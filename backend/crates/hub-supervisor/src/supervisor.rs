use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use hub_core::{BuildResult, Service, ServiceRuntime, ServiceStatus, Workspace};
use tokio::process::Child;
use tokio::sync::{broadcast, mpsc};
use tokio::task::AbortHandle;
use tokio::time::{MissedTickBehavior, interval, sleep};

use crate::actions::{Facts, check};
use crate::logs::Logs;
use crate::metrics::{self, Usage};
use crate::process::{self, ProcId};
use crate::state::{self, STATE_FILE, State};
use crate::{Action, Error, Result};

const EVENT_CAPACITY: usize = 1024;
const LOG_CAPACITY: usize = 1024;

#[derive(Debug, Clone)]
pub struct Config {
    /// Time between SIGTERM and SIGKILL.
    pub stop_timeout: Duration,
    /// Time to wait for processes to disappear after SIGKILL.
    pub kill_timeout: Duration,
    /// How often adopted processes and log sizes are checked.
    pub watch_interval: Duration,
    pub metrics_interval: Duration,
    /// How often a followed log is read.
    pub log_poll_interval: Duration,
    /// Size in bytes above which a log is rotated.
    pub log_cap: u64,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            stop_timeout: Duration::from_secs(10),
            kill_timeout: Duration::from_secs(5),
            watch_interval: Duration::from_millis(500),
            metrics_interval: Duration::from_secs(2),
            log_poll_interval: Duration::from_millis(250),
            log_cap: 5 * 1024 * 1024,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    /// The status, pid or last build of a service changed.
    Status {
        service_id: String,
        runtime: ServiceRuntime,
    },
    /// New CPU, RAM and port figures of a running service.
    Metrics {
        service_id: String,
        runtime: ServiceRuntime,
    },
}

#[derive(Debug, Default)]
struct Entry {
    /// State of the service process; never `Building`.
    phase: ServiceStatus,
    process: Option<Running>,
    /// The main process ended on its own and what it left behind is being stopped. Any
    /// other stop takes over by clearing this.
    cleaning: bool,
    /// The running build command.
    build: Option<ProcId>,
    /// The running build was asked to stop.
    build_stopped: bool,
    ports: Vec<u16>,
    cpu_percent: f32,
    ram_mb: u64,
    last_build: Option<BuildResult>,
    last_run_at: Option<u64>,
}

#[derive(Debug, Clone, Copy)]
struct Running {
    id: ProcId,
    /// Found in `state.json`: not our child, so nobody waits for it.
    adopted: bool,
}

impl Entry {
    fn status(&self) -> ServiceStatus {
        if self.build.is_some() {
            ServiceStatus::Building
        } else {
            self.phase.clone()
        }
    }

    fn runtime(&self) -> ServiceRuntime {
        ServiceRuntime {
            status: self.status(),
            pid: self.process.map(|running| running.id.pid),
            ports: self.ports.clone(),
            cpu_percent: self.cpu_percent,
            ram_mb: self.ram_mb,
            last_build: self.last_build.clone(),
            last_run_at: self.last_run_at,
        }
    }

    fn runs(&self, id: ProcId) -> bool {
        self.process.is_some_and(|running| running.id == id)
    }

    /// Records that there is no service process any more.
    fn ended(&mut self, phase: ServiceStatus) {
        self.phase = phase;
        self.process = None;
        self.cleaning = false;
        self.ports.clear();
        self.cpu_percent = 0.0;
        self.ram_mb = 0;
    }
}

type Table = HashMap<String, Entry>;

struct Inner {
    config: Config,
    logs: Arc<Logs>,
    state_path: PathBuf,
    table: Mutex<Table>,
    events: broadcast::Sender<Event>,
    background: Mutex<Vec<AbortHandle>>,
}

impl Drop for Inner {
    fn drop(&mut self) {
        let background = self
            .background
            .get_mut()
            .unwrap_or_else(PoisonError::into_inner);
        for task in background {
            task.abort();
        }
    }
}

/// Runs the processes of services. Clones share one supervisor.
///
/// Dropping it leaves the services running; the next `open` on the same folder finds
/// them again. Only one supervisor should own a data folder.
///
/// Every method that changes a service finishes its work even if the returned future is
/// dropped.
#[derive(Clone)]
pub struct Supervisor {
    inner: Arc<Inner>,
}

