//! The worktrees of the repositories of all sources and of the watched folders, with the
//! hub services inside them. One can be created for a ticket. A worktree is removed only on
//! request, and never while a service in it is not idle.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path as FsPath, PathBuf};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use hub_core::{Registry, ServiceRuntime, ServiceStatus};
use hub_discovery::repository_root;
use hub_git::{GitStatus, Worktree, resolve_path};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::App;
use crate::error::{ApiError, ApiJson, ApiResult, blocking};
use crate::records::Record;
use crate::workspaces::is_idle;
use crate::{jobs, setup};

/// Folders agents name `_wt-<ticket>` or `_wt-<ticket>-<suffix>`.
const TICKET_PREFIX: &str = "_wt-";
/// Where the Claude app makes its worktrees, inside the repository.
const CLAUDE_FOLDER: &str = "/.claude/worktrees/";
/// In characters.
const AGENT_LABEL_LIMIT: usize = 100;

#[derive(Serialize, utoipa::ToSchema)]
#[schema(as = WorktreeListing)]
pub(crate) struct Listing {
    repos: Vec<RepoView>,
    /// Records of created worktrees that are no longer there.
    gone: Vec<Record>,
}

#[derive(Serialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
struct RepoView {
    /// The main worktree, or the folder that was asked about if git failed there.
    #[schema(value_type = String)]
    root: PathBuf,
    from_source: bool,
    watched: bool,
    #[schema(required = true)]
    error: Option<String>,
    worktrees: Vec<WorktreeView>,
}

/// Who made a worktree, as far as the records and its path tell.
#[derive(Debug, PartialEq, Serialize, utoipa::ToSchema)]
#[serde(rename_all = "lowercase")]
enum Origin {
    Main,
    Hub,
    Claude,
    Agent,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, utoipa::ToSchema)]
#[serde(rename_all = "lowercase")]
enum TicketSource {
    Record,
    Branch,
    Folder,
}

#[derive(Serialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WorktreeView {
    #[serde(flatten)]
    worktree: Worktree,
    #[schema(required = true)]
    status: Option<GitStatus>,
    origin: Origin,
    #[schema(required = true)]
    ticket: Option<u64>,
    #[schema(required = true)]
    ticket_source: Option<TicketSource>,
    /// The label given when the hub created it.
    #[schema(required = true)]
    agent: Option<String>,
    /// When the hub created it, in seconds since the Unix epoch.
    #[schema(required = true)]
    created_at: Option<u64>,
    /// Of the `HEAD` commit, in seconds since the Unix epoch.
    #[schema(required = true)]
    last_commit_at: Option<u64>,
    services: Vec<ServiceInside>,
    /// Why removing it would be refused.
    #[schema(required = true)]
    remove_blocked: Option<String>,
}

#[derive(Serialize, utoipa::ToSchema)]
struct ServiceInside {
    id: String,
    name: String,
    status: ServiceStatus,
    ports: Vec<u16>,
}

#[derive(Deserialize, utoipa::ToSchema)]
pub(crate) struct Remove {
    #[schema(value_type = String)]
    path: PathBuf,
}

pub(crate) struct Repo {
    root: PathBuf,
    from_source: bool,
    watched: bool,
    pub(crate) worktrees: hub_git::Result<Vec<Worktree>>,
}

/// The repositories of all sources and their services and of the watched folders, each
/// once, ordered by the folder of the main worktree.
pub(crate) async fn repos(app: &App) -> ApiResult<Vec<Repo>> {
    let folders: Vec<PathBuf> = {
        let registry = app.registry();
        let sources = registry
            .list()
            .iter()
            .flat_map(|workspace| &workspace.sources);
        sources
            .flat_map(|source| {
                let services = source.services.iter().map(|service| &service.cwd);
                std::iter::once(&source.path).chain(services)
            })
            .cloned()
            .collect()
    };
    let home = app.home.clone();
    let roots: BTreeSet<PathBuf> = blocking(move || {
        Ok(folders
            .iter()
            .filter_map(|folder| repository_root(folder, &home))
            .collect())
    })
    .await?;

    let of_sources = roots.into_iter().map(|root| (root, true));
    let watched = app.watched.folders().into_iter().map(|root| (root, false));
    // Git runs for all of them at once.
    let tasks: Vec<_> = of_sources
        .chain(watched)
        .map(|(folder, from_source)| {
            let git = app.git.clone();
            tokio::spawn(async move {
                let worktrees = git.worktrees(&folder).await;
                (folder, from_source, worktrees)
            })
        })
        .collect();
    let mut repos = BTreeMap::new();
    for task in tasks {
        let (folder, from_source, worktrees) = task
            .await
            .map_err(|error| ApiError::internal(format!("task failed: {error}")))?;
        let root = match &worktrees {
            Ok(found) => found.first().map_or(folder, |main| main.path.clone()),
            Err(_) => folder,
        };
        // Several of the folders may be in worktrees of one repository.
        let repo = repos.entry(resolve_path(&root)).or_insert_with(|| Repo {
            root,
            from_source: false,
            watched: false,
            worktrees,
        });
        repo.from_source |= from_source;
        repo.watched |= !from_source;
    }
    Ok(repos.into_values().collect())
}

