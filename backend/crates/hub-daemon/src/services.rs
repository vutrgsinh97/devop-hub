//! Actions on services, their live state and their logs.

use std::collections::{BTreeMap, BTreeSet};
use std::future::Future;
use std::pin::Pin;
use std::task::{Context, Poll, Waker};

use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use hub_core::{Registry, Service, ServiceRuntime, ServiceStatus, Workspace};
use hub_supervisor::{Action, Supervisor};
use serde::{Deserialize, Serialize};

use crate::App;
use crate::error::{ApiError, ApiQuery, ApiResult, blocking};
use crate::jobs::End;
use crate::shared_env::{read_secrets, with_shared_env};
use crate::state::{ActionFailure, find_in_workspace, find_service};

pub(crate) const DEFAULT_TAIL: usize = 1000;
pub(crate) const MAX_TAIL: usize = 10_000;

type Accepted = ApiResult<(StatusCode, Json<RuntimeView>)>;

/// The job that holds a service.
#[derive(Debug, PartialEq, Serialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct HeldBy {
    job_id: String,
    ticket: u64,
}

/// The live state of a service as the API tells it.
#[derive(Debug, PartialEq, Serialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RuntimeView {
    #[serde(flatten)]
    runtime: ServiceRuntime,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    held_by: Option<HeldBy>,
}

pub(crate) fn runtime_view(app: &App, service_id: &str, runtime: ServiceRuntime) -> RuntimeView {
    let held_by = app.jobs.holder(service_id).map(|job| HeldBy {
        job_id: job.id,
        ticket: job.ticket,
    });
    RuntimeView { runtime, held_by }
}

/// Refuses while a job holds the service.
pub(crate) fn require_not_held(app: &App, service_id: &str) -> ApiResult<()> {
    match app.jobs.holder(service_id) {
        Some(job) => Err(ApiError::refused(format!(
            "held by job {} (ticket #{}); cancel the job or wait for it to end",
            job.id, job.ticket
        ))),
        None => Ok(()),
    }
}

/// The user stopped the service: a job that holds it has failed, unless it was ending
/// already, and does not start it again. Returns false if no job holds it.
fn fail_holder(app: &App, service: &Service) -> bool {
    app.jobs.holder(&service.id).is_some_and(|job| {
        // Before the end is asked for, which the job then acts on.
        app.jobs.keep_stopped(&service.id);
        let why = format!("\"{}\" was stopped by the user", service.name);
        app.jobs.end(&job.id, End::Failed(why));
        true
    })
}

/// The Stop of a held service that the supervisor would refuse: its job is building it, or
/// it has no process. The job fails all the same, which ends its build. Returns false if
/// the service is to be stopped the ordinary way.
fn stop_for_job(app: &App, service: &Service) -> bool {
    let runtime = app.supervisor.runtime(&service.id);
    let has_process = runtime.pid.is_some();
    if runtime.status == ServiceStatus::Building && app.jobs.stop_built(&service.id, has_process) {
        fail_holder(app, service);
        return true;
    }
    !has_process && fail_holder(app, service)
}

pub(crate) async fn run(State(app): State<App>, Path(id): Path<String>) -> Accepted {
    act(&app, &id, Action::Run).await
}

pub(crate) async fn stop(State(app): State<App>, Path(id): Path<String>) -> Accepted {
    act(&app, &id, Action::Stop).await
}

pub(crate) async fn restart(State(app): State<App>, Path(id): Path<String>) -> Accepted {
    act(&app, &id, Action::Restart).await
}

pub(crate) async fn build(State(app): State<App>, Path(id): Path<String>) -> Accepted {
    act(&app, &id, Action::Build).await
}

pub(crate) async fn build_restart(State(app): State<App>, Path(id): Path<String>) -> Accepted {
    act(&app, &id, Action::BuildRestart).await
}