impl Supervisor {
    /// Uses `data_dir` for `state.json` and `logs/`, and adopts the processes that are
    /// still running. A build left over from before is stopped and counts as
    /// interrupted; its service stays `building` until that is done. Must be called
    /// inside a Tokio runtime.
    pub fn open(data_dir: impl Into<PathBuf>, config: Config) -> Result<Self> {
        let data_dir = data_dir.into();
        let log_dir = data_dir.join("logs");
        let logs = Logs::create(log_dir.clone(), config.log_cap).map_err(Error::io(log_dir))?;
        let state_path = data_dir.join(STATE_FILE);

        let system = process::process_table()?;
        let saved = state::load(&state_path)?;
        let mut table: Table = saved
            .services
            .into_iter()
            .filter(|(service_id, id)| is_safe_id(service_id) && process::is_alive(&system, *id))
            .map(|(service_id, id)| {
                let entry = Entry {
                    phase: ServiceStatus::Running,
                    process: Some(Running { id, adopted: true }),
                    ..Entry::default()
                };
                (service_id, entry)
            })
            .collect();
        let mut leftover_builds = Vec::new();
        for (service_id, build) in saved.builds {
            if !is_safe_id(&service_id) {
                continue;
            }
            let entry = table.entry(service_id.clone()).or_default();
            if process::members(&system, build, &[]).is_empty() {
                entry.last_build = Some(interrupted_build());
            } else {
                entry.build = Some(build);
                leftover_builds.push((service_id, build));
            }
        }
        for (service_id, millis) in saved.last_runs {
            if is_safe_id(&service_id) {
                table.entry(service_id).or_default().last_run_at = Some(millis);
            }
        }
        state::save(&state_path, saved_state(&table))?;

        let inner = Arc::new(Inner {
            config,
            logs: Arc::new(logs),
            state_path,
            table: Mutex::new(table),
            events: broadcast::Sender::new(EVENT_CAPACITY),
            background: Mutex::default(),
        });
        let tasks = [
            tokio::spawn(watch(Arc::downgrade(&inner), inner.config.watch_interval)).abort_handle(),
            tokio::spawn(measure(
                Arc::downgrade(&inner),
                inner.config.metrics_interval,
            ))
            .abort_handle(),
        ];
        inner
            .background
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .extend(tasks);
        for (service_id, build) in leftover_builds {
            let inner = inner.clone();
            tokio::spawn(async move { inner.stop_leftover_build(&service_id, build).await });
        }
        Ok(Self { inner })
    }

    /// Status changes and metrics from now on.
    pub fn subscribe(&self) -> broadcast::Receiver<Event> {
        self.inner.events.subscribe()
    }

    /// The state of one service; one that was never started is stopped.
    pub fn runtime(&self, service_id: &str) -> ServiceRuntime {
        self.inner
            .table()
            .get(service_id)
            .map(Entry::runtime)
            .unwrap_or_default()
    }

    /// The state of every service the supervisor knows about.
    pub fn snapshot(&self) -> BTreeMap<String, ServiceRuntime> {
        self.inner
            .table()
            .iter()
            .map(|(id, entry)| (id.clone(), entry.runtime()))
            .collect()
    }

    pub async fn run(&self, service: &Service) -> Result<()> {
        require_safe_id(&service.id)?;
        let mut table = self.inner.table();
        allow(&mut table, Action::Run, service)?;
        self.inner.start(&mut table, service, false)
    }

    /// Ends the whole process tree of the service.
    pub async fn stop(&self, service_id: &str) -> Result<()> {
        require_safe_id(service_id)?;
        let root = {
            let mut table = self.inner.table();
            let entry = table.entry(service_id.to_owned()).or_default();
            let facts = Facts {
                status: &entry.status(),
                active: entry.process.is_some(),
                has_run: true,
                has_build: false,
            };
            check(Action::Stop, facts).map_err(|reason| Error::Refused {
                service_id: service_id.to_owned(),
                action: Action::Stop,
                reason,
            })?;
            self.inner.mark_stopping(&mut table, service_id)
        };
        let Some(root) = root else { return Ok(()) };
        let inner = self.inner.clone();
        let service_id = service_id.to_owned();
        tokio::spawn(async move { inner.end_process(&service_id, root, |_| Ok(())).await }).await?
    }

    /// Stop, then Run.
    pub async fn restart(&self, service: &Service) -> Result<()> {
        require_safe_id(&service.id)?;
        let root = {
            let mut table = self.inner.table();
            allow(&mut table, Action::Restart, service)?;
            self.inner.mark_stopping(&mut table, &service.id)
        };
        let Some(root) = root else { return Ok(()) };
        let inner = self.inner.clone();
        let service = service.clone();
        tokio::spawn(async move {
            inner
                .end_process(&service.id, root, |table| {
                    inner.start(table, &service, false)
                })
                .await
        })
        .await?
    }

