use std::path::PathBuf;

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, thiserror::Error)]
pub enum Error {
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
    #[error("workspace not found: {0}")]
    WorkspaceNotFound(String),
    #[error("source not found in the workspace: {0}")]
    SourceNotFound(String),
    #[error(transparent)]
    Invalid(#[from] ValidationError),
}

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum ValidationError {
    #[error("workspace name is empty")]
    EmptyWorkspaceName,
    #[error("service name is empty")]
    EmptyServiceName,
    #[error("run command of service \"{service}\" is empty")]
    EmptyRunCommand { service: String },
    #[error("source path is not an absolute path: {}", .0.display())]
    SourcePathNotAbsolute(PathBuf),
    #[error("source path is not an existing folder: {}", .0.display())]
    SourcePathNotFolder(PathBuf),
    #[error("source folder is already added: {}", .0.display())]
    DuplicateSourcePath(PathBuf),
    #[error("service folder is not an absolute path: {}", .0.display())]
    CwdNotAbsolute(PathBuf),
    #[error("service folder is not an existing folder: {}", .0.display())]
    CwdNotFolder(PathBuf),
    #[error("service folder is outside the source folder: {}", .0.display())]
    CwdOutsideSource(PathBuf),
    #[error("id may only contain letters, digits, '-' and '_': {0:?}")]
    InvalidId(String),
    #[error("id is already used: {0}")]
    DuplicateId(String),
    #[error(
        "environment variable name must start with a letter or '_' and contain only letters, digits and '_': {0:?}"
    )]
    InvalidEnvKey(String),
    #[error("{0} cannot be both a shared value and a shared secret")]
    EnvKeyAlsoSecret(String),
}
