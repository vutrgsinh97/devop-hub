//! Events worth telling the user about: a service that ended on its own, a failed build
//! and a job that waits for approval or failed. They are recorded whether or not a page is
//! open.

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::future::Future;
use std::io;
use std::path::PathBuf;
use std::pin::pin;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use anyhow::{Context, bail};
use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use hub_core::fsutil::{new_id, write_atomically};
use hub_core::{ExitReason, Registry, ServiceRuntime, ServiceStatus};
use hub_supervisor::{Event, Supervisor};
use hub_tasks::now_ms;
use serde::{Deserialize, Serialize};
use tokio::sync::broadcast;
use tokio::sync::broadcast::error::RecvError;

use crate::App;
use crate::error::{ApiError, ApiJson, ApiResult, blocking};

const NOTIFICATIONS_FILE: &str = "notifications.json";
const FORMAT_VERSION: u64 = 1;
const MAX_KEPT: usize = 200;
const KEPT_MS: u64 = 7 * 24 * 60 * 60 * 1000;
const PUSH_CAPACITY: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
#[schema(as = NotificationKind)]
pub(crate) enum Kind {
    ServiceExited,
    BuildFailed,
    JobAwaitingApproval,
    JobFailed,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Notification {
    pub id: String,
    pub kind: Kind,
    /// Empty for a job.
    pub service_id: String,
    /// As it was when the event happened, like `workspace_id`. `#<ticket>` for a job.
    pub service_name: String,
    pub workspace_id: String,
    /// Of a job only, like `ticket`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub job_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub ticket: Option<u64>,
    /// Why a job failed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub reason: Option<String>,
    /// How the service or the build command ended.
    #[schema(required = true)]
    pub detail: Option<ExitReason>,
    /// Milliseconds since the Unix epoch, like `read_at`.
    pub created_at: u64,
    #[schema(required = true)]
    pub read_at: Option<u64>,
}

#[derive(Serialize, Deserialize)]
struct Saved {
    version: u64,
    /// Oldest first.
    notifications: Vec<Notification>,
}

/// Every change is written to disk before it becomes visible.
struct Store {
    dir: PathBuf,
    saved: Vec<Notification>,
}

impl Store {
    /// A missing file is an empty store.
    fn load(dir: PathBuf) -> anyhow::Result<Self> {
        let path = dir.join(NOTIFICATIONS_FILE);
        let saved = match fs::read(&path) {
            Ok(bytes) => {
                let file: Saved = serde_json::from_slice(&bytes)
                    .with_context(|| format!("invalid file {}", path.display()))?;
                if file.version != FORMAT_VERSION {
                    bail!("unsupported version {} of {}", file.version, path.display());
                }
                file.notifications
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => Vec::new(),
            Err(error) => {
                return Err(error).with_context(|| format!("cannot read {}", path.display()));
            }
        };
        Ok(Self { dir, saved })
    }

    fn commit(&mut self, mut notifications: Vec<Notification>, now: u64) -> anyhow::Result<()> {
        notifications.retain(|one| is_kept(one, now));
        let excess = notifications.len().saturating_sub(MAX_KEPT);
        notifications.drain(..excess);
        let file = Saved {
            version: FORMAT_VERSION,
            notifications,
        };
        let json = serde_json::to_vec_pretty(&file)?;
        fs::create_dir_all(&self.dir)?;
        write_atomically(&self.dir.join(NOTIFICATIONS_FILE), &json)?;
        self.saved = file.notifications;
        Ok(())
    }

    fn add(&mut self, notification: Notification) -> anyhow::Result<()> {
        let now = notification.created_at;
        let mut notifications = self.saved.clone();
        notifications.push(notification);
        self.commit(notifications, now)
    }

    /// Newest first.
    fn list(&self, now: u64) -> Vec<Notification> {
        let kept = self.saved.iter().rev().filter(|one| is_kept(one, now));
        kept.cloned().collect()
    }

    /// `ids` of `None` marks everything.
    fn mark_read(&mut self, ids: Option<&HashSet<String>>, now: u64) -> anyhow::Result<()> {
        let wanted = |one: &Notification| {
            one.read_at.is_none() && ids.is_none_or(|ids| ids.contains(&one.id))
        };
        if !self.saved.iter().any(wanted) {
            return Ok(());
        }
        let mut notifications = self.saved.clone();
        for one in notifications.iter_mut().filter(|one| wanted(one)) {
            one.read_at = Some(now);
        }
        self.commit(notifications, now)
    }
}

fn is_kept(notification: &Notification, now: u64) -> bool {
    now.saturating_sub(notification.created_at) <= KEPT_MS
}

/// The saved notifications and those added from now on. Clones share both.
#[derive(Clone)]
pub(crate) struct Notifications {
    store: Arc<Mutex<Store>>,
    added: broadcast::Sender<Notification>,
}

impl Notifications {
    pub fn load(dir: impl Into<PathBuf>) -> anyhow::Result<Self> {
        Ok(Self {
            store: Arc::new(Mutex::new(Store::load(dir.into())?)),
            added: broadcast::Sender::new(PUSH_CAPACITY),
        })
    }