    /// Runs the build command and waits for it. The service process is not touched.
    pub async fn build(&self, service: &Service) -> Result<BuildResult> {
        self.start_build(service, Action::Build).await
    }

    /// Ends the process tree of the running build, which then counts as interrupted. The
    /// service process is not touched. Nothing happens without a build.
    pub async fn stop_build(&self, service_id: &str) -> Result<()> {
        require_safe_id(service_id)?;
        let build = {
            let mut table = self.inner.table();
            let Some(entry) = table.get_mut(service_id) else {
                return Ok(());
            };
            let Some(build) = entry.build else {
                return Ok(());
            };
            entry.build_stopped = true;
            build
        };
        let inner = self.inner.clone();
        tokio::spawn(async move { inner.terminate(build).await.map(drop) }).await?
    }

    /// Builds and, only if that succeeds, restarts the service, or runs it if it was not
    /// running.
    pub async fn build_restart(&self, service: &Service) -> Result<BuildResult> {
        self.start_build(service, Action::BuildRestart).await
    }

    /// Stops every running service of the workspace at the same time. Returns the outcome
    /// per service that had a process; one that is building refuses.
    pub async fn stop_workspace(&self, workspace: &Workspace) -> Vec<(String, Result<()>)> {
        let running: Vec<String> = {
            let table = self.inner.table();
            workspace
                .sources
                .iter()
                .flat_map(|source| &source.services)
                .filter(|service| {
                    table.get(&service.id).is_some_and(|entry| {
                        entry.process.is_some() && entry.status() != ServiceStatus::Stopping
                    })
                })
                .map(|service| service.id.clone())
                .collect()
        };
        let stops: Vec<_> = running
            .into_iter()
            .map(|id| {
                let supervisor = self.clone();
                let service_id = id.clone();
                (
                    id,
                    tokio::spawn(async move { supervisor.stop(&service_id).await }),
                )
            })
            .collect();
        let mut outcomes = Vec::with_capacity(stops.len());
        for (id, stop) in stops {
            let outcome = stop.await.map_err(Error::from).and_then(|result| result);
            outcomes.push((id, outcome));
        }
        outcomes
    }

    /// The last `count` lines of the service log.
    pub fn log_tail(&self, service_id: &str, count: usize) -> Result<Vec<String>> {
        require_safe_id(service_id)?;
        let logs = &self.inner.logs;
        logs.tail(service_id, count)
            .map_err(Error::io(logs.path(service_id)))
    }

    /// The last `count` finished lines of the service log, and every line finished after
    /// them. Following ends when the receiver is dropped.
    pub fn follow_log(
        &self,
        service_id: &str,
        count: usize,
    ) -> Result<(Vec<String>, mpsc::Receiver<String>)> {
        require_safe_id(service_id)?;
        let logs = self.inner.logs.clone();
        let (lines, mut cursor) = logs
            .start_following(service_id, count)
            .map_err(Error::io(logs.path(service_id)))?;
        let (sender, receiver) = mpsc::channel(LOG_CAPACITY);
        let pause = self.inner.config.log_poll_interval;
        let service_id = service_id.to_owned();
        tokio::spawn(async move {
            while !sender.is_closed() {
                match logs.read_new(&service_id, &mut cursor) {
                    Ok(new) => {
                        for line in new {
                            if sender.send(line).await.is_err() {
                                return;
                            }
                        }
                    }
                    Err(error) => tracing::warn!("cannot read the log of {service_id}: {error}"),
                }
                sleep(pause).await;
            }
        });
        Ok((lines, receiver))
    }

    async fn start_build(&self, service: &Service, action: Action) -> Result<BuildResult> {
        require_safe_id(&service.id)?;
        let (child, build) = {
            let mut table = self.inner.table();
            allow(&mut table, action, service)?;
            let command = service.build.as_deref().unwrap_or_default();
            let (child, build) = self.inner.spawn(service, command)?;
            let entry = table.entry(service.id.clone()).or_default();
            entry.build = Some(build);
            entry.last_build = None;
            self.inner.publish(&service.id, entry);
            self.inner.save_state(&table);
            (child, build)
        };
        let inner = self.inner.clone();
        let service = service.clone();
        let restart = action == Action::BuildRestart;
        tokio::spawn(async move { inner.finish_build(&service, child, build, restart).await })
            .await?
    }
}