async fn act(app: &App, id: &str, action: Action) -> Accepted {
    let require_startable = |workspace: &Workspace, service: &Service| match action {
        Action::Stop => Ok(()),
        _ => {
            require_not_held(app, &service.id)?;
            app.require_not_removing(&workspace.id)?;
            app.require_worktree_kept(&service.cwd)
        }
    };
    // Stopping starts nothing, so it must not depend on the secrets.
    let with_secrets = action != Action::Stop;
    with_env(
        app,
        id,
        with_secrets,
        require_startable,
        |registry, service| {
            if action == Action::Stop && stop_for_job(app, &service) {
                return Ok(());
            }
            start(app, registry, service.clone(), action)?;
            if action == Action::Stop {
                fail_holder(app, &service);
            }
            Ok(())
        },
    )
    .await?;
    let runtime = runtime_view(app, id, app.supervisor.runtime(id));
    Ok((StatusCode::ACCEPTED, Json(runtime)))
}

/// Calls `then` with the service as it is to be started, with the registry held. `require`
/// must pass both before the secrets are read and right before `then`.
pub(crate) async fn with_env<T>(
    app: &App,
    id: &str,
    with_secrets: bool,
    require: impl Fn(&Workspace, &Service) -> ApiResult<()>,
    then: impl FnOnce(&Registry, Service) -> ApiResult<T>,
) -> ApiResult<T> {
    let needed = |workspace: &Workspace| {
        if with_secrets {
            workspace.secret_env_keys.clone()
        } else {
            BTreeSet::new()
        }
    };
    loop {
        let (workspace_id, keys) = {
            let registry = app.registry();
            let (workspace, service) = find_in_workspace(&registry, id)?;
            require(workspace, service)?;
            (workspace.id.clone(), needed(workspace))
        };
        // Read without the registry held: the Keychain may wait for the user.
        let secrets = if keys.is_empty() {
            BTreeMap::new()
        } else {
            let (app, keys) = (app.clone(), keys.clone());
            blocking(move || read_secrets(&app, &workspace_id, &keys)).await?
        };

        let registry = app.registry();
        let (workspace, service) = find_in_workspace(&registry, id)?;
        // A removal or a job may have begun while the secrets were read.
        require(workspace, service)?;
        // A secret was added or removed while the others were read.
        if needed(workspace) != keys {
            continue;
        }
        let service = with_shared_env(workspace, secrets, service);
        return then(&registry, service);
    }
}

/// Begins an action and returns as soon as the supervisor has accepted it. Taking the
/// locked registry guarantees that the service is still saved while it begins.
pub(crate) fn start(
    app: &App,
    _saved: &Registry,
    service: Service,
    action: Action,
) -> ApiResult<()> {
    let service_id = service.id.clone();
    let mut work = Box::pin(perform(app.supervisor.clone(), service, action));
    // The supervisor decides on a refusal before it first waits, so one poll tells
    // whether the action was accepted. What remains runs in a task of its own.
    if let Poll::Ready(result) = Pin::new(&mut work).poll(&mut Context::from_waker(Waker::noop())) {
        return Ok(result?);
    }
    let failures = app.failures.clone();
    tokio::spawn(async move {
        if let Err(error) = work.await {
            tracing::warn!("{action} of service {service_id} failed: {error}");
            // Sending fails only when nobody listens.
            let _ = failures.send(ActionFailure {
                service_id,
                action: name_of(action),
                message: error.to_string(),
            });
        }
    });
    Ok(())
}

/// The result of a build is part of the runtime, so it is not returned here.
async fn perform(
    supervisor: Supervisor,
    service: Service,
    action: Action,
) -> hub_supervisor::Result<()> {
    match action {
        Action::Run => supervisor.run(&service).await,
        Action::Stop => supervisor.stop(&service.id).await,
        Action::Restart => supervisor.restart(&service).await,
        Action::Build => supervisor.build(&service).await.map(drop),
        Action::BuildRestart => supervisor.build_restart(&service).await.map(drop),
    }
}

