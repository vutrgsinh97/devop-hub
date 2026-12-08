use std::future::Future;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use anyhow::Context;
use hub_core::{Registry, Service};
use hub_git::Git;
use hub_supervisor::{Config, Supervisor};
use hub_tasks::{Glab, Keychain, RedmineConfig, SecretStore, SourceKind, TaskStore};
use serde::Serialize;
use tokio::sync::{broadcast, watch};

use crate::error::ApiError;
use crate::notifications::{self, Notifications};
use crate::tasks::Running;

const FAILURE_CAPACITY: usize = 64;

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
}

/// How the sources of the Tasks menu are reached.
pub struct TaskOptions {
    pub glab: Glab,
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
#[derive(Debug, Clone, PartialEq, Serialize)]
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
        Ok(Self {
            registry,
            supervisor,
            git: Git::with_timeouts(options.git_timeouts),
            tasks: Arc::new(Mutex::new(tasks)),
            running: Running::default(),
            glab: options.tasks.glab,
            secrets: options.tasks.secrets,
            redmine_timeout: options.tasks.redmine_timeout,
            tokens: Arc::default(),
            data_dir: options.data_dir,
            home: options.home,
            ui_dir: options.ui_dir,
            failures: broadcast::Sender::new(FAILURE_CAPACITY),
            notifications,
            shutdown,
        })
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
        let read = self.secrets.get(&account);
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

    /// Resolves once a shutdown was announced.
    pub(crate) fn stopping(&self) -> impl Future<Output = ()> + Send + use<> {
        resolve_on_shutdown(&self.shutdown)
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
    registry
        .list()
        .iter()
        .flat_map(|workspace| &workspace.sources)
        .flat_map(|source| &source.services)
        .find(|service| service.id == id)
        .cloned()
        .ok_or_else(|| ApiError::not_found(format!("service not found: {id}")))
}