/// Every saved service of every workspace, as id, name and folder.
fn saved_services(registry: &Registry) -> Vec<(String, String, PathBuf)> {
    registry
        .list()
        .iter()
        .flat_map(|workspace| &workspace.sources)
        .flat_map(|source| &source.services)
        .map(|service| {
            let cwd = service.cwd.clone();
            (service.id.clone(), service.name.clone(), cwd)
        })
        .collect()
}

/// Whether `folder` is `worktree` or below it. `worktree` must come from `resolve_path`.
pub(crate) fn is_inside(folder: &FsPath, worktree: &FsPath) -> bool {
    resolve_path(folder).starts_with(worktree)
}

/// The services in `worktree` that are running, building or in between.
fn busy_services(app: &App, registry: &Registry, worktree: &FsPath) -> Vec<String> {
    saved_services(registry)
        .into_iter()
        .filter(|(id, _, cwd)| is_inside(cwd, worktree) && !is_idle(app, id))
        .map(|(_, name, _)| format!("\"{name}\""))
        .collect()
}

fn busy_message(busy: &[String]) -> String {
    format!(
        "Services in this worktree are running or building: {}; stop them first",
        busy.join(", ")
    )
}

/// A number made of ASCII digits only; `parse` alone would also take a sign.
fn number(digits: &str) -> Option<u64> {
    digits
        .bytes()
        .all(|byte| byte.is_ascii_digit())
        .then(|| digits.parse().ok())
        .flatten()
}

/// From the name of the folder or, as in `_wt-<ticket>/<repo>`, of the one around it.
fn folder_ticket(worktree: &FsPath) -> Option<u64> {
    let of = |folder: &FsPath| {
        let rest = folder.file_name()?.to_str()?.strip_prefix(TICKET_PREFIX)?;
        number(rest.split_once('-').map_or(rest, |(first, _)| first))
    };
    of(worktree).or_else(|| of(worktree.parent()?))
}

/// The first `#<digits>` in the branch name.
fn branch_ticket(branch: &str) -> Option<u64> {
    branch.split('#').skip(1).find_map(|after| {
        let end = after
            .find(|character: char| !character.is_ascii_digit())
            .unwrap_or(after.len());
        number(&after[..end])
    })
}

fn ticket(worktree: &Worktree, record: Option<&Record>) -> Option<(u64, TicketSource)> {
    if let Some(record) = record {
        return Some((record.ticket, TicketSource::Record));
    }
    if let Some(found) = worktree.branch.as_deref().and_then(branch_ticket) {
        return Some((found, TicketSource::Branch));
    }
    folder_ticket(&worktree.path).map(|found| (found, TicketSource::Folder))
}

fn origin(worktree: &Worktree, record: Option<&Record>) -> Origin {
    if worktree.is_main {
        return Origin::Main;
    }
    if record.is_some() {
        return Origin::Hub;
    }
    if worktree.path.to_string_lossy().contains(CLAUDE_FOLDER) {
        return Origin::Claude;
    }
    if folder_ticket(&worktree.path).is_some() {
        return Origin::Agent;
    }
    Origin::Other
}

