//! Workspaces and sources as the API returns them: what is saved, plus what is read from
//! disk for each answer.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use hub_core::{Service, Source, Workspace};
use hub_discovery::{current_branch, nested_branch};
use serde::Serialize;

use crate::App;
use crate::error::{ApiResult, blocking};

#[derive(Serialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ServiceView {
    #[serde(flatten)]
    service: Service,
    /// Set only for a service in another repository than its source.
    #[schema(required = true)]
    branch: Option<String>,
}

#[derive(Serialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SourceView {
    id: String,
    name: String,
    #[schema(value_type = String)]
    path: PathBuf,
    services: Vec<ServiceView>,
    /// Branches are never saved: they change without the daemon knowing.
    #[schema(required = true)]
    branch: Option<String>,
}

#[derive(Serialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WorkspaceView {
    id: String,
    name: String,
    sources: Vec<SourceView>,
    shared_env: BTreeMap<String, String>,
    /// Names only: no answer ever carries a secret value.
    secret_env_keys: BTreeSet<String>,
    needs_approval: bool,
}

fn source_view(source: Source, home: &Path) -> SourceView {
    // Taken apart in full, so that a new field cannot be left out of the answer unnoticed.
    let Source {
        id,
        name,
        path,
        services,
    } = source;
    let branch = current_branch(&path, home);
    let services = services
        .into_iter()
        .map(|service| ServiceView {
            branch: nested_branch(&service.cwd, &path, home),
            service,
        })
        .collect();
    SourceView {
        id,
        name,
        path,
        services,
        branch,
    }
}

fn workspace_view(workspace: Workspace, home: &Path) -> WorkspaceView {
    let Workspace {
        id,
        name,
        sources,
        shared_env,
        secret_env_keys,
        needs_approval,
    } = workspace;
    WorkspaceView {
        id,
        name,
        sources: sources
            .into_iter()
            .map(|source| source_view(source, home))
            .collect(),
        shared_env,
        secret_env_keys,
        needs_approval,
    }
}

pub(crate) async fn source(app: &App, source: Source) -> ApiResult<SourceView> {
    let home = app.home.clone();
    blocking(move || Ok(source_view(source, &home))).await
}

pub(crate) async fn workspace(app: &App, workspace: Workspace) -> ApiResult<WorkspaceView> {
    let home = app.home.clone();
    blocking(move || Ok(workspace_view(workspace, &home))).await
}

pub(crate) async fn workspaces(
    app: &App,
    workspaces: Vec<Workspace>,
) -> ApiResult<Vec<WorkspaceView>> {
    let home = app.home.clone();
    blocking(move || {
        Ok(workspaces
            .into_iter()
            .map(|workspace| workspace_view(workspace, &home))
            .collect())
    })
    .await
}
