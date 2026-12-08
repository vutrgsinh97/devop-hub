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
    UnsupportedVersion { path: PathBuf, version: u64 },
    #[error("give the GitLab host name only, such as gitlab.example.com")]
    InvalidHost,
    #[error("give the Redmine address as http://… or https://…, without a user name or query")]
    InvalidUrl,
    #[error("the API token is empty or has characters a token cannot have")]
    InvalidToken,
    #[error("save the Redmine address first")]
    MissingUrl,
    #[error("enable {0} first")]
    NotEnabled(&'static str),
    #[error("no Redmine API token is saved")]
    NoToken,
    /// Why a refetch failed, in words for the user.
    #[error("{0}")]
    Fetch(String),
    #[error("Keychain: {0}")]
    Secret(String),
}

impl From<hub_core::SecretError> for Error {
    fn from(error: hub_core::SecretError) -> Self {
        Self::Secret(error.0)
    }
}
