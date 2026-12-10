use std::collections::{BTreeMap, BTreeSet};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use anyhow::Context;
use hub_core::{Keychain, Registry, SecretStore, Service, Workspace};
use hub_git::Git;
use hub_supervisor::{Config, Supervisor};
use hub_tasks::{Glab, RedmineConfig, SourceKind, TaskStore};
use serde::Serialize;
use tokio::sync::{OwnedMutexGuard, broadcast, watch};

use crate::error::ApiError;
use crate::jobs::{self, Jobs};
use crate::notifications::{self, Notifications};
use crate::records::Records;
use crate::tasks::Running;
use crate::watched::Watched;
use crate::worktrees::is_inside;

const FAILURE_CAPACITY: usize = 64;
/// How long a job may stay `ready` before the hub ends it.
pub const JOB_TIMEOUT: Duration = Duration::from_secs(30 * 60);
/// How long one build of a job may take before the hub stops it.
pub const BUILD_TIMEOUT: Duration = Duration::from_secs(20 * 60);
/// How long `pnpm install` in a run folder may take.
pub const INSTALL_TIMEOUT: Duration = Duration::from_secs(10 * 60);

pub struct Options {
    /// Holds the registry, `state.json` and the service logs.
    pub data_dir: PathBuf,
    /// The only folder tree the folder browser shows.
    pub home: PathBuf,
    /// The built web UI. It may be missing.
    pub ui_dir: PathBuf,
    pub supervisor: Config,
    pub git_timeouts: hub_git::Timeouts,
    pub tasks: TaskOptions,
    /// [`JOB_TIMEOUT`] outside of tests.
    pub job_timeout: Duration,
    /// [`BUILD_TIMEOUT`] outside of tests.
    pub build_timeout: Duration,
    /// The pnpm that installs in run folders: `pnpm` outside of tests.
    pub pnpm: PathBuf,
    /// [`INSTALL_TIMEOUT`] outside of tests.
    pub install_timeout: Duration,
}

/// How the sources of the Tasks menu are reached.
pub struct TaskOptions {
    pub glab: Glab,
    /// Also holds the shared secrets of the workspaces.
    pub secrets: Arc<dyn SecretStore>,
    /// For one request to Redmine.
    pub redmine_timeout: Duration,
}

impl Default for TaskOptions {
    fn default() -> Self {
        Self {
            glab: Glab::default(),
            secrets: Arc::new(Keychain),
            redmine_timeout: Duration::from_secs(30),
        }
    }
}

/// What was last learned about the token of a Keychain account: whether one is saved, or
/// why the Keychain could not be read. It saves asking on every listing of the sources,
/// and after a failure nothing asks again until the token or the address changes, so a
/// refused prompt does not keep coming back.
struct KnownToken {
    account: String,
    saved: Result<bool, String>,
}

/// An accepted action that failed later, when its request had already been answered.
#[derive(Debug, Clone, PartialEq, Serialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ActionFailure {
    pub service_id: String,
    pub action: &'static str,
    pub message: String,
}

/// What the request handlers share. Clones share one registry and one supervisor.
#[derive(Clone)]
pub struct App {
    registry: Arc<Mutex<Registry>>,
    pub(crate) supervisor: Supervisor,
    pub(crate) git: Git,
    tasks: Arc<Mutex<TaskStore>>,
    pub(crate) running: Running,
    pub(crate) glab: Glab,
    pub(crate) secrets: Arc<dyn SecretStore>,
    pub(crate) redmine_timeout: Duration,
    tokens: Arc<Mutex<Option<KnownToken>>>,
    /// Held while a shared secret and its recorded name are changed together.
    secret_changes: Arc<Mutex<()>>,
    /// The workspaces being removed, none of whose services may be started.
    removing: Arc<Mutex<BTreeSet<String>>>,
    /// The worktrees being removed, in which no service may be started.
    removing_worktrees: Arc<Mutex<BTreeSet<PathBuf>>>,
    /// One lock per worktree folder; see [`App::worktree_turn`].
    worktree_turns: Arc<Mutex<BTreeMap<PathBuf, Arc<tokio::sync::Mutex<()>>>>>,
    pub(crate) watched: Watched,
    /// Of the worktrees the hub created.
    pub(crate) records: Records,
    pub(crate) jobs: Jobs,
    pub(crate) job_timeout: Duration,
    pub(crate) build_timeout: Duration,
    pub(crate) pnpm: PathBuf,
    pub(crate) install_timeout: Duration,
    pub(crate) data_dir: PathBuf,
    pub(crate) home: PathBuf,
    pub(crate) ui_dir: PathBuf,
    pub(crate) failures: broadcast::Sender<ActionFailure>,
    pub(crate) notifications: Notifications,
    shutdown: watch::Sender<bool>,
}

