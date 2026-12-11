//! The queue of build and run jobs: an agent asks for its ticket's code to be built or
//! run, one job at a time per workspace, after the user's approval where the workspace
//! asks for it.

mod folder;
mod install;
mod runner;
mod store;
mod support;

use std::path::{Path as FsPath, PathBuf};
use std::time::Duration;

use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use hub_core::fsutil::new_id;
use hub_core::{Service, Workspace};
use hub_discovery::repository_root;
use hub_git::{Worktree, resolve_path};
use hub_tasks::now_ms;
use serde::Deserialize;
use serde_json::Value;
use tokio::time::sleep;

use runner::spoken;
pub(crate) use runner::{cancel_waiting, pump, recover, worktree_user};
pub(crate) use store::{End, Job, Jobs};
use store::{JobKind, JobRepo, JobState, JobSupport};

use crate::App;
use crate::error::{ApiError, ApiJson, ApiQuery, ApiResult};
use crate::worktrees::{Repo, checked_agent, repos, requested_ticket};

/// The longest `wait` holds a request, in seconds.
const MAX_WAIT: u64 = 10 * 60;

#[derive(Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
#[schema(as = NewJob)]
pub(crate) struct Create {
    workspace_id: String,
    /// Digits, as a string or a number.
    ticket: Value,
    agent: Option<String>,
    kind: JobKind,
    repos: Vec<JobRepo>,
    /// Every service of the workspace in the repositories, if not said.
    services: Option<Vec<String>>,
    /// Repositories the test needs that have no change; only for `run`.
    support: Option<Vec<NewSupport>>,
}

#[derive(Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct NewSupport {
    /// The main worktree, which must be on a clean `uat` when the job runs.
    #[schema(value_type = String)]
    repo: PathBuf,
    /// Every service of the workspace in the repository, if not said.
    services: Option<Vec<String>>,
}

/// The worktrees of the repository whose main worktree is `repo`.
fn worktrees_of<'a>(known: &'a [Repo], repo: &FsPath) -> Option<&'a [Worktree]> {
    // A relative path would be read from wherever the daemon was started.
    if !repo.is_absolute() {
        return None;
    }
    let main = resolve_path(repo);
    known
        .iter()
        .filter_map(|known| known.worktrees.as_deref().ok())
        .find(|listed| {
            listed
                .first()
                .is_some_and(|first| resolve_path(&first.path) == main)
        })
}

fn unknown_repo(repo: &FsPath) -> String {
    format!(
        "not the main worktree of a known repository: {}",
        repo.display()
    )
}

fn listed_twice(repo: &FsPath) -> ApiError {
    ApiError::bad_request(format!(
        "the repository is listed twice: {}",
        repo.display()
    ))
}

/// The repository and the worktree of it, both as git names them.
fn known_repos(known: &[Repo], wanted: Vec<JobRepo>) -> ApiResult<Vec<JobRepo>> {
    if wanted.is_empty() {
        return Err(ApiError::bad_request("a job needs at least one repository"));
    }
    let mut found: Vec<JobRepo> = Vec::new();
    for JobRepo { repo, worktree } in wanted {
        let listed = worktrees_of(known, &repo)
            .filter(|_| worktree.is_absolute())
            .ok_or_else(|| ApiError::not_found(unknown_repo(&repo)))?;
        let folder = resolve_path(&worktree);
        let worktree = listed
            .iter()
            .find(|listed| {
                !listed.is_main && !listed.prunable && resolve_path(&listed.path) == folder
            })
            .ok_or_else(|| {
                ApiError::not_found(format!(
                    "not a worktree of that repository: {}",
                    worktree.display()
                ))
            })?;
        let repo = listed[0].path.clone();
        if found.iter().any(|other| other.repo == repo) {
            return Err(listed_twice(&repo));
        }
        found.push(JobRepo {
            repo,
            worktree: worktree.path.clone(),
        });
    }
    Ok(found)
}

/// The support repositories as git names them, each with the services said for it. None of
/// them may be one of `repos`.
fn known_support(
    known: &[Repo],
    repos: &[JobRepo],
    wanted: Vec<NewSupport>,
) -> ApiResult<Vec<NewSupport>> {
    let mut found: Vec<NewSupport> = Vec::new();
    for NewSupport { repo, services } in wanted {
        let listed =
            worktrees_of(known, &repo).ok_or_else(|| ApiError::bad_request(unknown_repo(&repo)))?;
        let repo = listed[0].path.clone();
        if repos.iter().any(|other| other.repo == repo) {
            return Err(ApiError::bad_request(format!(
                "the repository is in both repos and support: {}",
                repo.display()
            )));
        }
        if found.iter().any(|other| other.repo == repo) {
            return Err(listed_twice(&repo));
        }
        found.push(NewSupport { repo, services });
    }
    Ok(found)
}