    pub fn subscribe(&self) -> broadcast::Receiver<Notification> {
        self.added.subscribe()
    }

    fn store(&self) -> MutexGuard<'_, Store> {
        // It only changes after a successful write, so it stays consistent.
        self.store.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn job_awaiting_approval(&self, workspace_id: &str, job_id: &str, ticket: u64) {
        let kind = Kind::JobAwaitingApproval;
        self.add_for_job(kind, workspace_id, job_id, ticket, None);
    }

    pub fn job_failed(&self, workspace_id: &str, job_id: &str, ticket: u64, reason: &str) {
        let reason = Some(reason.to_owned());
        self.add_for_job(Kind::JobFailed, workspace_id, job_id, ticket, reason);
    }

    /// For a build whose failure the watcher does not see, like one stopped for time.
    pub fn build_failed(&self, workspace_id: &str, service_id: &str, service_name: &str) {
        let kind = Kind::BuildFailed;
        self.add_for_service(kind, workspace_id, service_id, service_name, None);
    }

    fn add_for_service(
        &self,
        kind: Kind,
        workspace_id: &str,
        service_id: &str,
        service_name: &str,
        detail: Option<ExitReason>,
    ) {
        self.add(Notification {
            id: new_id("ntf"),
            kind,
            service_id: service_id.to_owned(),
            service_name: service_name.to_owned(),
            workspace_id: workspace_id.to_owned(),
            job_id: None,
            ticket: None,
            reason: None,
            detail,
            created_at: now_ms(),
            read_at: None,
        });
    }

    fn add_for_job(
        &self,
        kind: Kind,
        workspace_id: &str,
        job_id: &str,
        ticket: u64,
        reason: Option<String>,
    ) {
        self.add(Notification {
            id: new_id("ntf"),
            kind,
            service_id: String::new(),
            service_name: format!("#{ticket}"),
            workspace_id: workspace_id.to_owned(),
            job_id: Some(job_id.to_owned()),
            ticket: Some(ticket),
            reason,
            detail: None,
            created_at: now_ms(),
            read_at: None,
        });
    }

    /// The job no longer waits for approval, so there is nothing left to tell about it.
    pub fn job_decided(&self, job_id: &str) {
        let mut store = self.store();
        let of_job = store
            .saved
            .iter()
            .filter(|one| one.job_id.as_deref() == Some(job_id))
            .map(|one| one.id.clone())
            .collect();
        if let Err(error) = store.mark_read(Some(&of_job), now_ms()) {
            tracing::warn!("cannot mark a notification read: {error:#}");
        }
    }

    fn add(&self, notification: Notification) {
        if let Err(error) = self.store().add(notification.clone()) {
            tracing::warn!("cannot save a notification: {error:#}");
            return;
        }
        // Sending fails only when nobody listens.
        let _ = self.added.send(notification);
    }
}

/// What was last seen of a service, to tell a new event from a repeated state.
#[derive(Debug, Default)]
struct Seen {
    /// It had a process whose end has not been reported yet.
    alive: bool,
    build_finished_at: Option<u64>,
}

#[derive(Debug, Default)]
struct Detector(BTreeMap<String, Seen>);

impl Detector {
    /// Takes the state of a service as it is, without reporting anything.
    fn remember(&mut self, service_id: &str, runtime: &ServiceRuntime) {
        let seen = Seen {
            alive: runtime.pid.is_some(),
            build_finished_at: runtime.last_build.as_ref().map(|build| build.finished_at),
        };
        self.0.insert(service_id.to_owned(), seen);
    }