impl App {
    /// Loads the registry and adopts the services that are still running. Must be called
    /// inside a Tokio runtime.
    pub fn open(options: Options) -> anyhow::Result<Self> {
        let registry = Registry::load(&options.data_dir).context("cannot load the workspaces")?;
        let tasks = TaskStore::load(&options.data_dir).context("cannot load the tasks")?;
        let notifications =
            Notifications::load(&options.data_dir).context("cannot load the notifications")?;
        let watched =
            Watched::load(options.data_dir.clone()).context("cannot load the watched repos")?;
        let records =
            Records::load(options.data_dir.clone()).context("cannot load the worktree records")?;
        let (jobs, interrupted) =
            Jobs::load(options.data_dir.clone()).context("cannot load the jobs")?;
        let supervisor = Supervisor::open(&options.data_dir, options.supervisor)
            .context("cannot start the supervisor")?;
        let registry = Arc::new(Mutex::new(registry));
        let shutdown = watch::Sender::new(false);
        // It must not hold the app, which it would keep alive.
        notifications::record(
            notifications.clone(),
            supervisor.clone(),
            registry.clone(),
            resolve_on_shutdown(&shutdown),
        );
        let app = Self {
            registry,
            supervisor,
            git: Git::with_timeouts(options.git_timeouts),
            tasks: Arc::new(Mutex::new(tasks)),
            running: Running::default(),
            glab: options.tasks.glab,
            secrets: options.tasks.secrets,
            redmine_timeout: options.tasks.redmine_timeout,
            tokens: Arc::default(),
            secret_changes: Arc::default(),
            removing: Arc::default(),
            removing_worktrees: Arc::default(),
            worktree_turns: Arc::default(),
            watched,
            records,
            jobs,
            job_timeout: options.job_timeout,
            build_timeout: options.build_timeout,
            pnpm: options.pnpm,
            install_timeout: options.install_timeout,
            data_dir: options.data_dir,
            home: options.home,
            ui_dir: options.ui_dir,
            failures: broadcast::Sender::new(FAILURE_CAPACITY),
            notifications,
            shutdown,
        };
        jobs::recover(&app, interrupted);
        Ok(app)
    }

