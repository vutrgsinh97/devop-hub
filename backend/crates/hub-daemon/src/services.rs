//! Actions on services, their live state and their logs.

use std::collections::BTreeMap;
use std::future::Future;
use std::pin::Pin;
use std::task::{Context, Poll, Waker};

use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use hub_core::{Registry, Service, ServiceRuntime, ServiceStatus};
use hub_supervisor::{Action, Supervisor};
use serde::{Deserialize, Serialize};

use crate::App;
use crate::error::{ApiError, ApiQuery, ApiResult, blocking};
use crate::state::{ActionFailure, find_service};

pub(crate) const DEFAULT_TAIL: usize = 1000;
pub(crate) const MAX_TAIL: usize = 10_000;

type Accepted = ApiResult<(StatusCode, Json<ServiceRuntime>)>;

pub(crate) async fn run(State(app): State<App>, Path(id): Path<String>) -> Accepted {
    act(&app, &id, Action::Run)
}

pub(crate) async fn stop(State(app): State<App>, Path(id): Path<String>) -> Accepted {
    act(&app, &id, Action::Stop)
}

pub(crate) async fn restart(State(app): State<App>, Path(id): Path<String>) -> Accepted {
    act(&app, &id, Action::Restart)
}

pub(crate) async fn build(State(app): State<App>, Path(id): Path<String>) -> Accepted {
    act(&app, &id, Action::Build)
}

pub(crate) async fn build_restart(State(app): State<App>, Path(id): Path<String>) -> Accepted {
    act(&app, &id, Action::BuildRestart)
}

fn act(app: &App, id: &str, action: Action) -> Accepted {
    let registry = app.registry();
    let service = find_service(&registry, id)?;
    start(app, &registry, service, action)?;
    Ok((StatusCode::ACCEPTED, Json(app.supervisor.runtime(id))))
}

/// Begins an action and returns as soon as the supervisor has accepted it. Taking the
/// locked registry guarantees that the service is still saved while it begins.
fn start(app: &App, _saved: &Registry, service: Service, action: Action) -> ApiResult<()> {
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

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Refused {
    service_id: String,
    message: String,
}

#[derive(Serialize)]
pub(crate) struct WorkspaceStop {
    stopping: Vec<String>,
    refused: Vec<Refused>,
}

/// Stops every service of the workspace that has a process. A refusal is an error only
/// if nothing at all could be stopped.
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
    for service in workspace.sources.iter().flat_map(|source| &source.services) {
        let runtime = app.supervisor.runtime(&service.id);
        if runtime.pid.is_none() || runtime.status == ServiceStatus::Stopping {
            continue;
        }
        match start(&app, &registry, service.clone(), Action::Stop) {
            Ok(()) => outcome.stopping.push(service.id.clone()),
            Err(error) => outcome.refused.push(Refused {
                service_id: service.id.clone(),
                message: error.message().to_owned(),
            }),
        }
    }
    if outcome.stopping.is_empty() && !outcome.refused.is_empty() {
        let reasons: Vec<&str> = outcome.refused.iter().map(|r| r.message.as_str()).collect();
        return Err(ApiError::refused(reasons.join("; ")));
    }
    Ok((StatusCode::ACCEPTED, Json(outcome)))
}

/// The state of every saved service.
pub(crate) fn runtimes(app: &App) -> BTreeMap<String, ServiceRuntime> {
    app.registry()
        .list()
        .iter()
        .flat_map(|workspace| &workspace.sources)
        .flat_map(|source| &source.services)
        .map(|service| (service.id.clone(), app.supervisor.runtime(&service.id)))
        .collect()
}

pub(crate) async fn runtime(State(app): State<App>) -> Json<BTreeMap<String, ServiceRuntime>> {
    Json(runtimes(&app))
}

#[derive(Deserialize)]
pub(crate) struct Tail {
    tail: Option<usize>,
}

#[derive(Serialize)]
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
