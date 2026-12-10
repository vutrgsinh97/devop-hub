//! The folders the user watches on the Worktrees page, besides the repositories of the
//! sources.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use anyhow::Context;
use axum::Json;
use axum::extract::State;
use hub_core::fsutil::write_atomically;
use serde::{Deserialize, Serialize};

use crate::App;
use crate::error::{ApiError, ApiJson, ApiResult, blocking};

const WATCHED_FILE: &str = "worktree-repos.json";

struct Store {
    dir: PathBuf,
    folders: Vec<PathBuf>,
}

#[derive(Clone)]
pub(crate) struct Watched(Arc<Mutex<Store>>);

impl Watched {
    /// A missing file is an empty list.
    pub(crate) fn load(dir: PathBuf) -> anyhow::Result<Self> {
        let path = dir.join(WATCHED_FILE);
        let folders = match fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .with_context(|| format!("invalid file {}", path.display()))?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => Vec::new(),
            Err(error) => {
                return Err(error).with_context(|| format!("cannot read {}", path.display()));
            }
        };
        Ok(Self(Arc::new(Mutex::new(Store { dir, folders }))))
    }

    fn store(&self) -> MutexGuard<'_, Store> {
        // It only changes after a successful write, so it stays consistent.
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn folders(&self) -> Vec<PathBuf> {
        self.store().folders.clone()
    }

    fn replace(&self, folders: Vec<PathBuf>) -> anyhow::Result<()> {
        let mut store = self.store();
        let json = serde_json::to_vec_pretty(&folders)?;
        fs::create_dir_all(&store.dir)?;
        write_atomically(&store.dir.join(WATCHED_FILE), &json)?;
        store.folders = folders;
        Ok(())
    }
}

#[derive(Serialize, Deserialize, utoipa::ToSchema)]
pub(crate) struct Repos {
    #[schema(value_type = Vec<String>)]
    repos: Vec<PathBuf>,
}

pub(crate) async fn get(State(app): State<App>) -> Json<Repos> {
    Json(Repos {
        repos: app.watched.folders(),
    })
}

/// Replaces the whole list. Folders are saved as given.
pub(crate) async fn put(
    State(app): State<App>,
    ApiJson(body): ApiJson<Repos>,
) -> ApiResult<Json<Repos>> {
    let saved = app.watched.folders();
    let mut folders: Vec<PathBuf> = Vec::new();
    for folder in body.repos {
        if folders.contains(&folder) {
            continue;
        }
        // Not asked again about a saved one: a folder deleted since must not keep the
        // others from being changed.
        if !saved.contains(&folder) {
            require_repository(&app, &folder).await?;
        }
        folders.push(folder);
    }
    blocking(move || {
        app.watched
            .replace(folders.clone())
            .map_err(|error| ApiError::internal(format!("cannot save the repos: {error:#}")))?;
        Ok(Json(Repos { repos: folders }))
    })
    .await
}

async fn require_repository(app: &App, folder: &Path) -> ApiResult<()> {
    let refused = || {
        ApiError::bad_request(format!(
            "not an absolute path of a folder in a Git repository: {}",
            folder.display()
        ))
    };
    if !folder.is_absolute() || !folder.is_dir() {
        return Err(refused());
    }
    match app.git.worktrees(folder).await {
        Ok(_) => Ok(()),
        Err(hub_git::Error::Failed(_)) => Err(refused()),
        Err(error) => Err(error.into()),
    }
}
