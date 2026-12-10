use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// A named group of source folders. It has no folder of its own.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Workspace {
    /// Assigned by the registry.
    #[serde(default)]
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub sources: Vec<Source>,
    /// Environment of every service of the workspace; a service's own `env` wins.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub shared_env: BTreeMap<String, String>,
    /// Names of the shared secrets. Their values are only in the secret store.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub secret_env_keys: BTreeSet<String>,
    /// Whether the user approves each job before it is queued. A file from before jobs
    /// has none, which means yes.
    #[serde(default = "approval_needed")]
    pub needs_approval: bool,
}

fn approval_needed() -> bool {
    true
}

impl Default for Workspace {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            sources: Vec::new(),
            shared_env: BTreeMap::new(),
            secret_env_keys: BTreeSet::new(),
            needs_approval: approval_needed(),
        }
    }
}

/// A folder added to a workspace, under version control or not.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[serde(rename_all = "camelCase")]
pub struct Source {
    /// Empty for a source that is not saved yet; the registry assigns it.
    #[serde(default)]
    pub id: String,
    /// Left blank on input, the registry uses the folder name.
    #[serde(default)]
    pub name: String,
    /// Absolute path of the source folder.
    #[cfg_attr(feature = "schema", schema(value_type = String))]
    pub path: PathBuf,
    #[serde(default)]
    pub services: Vec<Service>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[serde(rename_all = "camelCase")]
pub struct Service {
    /// Empty for a service that is not saved yet; the registry assigns it.
    #[serde(default)]
    #[cfg_attr(feature = "schema", schema(required = true))]
    pub id: String,
    pub name: String,
    /// Absolute path of the working folder, inside the source folder.
    #[cfg_attr(feature = "schema", schema(value_type = String))]
    pub cwd: PathBuf,
    /// Empty only in a suggestion; the registry refuses to save it.
    #[serde(default)]
    #[cfg_attr(feature = "schema", schema(required = true))]
    pub run: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schema", schema(nullable = false))]
    pub build: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
}

/// What a service is doing now. It is never stored in the registry.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum ServiceStatus {
    #[default]
    Stopped,
    Starting,
    Running,
    Stopping,
    Building,
    /// The main process ended on its own.
    Exited {
        #[serde(flatten)]
        reason: ExitReason,
    },
}

/// How a process ended: either it returned a code or a signal killed it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum ExitReason {
    Code(i32),
    /// Signal name, such as `SIGKILL`.
    Signal(String),
}

/// Outcome of the last build. It is separate from the status: a failed build leaves the
/// service process as it was.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[serde(rename_all = "camelCase")]
pub struct BuildResult {
    pub ok: bool,
    /// How the build command ended; unknown only for an interrupted build.
    #[serde(flatten)]
    #[cfg_attr(feature = "schema", schema(schema_with = optional_reason))]
    pub reason: Option<ExitReason>,
    /// The build was stopped, or the supervisor stopped while it ran, so it has no
    /// outcome. Such a build is not `ok`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub interrupted: bool,
    /// Milliseconds since the Unix epoch.
    pub finished_at: u64,
}

/// A flattened `Option<ExitReason>` adds `code`, `signal` or nothing. The derive would
/// say that one of the two is always there.
#[cfg(feature = "schema")]
fn optional_reason() -> utoipa::openapi::schema::Object {
    use utoipa::openapi::schema::{Object, ObjectBuilder, Type};
    ObjectBuilder::new()
        .property("code", Object::with_type(Type::Integer))
        .property("signal", Object::with_type(Type::String))
        .build()
}

/// Live state of a service. It is never stored in the registry.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[serde(rename_all = "camelCase")]
pub struct ServiceRuntime {
    pub status: ServiceStatus,
    /// Set while the service process is alive, also during a build.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schema", schema(nullable = false))]
    pub pid: Option<u32>,
    /// Listening TCP ports of the process tree.
    pub ports: Vec<u16>,
    /// Summed over the process tree; 100 is one full core.
    pub cpu_percent: f32,
    /// Resident memory of the process tree, in MiB.
    pub ram_mb: u64,
    /// Cleared when the next build or run starts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schema", schema(nullable = false))]
    pub last_build: Option<BuildResult>,
    /// When the service process was last started by Run, Restart or Build + Restart, in
    /// milliseconds since the Unix epoch. A build alone does not count.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schema", schema(nullable = false))]
    pub last_run_at: Option<u64>,
}
