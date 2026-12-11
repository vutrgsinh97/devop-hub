//! Runs the jobs: copies the ticket's code, swaps the shared copies of its services for
//! ones in the run folder, and swaps them back at the end.

use std::path::Path;
use std::time::Duration;

use hub_core::{BuildResult, ExitReason, Service, ServiceStatus};
use hub_git::resolve_path;
use hub_supervisor::Action;
use hub_tasks::now_ms;
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::watch;
use tokio::time::{Instant, sleep, sleep_until};

use super::store::{End, Job, JobBuild, JobKind, JobState, RESTARTED};
use super::{folder, support};
use crate::App;
use crate::error::ApiError;
use crate::services::{self, with_env};
use crate::state::{ActionFailure, find_service};

/// How often a service is looked at while it is in between two states.
const SETTLE_POLL: Duration = Duration::from_millis(50);

/// Where a running job learns of the end asked for.
pub(super) type Asked = watch::Receiver<Option<End>>;

/// Starts every queued job whose turn it is.
pub(crate) fn pump(app: &App) {
    if app.is_stopping() {
        return;
    }
    let claimed = {
        // Held, so that no removal can begin between the check and the claim.
        let registry = app.registry();
        app.jobs.claim(|job| {
            registry.get(&job.workspace_id).is_some()
                && app.require_not_removing(&job.workspace_id).is_ok()
        })
    };
    let claimed = match claimed {
        Ok(claimed) => claimed,
        Err(error) => {
            tracing::warn!("cannot start the next job: {error:#}");
            return;
        }
    };
    for (job, asked) in claimed {
        let app = app.clone();
        let stopping = app.stopping();
        tokio::spawn(async move {
            tokio::select! {
                // The job stays as saved, and the next daemon finds it interrupted.
                () = stopping => {}
                () = execute(&app, job, asked) => pump(&app),
            }
        });
    }
}

/// Stops what the jobs interrupted by the last shutdown left running from their run
/// folders, then goes on with the queue. The shared copies are not started again.
pub(crate) fn recover(app: &App, interrupted: Vec<Job>) {
    for job in &interrupted {
        app.notifications
            .job_failed(&job.workspace_id, &job.id, job.ticket, RESTARTED);
    }
    let app = app.clone();
    let stopping = app.stopping();
    tokio::spawn(async move {
        let stopped = async {
            for service_id in interrupted.iter().flat_map(|job| &job.started) {
                if let Err(why) = stop(&app, service_id).await {
                    tracing::warn!("cannot stop what a job left running: {why}");
                }
            }
        };
        tokio::select! {
            () = stopping => {}
            () = stopped => {
                app.jobs.recovered();
                pump(&app);
            }
        }
    });
}

async fn execute(app: &App, job: Job, mut asked: Asked) {
    let mut cut_short = Vec::new();
    match prepare(app, &job, &asked, &mut cut_short).await {
        Ok(()) if job.kind == JobKind::Run => serve(app, &job, &mut asked).await,
        Ok(()) => {
            app.jobs.end(&job.id, End::Done);
        }
        Err(why) => {
            app.jobs.end(&job.id, End::Failed(why));
        }
    }
    restore(app, &job.id, &cut_short).await;
    // Before the job is over, so that whoever sees it failed finds the notification too.
    if let Some(End::Failed(why)) = &*asked.borrow() {
        app.notifications
            .job_failed(&job.workspace_id, &job.id, job.ticket, why);
    }
    app.jobs.finish(&job.id);
}

pub(super) fn is_ending(asked: &Asked) -> bool {
    asked.borrow().is_some()
}

/// One service of the job, ready to be started from the run folder.
async fn in_run_folder(app: &App, job: &Job, service_id: &str) -> Result<Service, String> {
    let service = with_env(
        app,
        service_id,
        true,
        |workspace, _| app.require_not_removing(&workspace.id),
        |_, service| Ok(service),
    )
    .await
    .map_err(|error| error.message().to_owned())?;
    let cwd = resolve_path(&service.cwd);
    // The innermost repository, should one lie in another.
    let (main, relative) = job
        .repos
        .iter()
        .filter_map(|repo| {
            let relative = cwd.strip_prefix(resolve_path(&repo.repo)).ok()?;
            Some((&repo.repo, relative))
        })
        .min_by_key(|(_, relative)| relative.components().count())
        .ok_or_else(|| {
            format!(
                "\"{}\" is no longer in a repository of the job",
                service.name
            )
        })?;
    let folder = folder::of(main).ok_or_else(|| "no run folder".to_owned())?;
    Ok(Service {
        cwd: folder.join(relative),
        ..service
    })
}