async fn view(
    app: &App,
    worktree: Worktree,
    listed: &[Worktree],
    record: Option<Record>,
) -> WorktreeView {
    let links = record
        .as_ref()
        .map_or(&[][..], |record| record.links.as_slice());
    let inspection = app.git.inspect(&worktree, listed, links).await;
    let last_commit_at = if worktree.prunable {
        None
    } else {
        // A repository without a commit has none to give.
        app.git.last_commit_at(&worktree.path).await.ok()
    };
    let folder = resolve_path(&worktree.path);
    let (services, busy) = {
        let registry = app.registry();
        let services = saved_services(&registry)
            .into_iter()
            .filter(|(_, _, cwd)| is_inside(cwd, &folder))
            .map(|(id, name, _)| {
                let ServiceRuntime { status, ports, .. } = app.supervisor.runtime(&id);
                ServiceInside {
                    id,
                    name,
                    status,
                    ports,
                }
            })
            .collect();
        (services, busy_services(app, &registry, &folder))
    };
    // The main worktree stays whatever runs in it, so that is the reason to give.
    let remove_blocked = if !worktree.is_main && !busy.is_empty() {
        Some(busy_message(&busy))
    } else {
        let used = (!worktree.is_main)
            .then(|| jobs::worktree_user(app, &folder))
            .flatten();
        used.or_else(|| inspection.refusal.map(|refusal| refusal.to_string()))
    };
    let ticket = ticket(&worktree, record.as_ref());
    WorktreeView {
        origin: origin(&worktree, record.as_ref()),
        ticket: ticket.map(|(number, _)| number),
        ticket_source: ticket.map(|(_, source)| source),
        created_at: record.as_ref().map(|record| record.created_at),
        agent: record.and_then(|record| record.agent),
        worktree,
        status: inspection.status,
        last_commit_at,
        services,
        remove_blocked,
    }
}

pub(crate) async fn list(State(app): State<App>) -> ApiResult<Json<Listing>> {
    // Read before git is asked: a worktree created in between must not count as gone.
    let mut unmatched: BTreeMap<PathBuf, Record> = app
        .records
        .all()
        .into_iter()
        .map(|record| (resolve_path(&record.path), record))
        .collect();
    let mut listed_repos = BTreeSet::new();
    let mut listing = Vec::new();
    for repo in repos(&app).await? {
        let (found, error) = match repo.worktrees {
            Ok(found) => (found, None),
            Err(error) => (Vec::new(), Some(error.to_string())),
        };
        if error.is_none() {
            listed_repos.insert(resolve_path(&repo.root));
        }
        // Git runs for all of them at once.
        let found = Arc::new(found);
        let tasks: Vec<_> = found
            .iter()
            .cloned()
            .map(|worktree| {
                let record = (!worktree.is_main)
                    .then(|| unmatched.remove(&resolve_path(&worktree.path)))
                    .flatten();
                let (app, found) = (app.clone(), found.clone());
                tokio::spawn(async move { view(&app, worktree, &found, record).await })
            })
            .collect();
        let mut worktrees = Vec::new();
        for task in tasks {
            let view = task
                .await
                .map_err(|error| ApiError::internal(format!("task failed: {error}")))?;
            worktrees.push(view);
        }
        listing.push(RepoView {
            root: repo.root,
            from_source: repo.from_source,
            watched: repo.watched,
            error,
            worktrees,
        });
    }
    // A folder that is there, of a repository that was not asked, may well be a worktree
    // still. A record dropped by a removal in the meantime is not gone either.
    let kept = app.records.all();
    let gone = unmatched
        .into_iter()
        .filter(|(folder, record)| {
            kept.contains(record)
                && (!folder.exists() || listed_repos.contains(&resolve_path(&record.repo)))
        })
        .map(|(_, record)| record)
        .collect();
    Ok(Json(Listing {
        repos: listing,
        gone,
    }))
}

#[derive(Deserialize, utoipa::ToSchema)]
#[schema(as = NewWorktree)]
pub(crate) struct Create {
    #[schema(value_type = String)]
    repo: PathBuf,
    /// Digits, as a string or a number.
    ticket: Value,
    base: String,
    branch: Option<String>,
    agent: Option<String>,
    /// Whether to link `node_modules` and copy `.env*` files; yes if not said.
    setup: Option<bool>,
}

#[derive(Serialize, utoipa::ToSchema)]
pub(crate) struct Ready {
    #[serde(flatten)]
    worktree: WorktreeView,
    setup: Vec<setup::Step>,
}

/// The label of an agent; an empty one is none.
pub(crate) fn checked_agent(agent: Option<String>) -> ApiResult<Option<String>> {
    let agent = agent.filter(|agent| !agent.is_empty());
    if agent
        .as_ref()
        .is_some_and(|agent| agent.chars().count() > AGENT_LABEL_LIMIT)
    {
        return Err(ApiError::bad_request(format!(
            "the agent label is longer than {AGENT_LABEL_LIMIT} characters"
        )));
    }
    Ok(agent)
}

