//! The jobs, saved in `jobs.json`, and what the running ones are asked to do.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use anyhow::Context;
use hub_core::BuildResult;
use hub_core::fsutil::write_atomically;
use hub_tasks::now_ms;
use serde::{Deserialize, Serialize};
use tokio::sync::{broadcast, watch};

use super::install;

const JOBS_FILE: &str = "jobs.json";
const SUPPORT_FILE: &str = "support.json";
/// Of the finished jobs of one workspace, this many of the newest are kept.
const HISTORY_KEPT: usize = 20;
const CHANGE_CAPACITY: usize = 64;
pub(super) const RESTARTED: &str = "daemon restarted";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "lowercase")]
pub(crate) enum JobKind {
    /// Builds and runs the services until the agent is done with them.
    Run,
    /// Builds the services and ends by itself.
    Build,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum JobState {
    AwaitingApproval,
    Queued,
    Preparing,
    Ready,
    Ending,
    Done,
    Failed,
    Rejected,
    Cancelled,
    TimedOut,
}

impl JobState {
    /// It holds its services and keeps the queue of its workspace waiting.
    pub(crate) fn is_active(self) -> bool {
        matches!(self, Self::Preparing | Self::Ready | Self::Ending)
    }

    pub(crate) fn is_final(self) -> bool {
        matches!(
            self,
            Self::Done | Self::Failed | Self::Rejected | Self::Cancelled | Self::TimedOut
        )
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct JobRepo {
    /// The main worktree.
    #[schema(value_type = String)]
    pub repo: PathBuf,
    /// The ticket's worktree, which is copied into the run folder.
    #[schema(value_type = String)]
    pub worktree: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct JobBuild {
    pub service_id: String,
    pub name: String,
    #[serde(flatten)]
    pub result: BuildResult,
}

/// What a job did with a service of a support repository.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "lowercase")]
pub(crate) enum SupportOutcome {
    /// Running the current commit already.
    Reused,
    /// It was not running.
    Started,
    Restarted,
    /// The job goes on without it.
    #[serde(rename = "build_failed")]
    BuildFailed,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SupportResult {
    pub service_id: String,
    pub outcome: SupportOutcome,
}

/// A repository the job needs without a change of its own: its services run from the main
/// worktree on `uat` and are left running.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct JobSupport {
    /// The main worktree.
    #[schema(value_type = String)]
    pub repo: PathBuf,
    /// The ids of its services the job needs.
    pub services: Vec<String>,
    /// The job's pull brought new commits.
    pub pulled: bool,
    /// What became of its services so far.
    pub results: Vec<SupportResult>,
    /// Why the job could not use it.
    #[schema(required = true)]
    pub refused: Option<String>,
}

impl JobSupport {
    fn is_skipped(&self, service_id: &str) -> bool {
        self.results.iter().any(|result| {
            result.service_id == service_id && result.outcome == SupportOutcome::BuildFailed
        })
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Job {
    pub id: String,
    pub workspace_id: String,
    pub ticket: u64,
    #[schema(required = true)]
    pub agent: Option<String>,
    pub kind: JobKind,
    pub repos: Vec<JobRepo>,
    /// The ids of the services it runs or builds from the ticket's code.
    pub services: Vec<String>,
    #[serde(default)]
    #[schema(required = true)]
    pub support: Vec<JobSupport>,
    pub state: JobState,
    /// Why it failed or was rejected.
    #[schema(required = true)]
    pub reason: Option<String>,
    /// Milliseconds since the Unix epoch, like the other times.
    pub created_at: u64,
    #[schema(required = true)]
    pub started_at: Option<u64>,
    #[schema(required = true)]
    pub ready_at: Option<u64>,
    /// When a ready job times out.
    #[schema(required = true)]
    pub expires_at: Option<u64>,
    #[schema(required = true)]
    pub ended_at: Option<u64>,
    /// The results of its builds so far.
    #[serde(default)]
    #[schema(required = true)]
    pub builds: Vec<JobBuild>,
    /// Services whose shared copy it stopped and starts again at its end.
    #[serde(default)]
    #[schema(required = true)]
    pub stopped_shared: Vec<String>,
    /// Services it has started from the run folder and not stopped yet.
    #[serde(default)]
    #[schema(required = true)]
    pub started: Vec<String>,
    /// What could not be put back at its end.
    #[serde(default)]
    #[schema(required = true)]
    pub restore_errors: Vec<String>,
    /// What it goes on without.
    #[serde(default)]
    #[schema(required = true)]
    pub warnings: Vec<String>,
}

impl Job {
    /// The ids of the services it holds: its own and those of its support repositories,
    /// but for the ones it goes on without.
    pub(crate) fn held(&self) -> impl Iterator<Item = &String> {
        let support = self.support.iter().flat_map(|support| {
            let services = support.services.iter();
            services.filter(|id| !support.is_skipped(id))
        });
        self.services.iter().chain(support)
    }

    /// The ids of all the services it was asked for, held or not.
    pub(crate) fn asked_services(&self) -> impl Iterator<Item = &String> {
        let support = self.support.iter().flat_map(|support| &support.services);
        self.services.iter().chain(support)
    }

    fn holds(&self, service_id: &str) -> bool {
        self.held().any(|held| held == service_id)
    }

    /// The main worktrees it needs for itself while it is active.
    fn repositories(&self) -> impl Iterator<Item = &PathBuf> {
        let support = self.support.iter().map(|support| &support.repo);
        self.repos.iter().map(|repo| &repo.repo).chain(support)
    }
}

/// Why a job that holds services comes to an end.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum End {
    Done,
    Cancelled,
    TimedOut,
    Failed(String),
}

impl End {
    pub(crate) fn state(&self) -> JobState {
        match self {
            Self::Done => JobState::Done,
            Self::Cancelled => JobState::Cancelled,
            Self::TimedOut => JobState::TimedOut,
            Self::Failed(_) => JobState::Failed,
        }
    }

    fn reason(&self) -> Option<String> {
        match self {
            Self::Failed(why) => Some(why.clone()),
            _ => None,
        }
    }
}

struct Store {
    dir: PathBuf,
    /// Oldest first.
    jobs: Vec<Job>,
    /// Of the jobs being run, by id: the first end asked for.
    ends: BTreeMap<String, watch::Sender<Option<End>>>,
    /// The services a job is building now.
    building: BTreeSet<String>,
    /// Services the user stopped while their job built them, to be stopped by the job.
    to_stop: BTreeSet<String>,
    /// Held services the user stopped, which their job does not start again.
    kept_stopped: BTreeSet<String>,
    /// What interrupted jobs left running is still being stopped, so no job may begin.
    recovering: bool,
    /// Of the services of support repositories, by id: the commit a job last built and
    /// started it from. Saved in `support.json`.
    built_from: BTreeMap<String, String>,
}

/// Clones share one store. A change is written to disk before it becomes visible, except
/// the final state of a job, which counts even if it cannot be saved.
#[derive(Clone)]
pub(crate) struct Jobs {
    store: Arc<Mutex<Store>>,
    changed: broadcast::Sender<Job>,
}

impl Jobs {
    /// A missing file is an empty list. A job that was under way when the daemon ended
    /// has failed; those are returned too, as they were, for what they left running.
    pub(crate) fn load(dir: PathBuf) -> anyhow::Result<(Self, Vec<Job>)> {
        let path = dir.join(JOBS_FILE);
        let mut jobs: Vec<Job> = match fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .with_context(|| format!("invalid file {}", path.display()))?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => Vec::new(),
            Err(error) => {
                return Err(error).with_context(|| format!("cannot read {}", path.display()));
            }
        };
        let mut interrupted = Vec::new();
        for job in jobs.iter_mut().filter(|job| job.state.is_active()) {
            interrupted.push(job.clone());
            job.state = JobState::Failed;
            job.reason = Some(RESTARTED.to_owned());
            job.ended_at = Some(now_ms());
        }
        if !interrupted.is_empty() {
            write(&dir, &jobs)?;
        }
        let path = dir.join(SUPPORT_FILE);
        let built_from = match fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .with_context(|| format!("invalid file {}", path.display()))?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => BTreeMap::new(),
            Err(error) => {
                return Err(error).with_context(|| format!("cannot read {}", path.display()));
            }
        };
        let jobs = Self {
            store: Arc::new(Mutex::new(Store {
                dir,
                jobs,
                ends: BTreeMap::new(),
                building: BTreeSet::new(),
                to_stop: BTreeSet::new(),
                kept_stopped: BTreeSet::new(),
                recovering: !interrupted.is_empty(),
                built_from,
            })),
            changed: broadcast::Sender::new(CHANGE_CAPACITY),
        };
        Ok((jobs, interrupted))
    }

    fn store(&self) -> MutexGuard<'_, Store> {
        // Each change is made in one step, so it stays consistent.
        self.store.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// What the interrupted jobs left running is stopped, so jobs may begin.
    pub(crate) fn recovered(&self) {
        self.store().recovering = false;
    }

    /// The commit a job last built and started the support service from.
    pub(crate) fn built_from(&self, service_id: &str) -> Option<String> {
        self.store().built_from.get(service_id).cloned()
    }

    /// Records that commit, or with `None` that it is no longer known.
    pub(crate) fn set_built_from(
        &self,
        service_id: &str,
        commit: Option<&str>,
    ) -> anyhow::Result<()> {
        let mut store = self.store();
        let mut built_from = store.built_from.clone();
        let before = match commit {
            Some(commit) => built_from.insert(service_id.to_owned(), commit.to_owned()),
            None => built_from.remove(service_id),
        };
        if before.as_deref() == commit {
            return Ok(());
        }
        let json = serde_json::to_vec_pretty(&built_from)?;
        fs::create_dir_all(&store.dir)?;
        write_atomically(&store.dir.join(SUPPORT_FILE), &json)?;
        store.built_from = built_from;
        Ok(())
    }

    /// Marks that a job is building the service, or no longer.
    pub(crate) fn set_building(&self, service_id: &str, building: bool) {
        let mut store = self.store();
        if building {
            store.building.insert(service_id.to_owned());
        } else {
            store.building.remove(service_id);
        }
    }

    /// Returns false unless a job is building the service. With `then_stop`, its job is to
    /// stop the service process once the build is gone.
    pub(crate) fn stop_built(&self, service_id: &str, then_stop: bool) -> bool {
        let mut store = self.store();
        if !store.building.contains(service_id) {
            return false;
        }
        if then_stop {
            store.to_stop.insert(service_id.to_owned());
        }
        true
    }

    /// Records that the user stopped the service, if a job holds it.
    pub(crate) fn keep_stopped(&self, service_id: &str) {
        self.keep_stopped_if(service_id, JobState::is_active);
    }

    /// The same, but only if the job that holds it is ending.
    pub(crate) fn keep_stopped_if_ending(&self, service_id: &str) {
        self.keep_stopped_if(service_id, |state| state == JobState::Ending);
    }

    fn keep_stopped_if(&self, service_id: &str, wanted: impl Fn(JobState) -> bool) {
        let mut store = self.store();
        let held = store
            .jobs
            .iter()
            .any(|job| wanted(job.state) && job.holds(service_id));
        if held {
            store.kept_stopped.insert(service_id.to_owned());
        }
    }

    pub(crate) fn is_kept_stopped(&self, service_id: &str) -> bool {
        self.store().kept_stopped.contains(service_id)
    }

    /// Which of these services their job is to stop. Each is returned once.
    pub(crate) fn take_stops<'a>(&self, services: impl Iterator<Item = &'a String>) -> Vec<String> {
        let mut store = self.store();
        services
            .filter(|id| store.to_stop.remove(*id))
            .cloned()
            .collect()
    }

    /// Every job as it is after a change of it.
    pub(crate) fn subscribe(&self) -> broadcast::Receiver<Job> {
        self.changed.subscribe()
    }

    /// Oldest first.
    pub(crate) fn all(&self) -> Vec<Job> {
        self.store().jobs.clone()
    }

    pub(crate) fn get(&self, id: &str) -> Option<Job> {
        self.store().jobs.iter().find(|job| job.id == id).cloned()
    }

    /// The job that holds the service.
    pub(crate) fn holder(&self, service_id: &str) -> Option<Job> {
        let store = self.store();
        let found = store
            .jobs
            .iter()
            .find(|job| job.state.is_active() && job.holds(service_id));
        found.cloned()
    }

    pub(crate) fn add(&self, job: Job) -> anyhow::Result<()> {
        let mut store = self.store();
        let mut jobs = store.jobs.clone();
        jobs.push(job.clone());
        self.commit(&mut store, jobs)?;
        let _ = self.changed.send(job);
        Ok(())
    }

    /// Applies `change` to the job if it answers true, and returns the job as it then is.
    /// `None` if there is no such job.
    pub(crate) fn update(
        &self,
        id: &str,
        change: impl FnOnce(&mut Job) -> bool,
    ) -> anyhow::Result<Option<(bool, Job)>> {
        let mut store = self.store();
        self.update_in(&mut store, id, change)
    }

    fn update_in(
        &self,
        store: &mut Store,
        id: &str,
        change: impl FnOnce(&mut Job) -> bool,
    ) -> anyhow::Result<Option<(bool, Job)>> {
        let mut jobs = store.jobs.clone();
        let Some(job) = jobs.iter_mut().find(|job| job.id == id) else {
            return Ok(None);
        };
        if !change(job) {
            return Ok(Some((false, job.clone())));
        }
        let job = job.clone();
        self.commit(store, jobs)?;
        // Sending fails only when nobody listens.
        let _ = self.changed.send(job.clone());
        Ok(Some((true, job)))
    }

    /// Moves the oldest queued jobs that may begin to `preparing`: one at a time per
    /// workspace and per repository, whose run folder or main worktree they would share.
    /// Returns each with where it learns of the end asked for.
    pub(crate) fn claim(
        &self,
        may_start: impl Fn(&Job) -> bool,
    ) -> anyhow::Result<Vec<(Job, watch::Receiver<Option<End>>)>> {
        let mut store = self.store();
        if store.recovering {
            return Ok(Vec::new());
        }
        let active = || store.jobs.iter().filter(|job| job.state.is_active());
        let mut workspaces: BTreeSet<String> =
            active().map(|job| job.workspace_id.clone()).collect();
        let mut repos: BTreeSet<PathBuf> = active().flat_map(Job::repositories).cloned().collect();
        let mut jobs = store.jobs.clone();
        let mut claimed = Vec::new();
        for job in jobs.iter_mut().filter(|job| job.state == JobState::Queued) {
            // Whether it can start or not, later jobs of its workspace wait behind it.
            if !workspaces.insert(job.workspace_id.clone())
                || job.repositories().any(|repo| repos.contains(repo))
                || !may_start(job)
            {
                continue;
            }
            job.state = JobState::Preparing;
            job.started_at = Some(now_ms());
            repos.extend(job.repositories().cloned());
            claimed.push(job.clone());
        }
        if claimed.is_empty() {
            return Ok(Vec::new());
        }
        self.commit(&mut store, jobs)?;
        let claimed = claimed
            .into_iter()
            .map(|job| {
                let (sender, receiver) = watch::channel(None);
                store.ends.insert(job.id.clone(), sender);
                let _ = self.changed.send(job.clone());
                (job, receiver)
            })
            .collect();
        Ok(claimed)
    }

    /// Asks a job that is being run to end, which makes it `ending`. The first to ask
    /// decides how it ends. Returns false if it was not asked in time.
    pub(crate) fn end(&self, id: &str, end: End) -> bool {
        let mut store = self.store();
        let Some(sender) = store.ends.get(id) else {
            return false;
        };
        let first = sender.send_if_modified(|asked| {
            let first = asked.is_none();
            if first {
                *asked = Some(end);
            }
            first
        });
        if first {
            let ending = self.update_in(&mut store, id, |job| {
                job.state = JobState::Ending;
                true
            });
            if let Err(error) = ending {
                // The job ends all the same; only the state in between is not seen.
                tracing::warn!("cannot save job {id}: {error:#}");
            }
        }
        first
    }

    /// Records the final state of a job that was being run.
    pub(crate) fn finish(&self, id: &str) {
        let mut store = self.store();
        let end = store
            .ends
            .remove(id)
            .and_then(|sender| sender.borrow().clone())
            .unwrap_or(End::Done);
        let mut jobs = store.jobs.clone();
        let Some(job) = jobs.iter_mut().find(|job| job.id == id) else {
            return;
        };
        job.state = end.state();
        job.reason = end.reason();
        job.ended_at = Some(now_ms());
        let job = job.clone();
        // With the hold, what the user stopped during it is forgotten.
        for service_id in job.asked_services() {
            store.kept_stopped.remove(service_id);
        }
        forget_logs(&store.dir, prune(&mut jobs));
        // It counts even if it cannot be saved, or the job would hold its services and its
        // queue until a restart. The next change that is saved takes it along.
        if let Err(error) = write(&store.dir, &jobs) {
            tracing::error!("cannot save the end of job {id}: {error:#}");
        }
        store.jobs = jobs;
        // Sending fails only when nobody listens.
        let _ = self.changed.send(job);
    }

    fn commit(&self, store: &mut Store, mut jobs: Vec<Job>) -> anyhow::Result<()> {
        let dropped = prune(&mut jobs);
        write(&store.dir, &jobs)?;
        store.jobs = jobs;
        forget_logs(&store.dir, dropped);
        Ok(())
    }
}

fn forget_logs(dir: &std::path::Path, job_ids: BTreeSet<String>) {
    for id in job_ids {
        // Most jobs have none.
        let _ = fs::remove_file(install::log_of(dir, &id));
    }
}

/// Drops the oldest finished jobs beyond what is kept of each workspace, and returns
/// their ids.
fn prune(jobs: &mut Vec<Job>) -> BTreeSet<String> {
    let mut kept: BTreeMap<String, usize> = BTreeMap::new();
    let mut dropped = BTreeSet::new();
    let mut finished: Vec<&Job> = jobs.iter().filter(|job| job.state.is_final()).collect();
    finished.sort_by_key(|job| std::cmp::Reverse(job.ended_at));
    for job in finished {
        let count = kept.entry(job.workspace_id.clone()).or_default();
        *count += 1;
        if *count > HISTORY_KEPT {
            dropped.insert(job.id.clone());
        }
    }
    jobs.retain(|job| !dropped.contains(&job.id));
    dropped
}

fn write(dir: &std::path::Path, jobs: &[Job]) -> anyhow::Result<()> {
    let json = serde_json::to_vec_pretty(jobs)?;
    fs::create_dir_all(dir)?;
    write_atomically(&dir.join(JOBS_FILE), &json)?;
    Ok(())
}