/// Everything up to the services being started. Returns early, with success, once an end
/// is asked for.
async fn prepare(
    app: &App,
    job: &Job,
    asked: &Asked,
    cut_short: &mut Vec<String>,
) -> Result<(), String> {
    // Before anything is copied, so that a support repository that cannot be used costs
    // little.
    support::prepare(app, job, asked, cut_short).await?;
    if is_ending(asked) {
        return Ok(());
    }
    for repo in &job.repos {
        let mut ending = asked.clone();
        tokio::select! {
            // Giving up the copy ends rsync.
            _ = ending.wait_for(Option::is_some) => return Ok(()),
            filled = folder::fill(app, &job.id, &repo.repo, &repo.worktree) => filled?,
        }
    }

    // All of them, before any shared copy is stopped for nothing.
    let mut services = Vec::new();
    for service_id in &job.services {
        let service = in_run_folder(app, job, service_id).await?;
        if !service.cwd.is_dir() {
            return Err(format!(
                "\"{}\" has no folder in the ticket's code: {}",
                service.name,
                service.cwd.display()
            ));
        }
        services.push(service);
    }

    // A job that only builds leaves the shared copies running: it needs no port.
    if job.kind == JobKind::Build {
        return build(app, job, &services, asked).await;
    }
    for service in &services {
        if settle_unless_ending(app, &service.id, asked).await {
            return Ok(());
        }
        if app.supervisor.runtime(&service.id).pid.is_none() {
            continue;
        }
        save(app, &job.id, |job| {
            job.stopped_shared.push(service.id.clone())
        })?;
        stop(app, &service.id).await?;
    }

    build(app, job, &services, asked).await?;
    for service in services {
        start_in_run_folder(app, job, service, asked)?;
    }
    Ok(())
}

/// Builds one after the other. A job that goes on to run stops at the first failure; one
/// that only builds builds them all.
pub(super) async fn build(
    app: &App,
    job: &Job,
    services: &[Service],
    asked: &Asked,
) -> Result<(), String> {
    let mut failed = Vec::new();
    for service in services {
        match build_one(app, job, service, asked).await? {
            Built::Ok => {}
            Built::Ended => return Ok(()),
            Built::TooLong => {
                return Err(format!(
                    "the build of \"{}\" took longer than {} and was stopped",
                    service.name,
                    spoken(app.build_timeout)
                ));
            }
            Built::Failed => {
                failed.push(format!("\"{}\"", service.name));
                if job.kind == JobKind::Run {
                    break;
                }
            }
        }
    }
    if failed.is_empty() {
        return Ok(());
    }
    Err(format!("build failed: {}", failed.join(", ")))
}

/// How the build of one service of a job went.
pub(super) enum Built {
    /// Also of a service without a build command.
    Ok,
    Failed,
    TooLong,
    /// An end was asked for, whatever became of the build.
    Ended,
}

/// Builds the service, if it has a build command, and records the result with the job.
pub(super) async fn build_one(
    app: &App,
    job: &Job,
    service: &Service,
    asked: &Asked,
) -> Result<Built, String> {
    if service.build.is_none() {
        return Ok(Built::Ok);
    }
    if settle_unless_ending(app, &service.id, asked).await {
        return Ok(Built::Ended);
    }
    app.jobs.set_building(&service.id, true);
    let built = limited_build(app, service, asked).await;
    app.jobs.set_building(&service.id, false);
    let (result, too_long) = built?;
    let ok = result.ok;
    save(app, &job.id, |job| {
        job.builds.push(JobBuild {
            service_id: service.id.clone(),
            name: service.name.clone(),
            result,
        });
    })?;
    Ok(if is_ending(asked) {
        Built::Ended
    } else if ok {
        Built::Ok
    } else if too_long {
        Built::TooLong
    } else {
        Built::Failed
    })
}

