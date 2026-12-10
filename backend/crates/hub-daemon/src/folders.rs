//! Looking at folders on disk: suggestions for a new source, repositories below a
//! parent folder, and the folder browser. Nothing is saved or executed.

use std::fs;
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};

use axum::Json;
use axum::extract::State;
use hub_core::Service;
use serde::{Deserialize, Serialize};

use crate::App;
use crate::error::{ApiError, ApiJson, ApiQuery, ApiResult, blocking};

#[derive(Deserialize, utoipa::ToSchema)]
pub(crate) struct Folder {
    #[schema(value_type = String)]
    path: PathBuf,
}

pub(crate) async fn scan(ApiJson(body): ApiJson<Folder>) -> ApiResult<Json<Vec<Service>>> {
    blocking(move || {
        require_folder(&body.path)?;
        Ok(Json(hub_discovery::scan(&body.path)))
    })
    .await
}

pub(crate) async fn find_repos(ApiJson(body): ApiJson<Folder>) -> ApiResult<Json<Vec<PathBuf>>> {
    blocking(move || {
        require_folder(&body.path)?;
        Ok(Json(hub_discovery::find_repos(&body.path)))
    })
    .await
}

// Discovery answers "nothing found" for a wrong path, which would hide a typing mistake.
fn require_folder(path: &Path) -> ApiResult<()> {
    if path.is_absolute() && path.is_dir() {
        return Ok(());
    }
    Err(ApiError::bad_request(format!(
        "not an absolute path of an existing folder: {}",
        path.display()
    )))
}

#[derive(Deserialize)]
pub(crate) struct Browse {
    path: Option<String>,
}

#[derive(Serialize, utoipa::ToSchema)]
#[schema(as = DirListing)]
pub(crate) struct Listing {
    #[schema(value_type = String)]
    path: PathBuf,
    /// `None` at the home folder: nothing above it can be browsed.
    #[schema(required = true, value_type = Option<String>)]
    parent: Option<PathBuf>,
    dirs: Vec<Dir>,
}

#[derive(Serialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
struct Dir {
    name: String,
    is_git_repo: bool,
}

pub(crate) async fn dirs(
    State(app): State<App>,
    ApiQuery(query): ApiQuery<Browse>,
) -> ApiResult<Json<Listing>> {
    blocking(move || {
        let requested = query
            .path
            .filter(|path| !path.is_empty())
            .map(PathBuf::from);
        list(&app.home, requested.as_deref()).map(Json)
    })
    .await
}

/// Lists the visible folders in `requested`, or in `home` without it.
fn list(home: &Path, requested: Option<&Path>) -> ApiResult<Listing> {
    let home = home
        .canonicalize()
        .map_err(|error| ApiError::internal(format!("cannot open the home folder: {error}")))?;
    let folder = resolve_below(&home, requested.unwrap_or(&home))?;
    let entries = fs::read_dir(&folder).map_err(|error| {
        ApiError::internal(format!("cannot read {}: {error}", folder.display()))
    })?;
    // Symlinks are left out, as in discovery: they can lead out of the home folder.
    let mut dirs: Vec<Dir> = entries
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            let is_git_repo = entry.path().join(".git").exists();
            (!name.starts_with('.')).then_some(Dir { name, is_git_repo })
        })
        .collect();
    dirs.sort_by_cached_key(|dir| (dir.name.to_lowercase(), dir.name.clone()));
    let parent = (folder != home)
        .then(|| folder.parent().map(Path::to_owned))
        .flatten();
    Ok(Listing {
        path: folder,
        parent,
        dirs,
    })
}

/// The canonical form of `path`, which has to be a folder at or below `home`.
fn resolve_below(home: &Path, path: &Path) -> ApiResult<PathBuf> {
    let outside = || {
        ApiError::bad_request(format!(
            "only folders under the home folder can be browsed: {}",
            path.display()
        ))
    };
    if !path.is_absolute() {
        return Err(ApiError::bad_request(format!(
            "not an absolute path: {}",
            path.display()
        )));
    }
    match path.canonicalize() {
        Ok(resolved) if !resolved.starts_with(home) => Err(outside()),
        Ok(resolved) if !resolved.is_dir() => Err(ApiError::bad_request(format!(
            "not a folder: {}",
            path.display()
        ))),
        Ok(resolved) => Ok(resolved),
        // Whether something exists outside the home folder is not given away.
        Err(_)
            if !path.starts_with(home) || path.components().any(|c| c == Component::ParentDir) =>
        {
            Err(outside())
        }
        Err(error) if error.kind() == ErrorKind::NotFound => Err(ApiError::not_found(format!(
            "folder not found: {}",
            path.display()
        ))),
        Err(error) => Err(ApiError::internal(format!(
            "cannot open {}: {error}",
            path.display()
        ))),
    }
}