impl Inner {
    fn table(&self) -> MutexGuard<'_, Table> {
        self.table.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn publish(&self, service_id: &str, entry: &Entry) {
        // Sending fails only when nobody listens.
        let _ = self.events.send(Event::Status {
            service_id: service_id.to_owned(),
            runtime: entry.runtime(),
        });
    }

    fn save_state(&self, table: &Table) {
        // The processes run whether or not they could be recorded, so this does not fail
        // the action.
        if let Err(error) = state::save(&self.state_path, saved_state(table)) {
            tracing::warn!("cannot record the running processes: {error}");
        }
    }

    fn spawn(&self, service: &Service, command: &str) -> Result<(Child, ProcId)> {
        let path = self.logs.path(&service.id);
        self.logs
            .rotate_if_needed(&service.id)
            .map_err(Error::io(&path))?;
        let log = self
            .logs
            .open_append(&service.id)
            .map_err(Error::io(path))?;
        let child = process::spawn(service, command, log)?;
        // The pid is there until the child has been waited for.
        let pid = child.id().ok_or_else(|| Error::Spawn {
            cwd: service.cwd.clone(),
            source: std::io::Error::other("the process has no id"),
        })?;
        // Not found only if it has already ended; no live process has start time zero.
        let id = process::identify(pid).unwrap_or(ProcId { pid, start_time: 0 });
        Ok((child, id))
    }

    /// Starts the service process. `keep_build` is for the run that is part of Build +
    /// Restart; any other run clears the last build.
    fn start(
        self: &Arc<Self>,
        table: &mut Table,
        service: &Service,
        keep_build: bool,
    ) -> Result<()> {
        let entry = table.entry(service.id.clone()).or_default();
        let before = std::mem::replace(&mut entry.phase, ServiceStatus::Starting);
        self.publish(&service.id, entry);
        let (child, id) = match self.spawn(service, &service.run) {
            Ok(spawned) => spawned,
            Err(error) => {
                entry.phase = before;
                self.publish(&service.id, entry);
                return Err(error);
            }
        };
        entry.phase = ServiceStatus::Running;
        entry.process = Some(Running { id, adopted: false });
        entry.last_run_at = Some(now_millis());
        if !keep_build {
            entry.last_build = None;
        }
        self.publish(&service.id, entry);
        self.save_state(table);
        tokio::spawn(await_exit(
            Arc::downgrade(self),
            service.id.clone(),
            id,
            child,
        ));
        Ok(())
    }

    /// Returns the process that now has to be ended.
    fn mark_stopping(&self, table: &mut Table, service_id: &str) -> Option<ProcId> {
        let entry = table.get_mut(service_id)?;
        let running = entry.process?;
        entry.phase = ServiceStatus::Stopping;
        entry.cleaning = false;
        self.publish(service_id, entry);
        Some(running.id)
    }

    async fn terminate(&self, root: ProcId) -> Result<usize> {
        process::terminate(root, self.config.stop_timeout, self.config.kill_timeout).await
    }

    /// Ends the process tree of a service marked as stopping, then calls `next` before
    /// anyone else can act on the service.
    async fn end_process(
        &self,
        service_id: &str,
        root: ProcId,
        next: impl FnOnce(&mut Table) -> Result<()>,
    ) -> Result<()> {
        let ended = self.terminate(root).await.map(drop);
        let mut table = self.table();
        let Some(entry) = table.get_mut(service_id) else {
            return ended;
        };
        if ended.is_err() && process::identify(root.pid) == Some(root) {
            entry.phase = ServiceStatus::Running;
        } else {
            entry.ended(ServiceStatus::Stopped);
        }
        self.publish(service_id, entry);
        self.save_state(&table);
        ended?;
        next(&mut table)
    }

