use std::future::Future;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use anyhow::Context;
use hub_core::{Registry, Service};
use hub_git::Git;
use hub_supervisor::{Config, Supervisor};
use serde::Serialize;
use tokio::sync::{broadcast, watch};

use crate::error::ApiError;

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
    pub(crate) data_dir: PathBuf,
    pub(crate) home: PathBuf,
    pub(crate) ui_dir: PathBuf,
    pub(crate) failures: broadcast::Sender<ActionFailure>,
    shutdown: watch::Sender<bool>,
}

impl App {
    /// Loads the registry and adopts the services that are still running. Must be called
    /// inside a Tokio runtime.
    pub fn open(options: Options) -> anyhow::Result<Self> {
        let registry = Registry::load(&options.data_dir).context("cannot load the workspaces")?;
        let supervisor = Supervisor::open(&options.data_dir, options.supervisor)
            .context("cannot start the supervisor")?;
        Ok(Self {
            registry: Arc::new(Mutex::new(registry)),
            supervisor,
            git: Git::with_timeouts(options.git_timeouts),
            data_dir: options.data_dir,
            home: options.home,
            ui_dir: options.ui_dir,
            failures: broadcast::Sender::new(FAILURE_CAPACITY),
            shutdown: watch::Sender::new(false),
        })
    }

    /// Whoever holds this keeps the saved services from changing. Actions on a service
    /// are started under it, so a service cannot be removed while it is being started.
    pub(crate) fn registry(&self) -> MutexGuard<'_, Registry> {
        // The registry only changes after a successful write, so it stays consistent
        // even if a holder panicked.
        self.registry.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn announce_shutdown(&self) {
        self.shutdown.send_replace(true);
    }

    /// Resolves once a shutdown was announced.
    pub(crate) fn stopping(&self) -> impl Future<Output = ()> + Send + use<> {
        let mut shutdown = self.shutdown.subscribe();
        async move {
            // An error means the app is gone, which is a shutdown too.
            let _ = shutdown.wait_for(|stop| *stop).await;
        }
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