pub(crate) fn requested_ticket(value: &Value) -> ApiResult<u64> {
    match value {
        Value::String(digits) => number(digits),
        other => other.as_u64(),
    }
    .ok_or_else(|| ApiError::bad_request("the ticket must be a number made of digits only"))
}

/// The worktree of a repository for a ticket: the one the hub made before (200), else a
/// new one in `_wt-<ticket>/<repo folder>` next to the main one (201).
pub(crate) async fn create(
    State(app): State<App>,
    ApiJson(body): ApiJson<Create>,
) -> ApiResult<(StatusCode, Json<Ready>)> {
    let ticket = requested_ticket(&body.ticket)?;
    let agent = checked_agent(body.agent)?;
    let unknown = || {
        ApiError::not_found(format!(
            "not the main worktree of a known repository: {}",
            body.repo.display()
        ))
    };
    // A relative path would be read from wherever the daemon was started.
    if !body.repo.is_absolute() {
        return Err(unknown());
    }
    let wanted = resolve_path(&body.repo);
    let main = repos(&app)
        .await?
        .into_iter()
        .filter_map(|repo| repo.worktrees.ok()?.into_iter().next())
        .find(|main| resolve_path(&main.path) == wanted)
        .ok_or_else(unknown)?
        .path;
    let (Some(parent), Some(name)) = (main.parent(), main.file_name()) else {
        return Err(unknown());
    };
    let folder = parent.join(format!("{TICKET_PREFIX}{ticket}")).join(name);
    let (base, branch) = (body.base, body.branch);
    let with_setup = body.setup.unwrap_or(true);
    // In a task of its own: a request that is given up must not leave a worktree that is
    // cut short or has no record.
    let creation = tokio::spawn(async move {
        let key = resolve_path(&folder);
        // Before the wait too: a removal under way must not be waited out and undone.
        refuse_while_removed(&app, &key)?;
        let _turn = app.worktree_turn(&key).await;
        refuse_while_removed(&app, &key)?;
        let records = records_of(&app, &main, ticket);
        let (status, worktree, listed, mut record) = match existing(&app, &main, &records).await? {
            Some((worktree, listed, record)) => (StatusCode::OK, worktree, listed, record),
            None => {
                let wanted = Wanted {
                    ticket,
                    base,
                    branch,
                    agent,
                };
                let before = match records.into_iter().next() {
                    Some(record) => Before::Gone(record),
                    None if app.records.was_removed(&resolve_path(&main), ticket) => {
                        Before::Removed
                    }
                    None => Before::Nothing,
                };
                let record = add(&app, &main, &folder, wanted, before).await?;
                let listed = app.git.worktrees(&main).await?;
                let worktree = listed
                    .iter()
                    .find(|worktree| resolve_path(&worktree.path) == record.path)
                    .cloned()
                    .ok_or_else(|| {
                        ApiError::internal(format!(
                            "git does not list the new worktree: {}",
                            folder.display()
                        ))
                    })?;
                (StatusCode::CREATED, worktree, listed, record)
            }
        };
        // Before the view, whose status then covers what was added.
        let setup = if with_setup {
            let mut steps = setup::run(&app.git, &main, &worktree.path).await?;
            if status == StatusCode::OK {
                let before: Vec<PathBuf> = record
                    .links
                    .iter()
                    .filter(|link| !steps.iter().any(|step| step.linked() == Some(link)))
                    .cloned()
                    .collect();
                let again = setup::exclude_again(&app.git, &main, &worktree.path, &before);
                steps.extend(again.await);
            }
            steps
        } else {
            Vec::new()
        };
        remember_links(&app, &mut record, &setup);
        let worktree = view(&app, worktree, &listed, Some(record)).await;
        Ok((status, Json(Ready { worktree, setup })))
    });
    creation
        .await
        .map_err(|error| ApiError::internal(format!("task failed: {error}")))?
}

/// `folder` must come from `resolve_path`.
fn refuse_while_removed(app: &App, folder: &FsPath) -> ApiResult<()> {
    if app.is_worktree_being_removed(folder) {
        return Err(ApiError::conflict(format!(
            "the worktree is being removed, ask again afterwards: {}",
            folder.display()
        )));
    }
    Ok(())
}

/// Records the links setup has made, which a removal must know as the hub's own.
fn remember_links(app: &App, record: &mut Record, steps: &[setup::Step]) {
    let made: Vec<PathBuf> = steps
        .iter()
        .filter_map(setup::Step::linked)
        .filter(|link| !record.links.iter().any(|known| known == link))
        .map(FsPath::to_owned)
        .collect();
    if made.is_empty() {
        return;
    }
    record.links.extend(made);
    // Without it, the links stay excluded but count as changes no more, and the guard against
    // something else at their path is lost.
    if let Err(error) = app.records.add(record.clone()) {
        tracing::warn!(
            "cannot record the links in {}: {error:#}",
            record.path.display()
        );
    }
}

