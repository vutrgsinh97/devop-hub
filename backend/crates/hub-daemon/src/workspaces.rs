//! Saved workspaces and their sources. Nothing that still has a process or a build may
//! be removed, or it could no longer be stopped.

use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use hub_core::{Service, ServiceStatus, Source, Workspace};
use serde::Deserialize;

use crate::error::{ApiError, ApiJson, ApiResult, blocking};
use crate::services::require_not_held;
use crate::views::{SourceView, WorkspaceView};
use crate::{App, jobs, shared_env, views};

#[derive(Deserialize, utoipa::ToSchema)]
pub(crate) struct Name {
    name: String,
}

pub(crate) async fn list(State(app): State<App>) -> ApiResult<Json<Vec<WorkspaceView>>> {
    // Copied first, so that the registry is not held while folders are read.
    let saved = app.registry().list().to_vec();
    Ok(Json(views::workspaces(&app, saved).await?))
}

pub(crate) async fn add(
    State(app): State<App>,
    ApiJson(body): ApiJson<Name>,
) -> ApiResult<(StatusCode, Json<WorkspaceView>)> {
    let workspace = app.registry().add(body.name)?;
    let view = views::workspace(&app, workspace).await?;
    Ok((StatusCode::CREATED, Json(view)))
}

pub(crate) async fn rename(
    State(app): State<App>,
    Path(id): Path<String>,
    ApiJson(body): ApiJson<Name>,
) -> ApiResult<Json<WorkspaceView>> {
    let workspace = app.registry().rename(&id, body.name)?;
    Ok(Json(views::workspace(&app, workspace).await?))
}

pub(crate) async fn remove(
    State(app): State<App>,
    Path(id): Path<String>,
) -> ApiResult<StatusCode> {
    let removing = app.clone();
    let removed = blocking(move || {
        let app = removing;
        let _changing = app.secret_changes();
        // The secrets go before the workspace: if the Keychain refuses, the workspace
        // stays and removing it can be tried again. Nothing of it can be started in the
        // meantime, so it is still idle when it is removed.
        let (_removal, secret_keys) = {
            let registry = app.registry();
            let workspace = registry.get(&id);
            require_idle_workspace(&app, workspace)?;
            let keys = workspace.map(|workspace| workspace.secret_env_keys.clone());
            (app.begin_removal(&id), keys)
        };
        for key in secret_keys.iter().flatten() {
            shared_env::delete_secret(&app, &id, key)?;
        }
        app.registry().remove(&id)?;
        jobs::cancel_waiting(&app, &id);
        Ok(StatusCode::NO_CONTENT)
    })
    .await;
    // A job that was passed over during a removal that failed has its turn now.
    jobs::pump(&app);
    removed
}

fn require_idle_workspace(app: &App, workspace: Option<&Workspace>) -> ApiResult<()> {
    let sources = workspace
        .into_iter()
        .flat_map(|workspace| &workspace.sources);
    require_idle(app, sources.flat_map(|source| &source.services))
}

#[derive(Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Approval {
    needs_approval: bool,
}

/// Whether jobs of the workspace wait for the user's approval. Jobs already waiting for
/// it stay as they are.
pub(crate) async fn set_approval(
    State(app): State<App>,
    Path(id): Path<String>,
    ApiJson(body): ApiJson<Approval>,
) -> ApiResult<Json<WorkspaceView>> {
    let workspace = app
        .registry()
        .set_needs_approval(&id, body.needs_approval)?;
    Ok(Json(views::workspace(&app, workspace).await?))
}

pub(crate) async fn add_source(
    State(app): State<App>,
    Path(id): Path<String>,
    ApiJson(source): ApiJson<Source>,
) -> ApiResult<(StatusCode, Json<SourceView>)> {
    let source = app.registry().add_source(&id, source)?;
    let view = views::source(&app, source).await?;
    Ok((StatusCode::CREATED, Json(view)))
}

pub(crate) async fn update_source(
    State(app): State<App>,
    Path((id, source_id)): Path<(String, String)>,
    ApiJson(mut source): ApiJson<Source>,
) -> ApiResult<Json<SourceView>> {
    source.id = source_id;
    let source = replace_source(&app, &id, source)?;
    Ok(Json(views::source(&app, source).await?))
}

/// Saves the new version of a source, unless it drops a service that is busy.
fn replace_source(app: &App, id: &str, source: Source) -> ApiResult<Source> {
    let mut registry = app.registry();
    if let Some(saved) = find_source(registry.get(id), &source.id) {
        let dropped = saved
            .services
            .iter()
            .filter(|old| !source.services.iter().any(|new| new.id == old.id));
        require_idle(app, dropped)?;
    }
    Ok(registry.update_source(id, source)?)
}

pub(crate) async fn remove_source(
    State(app): State<App>,
    Path((id, source_id)): Path<(String, String)>,
) -> ApiResult<StatusCode> {
    let mut registry = app.registry();
    if let Some(source) = find_source(registry.get(&id), &source_id) {
        require_idle(&app, &source.services)?;
    }
    registry.remove_source(&id, &source_id)?;
    Ok(StatusCode::NO_CONTENT)
}

fn find_source<'a>(workspace: Option<&'a Workspace>, source_id: &str) -> Option<&'a Source> {
    workspace?
        .sources
        .iter()
        .find(|source| source.id == source_id)
}

/// Stopped or exited, which excludes a running build.
pub(crate) fn is_idle(app: &App, service_id: &str) -> bool {
    matches!(
        app.supervisor.runtime(service_id).status,
        ServiceStatus::Stopped | ServiceStatus::Exited { .. }
    )
}

/// Refuses unless every service is idle and held by no job.
fn require_idle<'a>(app: &App, services: impl IntoIterator<Item = &'a Service>) -> ApiResult<()> {
    let services: Vec<&Service> = services.into_iter().collect();
    for service in &services {
        require_not_held(app, &service.id)?;
    }
    let busy: Vec<String> = services
        .into_iter()
        .filter(|service| !is_idle(app, &service.id))
        .map(|service| format!("\"{}\"", service.name))
        .collect();
    if busy.is_empty() {
        return Ok(());
    }
    Err(ApiError::refused(format!(
        "cannot remove services that are running or building: {}; stop them first",
        busy.join(", ")
    )))
}
