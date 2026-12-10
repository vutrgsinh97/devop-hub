//! Git of a source and of a service: status, branches and the three actions. A source
//! uses the repository it is in. A service uses its own repository, and has none when it
//! is in the repository of its source.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path as FsPath, PathBuf};

use axum::Json;
use axum::extract::{Path, State};
use hub_discovery::repository_root;
use hub_git::{Branch, GitStatus};
use serde::{Deserialize, Serialize};
use utoipa::openapi::Ref;
use utoipa::openapi::schema::{Object, ObjectBuilder, OneOfBuilder, Schema, Type};

use crate::App;
use crate::error::{ApiError, ApiJson, ApiResult, blocking};

#[derive(Serialize, utoipa::ToSchema)]
pub(crate) struct Branches {
    branches: Vec<Branch>,
}

#[derive(Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Checkout {
    branch: String,
}

#[derive(Serialize, utoipa::ToSchema)]
pub(crate) struct Statuses {
    #[schema(schema_with = statuses_by_id)]
    sources: BTreeMap<String, Option<GitStatus>>,
    /// Only services that have a repository of their own.
    #[schema(schema_with = statuses_by_id)]
    services: BTreeMap<String, Option<GitStatus>>,
}

/// Written by hand: the derive does not compile for a map with optional values.
fn statuses_by_id() -> Object {
    let status = OneOfBuilder::new()
        .item(Object::with_type(Type::Null))
        .item(Ref::from_schema_name("GitStatus"));
    ObjectBuilder::new()
        .additional_properties(Some(Schema::from(status)))
        .build()
}

/// The saved path of a source, if it exists.
fn source_path(app: &App, workspace_id: &str, source_id: &str) -> ApiResult<PathBuf> {
    let registry = app.registry();
    let workspace = registry
        .get(workspace_id)
        .ok_or_else(|| ApiError::not_found(format!("workspace not found: {workspace_id}")))?;
    workspace
        .sources
        .iter()
        .find(|source| source.id == source_id)
        .map(|source| source.path.clone())
        .ok_or_else(|| ApiError::not_found(format!("source not found: {source_id}")))
}

/// The folder of a service and the path of the source it belongs to.
fn service_paths(app: &App, service_id: &str) -> ApiResult<(PathBuf, PathBuf)> {
    let registry = app.registry();
    registry
        .list()
        .iter()
        .flat_map(|workspace| &workspace.sources)
        .find_map(|source| {
            source
                .services
                .iter()
                .find(|service| service.id == service_id)
                .map(|service| (service.cwd.clone(), source.path.clone()))
        })
        .ok_or_else(|| ApiError::not_found(format!("service not found: {service_id}")))
}

/// The repository of `cwd` when it is not the one of `source`.
fn own_root(cwd: &FsPath, source: &FsPath, home: &FsPath) -> Option<PathBuf> {
    let root = repository_root(cwd, home)?;
    (repository_root(source, home).as_ref() != Some(&root)).then_some(root)
}

async fn source_root(app: &App, workspace_id: &str, source_id: &str) -> ApiResult<PathBuf> {
    let path = source_path(app, workspace_id, source_id)?;
    let home = app.home.clone();
    blocking(move || Ok(repository_root(&path, &home)))
        .await?
        .ok_or_else(|| ApiError::not_found("the source is not in a Git repository"))
}

async fn service_root(app: &App, service_id: &str) -> ApiResult<PathBuf> {
    let (cwd, source) = service_paths(app, service_id)?;
    let home = app.home.clone();
    blocking(move || Ok(own_root(&cwd, &source, &home)))
        .await?
        .ok_or_else(|| ApiError::not_found("This service has no repository of its own"))
}