/// What the hub created for this ticket in the repository of `main`.
fn records_of(app: &App, main: &FsPath, ticket: u64) -> Vec<Record> {
    let repo = resolve_path(main);
    app.records
        .all()
        .into_iter()
        .filter(|record| record.ticket == ticket && resolve_path(&record.repo) == repo)
        .collect()
}

/// The recorded worktree that is still there, with all that git lists next to it.
async fn existing(
    app: &App,
    main: &FsPath,
    records: &[Record],
) -> ApiResult<Option<(Worktree, Vec<Worktree>, Record)>> {
    if records.is_empty() {
        return Ok(None);
    }
    let listed = app.git.worktrees(main).await?;
    let found = records.iter().find_map(|record| {
        let folder = resolve_path(&record.path);
        let worktree = listed.iter().find(|worktree| {
            !worktree.is_main
                && !worktree.prunable
                && worktree.path.is_dir()
                && resolve_path(&worktree.path) == folder
        })?;
        Some((worktree.clone(), record.clone()))
    });
    if let Some((worktree, _)) = &found
        && worktree.initializing
    {
        return Err(ApiError::conflict(format!(
            "git has the worktree locked as initializing: it is still being added, or was left half made: {}",
            worktree.path.display()
        )));
    }
    Ok(found.map(|(worktree, record)| (worktree, listed, record)))
}

struct Wanted {
    ticket: u64,
    base: String,
    branch: Option<String>,
    agent: Option<String>,
}

/// What the hub knows of an earlier worktree for the same ticket.
enum Before {
    Nothing,
    /// Its record, kept because it vanished behind the hub's back.
    Gone(Record),
    /// It was removed through the hub.
    Removed,
}

/// Adds the worktree at `folder` and records it. After an earlier one, a branch that is
/// asked for and is there locally is checked out again.
async fn add(
    app: &App,
    main: &FsPath,
    folder: &FsPath,
    wanted: Wanted,
    before: Before,
) -> ApiResult<Record> {
    // A worktree that is there despite a failure is the hub's too, so it is recorded.
    let left = |added: hub_git::Result<bool>| match added {
        Ok(done) => Ok((done, None)),
        Err(error @ hub_git::Error::WorktreeLeft { .. }) => Ok((true, Some(error))),
        Err(error) => Err(ApiError::from(error)),
    };
    let (restored, mut failure) = match (&before, &wanted.branch) {
        (Before::Gone(_) | Before::Removed, Some(branch)) => {
            left(app.git.add_worktree_of_branch(main, folder, branch).await)?
        }
        _ => (false, None),
    };
    if !restored {
        let branch = wanted.branch.as_deref();
        let added = app
            .git
            .add_worktree(main, folder, &wanted.base, branch)
            .await;
        (_, failure) = left(added.map(|()| true))?;
    }
    let path = resolve_path(folder);
    let record = match &before {
        // The folder is new, so none of the old links are in it.
        Before::Gone(old) if restored => Record {
            path,
            links: Vec::new(),
            ..old.clone()
        },
        _ => Record {
            path,
            repo: main.to_owned(),
            ticket: wanted.ticket,
            agent: wanted.agent,
            base: wanted.base,
            created_at: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |elapsed| elapsed.as_secs()),
            links: Vec::new(),
        },
    };
    let unsaved = |error: anyhow::Error| {
        ApiError::internal(format!(
            "the worktree was created at {}, but its record was not saved: {error:#}",
            folder.display()
        ))
    };
    app.records.add(record.clone()).map_err(unsaved)?;
    // One of the same folder has just been replaced.
    if let Before::Gone(old) = before {
        let old = resolve_path(&old.path);
        if old != record.path {
            app.records.forget(&old).map_err(unsaved)?;
        }
    }
    if let Some(failure) = failure {
        return Err(ApiError::refused(format!("{failure}\nIt was recorded.")));
    }
    Ok(record)
}

