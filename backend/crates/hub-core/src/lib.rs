//! Data model and registry: workspaces, sources, services, status.

mod error;
pub mod fsutil;
mod model;
mod registry;
mod secrets;
mod validate;

pub use error::{Error, Result, ValidationError};
pub use model::{
    BuildResult, ExitReason, Service, ServiceRuntime, ServiceStatus, Source, Workspace,
};
pub use registry::{Registry, WORKSPACES_FILE, default_data_dir};
pub use secrets::{Keychain, SecretError, SecretStore};
