//! Basic Git for one repository through the `git` command: status, fetch, checkout of an
//! existing branch and fast-forward pull. Nothing else is ever run, and a prompt for
//! credentials fails at once instead of waiting for input.

mod parse;

use std::collections::HashSet;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use nix::sys::signal::{Signal, killpg};
use nix::unistd::Pid;
use serde::Serialize;
use tokio::process::Command;
use tokio::time::timeout;

/// The one remote whose branches are offered besides the local ones.
const REMOTE: &str = "origin";

#[derive(Debug, PartialEq, thiserror::Error)]
pub enum Error {
    #[error("Commit or stash your changes first")]
    Dirty,
    #[error("No upstream branch")]
    NoUpstream,
    #[error("unknown branch: {0}")]
    UnknownBranch(String),
    #[error("Another Git action is running")]
    Busy,
    #[error("git timed out")]
    Timeout,
    #[error("git was not found; is it installed and on PATH?")]
    NotFound,
    /// Git's own message, trimmed.
    #[error("{0}")]
    Failed(String),
}

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GitStatus {
    /// For a detached `HEAD` the first 7 characters of the commit id.
    pub branch: String,
    pub detached: bool,
    pub upstream: Option<String>,
    /// Against the upstream as of the last fetch.
    pub ahead: u32,
    pub behind: u32,
    /// Changed or untracked entries, as `git status` lists them: an untracked folder is one.
    pub changes: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Branch {
    pub name: String,
    /// Only on the remote so far; checking it out creates the local branch.
    pub remote: bool,
    pub current: bool,
}

/// How long each kind of call may take.
#[derive(Debug, Clone, Copy)]
pub struct Timeouts {
    pub status: Duration,
    pub branches: Duration,
    pub checkout: Duration,
    pub fetch: Duration,
    pub pull: Duration,
}

impl Default for Timeouts {
    fn default() -> Self {
        Self {
            status: Duration::from_secs(10),
            branches: Duration::from_secs(10),
            checkout: Duration::from_secs(30),
            fetch: Duration::from_secs(60),
            pull: Duration::from_secs(60),
        }
    }
}

/// Clones share the lock that allows one action at a time per repository.
#[derive(Debug, Clone, Default)]
pub struct Git {
    timeouts: Timeouts,
    busy: Arc<Mutex<HashSet<PathBuf>>>,
}

/// Holds a repository for one action until dropped.
struct Busy {
    busy: Arc<Mutex<HashSet<PathBuf>>>,
    root: PathBuf,
}

impl Drop for Busy {
    fn drop(&mut self) {
        self.busy
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&self.root);
    }
}

impl Git {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_timeouts(timeouts: Timeouts) -> Self {
        Self {
            timeouts,
            ..Self::default()
        }
    }

    pub async fn status(&self, root: &Path) -> Result<GitStatus> {
        let output = run(
            root,
            &[
                "--no-optional-locks",
                "status",
                "--porcelain=v2",
                "--branch",
            ],
            self.timeouts.status,
            None,
        )
        .await?;
        Ok(parse::status(&output))
    }

    /// Local branches and the ones only on `origin`, sorted by name.
    pub async fn branches(&self, root: &Path) -> Result<Vec<Branch>> {
        let remote_refs = format!("refs/remotes/{REMOTE}");
        let output = run(
            root,
            &[
                "--no-optional-locks",
                "for-each-ref",
                "--format=%(HEAD)%(refname)",
                "refs/heads",
                &remote_refs,
            ],
            self.timeouts.branches,
            None,
        )
        .await?;
        Ok(parse::branches(&output, REMOTE))
    }

    /// Default remote, nothing pruned.
    pub async fn fetch(&self, root: &Path) -> Result<GitStatus> {
        let _busy = self.lock(root)?;
        let ssh = ssh_command(root, self.timeouts.status).await;
        run(root, &["fetch"], self.timeouts.fetch, Some(&ssh)).await?;
        self.status(root).await
    }

    /// Switches to `name`, which must be one of `branches`. Never creates a branch from
    /// anything else and never discards work.
    pub async fn checkout(&self, root: &Path, name: &str) -> Result<GitStatus> {
        let _busy = self.lock(root)?;
        let known = self.branches(root).await?;
        if !known.iter().any(|branch| branch.name == name) {
            return Err(Error::UnknownBranch(name.to_owned()));
        }
        if self.status(root).await?.changes > 0 {
            return Err(Error::Dirty);
        }
        run(root, &["switch", name], self.timeouts.checkout, None).await?;
        self.status(root).await
    }