/// The action as it appears in its URL.
fn name_of(action: Action) -> &'static str {
    match action {
        Action::Run => "run",
        Action::Stop => "stop",
        Action::Restart => "restart",
        Action::Build => "build",
        Action::BuildRestart => "build-restart",
    }
}

#[derive(Serialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Refused {
    service_id: String,
    message: String,
}

#[derive(Serialize, utoipa::ToSchema)]
pub(crate) struct WorkspaceStop {
    stopping: Vec<String>,
    refused: Vec<Refused>,
}

/// Stops every service of the workspace that has a process, and fails the jobs that hold
/// one of its services. A refusal is an error only if nothing at all could be stopped.
pub(crate) async fn stop_workspace(
    State(app): State<App>,
    Path(id): Path<String>,
) -> ApiResult<(StatusCode, Json<WorkspaceStop>)> {
    let registry = app.registry();
    let workspace = registry
        .get(&id)
        .ok_or_else(|| ApiError::not_found(format!("workspace not found: {id}")))?;
    let mut outcome = WorkspaceStop {
        stopping: Vec::new(),
        refused: Vec::new(),
    };
    let mut failed_job = false;
    let mut on_the_way_down = Vec::new();
    for service in workspace.sources.iter().flat_map(|source| &source.services) {
        let runtime = app.supervisor.runtime(&service.id);
        let has_process = runtime.pid.is_some() && runtime.status != ServiceStatus::Stopping;
        if stop_for_job(&app, service) {
            failed_job = true;
            if has_process {
                outcome.stopping.push(service.id.clone());
            }
            continue;
        }
        if !has_process {
            if runtime.status == ServiceStatus::Stopping {
                on_the_way_down.push(&service.id);
            }
            continue;
        }
        match start(&app, &registry, service.clone(), Action::Stop) {
            Ok(()) => {
                fail_holder(&app, service);
                outcome.stopping.push(service.id.clone());
            }
            Err(error) => outcome.refused.push(Refused {
                service_id: service.id.clone(),
                message: error.message().to_owned(),
            }),
        }
    }
    // One that was stopping already stays down if its job is ending, by this Stop or
    // otherwise. A job that goes on starts it again as usual.
    for service_id in on_the_way_down {
        app.jobs.keep_stopped_if_ending(service_id);
    }
    if outcome.stopping.is_empty() && !failed_job && !outcome.refused.is_empty() {
        let reasons: Vec<&str> = outcome.refused.iter().map(|r| r.message.as_str()).collect();
        return Err(ApiError::refused(reasons.join("; ")));
    }
    Ok((StatusCode::ACCEPTED, Json(outcome)))
}

/// The state of every saved service.
pub(crate) fn runtimes(app: &App) -> BTreeMap<String, RuntimeView> {
    app.registry()
        .list()
        .iter()
        .flat_map(|workspace| &workspace.sources)
        .flat_map(|source| &source.services)
        .map(|service| {
            let runtime = app.supervisor.runtime(&service.id);
            let view = runtime_view(app, &service.id, runtime);
            (service.id.clone(), view)
        })
        .collect()
}

pub(crate) async fn runtime(State(app): State<App>) -> Json<BTreeMap<String, RuntimeView>> {
    Json(runtimes(&app))
}

#[derive(Deserialize)]
pub(crate) struct Tail {
    tail: Option<usize>,
}

#[derive(Serialize, utoipa::ToSchema)]
pub(crate) struct LogLines {
    lines: Vec<String>,
}

pub(crate) async fn logs(
    State(app): State<App>,
    Path(id): Path<String>,
    ApiQuery(query): ApiQuery<Tail>,
) -> ApiResult<Json<LogLines>> {
    find_service(&app.registry(), &id)?;
    let count = query.tail.unwrap_or(DEFAULT_TAIL).min(MAX_TAIL);
    let supervisor = app.supervisor.clone();
    let lines = blocking(move || Ok(supervisor.log_tail(&id, count)?)).await?;
    Ok(Json(LogLines { lines }))
}