    async fn finish_build(
        self: &Arc<Self>,
        service: &Service,
        mut child: Child,
        build: ProcId,
        restart: bool,
    ) -> Result<BuildResult> {
        let outcome = child
            .wait()
            .await
            .map(|status| BuildResult {
                ok: status.success(),
                reason: Some(process::exit_reason(status)),
                interrupted: false,
                finished_at: now_millis(),
            })
            .map_err(Error::io(&service.cwd));
        // The service stays `building`, and the build recorded, until nothing is left of it.
        self.stop_remains(&service.id, build, "leftover build")
            .await;
        let pending = {
            let mut table = self.table();
            table.entry(service.id.clone()).or_default().build = None;
            self.save_state(&table);
            let entry = table.entry(service.id.clone()).or_default();
            let stopped = std::mem::take(&mut entry.build_stopped);
            let mut result = match outcome {
                Ok(result) => result,
                Err(error) => {
                    self.publish(&service.id, entry);
                    return Err(error);
                }
            };
            // How a stopped build ended says nothing about the code. One that succeeded
            // before the stop reached it did succeed.
            if stopped && !result.ok {
                result.reason = None;
                result.interrupted = true;
            }
            entry.last_build = Some(result.clone());
            if !restart || !result.ok {
                self.publish(&service.id, entry);
                return Ok(result);
            }
            // Decided under the same lock, so no other action can slip in before the restart.
            match self.mark_stopping(&mut table, &service.id) {
                Some(root) => (root, result),
                None => {
                    self.start(&mut table, service, true)?;
                    return Ok(result);
                }
            }
        };
        let (root, result) = pending;
        self.end_process(&service.id, root, |table| self.start(table, service, true))
            .await?;
        Ok(result)
    }

    /// The main process `id` ended without being asked to. What it left behind is
    /// stopped before the service takes on `phase`; until then it is `stopping`.
    fn process_ended(self: &Arc<Self>, service_id: &str, id: ProcId, phase: ServiceStatus) {
        let mut table = self.table();
        let Some(entry) = table.get_mut(service_id) else {
            return;
        };
        // While stopping, the one who stops records the end.
        if !entry.runs(id) || entry.phase == ServiceStatus::Stopping {
            return;
        }
        let nothing_left = process::process_table()
            .is_ok_and(|system| process::members(&system, id, &[]).is_empty());
        if nothing_left {
            entry.ended(phase);
            self.publish(service_id, entry);
            self.save_state(&table);
            return;
        }
        entry.phase = ServiceStatus::Stopping;
        entry.cleaning = true;
        self.publish(service_id, entry);
        let inner = self.clone();
        let service_id = service_id.to_owned();
        tokio::spawn(async move { inner.stop_leftovers(&service_id, id, phase).await });
    }

    /// Stops what is left of the process tree of `root`, which has ended, and says so in
    /// the service log. `kind` names those processes there.
    async fn stop_remains(&self, service_id: &str, root: ProcId, kind: &str) {
        match self.terminate(root).await {
            Ok(0) => {}
            Ok(count) => {
                let noun = if count == 1 { "process" } else { "processes" };
                let line = format!("stopped {count} {kind} {noun}");
                if let Err(error) = self.logs.append_line(service_id, &line) {
                    tracing::warn!("cannot write to the log of {service_id}: {error}");
                }
            }
            Err(error) => tracing::warn!("{kind} processes of service {service_id}: {error}"),
        }
    }

    async fn stop_leftovers(&self, service_id: &str, id: ProcId, phase: ServiceStatus) {
        self.stop_remains(service_id, id, "leftover").await;
        let mut table = self.table();
        let Some(entry) = table
            .get_mut(service_id)
            .filter(|entry| entry.cleaning && entry.runs(id))
        else {
            return;
        };
        entry.ended(phase);
        self.publish(service_id, entry);
        self.save_state(&table);
    }

    /// Stops a build that an earlier supervisor started and did not see finish.
    async fn stop_leftover_build(&self, service_id: &str, build: ProcId) {
        if let Err(error) = self.terminate(build).await {
            tracing::warn!("leftover build of service {service_id}: {error}");
        }
        let mut table = self.table();
        let Some(entry) = table
            .get_mut(service_id)
            .filter(|entry| entry.build == Some(build))
        else {
            return;
        };
        entry.build = None;
        entry.last_build = Some(interrupted_build());
        self.publish(service_id, entry);
        self.save_state(&table);
    }

    fn check_adopted(self: &Arc<Self>) {
        let adopted: Vec<(String, ProcId)> = self
            .table()
            .iter()
            .filter_map(|(service_id, entry)| {
                entry
                    .process
                    .filter(|running| running.adopted)
                    .map(|running| (service_id.clone(), running.id))
            })
            .collect();
        if adopted.is_empty() {
            return;
        }
        let system = match process::process_table() {
            Ok(system) => system,
            Err(error) => {
                tracing::warn!("{error}");
                return;
            }
        };
        for (service_id, id) in adopted {
            if !process::is_alive(&system, id) {
                // Only a parent learns how a process ended, so there is no exit reason.
                self.process_ended(&service_id, id, ServiceStatus::Stopped);
            }
        }
    }