/// Builds, and stops the build when an end is asked for or when it takes too long, which
/// the second value tells.
async fn limited_build(
    app: &App,
    service: &Service,
    asked: &Asked,
) -> Result<(BuildResult, bool), String> {
    let mut ending = asked.clone();
    let build = app.supervisor.build(service);
    tokio::pin!(build);
    let too_long = tokio::select! {
        // The build first, so that there is one to stop once anything else is seen.
        biased;
        result = &mut build => {
            return result
                .map(|result| (result, false))
                .map_err(|error| error.to_string());
        }
        _ = ending.wait_for(Option::is_some) => false,
        () = sleep(app.build_timeout) => true,
    };
    app.supervisor
        .stop_build(&service.id)
        .await
        .map_err(|error| error.to_string())?;
    let result = build.await.map_err(|error| error.to_string())?;
    Ok((result, too_long))
}

pub(super) fn spoken(limit: Duration) -> String {
    match limit.as_secs() {
        seconds if seconds < 60 => format!("{seconds} s"),
        seconds => format!("{} min", seconds / 60),
    }
}

fn start_in_run_folder(
    app: &App,
    job: &Job,
    service: Service,
    asked: &Asked,
) -> Result<(), String> {
    // Held, so that a Stop of the user cannot come between the check and the start.
    let registry = app.registry();
    if is_ending(asked) {
        return Ok(());
    }
    // Recorded first: after a crash, what runs is then known as the job's.
    save(app, &job.id, |job| job.started.push(service.id.clone()))?;
    services::start(app, &registry, service, Action::Run)
        .map_err(|error| error.message().to_owned())
}