pub(crate) async fn statuses(
    State(app): State<App>,
    Path(workspace_id): Path<String>,
) -> ApiResult<Json<Statuses>> {
    // Copied first, so that the registry is not held while git runs.
    let sources: Vec<_> = {
        let registry = app.registry();
        let workspace = registry
            .get(&workspace_id)
            .ok_or_else(|| ApiError::not_found(format!("workspace not found: {workspace_id}")))?;
        workspace.sources.clone()
    };
    let home = app.home.clone();
    let (source_roots, service_roots) = blocking(move || {
        let mut source_roots = Vec::new();
        let mut service_roots = Vec::new();
        for source in &sources {
            source_roots.push((source.id.clone(), repository_root(&source.path, &home)));
            for service in &source.services {
                let root = own_root(&service.cwd, &source.path, &home);
                service_roots.extend(root.map(|root| (service.id.clone(), root)));
            }
        }
        Ok((source_roots, service_roots))
    })
    .await?;

    // One status per repository, however many services are in it.
    let roots: HashSet<&PathBuf> = source_roots
        .iter()
        .filter_map(|(_, root)| root.as_ref())
        .chain(service_roots.iter().map(|(_, root)| root))
        .collect();
    let tasks: Vec<_> = roots
        .into_iter()
        .map(|root| {
            let (app, root) = (app.clone(), root.clone());
            let task = tokio::spawn({
                let root = root.clone();
                async move { app.git.status(&root).await.ok() }
            });
            (root, task)
        })
        .collect();
    let mut found = HashMap::new();
    for (root, task) in tasks {
        found.insert(root, task.await.ok().flatten());
    }

    Ok(Json(Statuses {
        sources: source_roots
            .into_iter()
            .map(|(id, root)| (id, root.and_then(|root| found[&root].clone())))
            .collect(),
        services: service_roots
            .into_iter()
            .map(|(id, root)| (id, found[&root].clone()))
            .collect(),
    }))
}

async fn list_branches(app: &App, root: PathBuf) -> ApiResult<Json<Branches>> {
    let branches = app.git.branches(&root).await?;
    Ok(Json(Branches { branches }))
}

pub(crate) async fn branches(
    State(app): State<App>,
    Path((workspace_id, source_id)): Path<(String, String)>,
) -> ApiResult<Json<Branches>> {
    list_branches(&app, source_root(&app, &workspace_id, &source_id).await?).await
}

pub(crate) async fn fetch(
    State(app): State<App>,
    Path((workspace_id, source_id)): Path<(String, String)>,
) -> ApiResult<Json<GitStatus>> {
    let root = source_root(&app, &workspace_id, &source_id).await?;
    Ok(Json(app.git.fetch(&root).await?))
}

pub(crate) async fn pull(
    State(app): State<App>,
    Path((workspace_id, source_id)): Path<(String, String)>,
) -> ApiResult<Json<GitStatus>> {
    let root = source_root(&app, &workspace_id, &source_id).await?;
    Ok(Json(app.git.pull(&root).await?))
}

pub(crate) async fn checkout(
    State(app): State<App>,
    Path((workspace_id, source_id)): Path<(String, String)>,
    ApiJson(body): ApiJson<Checkout>,
) -> ApiResult<Json<GitStatus>> {
    let root = source_root(&app, &workspace_id, &source_id).await?;
    Ok(Json(app.git.checkout(&root, &body.branch).await?))
}

pub(crate) async fn service_branches(
    State(app): State<App>,
    Path(service_id): Path<String>,
) -> ApiResult<Json<Branches>> {
    list_branches(&app, service_root(&app, &service_id).await?).await
}

pub(crate) async fn service_fetch(
    State(app): State<App>,
    Path(service_id): Path<String>,
) -> ApiResult<Json<GitStatus>> {
    let root = service_root(&app, &service_id).await?;
    Ok(Json(app.git.fetch(&root).await?))
}

pub(crate) async fn service_pull(
    State(app): State<App>,
    Path(service_id): Path<String>,
) -> ApiResult<Json<GitStatus>> {
    let root = service_root(&app, &service_id).await?;
    Ok(Json(app.git.pull(&root).await?))
}

pub(crate) async fn service_checkout(
    State(app): State<App>,
    Path(service_id): Path<String>,
    ApiJson(body): ApiJson<Checkout>,
) -> ApiResult<Json<GitStatus>> {
    let root = service_root(&app, &service_id).await?;
    Ok(Json(app.git.checkout(&root, &body.branch).await?))
}