    fn rotate_logs(&self) {
        let ids: Vec<String> = self.table().keys().cloned().collect();
        for id in ids {
            if let Err(error) = self.logs.rotate_if_needed(&id) {
                tracing::warn!("cannot rotate the log of {id}: {error}");
            }
        }
    }

    fn running(&self) -> Vec<(String, ProcId)> {
        self.table()
            .iter()
            .filter_map(|(service_id, entry)| {
                entry
                    .process
                    .map(|running| (service_id.clone(), running.id))
            })
            .collect()
    }

    fn record_usage(&self, service_id: &str, id: ProcId, usage: Usage) {
        let mut table = self.table();
        let Some(entry) = table.get_mut(service_id).filter(|entry| entry.runs(id)) else {
            return;
        };
        entry.cpu_percent = usage.cpu_percent;
        entry.ram_mb = usage.ram_mb;
        entry.ports = usage.ports;
        let _ = self.events.send(Event::Metrics {
            service_id: service_id.to_owned(),
            runtime: entry.runtime(),
        });
    }
}

async fn await_exit(inner: Weak<Inner>, service_id: String, id: ProcId, mut child: Child) {
    let phase = match child.wait().await {
        Ok(status) => ServiceStatus::Exited {
            reason: process::exit_reason(status),
        },
        Err(error) => {
            tracing::warn!("cannot wait for service {service_id}: {error}");
            ServiceStatus::Stopped
        }
    };
    if let Some(inner) = inner.upgrade() {
        inner.process_ended(&service_id, id, phase);
    }
}

// The background tasks hold the supervisor weakly, so that dropping it ends them.
async fn watch(inner: Weak<Inner>, period: Duration) {
    let mut ticks = interval(period);
    ticks.set_missed_tick_behavior(MissedTickBehavior::Delay);
    loop {
        ticks.tick().await;
        let Some(inner) = inner.upgrade() else { return };
        inner.check_adopted();
        inner.rotate_logs();
    }
}

async fn measure(inner: Weak<Inner>, period: Duration) {
    let mut system = match process::empty_table() {
        Ok(system) => system,
        Err(error) => {
            tracing::warn!("no metrics: {error}");
            return;
        }
    };
    let mut ticks = interval(period);
    ticks.set_missed_tick_behavior(MissedTickBehavior::Delay);
    loop {
        ticks.tick().await;
        let Some(running) = inner.upgrade().map(|inner| inner.running()) else {
            return;
        };
        if running.is_empty() {
            continue;
        }
        let roots: Vec<ProcId> = running.iter().map(|(_, id)| *id).collect();
        let usages = metrics::sample(&mut system, &roots).await;
        let Some(inner) = inner.upgrade() else { return };
        for ((service_id, id), usage) in running.into_iter().zip(usages) {
            inner.record_usage(&service_id, id, usage);
        }
    }
}

fn allow(table: &mut Table, action: Action, service: &Service) -> Result<()> {
    let entry = table.entry(service.id.clone()).or_default();
    let facts = Facts {
        status: &entry.status(),
        active: entry.process.is_some(),
        has_run: !service.run.is_empty(),
        has_build: service
            .build
            .as_ref()
            .is_some_and(|build| !build.is_empty()),
    };
    check(action, facts).map_err(|reason| Error::Refused {
        service_id: service.id.clone(),
        action,
        reason,
    })
}

// Ids become file names, so path characters must not get through.
fn is_safe_id(id: &str) -> bool {
    !id.is_empty()
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

fn require_safe_id(id: &str) -> Result<()> {
    if is_safe_id(id) {
        Ok(())
    } else {
        Err(Error::InvalidId(id.to_owned()))
    }
}

fn saved_state(table: &Table) -> State {
    let mut state = State::default();
    for (service_id, entry) in table {
        if let Some(running) = entry.process {
            state.services.insert(service_id.clone(), running.id);
        }
        if let Some(build) = entry.build {
            state.builds.insert(service_id.clone(), build);
        }
        if let Some(millis) = entry.last_run_at {
            state.last_runs.insert(service_id.clone(), millis);
        }
    }
    state
}

fn interrupted_build() -> BuildResult {
    BuildResult {
        ok: false,
        reason: None,
        interrupted: true,
        finished_at: now_millis(),
    }
}

fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis() as u64)
}
