//! The support repositories of a job: their services run from the user's main worktree on
//! the latest `uat`, are built and started only when needed, and are left running.

use std::path::Path;

use hub_core::Service;
use hub_discovery::repository_root;
use hub_git::{GitStatus, resolve_path};
use hub_supervisor::Action;

use super::runner::{
    Asked, Built, build_one, is_ending, save, settle_unless_ending, spoken, start_shared, stop,
};
use super::store::{Job, JobSupport, SupportOutcome, SupportResult};
use crate::App;
use crate::services::{self, with_env};

const BRANCH: &str = "uat";
const UPSTREAM: &str = "origin/uat";

/// Checks every support repository, pulls them all, then has their services run the commit
/// pulled. One whose build fails is left as it is, with a warning on the job. Returns early,
/// with success, once an end is asked for.
///
/// `cut_short` is left with the services that ran before and may by now be without a
/// process, for the end of the job to start again.
pub(super) async fn prepare(
    app: &App,
    job: &Job,
    asked: &Asked,
    cut_short: &mut Vec<String>,
) -> Result<(), String> {
    // All of them first, so that none is pulled, stopped or built for a job that cannot go
    // on. Git is not interrupted: an end is looked for between its calls.
    for (index, support) in job.support.iter().enumerate() {
        if is_ending(asked) {
            return Ok(());
        }
        if let Err(why) = check(app, &support.repo).await {
            return Err(refuse(app, job, index, why));
        }
    }
    let mut heads = Vec::new();
    for (index, support) in job.support.iter().enumerate() {
        if is_ending(asked) {
            return Ok(());
        }
        let (head, pulled) = match pull(app, &support.repo).await {
            Ok(pulled) => pulled,
            Err(why) => return Err(refuse(app, job, index, why)),
        };
        if pulled {
            save(app, &job.id, |job| job.support[index].pulled = true)?;
        }
        heads.push(head);
    }
    for (index, (support, head)) in job.support.iter().zip(&heads).enumerate() {
        for service_id in &support.services {
            if settle_unless_ending(app, service_id, asked).await {
                return Ok(());
            }
            let service = from_checkout(app, support, service_id).await?;
            let name = service.name.clone();
            let running = app.supervisor.runtime(service_id).pid.is_some();
            let mut warning = None;
            let outcome = if running && app.jobs.built_from(service_id).as_ref() == Some(head) {
                SupportOutcome::Reused
            } else {
                if running {
                    cut_short.push(service_id.clone());
                }
                let started = build_and_start(app, job, index, service, head, asked).await?;
                let outcome = match started {
                    Started::Ended => return Ok(()),
                    Started::BuildFailed { too_long } => {
                        if too_long {
                            tell_stopped_build(app, job, service_id, &name);
                        }
                        let Some(now) = after_skip(app, service_id, running, asked).await else {
                            return Ok(());
                        };
                        let what = if too_long {
                            format!("build took longer than {}", spoken(app.build_timeout))
                        } else {
                            "build failed".to_owned()
                        };
                        warning = Some(format!("{name}: {what}, {now}"));
                        SupportOutcome::BuildFailed
                    }
                    Started::Yes if running => SupportOutcome::Restarted,
                    Started::Yes => SupportOutcome::Started,
                };
                // Started, or no longer the job's: not for its end to start again.
                cut_short.retain(|id| id != service_id);
                outcome
            };
            save(app, &job.id, |job| {
                job.support[index].results.push(SupportResult {
                    service_id: service_id.clone(),
                    outcome,
                });
                job.warnings.extend(warning);
            })?;
        }
    }
    Ok(())
}

/// A skipped build that was stopped for time counts as interrupted, which the watcher of
/// the notifications passes over, and no failed job tells of it either.
fn tell_stopped_build(app: &App, job: &Job, service_id: &str, name: &str) {
    let last = app.supervisor.runtime(service_id).last_build;
    // One that failed by itself just then has been told of already.
    if last.is_some_and(|build| build.interrupted) {
        app.notifications
            .build_failed(&job.workspace_id, service_id, name);
    }
}

/// How a service whose build is skipped is left, for its warning. One that ran before and
/// lost its process meanwhile is started again here rather than at the end of the job, so
/// that a later Stop of the user is not undone. None once an end is asked for.
async fn after_skip(app: &App, service_id: &str, ran: bool, asked: &Asked) -> Option<String> {
    if settle_unless_ending(app, service_id, asked).await {
        return None;
    }
    let running = app.supervisor.runtime(service_id).pid.is_some();
    let left = match (running, ran) {
        (true, _) => "running the previous build".to_owned(),
        (false, false) => "not running".to_owned(),
        (false, true) => match start_shared(app, service_id).await {
            Ok(()) => "started again with the previous build".to_owned(),
            Err(error) => format!("not running (cannot start it again: {})", error.message()),
        },
    };
    // A Stop of the user during the start leaves it stopped, and then none of these holds.
    (!is_ending(asked)).then_some(left)
}

/// Records why the repository cannot be used, and returns it as the reason of the job.
fn refuse(app: &App, job: &Job, index: usize, why: String) -> String {
    let repo = &job.support[index].repo;
    let name = repo.file_name().unwrap_or(repo.as_os_str());
    let why = format!("{}: {why}", name.to_string_lossy());
    let saved = save(app, &job.id, |job| {
        job.support[index].refused = Some(why.clone());
    });
    if let Err(error) = saved {
        tracing::warn!("{error}");
    }
    why
}