/// The ids of the services in the repositories that the job acts on: those said, else all.
fn job_services<'a>(
    workspace: &Workspace,
    home: &FsPath,
    repos: impl Iterator<Item = &'a PathBuf>,
    kind: JobKind,
    wanted: Option<Vec<String>>,
) -> ApiResult<Vec<String>> {
    let mains: Vec<PathBuf> = repos.map(|repo| resolve_path(repo)).collect();
    let inside: Vec<&Service> = workspace
        .sources
        .iter()
        .flat_map(|source| &source.services)
        .filter(|service| {
            repository_root(&service.cwd, home)
                .is_some_and(|root| mains.contains(&resolve_path(&root)))
        })
        .collect();
    // Without a build command there is nothing a job that only builds can do.
    let usable = |service: &Service| kind == JobKind::Run || service.build.is_some();
    let ids = match wanted {
        Some(wanted) => {
            let mut ids = Vec::new();
            for id in wanted {
                let service = inside
                    .iter()
                    .find(|service| service.id == id)
                    .ok_or_else(|| {
                        ApiError::bad_request(format!(
                            "not a service of the workspace in a listed repository: {id}"
                        ))
                    })?;
                if !usable(service) {
                    return Err(ApiError::bad_request(format!(
                        "\"{}\" has no build command",
                        service.name
                    )));
                }
                if !ids.contains(&id) {
                    ids.push(id);
                }
            }
            ids
        }
        None => inside
            .iter()
            .filter(|service| usable(service))
            .map(|service| service.id.clone())
            .collect(),
    };
    Ok(ids)
}

pub(crate) async fn create(
    State(app): State<App>,
    ApiJson(body): ApiJson<Create>,
) -> ApiResult<(StatusCode, Json<Job>)> {
    let ticket = requested_ticket(&body.ticket)?;
    let agent = checked_agent(body.agent)?;
    let wanted_support = body.support.unwrap_or_default();
    if body.kind == JobKind::Build && !wanted_support.is_empty() {
        return Err(ApiError::bad_request(
            "support repositories are only for a job of kind \"run\"",
        ));
    }
    let known = repos(&app).await?;
    let repos = known_repos(&known, body.repos)?;
    let wanted_support = known_support(&known, &repos, wanted_support)?;
    let job = {
        // Held, so that no removal of the workspace or a worktree can come in between.
        let registry = app.registry();
        let workspace = registry.get(&body.workspace_id).ok_or_else(|| {
            ApiError::not_found(format!("workspace not found: {}", body.workspace_id))
        })?;
        app.require_not_removing(&workspace.id)?;
        for repo in &repos {
            app.require_worktree_kept(&repo.worktree)?;
            if !repo.worktree.is_dir() {
                return Err(ApiError::not_found(format!(
                    "the worktree is gone: {}",
                    repo.worktree.display()
                )));
            }
        }
        let mains = repos.iter().map(|repo| &repo.repo);
        let services = job_services(workspace, &app.home, mains, body.kind, body.services)?;
        if services.is_empty() {
            return Err(ApiError::bad_request(
                "no service of the workspace to act on in the listed repositories",
            ));
        }
        let mut support = Vec::new();
        for NewSupport { repo, services } in wanted_support {
            let main = std::iter::once(&repo);
            let services = job_services(workspace, &app.home, main, body.kind, services)?;
            if services.is_empty() {
                return Err(ApiError::bad_request(format!(
                    "no service of the workspace in the support repository: {}",
                    repo.display()
                )));
            }
            support.push(JobSupport {
                repo,
                services,
                pulled: false,
                results: Vec::new(),
                refused: None,
            });
        }
        let state = if workspace.needs_approval {
            JobState::AwaitingApproval
        } else {
            JobState::Queued
        };
        let job = Job {
            id: new_id("job"),
            workspace_id: workspace.id.clone(),
            ticket,
            agent,
            kind: body.kind,
            repos,
            services,
            support,
            state,
            reason: None,
            created_at: now_ms(),
            started_at: None,
            ready_at: None,
            expires_at: None,
            ended_at: None,
            builds: Vec::new(),
            stopped_shared: Vec::new(),
            started: Vec::new(),
            restore_errors: Vec::new(),
            warnings: Vec::new(),
        };
        app.jobs.add(job.clone()).map_err(unsaved)?;
        job
    };
    if job.state == JobState::AwaitingApproval {
        app.notifications
            .job_awaiting_approval(&job.workspace_id, &job.id, job.ticket);
    }
    pump(&app);
    let job = app.jobs.get(&job.id).unwrap_or(job);
    Ok((StatusCode::CREATED, Json(job)))
}

fn unsaved(error: anyhow::Error) -> ApiError {
    ApiError::internal(format!("cannot save the job: {error:#}"))
}

fn unknown(id: &str) -> ApiError {
    ApiError::not_found(format!("job not found: {id}"))
}