    /// The events that the new state of a service stands for.
    fn observe(
        &mut self,
        service_id: &str,
        runtime: &ServiceRuntime,
    ) -> Vec<(Kind, Option<ExitReason>)> {
        let seen = self.0.entry(service_id.to_owned()).or_default();
        let mut events = Vec::new();
        match &runtime.status {
            // A build of an exited service leads back to `Exited`: only the first counts.
            ServiceStatus::Exited { reason } => {
                if seen.alive {
                    events.push((Kind::ServiceExited, Some(reason.clone())));
                }
                seen.alive = false;
            }
            ServiceStatus::Stopped => seen.alive = false,
            // Without a pid while building, the exit is only reported when the build ends.
            _ => seen.alive |= runtime.pid.is_some(),
        }
        if let Some(build) = &runtime.last_build
            && seen.build_finished_at != Some(build.finished_at)
        {
            seen.build_finished_at = Some(build.finished_at);
            // An interrupted build has no known outcome.
            if !build.ok && !build.interrupted {
                events.push((Kind::BuildFailed, build.reason.clone()));
            }
        }
        events
    }
}

/// Records the events of the supervisor until `stopping` resolves. Must be called inside a
/// Tokio runtime, before any action can change a service.
pub(crate) fn record(
    notifications: Notifications,
    supervisor: Supervisor,
    registry: Arc<Mutex<Registry>>,
    stopping: impl Future<Output = ()> + Send + 'static,
) {
    let mut events = supervisor.subscribe();
    let mut detector = Detector::default();
    for (service_id, runtime) in supervisor.snapshot() {
        detector.remember(&service_id, &runtime);
    }
    tokio::spawn(async move {
        let mut stopping = pin!(stopping);
        loop {
            let event = tokio::select! {
                () = &mut stopping => return,
                event = events.recv() => event,
            };
            let changed = match event {
                Ok(Event::Status {
                    service_id,
                    runtime,
                }) => vec![(service_id, runtime)],
                Ok(Event::Metrics { .. }) => continue,
                // Changes were missed, so every service is looked at.
                Err(RecvError::Lagged(_)) => supervisor.snapshot().into_iter().collect(),
                Err(RecvError::Closed) => return,
            };
            for (service_id, runtime) in changed {
                for (kind, detail) in detector.observe(&service_id, &runtime) {
                    let Some((workspace_id, service_name)) = locate(&registry, &service_id) else {
                        continue;
                    };
                    notifications.add_for_service(
                        kind,
                        &workspace_id,
                        &service_id,
                        &service_name,
                        detail,
                    );
                }
            }
        }
    });
}

/// The workspace and name of a saved service.
fn locate(registry: &Mutex<Registry>, service_id: &str) -> Option<(String, String)> {
    let registry = registry.lock().unwrap_or_else(PoisonError::into_inner);
    registry.list().iter().find_map(|workspace| {
        let mut services = workspace.sources.iter().flat_map(|source| &source.services);
        let service = services.find(|service| service.id == service_id)?;
        Some((workspace.id.clone(), service.name.clone()))
    })
}

pub(crate) async fn list(State(app): State<App>) -> Json<Vec<Notification>> {
    Json(app.notifications.store().list(now_ms()))
}

#[derive(Deserialize, utoipa::ToSchema)]
pub(crate) struct Read {
    ids: Option<Vec<String>>,
    #[serde(default)]
    all: bool,
}

pub(crate) async fn read(
    State(app): State<App>,
    ApiJson(body): ApiJson<Read>,
) -> ApiResult<StatusCode> {
    let ids: Option<HashSet<String>> = match (body.ids, body.all) {
        (Some(ids), false) => Some(ids.into_iter().collect()),
        (None, true) => None,
        _ => {
            return Err(ApiError::bad_request(
                r#"expected "ids" or "all": true, not both"#,
            ));
        }
    };
    blocking(move || {
        let mut store = app.notifications.store();
        store
            .mark_read(ids.as_ref(), now_ms())
            .map_err(|error| ApiError::internal(format!("{error:#}")))?;
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}

#[cfg(test)]
mod tests {
    use hub_core::BuildResult;

    use super::*;

    fn runtime(status: ServiceStatus, pid: Option<u32>) -> ServiceRuntime {
        ServiceRuntime {
            status,
            pid,
            ..ServiceRuntime::default()
        }
    }

    fn running() -> ServiceRuntime {
        runtime(ServiceStatus::Running, Some(1))
    }

    fn exited() -> ServiceRuntime {
        let reason = ExitReason::Code(2);
        runtime(ServiceStatus::Exited { reason }, None)
    }

    fn built(ok: bool, interrupted: bool, finished_at: u64) -> ServiceRuntime {
        ServiceRuntime {
            last_build: Some(BuildResult {
                ok,
                reason: (!interrupted).then_some(ExitReason::Code(i32::from(!ok))),
                interrupted,
                finished_at,
            }),
            ..ServiceRuntime::default()
        }
    }

    fn observe_all(states: &[ServiceRuntime]) -> Vec<(Kind, Option<ExitReason>)> {
        let mut detector = Detector::default();
        states
            .iter()
            .flat_map(|state| detector.observe("web", state))
            .collect()
    }

    fn one_exit() -> Vec<(Kind, Option<ExitReason>)> {
        vec![(Kind::ServiceExited, Some(ExitReason::Code(2)))]
    }

    #[test]
    fn an_exit_is_one_event() {
        assert_eq!(observe_all(&[running(), exited(), exited()]), one_exit());
        // With processes left behind that are stopped first.
        let stopping = runtime(ServiceStatus::Stopping, Some(1));
        assert_eq!(observe_all(&[running(), stopping, exited()]), one_exit());
    }

    #[test]
    fn a_stop_is_no_event() {
        let stopping = runtime(ServiceStatus::Stopping, Some(1));
        let stopped = runtime(ServiceStatus::Stopped, None);

        assert_eq!(observe_all(&[running(), stopping, stopped]), []);
    }

    #[test]
    fn building_an_exited_service_does_not_repeat_its_exit() {
        let building = runtime(ServiceStatus::Building, None);

        let events = observe_all(&[running(), exited(), building, exited()]);

        assert_eq!(events, one_exit());
    }

    #[test]
    fn an_exit_during_a_build_is_reported_when_the_build_ends() {
        let with_process = runtime(ServiceStatus::Building, Some(1));
        let without = runtime(ServiceStatus::Building, None);

        let events = observe_all(&[running(), with_process, without, exited()]);

        assert_eq!(events, one_exit());
    }

    #[test]
    fn a_failed_build_is_one_event() {
        let events = observe_all(&[built(false, false, 10), built(false, false, 10)]);

        assert_eq!(events, [(Kind::BuildFailed, Some(ExitReason::Code(1)))]);
        let again = observe_all(&[built(false, false, 10), built(false, false, 11)]);
        assert_eq!(again.len(), 2);
    }

    #[test]
    fn a_good_or_interrupted_build_is_no_event() {
        assert_eq!(
            observe_all(&[built(true, false, 10), built(false, true, 11)]),
            []
        );
    }

    #[test]
    fn what_was_there_at_the_start_is_no_event() {
        let mut detector = Detector::default();
        detector.remember("web", &built(false, false, 10));

        assert_eq!(detector.observe("web", &built(false, false, 10)), []);
    }

    fn notification(id: &str, created_at: u64) -> Notification {
        Notification {
            id: id.to_owned(),
            kind: Kind::BuildFailed,
            service_id: "svc".to_owned(),
            service_name: "web".to_owned(),
            workspace_id: "ws".to_owned(),
            job_id: None,
            ticket: None,
            reason: None,
            detail: None,
            created_at,
            read_at: None,
        }
    }

    #[test]
    fn only_the_newest_200_of_the_last_7_days_are_kept() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::load(dir.path().to_owned()).unwrap();
        let start = 10 * KEPT_MS;
        for number in 0..=MAX_KEPT as u64 {
            store
                .add(notification(&number.to_string(), start + number))
                .unwrap();
        }
        let listed = store.list(start + MAX_KEPT as u64);
        assert_eq!(listed.len(), MAX_KEPT);
        assert_eq!(listed[0].id, "200");
        assert_eq!(listed[MAX_KEPT - 1].id, "1");

        assert_eq!(store.list(start + KEPT_MS + MAX_KEPT as u64).len(), 1);
        store
            .add(notification("late", start + 2 * KEPT_MS))
            .unwrap();
        let reloaded = Store::load(dir.path().to_owned()).unwrap();
        assert_eq!(reloaded.saved, [notification("late", start + 2 * KEPT_MS)]);
    }
}