async fn check(app: &App, repo: &Path) -> Result<(), String> {
    // For how far ahead of the remote it is by now.
    let status = app
        .git
        .fetch(repo)
        .await
        .map_err(|error| format!("git fetch failed: {error}"))?;
    require_usable(&status)
}

fn require_usable(status: &GitStatus) -> Result<(), String> {
    unusable(status).map_or(Ok(()), Err)
}

/// Why a checkout with this status is not the latest `uat` after a pull.
fn unusable(status: &GitStatus) -> Option<String> {
    let again = "and run the job again";
    if status.detached {
        return Some(format!(
            "HEAD is detached, not on {BRANCH} (switch it to {BRANCH} {again})"
        ));
    }
    if status.branch != BRANCH {
        return Some(format!(
            "on {}, not {BRANCH} (switch it to {BRANCH} {again})",
            status.branch
        ));
    }
    if status.upstream.as_deref() != Some(UPSTREAM) {
        return Some(format!(
            "{BRANCH} does not follow {UPSTREAM} (set that as its upstream {again})"
        ));
    }
    if status.changes > 0 {
        return Some(format!(
            "it has changed or untracked files (commit, stash or remove them {again})"
        ));
    }
    if status.ahead > 0 {
        return Some(format!(
            "{BRANCH} has commits that {UPSTREAM} has not (push or move them {again})"
        ));
    }
    None
}

/// The commit after the pull, and whether the pull moved to it.
async fn pull(app: &App, repo: &Path) -> Result<(String, bool), String> {
    let failed = |error: hub_git::Error| format!("git pull failed: {error}");
    let before = app.git.head(repo).await.map_err(failed)?;
    // The user may have changed it since the check, while the others were fetched. A pull
    // acts on whatever is checked out, so look right before it, and at what it left.
    require_usable(&app.git.status(repo).await.map_err(failed)?)?;
    require_usable(&app.git.pull(repo).await.map_err(failed)?)?;
    let after = app.git.head(repo).await.map_err(failed)?;
    let pulled = before != after;
    Ok((after, pulled))
}

/// That the checkout is still `uat` at `head`: it is the user's to change during a build,
/// which then may have been made from other code.
async fn unchanged(app: &App, repo: &Path, head: &str) -> Result<(), String> {
    let failed = |error: hub_git::Error| format!("cannot check it after the build: {error}");
    let status = app.git.status(repo).await.map_err(failed)?;
    let now = app.git.head(repo).await.map_err(failed)?;
    let what = if status.detached {
        "HEAD is now detached".to_owned()
    } else if status.branch != BRANCH {
        format!("now on {}", status.branch)
    } else if status.upstream.as_deref() != Some(UPSTREAM) {
        format!("{BRANCH} no longer follows {UPSTREAM}")
    } else if status.changes > 0 {
        "it now has changed or untracked files".to_owned()
    } else if now != head {
        format!("{BRANCH} is now at another commit")
    } else {
        return Ok(());
    };
    Err(format!(
        "changed during the build ({what}); run the job again"
    ))
}

/// The service as it runs from the main worktree.
async fn from_checkout(
    app: &App,
    support: &JobSupport,
    service_id: &str,
) -> Result<Service, String> {
    let service = with_env(
        app,
        service_id,
        true,
        |workspace, service| {
            app.require_not_removing(&workspace.id)?;
            app.require_worktree_kept(&service.cwd)
        },
        |_, service| Ok(service),
    )
    .await
    .map_err(|error| error.message().to_owned())?;
    // It may have been moved while the job waited.
    let inside = repository_root(&service.cwd, &app.home)
        .is_some_and(|root| resolve_path(&root) == resolve_path(&support.repo));
    if !inside {
        return Err(format!(
            "\"{}\" is no longer in its support repository",
            service.name
        ));
    }
    Ok(service)
}

enum Started {
    Yes,
    /// Or it took too long, and was stopped. What ran before is left alone.
    BuildFailed {
        too_long: bool,
    },
    /// An end was asked for first.
    Ended,
}

/// Builds the service, if it has a build command, then starts or restarts it, unless its
/// checkout changed meanwhile.
async fn build_and_start(
    app: &App,
    job: &Job,
    index: usize,
    service: Service,
    head: &str,
    asked: &Asked,
) -> Result<Started, String> {
    let record = |commit| {
        app.jobs
            .set_built_from(&service.id, commit)
            .map_err(|error| format!("cannot save what was built: {error:#}"))
    };
    // Until it is started, what it was last built from is not known.
    record(None)?;
    match build_one(app, job, &service, asked).await? {
        Built::Ok => {}
        Built::Failed => return Ok(Started::BuildFailed { too_long: false }),
        Built::TooLong => return Ok(Started::BuildFailed { too_long: true }),
        Built::Ended => return Ok(Started::Ended),
    }
    if is_ending(asked) {
        return Ok(Started::Ended);
    }
    // Before the restart, so that what runs is left alone if the build cannot be trusted.
    if let Err(why) = unchanged(app, &job.support[index].repo, head).await {
        return Err(refuse(app, job, index, why));
    }
    stop(app, &service.id).await?;
    {
        // Held, so that a Stop of the user cannot come between the check and the start.
        let registry = app.registry();
        if is_ending(asked) {
            return Ok(Started::Ended);
        }
        services::start(app, &registry, service.clone(), Action::Run)
            .map_err(|error| error.message().to_owned())?;
    }
    record(Some(head))?;
    Ok(Started::Yes)
}
