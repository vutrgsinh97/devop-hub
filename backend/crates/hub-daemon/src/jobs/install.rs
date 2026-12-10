//! `pnpm install` in a run folder whose code pins its packages with a pnpm lockfile, in
//! place of a link to the main worktree's `node_modules`: some build tools refuse what
//! leads out of the folder. Only what pnpm already has is used; nothing is downloaded.

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::Stdio;

use nix::sys::signal::{Signal, killpg};
use nix::unistd::Pid;
use tokio::process::Command;
use tokio::time::timeout;

use super::spoken;
use crate::App;

const LOCKFILE: &str = "pnpm-lock.yaml";
/// With the login shell, as services are run, so that the same pnpm and Node are found.
/// Set after the shell's profile, so that Corepack downloads neither of them. `$0` is pnpm.
const SCRIPT: &str = "exec 2>&1; export COREPACK_ENABLE_NETWORK=0; \
                      exec \"$0\" install --offline --frozen-lockfile";
/// How much of the output a failed job carries as its reason.
const REASON_LINES: usize = 8;
const REASON_CHARS: usize = 2000;
const LEFT_OUT: &str = "[a line with a credential is left out]";

pub(super) fn wanted(folder: &Path) -> bool {
    folder.join(LOCKFILE).is_file()
}

/// Where the output of the installs of a job is kept.
pub(super) fn log_of(data_dir: &Path, job_id: &str) -> PathBuf {
    data_dir.join("logs").join(format!("{job_id}.log"))
}

/// Installs in the run folder. It is given no variable of a service or workspace, so no
/// secret of theirs can show in the output. Dropping the call ends the install.
pub(super) async fn run(app: &App, job_id: &str, folder: &Path) -> Result<(), String> {
    let log = log_of(&app.data_dir, job_id);
    let unlogged = |error: io::Error| format!("cannot write {}: {error}", log.display());
    let mut file = OpenOptions::new()
        .append(true)
        .create(true)
        .open(&log)
        .map_err(unlogged)?;
    writeln!(
        file,
        "$ pnpm install --offline --frozen-lockfile  # in {}",
        folder.display()
    )
    .map_err(unlogged)?;
    let from = file.metadata().map_err(unlogged)?.len() as usize;

    let mut child = Command::new("/bin/zsh")
        .arg("-lc")
        .arg(SCRIPT)
        .arg(&app.pnpm)
        .current_dir(folder)
        .stdin(Stdio::null())
        .stdout(file)
        .stderr(Stdio::null())
        .process_group(0)
        .kill_on_drop(true)
        .spawn()
        .map_err(|error| format!("cannot run pnpm: {error}"))?;
    let group = Group {
        leader: child.id().and_then(|id| i32::try_from(id).ok()),
        log: log.clone(),
        from,
    };
    let waited = timeout(app.install_timeout, child.wait()).await;
    // What it started and left behind goes too, before the output is read.
    drop(group);

    let how = match waited {
        Ok(Ok(status)) if status.success() => return Ok(()),
        Ok(Ok(status)) => format!("pnpm install failed in the run folder ({status})"),
        Ok(Err(error)) => format!("cannot wait for pnpm: {error}"),
        Err(_) => {
            let _ = child.wait().await;
            format!(
                "pnpm install took longer than {} and was stopped",
                spoken(app.install_timeout)
            )
        }
    };
    Err(format!(
        "{how}; full output in {}\n{}",
        log.display(),
        last_lines(&log, from)
    ))
}

/// The process group of an install. Dropping it ends the group and takes credentials out
/// of what it wrote.
struct Group {
    leader: Option<i32>,
    log: PathBuf,
    /// Where its output begins in the log.
    from: usize,
}

impl Drop for Group {
    fn drop(&mut self) {
        if let Some(leader) = self.leader {
            // Fails harmlessly when nothing of the group is left.
            let _ = killpg(Pid::from_raw(leader), Signal::SIGKILL);
        }
        if let Err(error) = redact(&self.log, self.from) {
            tracing::warn!("cannot clean {}: {error}", self.log.display());
        }
    }
}

fn redact(log: &Path, from: usize) -> io::Result<()> {
    let bytes = fs::read(log)?;
    let Some((before, said)) = bytes.split_at_checked(from) else {
        return Ok(());
    };
    let said = String::from_utf8_lossy(said);
    if !said.lines().any(has_credential) {
        return Ok(());
    }
    let mut cleaned = before.to_vec();
    for line in said.lines() {
        let line = if has_credential(line) { LEFT_OUT } else { line };
        writeln!(cleaned, "{line}")?;
    }
    fs::write(log, cleaned)
}

/// A registry token or password, as `.npmrc` entries, headers and URLs carry them.
fn has_credential(line: &str) -> bool {
    let lower = line.to_ascii_lowercase();
    let in_url = lower.split("://").skip(1).any(|rest| {
        let host = rest.split(['/', ' ', '"', '\'']).next().unwrap_or_default();
        host.contains('@')
    });
    let named = ["_auth", "authorization", "_password", "_token"];
    in_url || named.iter().any(|name| lower.contains(name))
}

fn last_lines(log: &Path, from: usize) -> String {
    let bytes = fs::read(log).unwrap_or_default();
    let said = String::from_utf8_lossy(bytes.get(from..).unwrap_or_default());
    let lines: Vec<&str> = said
        .lines()
        .filter(|line| !line.trim().is_empty())
        .collect();
    let last = lines[lines.len().saturating_sub(REASON_LINES)..].join("\n");
    let skipped = last.chars().count().saturating_sub(REASON_CHARS);
    last.chars().skip(skipped).collect()
}

#[cfg(test)]
mod tests {
    use super::has_credential;

    #[test]
    fn lines_with_credentials_are_recognised() {
        for line in [
            "//registry.example/:_authToken=abc",
            "//registry.example/:_password=abc",
            "NPM_TOKEN=abc",
            "Authorization: Bearer abc",
            "GET https://user:pass@registry.example/pkg",
        ] {
            assert!(has_credential(line), "{line}");
        }
        for line in [
            "GET https://registry.example/@scope/pkg: not in the store",
            "reused 670, downloaded 0",
        ] {
            assert!(!has_credential(line), "{line}");
        }
    }
}