fn find(app: &App, id: &str) -> ApiResult<Job> {
    app.jobs.get(id).ok_or_else(|| unknown(id))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Listed {
    workspace_id: Option<String>,
}

/// Oldest first, which is the order of the queue.
pub(crate) async fn list(
    State(app): State<App>,
    ApiQuery(query): ApiQuery<Listed>,
) -> Json<Vec<Job>> {
    let mut jobs = app.jobs.all();
    if let Some(workspace_id) = query.workspace_id {
        jobs.retain(|job| job.workspace_id == workspace_id);
    }
    Json(jobs)
}

pub(crate) async fn get(State(app): State<App>, Path(id): Path<String>) -> ApiResult<Json<Job>> {
    Ok(Json(find(&app, &id)?))
}

#[derive(Deserialize)]
pub(crate) struct Wait {
    /// In seconds.
    timeout: Option<u64>,
}

/// Answers once the job is `ready` or over, else after the timeout with the job as it is.
pub(crate) async fn wait(
    State(app): State<App>,
    Path(id): Path<String>,
    ApiQuery(query): ApiQuery<Wait>,
) -> ApiResult<Json<Job>> {
    // Before the job is read, so that no change falls in between.
    let mut changes = app.jobs.subscribe();
    let seconds = query.timeout.unwrap_or(MAX_WAIT).min(MAX_WAIT);
    let expired = sleep(Duration::from_secs(seconds));
    tokio::pin!(expired);
    let stopping = app.stopping();
    tokio::pin!(stopping);
    loop {
        let job = find(&app, &id)?;
        if job.state == JobState::Ready || job.state.is_final() {
            return Ok(Json(job));
        }
        tokio::select! {
            () = &mut expired => break,
            () = &mut stopping => break,
            // One that was missed is seen when the job is read again.
            _ = changes.recv() => {}
        }
    }
    Ok(Json(find(&app, &id)?))
}

/// Applies `change` to a job in a state it accepts; refuses otherwise.
fn change(app: &App, id: &str, change: impl FnOnce(&mut Job) -> bool) -> ApiResult<Job> {
    let (changed, job) = app
        .jobs
        .update(id, change)
        .map_err(unsaved)?
        .ok_or_else(|| unknown(id))?;
    if !changed {
        return Err(not_now(&job));
    }
    Ok(job)
}

fn not_now(job: &Job) -> ApiError {
    let state = serde_json::to_value(job.state).unwrap_or_default();
    ApiError::refused(format!(
        "not possible while the job is {}",
        state.as_str().unwrap_or_default()
    ))
}

/// The agent has finished with a ready job.
pub(crate) async fn done(State(app): State<App>, Path(id): Path<String>) -> ApiResult<Json<Job>> {
    let job = find(&app, &id)?;
    if job.state != JobState::Ready || !app.jobs.end(&id, End::Done) {
        return Err(not_now(&find(&app, &id)?));
    }
    Ok(Json(find(&app, &id)?))
}

pub(crate) async fn cancel(State(app): State<App>, Path(id): Path<String>) -> ApiResult<Json<Job>> {
    let waiting = change(&app, &id, |job| {
        if !matches!(job.state, JobState::AwaitingApproval | JobState::Queued) {
            return false;
        }
        job.state = JobState::Cancelled;
        job.ended_at = Some(now_ms());
        true
    });
    match waiting {
        Ok(job) => {
            app.notifications.job_decided(&id);
            // Later jobs of its workspace may have waited behind it.
            pump(&app);
            Ok(Json(job))
        }
        // It may be under way, which ends it in its own time.
        Err(_) if app.jobs.end(&id, End::Cancelled) => Ok(Json(find(&app, &id)?)),
        Err(refusal) => Err(refusal),
    }
}

pub(crate) async fn approve(
    State(app): State<App>,
    Path(id): Path<String>,
) -> ApiResult<Json<Job>> {
    change(&app, &id, |job| {
        if job.state != JobState::AwaitingApproval {
            return false;
        }
        job.state = JobState::Queued;
        true
    })?;
    app.notifications.job_decided(&id);
    pump(&app);
    Ok(Json(find(&app, &id)?))
}

#[derive(Deserialize, utoipa::ToSchema)]
pub(crate) struct Reject {
    reason: String,
}

pub(crate) async fn reject(
    State(app): State<App>,
    Path(id): Path<String>,
    ApiJson(body): ApiJson<Reject>,
) -> ApiResult<Json<Job>> {
    let job = change(&app, &id, |job| {
        if job.state != JobState::AwaitingApproval {
            return false;
        }
        job.state = JobState::Rejected;
        job.reason = Some(body.reason);
        job.ended_at = Some(now_ms());
        true
    })?;
    app.notifications.job_decided(&id);
    Ok(Json(job))
}
