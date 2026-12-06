//! CPU, RAM and listening ports of the service process trees.

use std::collections::{BTreeSet, HashMap};
use std::time::Duration;

use sysinfo::{Pid, ProcessRefreshKind, System};
use tokio::process::Command;
use tokio::time::timeout;

use crate::process::{self, ProcId};

const LSOF: &str = "/usr/sbin/lsof";
const LSOF_TIMEOUT: Duration = Duration::from_secs(5);
const MIB: u64 = 1024 * 1024;

/// Listening TCP ports by pid.
type Ports = HashMap<u32, BTreeSet<u16>>;

#[derive(Debug, Default)]
pub(crate) struct Usage {
    pub cpu_percent: f32,
    pub ram_mb: u64,
    pub ports: Vec<u16>,
}

/// Measures the tree of every root. `system` must be the same between calls: CPU use is
/// the difference to the previous call, so the first one reports zero.
pub(crate) async fn sample(system: &mut System, roots: &[ProcId]) -> Vec<Usage> {
    process::refresh(
        system,
        ProcessRefreshKind::nothing().with_cpu().with_memory(),
    );
    let listening = listening_ports().await;
    roots
        .iter()
        .map(|root| usage_of(system, &listening, &process::members(system, *root, &[])))
        .collect()
}

fn usage_of(system: &System, listening: &Ports, tree: &[ProcId]) -> Usage {
    let mut cpu_percent = 0.0;
    let mut bytes = 0;
    let mut ports = BTreeSet::new();
    for id in tree {
        if let Some(found) = system.process(Pid::from_u32(id.pid)) {
            cpu_percent += found.cpu_usage();
            bytes += found.memory();
        }
        if let Some(open) = listening.get(&id.pid) {
            ports.extend(open);
        }
    }
    Usage {
        cpu_percent,
        ram_mb: bytes / MIB,
        ports: ports.into_iter().collect(),
    }
}

async fn listening_ports() -> Ports {
    let mut command = Command::new(LSOF);
    command
        .args(["-nP", "-iTCP", "-sTCP:LISTEN", "-Fpn"])
        .kill_on_drop(true);
    match timeout(LSOF_TIMEOUT, command.output()).await {
        // lsof also exits with an error when it merely finds nothing, so only the output counts.
        Ok(Ok(output)) => parse_lsof(&String::from_utf8_lossy(&output.stdout)),
        Ok(Err(error)) => {
            tracing::warn!("cannot run lsof: {error}");
            Ports::new()
        }
        Err(_) => {
            tracing::warn!("lsof did not answer in time");
            Ports::new()
        }
    }
}

/// Reads `lsof -Fpn` output: a `p<pid>` line, then one `n<address>:<port>` line per socket.
fn parse_lsof(output: &str) -> Ports {
    let mut ports = Ports::new();
    let mut pid = None;
    for line in output.lines() {
        if let Some(number) = line.strip_prefix('p') {
            pid = number.parse().ok();
        } else if let Some(address) = line.strip_prefix('n')
            && let Some(pid) = pid
            && let Some((_, port)) = address.rsplit_once(':')
            && let Ok(port) = port.parse()
        {
            ports.entry(pid).or_default().insert(port);
        }
    }
    ports
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lsof_output_is_grouped_by_pid() {
        let ports = parse_lsof(
            "p12\nf5\nn*:3000\nf6\nn[::1]:3000\nf7\nn127.0.0.1:9229\np40\nf3\nn[::]:8080\n",
        );

        assert_eq!(ports.len(), 2);
        assert_eq!(Vec::from_iter(&ports[&12]), [&3000, &9229]);
        assert_eq!(Vec::from_iter(&ports[&40]), [&8080]);
    }
}
