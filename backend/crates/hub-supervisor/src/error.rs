use std::path::PathBuf;

use crate::{Action, Refusal};

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("cannot {action} service {service_id}: {reason}")]
    Refused {
        service_id: String,
        action: Action,
        reason: Refusal,
    },
    #[error("id may only contain letters, digits, '-' and '_': {0:?}")]
    InvalidId(String),
    #[error("cannot start a command in {}: {source}", cwd.display())]
    Spawn {
        cwd: PathBuf,
        source: std::io::Error,
    },
    #[error("cannot access {}: {source}", path.display())]
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("invalid JSON for {}: {source}", path.display())]
    Json {
        path: PathBuf,
        source: serde_json::Error,
    },
    #[error("unsupported format version {version} in {}", path.display())]
    UnsupportedVersion { path: PathBuf, version: u32 },
    #[error("cannot read the process table: {0}")]
    ProcessTable(String),
    #[error("processes survived SIGKILL: {pids:?}")]
    StillRunning { pids: Vec<u32> },
    #[error("supervisor task failed: {0}")]
    Task(#[from] tokio::task::JoinError),
}

impl Error {
    pub(crate) fn io(path: impl Into<PathBuf>) -> impl FnOnce(std::io::Error) -> Self {
        let path = path.into();
        move |source| Self::Io { path, source }
    }
}