/// Waits, with the job `ready` once every service it holds runs, until it is asked to end,
/// times out, or one of those ends.
async fn serve(app: &App, job: &Job, asked: &mut Asked) {
    // As saved by now: what it holds is known only once it is prepared.
    let Some(job) = &app.jobs.get(&job.id) else {
        return;
    };
    // Before the services are looked at, so that no change falls in between.
    let mut events = app.supervisor.subscribe();
    let mut deadline = None;
    while !is_ending(asked) {
        if let Some(why) = ended_service(app, job) {
            app.jobs.end(&job.id, End::Failed(why));
            return;
        }
        let running = job
            .held()
            .all(|id| app.supervisor.runtime(id).status == ServiceStatus::Running);
        if deadline.is_none() && running {
            let timeout = app.job_timeout;
            let ready = app.jobs.update(&job.id, |job| {
                // Not if an end was asked for a moment ago.
                if job.state != JobState::Preparing {
                    return false;
                }
                let now = now_ms();
                job.state = JobState::Ready;
                job.ready_at = Some(now);
                job.expires_at = Some(now.saturating_add(timeout.as_millis() as u64));
                true
            });
            if let Err(error) = ready {
                app.jobs
                    .end(&job.id, End::Failed(format!("cannot save: {error:#}")));
                return;
            }
            deadline = Some(Instant::now() + timeout);
        }
        let expired = async {
            match deadline {
                Some(deadline) => sleep_until(deadline).await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            _ = asked.wait_for(Option::is_some) => return,
            () = expired => {
                app.jobs.end(&job.id, End::TimedOut);
                return;
            }
            event = events.recv() => if matches!(event, Err(RecvError::Closed)) {
                return;
            },
        }
    }
}

/// What became of the first service of the job that has no process any more.
fn ended_service(app: &App, job: &Job) -> Option<String> {
    job.held().find_map(|id| {
        let how = match app.supervisor.runtime(id).status {
            ServiceStatus::Exited { reason } => match reason {
                ExitReason::Code(code) => format!("exited with code {code}"),
                ExitReason::Signal(signal) => format!("was ended by {signal}"),
            },
            ServiceStatus::Stopped => "stopped".to_owned(),
            _ => return None,
        };
        let name = find_service(&app.registry(), id).map_or_else(|_| id.clone(), |s| s.name);
        Some(format!("\"{name}\" {how}"))
    })
}

/// Stops what the job started and starts again the shared copies it stopped, as well as
/// the support services of `cut_short` that are left without a process, except what the
/// user stopped.
async fn restore(app: &App, job_id: &str, cut_short: &[String]) {
    let Some(job) = app.jobs.get(job_id) else {
        return;
    };
    let mut errors = Vec::new();
    // What the user stopped while the job was building it.
    for service_id in app.jobs.take_stops(job.asked_services()) {
        errors.extend(stop(app, &service_id).await.err());
    }
    for service_id in &job.started {
        match stop(app, service_id).await {
            // No longer the job's, so a restart of the daemon must not stop it.
            Ok(()) => {
                let forgotten = save(app, job_id, |job| {
                    job.started.retain(|started| started != service_id);
                });
                errors.extend(forgotten.err());
            }
            Err(why) => errors.push(why),
        }
    }
    for service_id in job.stopped_shared.iter().chain(cut_short) {
        settle(app, service_id).await;
        if app.supervisor.runtime(service_id).pid.is_some() || app.jobs.is_kept_stopped(service_id)
        {
            continue;
        }
        if let Err(error) = start_shared(app, service_id).await {
            let message = error.message().to_owned();
            // Sending fails only when nobody listens.
            let _ = app.failures.send(ActionFailure {
                service_id: service_id.clone(),
                action: "run",
                message: message.clone(),
            });
            errors.push(message);
        }
    }
    if errors.is_empty() {
        return;
    }
    tracing::warn!("job {job_id} left behind: {}", errors.join("; "));
    if let Err(why) = save(app, job_id, |job| job.restore_errors = errors) {
        tracing::warn!("{why}");
    }
}

pub(super) async fn start_shared(app: &App, service_id: &str) -> Result<(), ApiError> {
    with_env(
        app,
        service_id,
        true,
        |workspace, service| {
            app.require_not_removing(&workspace.id)?;
            app.require_worktree_kept(&service.cwd)
        },
        |registry, service| {
            // Looked at with the registry held, as a Stop of the user holds it.
            if app.jobs.is_kept_stopped(&service.id) {
                return Ok(());
            }
            services::start(app, registry, service, Action::Run)
        },
    )
    .await
}

/// Waits while the service is on its way from one state to another.
async fn settle(app: &App, service_id: &str) {
    while matches!(
        app.supervisor.runtime(service_id).status,
        ServiceStatus::Starting | ServiceStatus::Stopping | ServiceStatus::Building
    ) {
        sleep(SETTLE_POLL).await;
    }
}

/// Like [`settle`], but gives up once an end is asked for, and then returns true: what
/// someone else has under way, such as a build by hand, is not waited out.
pub(super) async fn settle_unless_ending(app: &App, service_id: &str, asked: &Asked) -> bool {
    let mut ending = asked.clone();
    tokio::select! {
        _ = ending.wait_for(Option::is_some) => {}
        () = settle(app, service_id) => {}
    }
    is_ending(asked)
}

/// Leaves the service without a process.
pub(super) async fn stop(app: &App, service_id: &str) -> Result<(), String> {
    settle(app, service_id).await;
    if app.supervisor.runtime(service_id).pid.is_none() {
        return Ok(());
    }
    let stopped = app.supervisor.stop(service_id).await;
    // Someone else may have been stopping it already.
    settle(app, service_id).await;
    if app.supervisor.runtime(service_id).pid.is_none() {
        return Ok(());
    }
    Err(match stopped {
        Ok(()) => format!("{service_id} still runs"),
        Err(error) => error.to_string(),
    })
}

pub(super) fn save(
    app: &App,
    job_id: &str,
    change: impl FnOnce(&mut super::store::Job),
) -> Result<(), String> {
    app.jobs
        .update(job_id, |job| {
            change(job);
            true
        })
        .map(drop)
        .map_err(|error| format!("cannot save the job: {error:#}"))
}

/// Cancels what still waits of a workspace that has been removed.
pub(crate) fn cancel_waiting(app: &App, workspace_id: &str) {
    let waiting = app.jobs.all().into_iter().filter(|job| {
        job.workspace_id == workspace_id
            && matches!(job.state, JobState::AwaitingApproval | JobState::Queued)
    });
    for job in waiting {
        let cancelled = save(app, &job.id, |job| {
            job.state = JobState::Cancelled;
            job.reason = Some("the workspace was removed".to_owned());
            job.ended_at = Some(now_ms());
        });
        match cancelled {
            Ok(()) => app.notifications.job_decided(&job.id),
            Err(why) => tracing::warn!("{why}"),
        }
    }
}

/// Whether the folder of `worktree`, from `resolve_path`, is the code of a job that is
/// not over; says which if so.
pub(crate) fn worktree_user(app: &App, worktree: &Path) -> Option<String> {
    let job = app.jobs.all().into_iter().find(|job| {
        !job.state.is_final()
            && job
                .repos
                .iter()
                .any(|repo| resolve_path(&repo.worktree) == worktree)
    })?;
    Some(format!(
        "the worktree is used by job {} (ticket #{}); cancel it or wait for it to end",
        job.id, job.ticket
    ))
}