    /// Whoever holds this keeps the saved services from changing. Actions on a service
    /// are started under it, so a service cannot be removed while it is being started.
    pub(crate) fn registry(&self) -> MutexGuard<'_, Registry> {
        // The registry only changes after a successful write, so it stays consistent
        // even if a holder panicked.
        self.registry.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn tasks(&self) -> MutexGuard<'_, TaskStore> {
        // Like the registry, it only changes after a successful write.
        self.tasks.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// May be held across a Keychain prompt, so take it off the request threads.
    pub(crate) fn secret_changes(&self) -> MutexGuard<'_, ()> {
        self.secret_changes
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    fn removing(&self) -> MutexGuard<'_, BTreeSet<String>> {
        self.removing.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Keeps the services of the workspace from being started until the answer is dropped.
    /// Call it with the registry held, so that no start can come between this and the
    /// check that the workspace is idle.
    pub(crate) fn begin_removal(&self, workspace_id: &str) -> Removal<'_> {
        self.removing().insert(workspace_id.to_owned());
        Removal {
            app: self,
            workspace_id: workspace_id.to_owned(),
        }
    }

    /// Asked with the registry held, before anything of the workspace is started.
    pub(crate) fn require_not_removing(&self, workspace_id: &str) -> Result<(), ApiError> {
        if self.removing().contains(workspace_id) {
            return Err(ApiError::refused(
                "the workspace is being removed; nothing of it can be started or built",
            ));
        }
        Ok(())
    }

    fn removing_worktrees(&self) -> MutexGuard<'_, BTreeSet<PathBuf>> {
        self.removing_worktrees
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Like [`App::begin_removal`] for the services inside a worktree. `path` must come
    /// from `hub_git::resolve_path`.
    pub(crate) fn begin_worktree_removal(
        &self,
        path: &Path,
    ) -> Result<WorktreeRemoval<'_>, ApiError> {
        // A second one must not take the mark of the first away when it ends.
        if !self.removing_worktrees().insert(path.to_owned()) {
            return Err(ApiError::conflict("the worktree is already being removed"));
        }
        Ok(WorktreeRemoval {
            app: self,
            path: path.to_owned(),
        })
    }

    /// `path` must come from `hub_git::resolve_path`.
    pub(crate) fn is_worktree_being_removed(&self, path: &Path) -> bool {
        self.removing_worktrees().contains(path)
    }

    /// Waits until nothing else creates, prepares or removes the worktree at `folder`,
    /// which must come from `hub_git::resolve_path`.
    pub(crate) async fn worktree_turn(&self, folder: &Path) -> OwnedMutexGuard<()> {
        let turn = self
            .worktree_turns
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(folder.to_owned())
            .or_default()
            .clone();
        turn.lock_owned().await
    }

    /// Asked with the registry held, before a service in `cwd` is started.
    pub(crate) fn require_worktree_kept(&self, cwd: &Path) -> Result<(), ApiError> {
        if self
            .removing_worktrees()
            .iter()
            .any(|worktree| is_inside(cwd, worktree))
        {
            return Err(ApiError::refused(
                "the worktree is being removed; nothing in it can be started or built",
            ));
        }
        Ok(())
    }

    fn known_token(&self) -> MutexGuard<'_, Option<KnownToken>> {
        self.tokens.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn token_set(&self, config: &RedmineConfig) -> hub_tasks::Result<bool> {
        if config.url.is_empty() {
            return Ok(false);
        }
        let account = config.account();
        let mut known = self.known_token();
        if let Some(token) = known.as_ref().filter(|token| token.account == account) {
            return token.saved.clone().map_err(hub_tasks::Error::Secret);
        }
        let read = self.ask_keychain(&mut known, account);
        read.map(|token| token.is_some())
    }

    /// The token itself, which is not kept in memory.
    pub(crate) fn read_token(&self, config: &RedmineConfig) -> hub_tasks::Result<Option<String>> {
        let account = config.account();
        let mut known = self.known_token();
        if let Some(KnownToken {
            saved: Err(why), ..
        }) = known.as_ref().filter(|token| token.account == account)
        {
            return Err(hub_tasks::Error::Secret(why.clone()));
        }
        self.ask_keychain(&mut known, account)
    }

    fn ask_keychain(
        &self,
        known: &mut Option<KnownToken>,
        account: String,
    ) -> hub_tasks::Result<Option<String>> {
        let read = self.secrets.get(&account).map_err(hub_tasks::Error::from);
        let saved = match &read {
            Ok(token) => Ok(token.is_some()),
            Err(error) => {
                tracing::warn!("{error}");
                Err(match error {
                    // Without the prefix, which the error adds again.
                    hub_tasks::Error::Secret(why) => why.clone(),
                    other => other.to_string(),
                })
            }
        };
        *known = Some(KnownToken { account, saved });
        read
    }

    /// Saves or, with `None`, removes the token of the saved Redmine address.
    pub(crate) fn save_token(&self, token: Option<&str>) -> hub_tasks::Result<()> {
        let config = self.tasks().configs().redmine.clone();
        if config.url.is_empty() {
            return Err(hub_tasks::Error::MissingUrl);
        }
        let account = config.account();
        match token {
            Some(token) => self.secrets.set(&account, token)?,
            None => self.secrets.delete(&account)?,
        }
        *self.known_token() = Some(KnownToken {
            account,
            saved: Ok(token.is_some()),
        });
        self.tasks().set_error(SourceKind::Redmine, None);
        Ok(())
    }

    pub(crate) fn announce_shutdown(&self) {
        self.shutdown.send_replace(true);
    }

    pub(crate) fn is_stopping(&self) -> bool {
        *self.shutdown.borrow()
    }

    /// Resolves once a shutdown was announced.
    pub(crate) fn stopping(&self) -> impl Future<Output = ()> + Send + use<> {
        resolve_on_shutdown(&self.shutdown)
    }
}

/// A removal under way; see [`App::begin_removal`].
pub(crate) struct Removal<'a> {
    app: &'a App,
    workspace_id: String,
}

impl Drop for Removal<'_> {
    fn drop(&mut self) {
        self.app.removing().remove(&self.workspace_id);
    }
}

/// A worktree removal under way; see [`App::begin_worktree_removal`].
pub(crate) struct WorktreeRemoval<'a> {
    app: &'a App,
    path: PathBuf,
}

impl Drop for WorktreeRemoval<'_> {
    fn drop(&mut self) {
        self.app.removing_worktrees().remove(&self.path);
    }
}

fn resolve_on_shutdown(shutdown: &watch::Sender<bool>) -> impl Future<Output = ()> + Send + use<> {
    let mut shutdown = shutdown.subscribe();
    async move {
        // An error means the app is gone, which is a shutdown too.
        let _ = shutdown.wait_for(|stop| *stop).await;
    }
}

pub(crate) fn find_service(registry: &Registry, id: &str) -> Result<Service, ApiError> {
    find_in_workspace(registry, id).map(|(_, service)| service.clone())
}

/// A service together with the workspace it belongs to.
pub(crate) fn find_in_workspace<'a>(
    registry: &'a Registry,
    id: &str,
) -> Result<(&'a Workspace, &'a Service), ApiError> {
    registry
        .list()
        .iter()
        .flat_map(|workspace| {
            workspace
                .sources
                .iter()
                .flat_map(move |source| source.services.iter().map(move |s| (workspace, s)))
        })
        .find(|(_, service)| service.id == id)
        .ok_or_else(|| ApiError::not_found(format!("service not found: {id}")))
}