    /// Fast-forward only.
    pub async fn pull(&self, root: &Path) -> Result<GitStatus> {
        let _busy = self.lock(root)?;
        let status = self.status(root).await?;
        if status.changes > 0 {
            return Err(Error::Dirty);
        }
        if status.upstream.is_none() {
            return Err(Error::NoUpstream);
        }
        let ssh = ssh_command(root, self.timeouts.status).await;
        run(root, &["pull", "--ff-only"], self.timeouts.pull, Some(&ssh)).await?;
        self.status(root).await
    }

    fn lock(&self, root: &Path) -> Result<Busy> {
        let inserted = self
            .busy
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(root.to_owned());
        if !inserted {
            return Err(Error::Busy);
        }
        Ok(Busy {
            busy: self.busy.clone(),
            root: root.to_owned(),
        })
    }
}

/// The ssh command git would use, plus `-o BatchMode=yes` so that a password or
/// passphrase prompt fails at once. `GIT_SSH_COMMAND` wins over `core.sshCommand`.
async fn ssh_command(root: &Path, limit: Duration) -> String {
    let from_env = std::env::var("GIT_SSH_COMMAND").ok();
    let from_config = match from_env {
        Some(_) => None,
        // Exits with an error when the setting is missing, which is no problem.
        None => run(root, &["config", "--get", "core.sshCommand"], limit, None)
            .await
            .ok(),
    };
    batch_ssh(from_env, from_config)
}

fn batch_ssh(from_env: Option<String>, from_config: Option<String>) -> String {
    let base = [from_env, from_config]
        .into_iter()
        .flatten()
        .map(|command| command.trim().to_owned())
        .find(|command| !command.is_empty())
        .unwrap_or_else(|| "ssh".to_owned());
    format!("{base} -o BatchMode=yes")
}

/// Standard output of `git -C root args`. `ssh` is the whole `GIT_SSH_COMMAND`, for calls
/// that may reach a remote. Git runs in a group of its own, so that on a timeout what it
/// started (ssh, a hook) is killed with it.
async fn run(root: &Path, args: &[&str], limit: Duration, ssh: Option<&str>) -> Result<String> {
    let mut command = Command::new("git");
    command
        .arg("-C")
        .arg(root)
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_ASKPASS", "true")
        .env("SSH_ASKPASS_REQUIRE", "never")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0)
        .kill_on_drop(true);
    if let Some(ssh) = ssh {
        command.env("GIT_SSH_COMMAND", ssh);
    }
    let child = match command.spawn() {
        Ok(child) => child,
        Err(error) if error.kind() == ErrorKind::NotFound => return Err(Error::NotFound),
        Err(error) => return Err(Error::Failed(format!("cannot run git: {error}"))),
    };
    let group = child.id();
    let output = match timeout(limit, child.wait_with_output()).await {
        Ok(Ok(output)) => output,
        Ok(Err(error)) => return Err(Error::Failed(format!("cannot run git: {error}"))),
        Err(_) => {
            if let Some(group) = group {
                // Gone already is fine; git itself is killed by dropping the child.
                let _ = killpg(Pid::from_raw(group as i32), Signal::SIGKILL);
            }
            return Err(Error::Timeout);
        }
    };
    if output.status.success() {
        return Ok(String::from_utf8_lossy(&output.stdout).into_owned());
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    let message = stderr.trim();
    if message.is_empty() {
        return Err(Error::Failed(format!("git failed: {}", output.status)));
    }
    Err(Error::Failed(message.to_owned()))
}

#[cfg(test)]
mod tests {
    use super::batch_ssh;

    #[test]
    fn the_ssh_base_is_the_environment_then_the_config_then_ssh() {
        let some = |text: &str| Some(text.to_owned());
        assert_eq!(batch_ssh(None, None), "ssh -o BatchMode=yes");
        assert_eq!(
            batch_ssh(None, some("ssh -i key")),
            "ssh -i key -o BatchMode=yes"
        );
        assert_eq!(
            batch_ssh(some("my-ssh"), some("ssh -i key")),
            "my-ssh -o BatchMode=yes"
        );
        // An empty setting is no setting; the config's trailing newline goes.
        assert_eq!(
            batch_ssh(some(" "), some("ssh -i key\n")),
            "ssh -i key -o BatchMode=yes"
        );
    }
}
