//! Process groups: spawning a command, finding its process tree and ending it.

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::os::unix::process::ExitStatusExt;
use std::process::{ExitStatus, Stdio};
use std::time::Duration;

use hub_core::{ExitReason, Service};
use nix::sys::signal::{Signal, kill, killpg};
use nix::unistd::{Pid as UnixPid, getpgid};
use serde::{Deserialize, Serialize};
use sysinfo::{Pid, ProcessRefreshKind, ProcessStatus, ProcessesToUpdate, System};
use tokio::process::{Child, Command};
use tokio::time::{Instant, sleep};

use crate::{Error, Result};

const SHELL: &str = "/bin/zsh";
const STOP_POLL: Duration = Duration::from_millis(50);

/// A process as it can be found again later: a pid alone may be reused by the system.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ProcId {
    pub pid: u32,
    /// Seconds since the Unix epoch.
    pub start_time: u64,
}

/// Runs `command` with a login shell as the leader of a new process group. Output goes
/// straight to `log`, so the process keeps logging without the supervisor.
pub(crate) fn spawn(service: &Service, command: &str, log: File) -> Result<Child> {
    let failed = |source| Error::Spawn {
        cwd: service.cwd.clone(),
        source,
    };
    let errors = log.try_clone().map_err(failed)?;
    Command::new(SHELL)
        .arg("-lc")
        .arg(command)
        .current_dir(&service.cwd)
        .envs(&service.env)
        .stdin(Stdio::null())
        .stdout(log)
        .stderr(errors)
        .process_group(0)
        .spawn()
        .map_err(failed)
}

pub(crate) fn exit_reason(status: ExitStatus) -> ExitReason {
    match status.signal() {
        Some(number) => ExitReason::Signal(
            Signal::try_from(number)
                .map_or_else(|_| format!("signal {number}"), |s| s.as_str().to_owned()),
        ),
        // Without a signal the process has an exit code.
        None => ExitReason::Code(status.code().unwrap_or(-1)),
    }
}

pub(crate) fn refresh(system: &mut System, kind: ProcessRefreshKind) {
    system.refresh_processes_specifics(ProcessesToUpdate::All, true, kind);
}

pub(crate) fn empty_table() -> Result<System> {
    System::new().map_err(|error| Error::ProcessTable(error.to_string()))
}

pub(crate) fn process_table() -> Result<System> {
    let mut system = empty_table()?;
    refresh(&mut system, ProcessRefreshKind::nothing());
    Ok(system)
}

/// Looks up one live process.
pub(crate) fn identify(pid: u32) -> Option<ProcId> {
    let mut system = empty_table().ok()?;
    system.refresh_processes_specifics(
        ProcessesToUpdate::Some(&[Pid::from_u32(pid)]),
        true,
        ProcessRefreshKind::nothing(),
    );
    start_time(&system, pid).map(|start_time| ProcId { pid, start_time })
}

pub(crate) fn is_alive(system: &System, id: ProcId) -> bool {
    start_time(system, id.pid) == Some(id.start_time)
}

fn start_time(system: &System, pid: u32) -> Option<u64> {
    system
        .process(Pid::from_u32(pid))
        .filter(|process| !matches!(process.status(), ProcessStatus::Zombie))
        .map(|process| process.start_time())
}

fn group_of(pid: u32) -> Option<u32> {
    let pid = i32::try_from(pid).ok()?;
    let group = getpgid(Some(UnixPid::from_raw(pid))).ok()?;
    u32::try_from(group.as_raw()).ok()
}

/// The live processes that belong to the service started as `root`: its process group,
/// the processes in `known`, and every descendant of those, also one that left the group.
pub(crate) fn members(system: &System, root: ProcId, known: &[ProcId]) -> Vec<ProcId> {
    let mut found: HashMap<u32, u64> = known
        .iter()
        .filter(|id| is_alive(system, **id))
        .map(|id| (id.pid, id.start_time))
        .collect();
    // If another process now has the root pid, the group with that number is not ours.
    let group_is_ours = root.pid > 1
        && start_time(system, root.pid).is_none_or(|started| started == root.start_time);
    if group_is_ours {
        for pid in system.processes().keys().map(|pid| pid.as_u32()) {
            if (pid == root.pid || group_of(pid) == Some(root.pid))
                && let Some(started) = start_time(system, pid)
            {
                found.insert(pid, started);
            }
        }
    }

    loop {
        let children: Vec<(u32, u64)> = system
            .processes()
            .iter()
            .filter(|(pid, process)| {
                !found.contains_key(&pid.as_u32())
                    && process
                        .parent()
                        .is_some_and(|parent| found.contains_key(&parent.as_u32()))
            })
            .filter_map(|(pid, _)| {
                start_time(system, pid.as_u32()).map(|started| (pid.as_u32(), started))
            })
            .collect();
        if children.is_empty() {
            break;
        }
        found.extend(children);
    }

    found.remove(&std::process::id());
    found
        .into_iter()
        .map(|(pid, start_time)| ProcId { pid, start_time })
        .collect()
}

fn signal_all(root: ProcId, targets: &[ProcId], signal: Signal) {
    let (grouped, escaped): (Vec<&ProcId>, Vec<&ProcId>) = targets
        .iter()
        .partition(|id| group_of(id.pid) == Some(root.pid));
    // A target that is already gone makes these fail, which is what we want anyway.
    if !grouped.is_empty()
        && let Ok(group) = i32::try_from(root.pid)
    {
        let _ = killpg(UnixPid::from_raw(group), signal);
    }
    for id in escaped {
        if let Ok(pid) = i32::try_from(id.pid) {
            let _ = kill(UnixPid::from_raw(pid), signal);
        }
    }
}

/// Sends SIGTERM to the whole tree of `root` and SIGKILL to what is left after
/// `term_timeout`. Returns how many processes there were to end.
pub(crate) async fn terminate(
    root: ProcId,
    term_timeout: Duration,
    kill_timeout: Duration,
) -> Result<usize> {
    let mut system = process_table()?;
    // Collected before the first signal: a child is hard to find once its parent is gone.
    let mut targets = members(&system, root, &[]);
    signal_all(root, &targets, Signal::SIGTERM);

    let mut ended: HashSet<u32> = targets.iter().map(|id| id.pid).collect();
    let mut deadline = Instant::now() + term_timeout;
    let mut killing = false;
    while !targets.is_empty() {
        if Instant::now() >= deadline {
            if killing {
                return Err(Error::StillRunning {
                    pids: targets.iter().map(|id| id.pid).collect(),
                });
            }
            killing = true;
            deadline = Instant::now() + kill_timeout;
        }
        if killing {
            signal_all(root, &targets, Signal::SIGKILL);
        }
        sleep(STOP_POLL).await;
        refresh(&mut system, ProcessRefreshKind::nothing());
        targets = members(&system, root, &targets);
        ended.extend(targets.iter().map(|id| id.pid));
    }
    Ok(ended.len())
}