pub(crate) async fn remove(
    State(app): State<App>,
    ApiJson(body): ApiJson<Remove>,
) -> ApiResult<StatusCode> {
    let path = body.path;
    let repo = repos(&app)
        .await?
        .into_iter()
        .find(|repo| {
            repo.worktrees
                .iter()
                .flatten()
                .any(|worktree| !worktree.is_main && worktree.path == path)
        })
        .ok_or_else(|| {
            ApiError::not_found(format!(
                "not a removable worktree of a known repository: {}",
                path.display()
            ))
        })?;
    // In a task of its own: a request that is given up must not cut a removal short.
    let removal = tokio::spawn(async move {
        // Once, while the whole folder is still there.
        let folder = resolve_path(&path);
        let _removal = {
            // Held, so that no start can come between the check and the mark.
            let registry = app.registry();
            let busy = busy_services(&app, &registry, &folder);
            if !busy.is_empty() {
                return Err(ApiError::refused(busy_message(&busy)));
            }
            if let Some(used) = jobs::worktree_user(&app, &folder) {
                return Err(ApiError::refused(used));
            }
            app.begin_worktree_removal(&folder)?
        };
        // After the mark, which makes new requests refuse; one already preparing ends first.
        let _turn = app.worktree_turn(&folder).await;
        let links = app.records.of(&folder).map(|record| record.links);
        let links = links.unwrap_or_default();
        app.git.remove_worktree(&repo.root, &path, &links).await?;
        // The worktree is gone whatever happens to the record, which would then show so.
        if let Err(error) = app.records.removed_by_hub(&folder) {
            tracing::warn!("cannot drop the record of {}: {error:#}", folder.display());
        }
        Ok(StatusCode::NO_CONTENT)
    });
    removal
        .await
        .map_err(|error| ApiError::internal(format!("task failed: {error}")))?
}

#[cfg(test)]
mod tests {
    use super::*;

    fn worktree(path: &str, branch: Option<&str>, is_main: bool) -> Worktree {
        Worktree {
            path: path.into(),
            head: String::new(),
            branch: branch.map(str::to_owned),
            detached: branch.is_none(),
            locked: false,
            initializing: false,
            prunable: false,
            is_main,
        }
    }

    fn record(ticket: u64) -> Record {
        Record {
            path: "/code/_wt-1/app".into(),
            repo: "/code/app".into(),
            ticket,
            agent: None,
            base: "origin/uat".into(),
            created_at: 1,
            links: Vec::new(),
        }
    }

    #[test]
    fn the_folder_ticket_is_the_number_after_the_prefix() {
        let of = |name: &str| folder_ticket(&FsPath::new("/code").join(name));
        assert_eq!(of("_wt-4377"), Some(4377));
        assert_eq!(of("_wt-4377-reopen"), Some(4377));
        assert_eq!(of("_wt-4338/marketing"), Some(4338));
        for other in ["_wt-", "_wt-a1", "_wt-12a", "_wt-+12", "wt-12", "app"] {
            assert_eq!(of(other), None, "{other}");
        }
        assert_eq!(of("_wt-1/deeper/app"), None);
    }

    #[test]
    fn the_ticket_is_the_record_then_the_branch_then_the_folder() {
        let found = worktree("/code/_wt-2/app", Some("feature/#3-fix"), false);
        assert_eq!(
            ticket(&found, Some(&record(1))),
            Some((1, TicketSource::Record))
        );
        assert_eq!(ticket(&found, None), Some((3, TicketSource::Branch)));
        let found = worktree("/code/_wt-2/app", Some("topic-4"), false);
        assert_eq!(ticket(&found, None), Some((2, TicketSource::Folder)));
        assert_eq!(ticket(&worktree("/code/app", None, true), None), None);
        assert_eq!(branch_ticket("#x/#12/#13"), Some(12));
        assert_eq!(branch_ticket("a#"), None);
    }

    #[test]
    fn the_origin_is_told_by_the_record_and_the_path() {
        let of = |path: &str, is_main: bool| origin(&worktree(path, None, is_main), None);
        let recorded = worktree("/code/_wt-1/app", None, false);
        assert_eq!(origin(&recorded, Some(&record(1))), Origin::Hub);
        assert_eq!(of("/code/app", true), Origin::Main);
        assert_eq!(of("/code/_wt-1", true), Origin::Main);
        assert_eq!(
            of("/code/app/.claude/worktrees/kind-1a", false),
            Origin::Claude
        );
        assert_eq!(of("/code/_wt-4377-reopen", false), Origin::Agent);
        for other in ["/code/topic", "/code/.claude/other", "/code/_wt-x"] {
            assert_eq!(of(other, false), Origin::Other, "{other}");
        }
    }
}
