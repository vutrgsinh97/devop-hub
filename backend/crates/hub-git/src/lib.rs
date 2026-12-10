//! Basic Git for one repository through the `git` command: status, fetch, checkout of an
//! existing branch, fast-forward pull, the commit `HEAD` is on and the time of the last one,
//! whether a file is ignored, and listing, creating and guarded removal of worktrees. Besides
//! git itself, only the
//! repository's local `info/exclude` is written, and only appended to.
//! Nothing else is ever run, and a prompt for credentials fails at once instead of waiting
//! for input.

mod parse;

use std::collections::HashSet;
use std::fs::{self, OpenOptions};
use std::io::{self, ErrorKind, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::process::{Output, Stdio};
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
    #[error("{0} is not the hub's link; delete or move it first")]
    NotHubLink(String),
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
    #[error("not a worktree of this repository: {0}")]
    UnknownWorktree(String),
    #[error("The main worktree cannot be removed")]
    MainWorktree,
    #[error("The worktree is locked")]
    Locked,
    #[error("The folder of the worktree is missing or broken, so it cannot be checked")]
    Prunable,
    #[error("HEAD is on no branch or tag; create one first, or its commits are lost")]
    UnreachableHead,
    #[error("Another worktree is inside this folder and would be deleted with it: {0}")]
    Nested(String),
    #[error("git fetch failed, so no worktree was created: {0}")]
    FetchFailed(String),
    #[error("not a valid branch name: {0}")]
    InvalidBranch(String),
    #[error("the branch already exists: {0}")]
    BranchExists(String),
    #[error("not a commit: {0}")]
    UnknownBase(String),
    #[error("the folder already exists: {0}")]
    FolderExists(String),
    #[error("the folder would be inside another checkout: {0}")]
    InsideCheckout(String),
    #[error("git already has a worktree registered at this path: {0}")]
    Registered(String),
    #[error("the new branch name already means something to git: {0}")]
    ResolvingBranch(String),
    #[error("git worktree add failed, but the worktree exists at {path}: {cause}")]
    WorktreeLeft { path: String, cause: String },
    #[error("git worktree add failed and left the new branch {branch} behind: {cause}")]
    BranchLeft { branch: String, cause: String },
    /// Git's own message, trimmed.
    #[error("{0}")]
    Failed(String),
}

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[serde(rename_all = "camelCase")]
pub struct GitStatus {
    /// For a detached `HEAD` the first 7 characters of the commit id.
    pub branch: String,
    pub detached: bool,
    #[cfg_attr(feature = "schema", schema(required = true))]
    pub upstream: Option<String>,
    /// Against the upstream as of the last fetch.
    pub ahead: u32,
    pub behind: u32,
    /// Changed or untracked entries, as `git status` lists them: an untracked folder is one.
    pub changes: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[serde(rename_all = "camelCase")]
pub struct Branch {
    pub name: String,
    /// Only on the remote so far; checking it out creates the local branch.
    pub remote: bool,
    pub current: bool,
}

/// One entry of `git worktree list`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
#[serde(rename_all = "camelCase")]
pub struct Worktree {
    /// As git reports it: how the folder was reached when it was added, which may by now
    /// differ from the disk. Compare folders through [`resolve_path`].
    #[cfg_attr(feature = "schema", schema(value_type = String))]
    pub path: PathBuf,
    /// The first 7 characters of the commit id; empty for a bare repository.
    pub head: String,
    /// `None` when detached or bare.
    #[cfg_attr(feature = "schema", schema(required = true))]
    pub branch: Option<String>,
    pub detached: bool,
    pub locked: bool,
    /// Locked by a `worktree add` that is still running or was cut short.
    #[serde(skip)]
    pub initializing: bool,
    /// Git can no longer find the folder or its link to the repository.
    pub prunable: bool,
    pub is_main: bool,
}

/// A worktree as it is now.
#[derive(Debug, PartialEq)]
pub struct Inspection {
    /// `None` if it cannot be read.
    pub status: Option<GitStatus>,
    /// Why removing it would be refused.
    pub refusal: Option<Error>,
}

/// How long each kind of call may take.
#[derive(Debug, Clone, Copy)]
pub struct Timeouts {
    pub status: Duration,
    pub branches: Duration,
    pub checkout: Duration,
    pub fetch: Duration,
    pub pull: Duration,
    /// Long, because ignored folders such as build output are deleted too and a removal
    /// cut short leaves half a worktree. Adding one, which checks out every file, has the
    /// same limit.
    pub remove_worktree: Duration,
}

impl Default for Timeouts {
    fn default() -> Self {
        Self {
            status: Duration::from_secs(10),
            branches: Duration::from_secs(10),
            checkout: Duration::from_secs(30),
            fetch: Duration::from_secs(60),
            pull: Duration::from_secs(60),
            remove_worktree: Duration::from_secs(300),
        }
    }
}

/// Clones share the lock that allows one action at a time per repository.
#[derive(Debug, Clone, Default)]
pub struct Git {
    timeouts: Timeouts,
    busy: Arc<Mutex<HashSet<PathBuf>>>,
    /// Keeps two appends to an exclude file from both adding the same line.
    excluding: Arc<Mutex<()>>,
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
        self.fetch_remote(root).await?;
        self.status(root).await
    }

    /// The caller holds the lock of the repository.
    async fn fetch_remote(&self, root: &Path) -> Result<()> {
        let ssh = ssh_command(root, self.timeouts.status).await;
        run(root, &["fetch"], self.timeouts.fetch, Some(&ssh)).await?;
        Ok(())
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

    /// The full id of the commit `HEAD` is on.
    pub async fn head(&self, root: &Path) -> Result<String> {
        let output = run(
            root,
            &["--no-optional-locks", "rev-parse", "--verify", "HEAD"],
            self.timeouts.status,
            None,
        )
        .await?;
        Ok(output.trim().to_owned())
    }

    /// The worktrees of the repository that `root` is in, the main one first.
    pub async fn worktrees(&self, root: &Path) -> Result<Vec<Worktree>> {
        let output = run(
            root,
            &["--no-optional-locks", "worktree", "list", "--porcelain"],
            self.timeouts.status,
            None,
        )
        .await?;
        Ok(parse::worktrees(&output))
    }

    /// When the commit `HEAD` is on was made, in seconds since the Unix epoch. `path` must
    /// not be of a prunable worktree, for which git may answer about a repository around it.
    pub async fn last_commit_at(&self, path: &Path) -> Result<u64> {
        let output = run(
            path,
            &[
                "--no-optional-locks",
                "log",
                "-1",
                // The user's settings could put a signature check before the time.
                "--no-show-signature",
                "--format=%ct",
                "HEAD",
                "--",
            ],
            self.timeouts.status,
            None,
        )
        .await?;
        let time = output.trim();
        time.parse()
            .map_err(|_| Error::Failed(format!("not a commit time: {time}")))
    }

    /// Makes git ignore `path`, relative to the top of every worktree of the repository of
    /// `root`, through its local `info/exclude`. A line is appended unless it is there.
    pub async fn exclude(&self, root: &Path, path: &Path) -> Result<()> {
        let output = run(
            root,
            &["rev-parse", "--git-common-dir"],
            self.timeouts.status,
            None,
        )
        .await?;
        // Relative to `root` when it is the main worktree.
        let common = root.join(output.trim_end_matches('\n'));
        let file = common.join("info").join("exclude");
        let line = exclude_line(path).ok_or_else(|| {
            Error::Failed(format!(
                "cannot be written as a pattern: {}",
                path.display()
            ))
        })?;
        let _turn = self
            .excluding
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        append_line(&file, &line)
            .map_err(|error| Error::Failed(format!("cannot write {}: {error}", file.display())))
    }

    /// The status of a worktree and whether it may be removed. `listed` are all worktrees
    /// of its repository. `links` are paths in it, relative, where the caller made a link to
    /// the same path of the main worktree; while they are such links they are no changes,
    /// and anything else found at one of them is.
    pub async fn inspect(
        &self,
        worktree: &Worktree,
        listed: &[Worktree],
        links: &[PathBuf],
    ) -> Inspection {
        // Without its link to the repository, git would answer for a repository around it.
        let status = if worktree.prunable {
            Err(Error::Prunable)
        } else {
            self.status(&worktree.path).await
        };
        let own = listed.first().map_or_else(Vec::new, |main| {
            own_links(&main.path, &worktree.path, links)
        });
        // Git does not tell of these where it ignores the path, as after `exclude`.
        let replaced = links.iter().find(|link| {
            !own.contains(&link.as_path()) && worktree.path.join(link).symlink_metadata().is_ok()
        });
        let refusal = self
            .check_removal(worktree, listed, status.as_ref(), &own, replaced)
            .await
            .err();
        Inspection {
            status: status.ok(),
            refusal,
        }
    }

    async fn check_removal(
        &self,
        worktree: &Worktree,
        listed: &[Worktree],
        status: std::result::Result<&GitStatus, &Error>,
        own: &[&Path],
        replaced: Option<&PathBuf>,
    ) -> Result<()> {
        if worktree.is_main {
            return Err(Error::MainWorktree);
        }
        if worktree.locked {
            return Err(Error::Locked);
        }
        if worktree.prunable {
            return Err(Error::Prunable);
        }
        // Git deletes an ignored folder with all in it, past the guards of a worktree there.
        let folder = resolve_path(&worktree.path);
        if let Some(inner) = listed.iter().find(|other| {
            other.path != worktree.path && resolve_path(&other.path).starts_with(&folder)
        }) {
            return Err(Error::Nested(inner.path.display().to_string()));
        }
        let status = status.map_err(|error| Error::Failed(error.to_string()))?;
        // Git may not list it at all, so commit or stash would not help.
        if let Some(link) = replaced {
            return Err(Error::NotHubLink(link.display().to_string()));
        }
        if status.changes > 0 && !self.changes_are_only(&worktree.path, own).await? {
            return Err(Error::Dirty);
        }
        if worktree.detached {
            let refs = run(
                &worktree.path,
                &["--no-optional-locks", "for-each-ref", "--contains", "HEAD"],
                self.timeouts.branches,
                None,
            )
            .await?;
            if refs.trim().is_empty() {
                return Err(Error::UnreachableHead);
            }
        }
        Ok(())
    }

    /// Whether every change in the worktree `path` is an untracked entry among `links`.
    async fn changes_are_only(&self, path: &Path, links: &[&Path]) -> Result<bool> {
        if links.is_empty() {
            return Ok(false);
        }
        let output = run(
            path,
            &[
                "--no-optional-locks",
                "status",
                "--porcelain=v2",
                "-z",
                // A folder with nothing but a link in it would be listed in its place.
                "--untracked-files=all",
            ],
            self.timeouts.status,
            None,
        )
        .await?;
        Ok(output.split_terminator('\0').all(|entry| {
            entry
                .strip_prefix("? ")
                .is_some_and(|name| links.contains(&Path::new(name)))
        }))
    }

    /// Fetches, then `git worktree add` without `--force` of the new folder `path` on `base`:
    /// detached, or on the new branch `branch`, which gets no upstream. `root` is the main
    /// worktree. Folders missing above `path` are made.
    pub async fn add_worktree(
        &self,
        root: &Path,
        path: &Path,
        base: &str,
        branch: Option<&str>,
    ) -> Result<()> {
        let _repository = self.lock(root)?;
        if let Some(branch) = branch {
            self.check_branch_name(root, branch).await?;
        }
        let (parent, target) = self.prepare_add(root, path).await?;
        // After the fetch, which may have brought the branch or the base.
        if let Some(branch) = branch {
            self.require_new_branch(root, branch).await?;
            // A branch such as `origin/uat` would be taken for the remote one from then on.
            if self.resolves(root, branch).await? {
                return Err(Error::ResolvingBranch(branch.to_owned()));
            }
        }
        self.require_commit(root, base).await?;
        let mut args = vec!["worktree", "add"];
        match branch {
            // Git would make a remote base the upstream, which a pull would then merge.
            Some(branch) => args.extend(["--no-track", "-b", branch]),
            None => args.push("--detach"),
        }
        args.extend(["--", target, base]);
        self.run_add(root, path, parent, &args, branch).await
    }

    /// Like [`Git::add_worktree`], but checks out the existing local branch `branch`.
    /// `false`, with nothing done, if there is no such branch.
    pub async fn add_worktree_of_branch(
        &self,
        root: &Path,
        path: &Path,
        branch: &str,
    ) -> Result<bool> {
        let _repository = self.lock(root)?;
        self.check_branch_name(root, branch).await?;
        if !self.resolves(root, &format!("refs/heads/{branch}")).await? {
            return Ok(false);
        }
        let (parent, target) = self.prepare_add(root, path).await?;
        let args = ["worktree", "add", "--", target, branch];
        // The branch was there before, so a failure leaves none behind.
        self.run_add(root, path, parent, &args, None).await?;
        Ok(true)
    }

    /// Refuses a folder that cannot take a new worktree, then fetches. Returns the folder
    /// around `path` and `path` as an argument for git. The caller holds the lock.
    async fn prepare_add<'a>(&self, root: &Path, path: &'a Path) -> Result<(&'a Path, &'a str)> {
        let shown = || path.display().to_string();
        // Also true for a link that leads nowhere.
        if path.symlink_metadata().is_ok() {
            return Err(Error::FolderExists(shown()));
        }
        // A worktree inside another one is deleted with it, or keeps it from being removed.
        let parent = path
            .parent()
            .ok_or_else(|| Error::InsideCheckout(shown()))?;
        if parent.join(".git").symlink_metadata().is_ok() {
            return Err(Error::InsideCheckout(parent.display().to_string()));
        }
        let target = path
            .to_str()
            .ok_or_else(|| Error::Failed(format!("the path is not UTF-8: {}", shown())))?;
        // Git refuses a registered folder that is missing, but only after making the branch.
        if self.is_registered(root, path).await? {
            return Err(Error::Registered(shown()));
        }
        self.fetch_remote(root)
            .await
            .map_err(|error| Error::FetchFailed(error.to_string()))?;
        Ok((parent, target))
    }

    /// Runs the `worktree add` in `args`; `new_branch` is the one it is to create.
    async fn run_add(
        &self,
        root: &Path,
        path: &Path,
        parent: &Path,
        args: &[&str],
        new_branch: Option<&str>,
    ) -> Result<()> {
        std::fs::create_dir_all(parent).map_err(|error| {
            Error::Failed(format!("cannot create {}: {error}", parent.display()))
        })?;
        match run(root, args, self.timeouts.remove_worktree, None).await {
            Ok(_) => Ok(()),
            Err(error) => Err(self.failed_add(root, path, new_branch, error).await),
        }
    }

    /// Whether git ignores `path`, which is in the worktree `root`. A tracked file is not
    /// ignored, whatever the patterns say.
    pub async fn is_ignored(&self, root: &Path, path: &Path) -> Result<bool> {
        let path = path
            .to_str()
            .ok_or_else(|| Error::Failed(format!("the path is not UTF-8: {}", path.display())))?;
        let args = ["--no-optional-locks", "check-ignore", "--quiet", "--", path];
        let output = execute(root, &args, self.timeouts.status, None).await?;
        // 1 is git's answer for "not ignored"; anything else but 0 is an error.
        match output.status.code() {
            Some(0) => Ok(true),
            Some(1) => Ok(false),
            _ => Err(failure(&output)),
        }
    }

    /// `error` with what the failed `worktree add` left behind, such as when a hook fails
    /// after the checkout. Nothing of it is deleted: that would be another Git write.
    async fn failed_add(
        &self,
        root: &Path,
        path: &Path,
        branch: Option<&str>,
        error: Error,
    ) -> Error {
        // If git cannot be asked, its first error is the one to give.
        if self.is_registered(root, path).await.unwrap_or(false) {
            return Error::WorktreeLeft {
                path: path.display().to_string(),
                cause: error.to_string(),
            };
        }
        if let Some(branch) = branch {
            let local = format!("refs/heads/{branch}");
            if self.resolves(root, &local).await.unwrap_or(false) {
                return Error::BranchLeft {
                    branch: branch.to_owned(),
                    cause: error.to_string(),
                };
            }
        }
        error
    }

    /// Also true for a worktree whose folder is missing.
    async fn is_registered(&self, root: &Path, path: &Path) -> Result<bool> {
        let folder = resolve_path(path);
        let listed = self.worktrees(root).await?;
        Ok(listed
            .iter()
            .any(|found| resolve_path(&found.path) == folder))
    }

    /// Whether git takes `name` for an object.
    async fn resolves(&self, root: &Path, name: &str) -> Result<bool> {
        let found = run(
            root,
            &["rev-parse", "--verify", "--quiet", "--end-of-options", name],
            self.timeouts.branches,
            None,
        )
        .await;
        match found {
            Ok(_) => Ok(true),
            Err(Error::Failed(_)) => Ok(false),
            Err(other) => Err(other),
        }
    }

    async fn check_branch_name(&self, root: &Path, name: &str) -> Result<()> {
        let invalid = || Error::InvalidBranch(name.to_owned());
        let output = run(
            root,
            &["check-ref-format", "--branch", name],
            self.timeouts.branches,
            None,
        )
        .await
        .map_err(|error| match error {
            Error::Failed(_) => invalid(),
            other => other,
        })?;
        // `--branch` also accepts `@{-1}` and answers with the branch it stands for.
        if output.trim_end() != name {
            return Err(invalid());
        }
        Ok(())
    }

    /// Neither a local branch nor one on the remote, which a local one would hide.
    async fn require_new_branch(&self, root: &Path, name: &str) -> Result<()> {
        let local = format!("refs/heads/{name}");
        let remote = format!("refs/remotes/{REMOTE}/{name}");
        let output = run(
            root,
            &[
                "--no-optional-locks",
                "for-each-ref",
                "--format=%(refname)",
                &local,
                &remote,
            ],
            self.timeouts.branches,
            None,
        )
        .await?;
        // A pattern also matches the branches below it, which are other names.
        if output.lines().any(|line| line == local || line == remote) {
            return Err(Error::BranchExists(name.to_owned()));
        }
        Ok(())
    }

    async fn require_commit(&self, root: &Path, base: &str) -> Result<()> {
        let unknown = || Error::UnknownBase(base.to_owned());
        // `git worktree add` would read a leading `-` as "the previous branch".
        if base.starts_with('-') {
            return Err(unknown());
        }
        let commit = format!("{base}^{{commit}}");
        run(
            root,
            &[
                "rev-parse",
                "--verify",
                "--quiet",
                "--end-of-options",
                &commit,
            ],
            self.timeouts.branches,
            None,
        )
        .await
        .map_err(|error| match error {
            Error::Failed(_) => unknown(),
            other => other,
        })?;
        Ok(())
    }

    /// `git worktree remove` without `--force` for `path`, which must be listed by
    /// `worktrees(root)`. Ignored files in it are deleted with it. For `links` see
    /// [`Git::inspect`]; they are unlinked first, as git would refuse over one it does not
    /// ignore, and made again if the removal fails.
    pub async fn remove_worktree(&self, root: &Path, path: &Path, links: &[PathBuf]) -> Result<()> {
        let worktrees = self.worktrees(root).await?;
        let unknown = || Error::UnknownWorktree(path.display().to_string());
        let main = worktrees.first().ok_or_else(unknown)?;
        let target = worktrees
            .iter()
            .find(|worktree| worktree.path == path)
            .ok_or_else(unknown)?;
        let _repository = self.lock(&main.path)?;
        // Also keeps a checkout or pull from running in what is being removed.
        let _target = (!target.is_main)
            .then(|| self.lock(&target.path))
            .transpose()?;
        if let Some(refusal) = self.inspect(target, &worktrees, links).await.refusal {
            return Err(refusal);
        }
        let path = target.path.to_str().ok_or_else(unknown)?;
        let own = own_links(&main.path, &target.path, links);
        let relink = |unlinked: &[&Path]| {
            for link in unlinked {
                // Fails harmlessly where the folder around it is gone.
                let _ = symlink(main.path.join(link), target.path.join(link));
            }
        };
        for (done, link) in own.iter().enumerate() {
            if let Err(error) = std::fs::remove_file(target.path.join(link)) {
                relink(&own[..done]);
                let link = link.display();
                return Err(Error::Failed(format!("cannot unlink {link}: {error}")));
            }
        }
        let removed = run(
            &main.path,
            // Git's own check for untracked files follows this setting, and would delete
            // them if the user has turned it off.
            &[
                "-c",
                "status.showUntrackedFiles=normal",
                "worktree",
                "remove",
                path,
            ],
            self.timeouts.remove_worktree,
            None,
        )
        .await;
        if let Err(error) = removed {
            relink(&own);
            return Err(error);
        }
        Ok(())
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

/// `path` with symbolic links and letter case as on disk, as far as it exists, so that it
/// stays comparable while the folder is being deleted.
pub fn resolve_path(path: &Path) -> PathBuf {
    if let Ok(resolved) = path.canonicalize() {
        return resolved;
    }
    match (path.parent(), path.file_name()) {
        (Some(parent), Some(name)) => resolve_path(parent).join(name),
        _ => path.to_owned(),
    }
}

/// The exclude pattern for exactly `path`, anchored to the top of a worktree.
fn exclude_line(path: &Path) -> Option<Vec<u8>> {
    let mut line = vec![b'/'];
    for &byte in path.as_os_str().as_bytes() {
        match byte {
            b'\n' | b'\r' => return None,
            b'*' | b'?' | b'[' | b'\\' => line.push(b'\\'),
            _ => {}
        }
        line.push(byte);
    }
    Some(line)
}

/// Appends `line` to `file`, which is made if missing, unless it has that line already.
fn append_line(file: &Path, line: &[u8]) -> io::Result<()> {
    let content = match fs::read(file) {
        Ok(content) => content,
        Err(error) if error.kind() == ErrorKind::NotFound => Vec::new(),
        Err(error) => return Err(error),
    };
    let mut lines = content.split(|&byte| byte == b'\n');
    if lines.any(|found| found.strip_suffix(b"\r").unwrap_or(found) == line) {
        return Ok(());
    }
    if let Some(folder) = file.parent() {
        fs::create_dir_all(folder)?;
    }
    let mut added = Vec::new();
    // The last line may lack its end, and the new one must not become part of it.
    if content.last().is_some_and(|&byte| byte != b'\n') {
        added.push(b'\n');
    }
    added.extend_from_slice(line);
    added.push(b'\n');
    let mut file = OpenOptions::new().append(true).create(true).open(file)?;
    file.write_all(&added)
}

/// Of `links`, those that are links in `worktree` to the same path of `main`.
fn own_links<'a>(main: &Path, worktree: &Path, links: &'a [PathBuf]) -> Vec<&'a Path> {
    links
        .iter()
        .map(PathBuf::as_path)
        .filter(|link| {
            std::fs::read_link(worktree.join(link)).is_ok_and(|target| target == main.join(link))
        })
        .collect()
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

/// Standard output of `git -C root args`, see [`execute`].
async fn run(root: &Path, args: &[&str], limit: Duration, ssh: Option<&str>) -> Result<String> {
    let output = execute(root, args, limit, ssh).await?;
    if output.status.success() {
        return Ok(String::from_utf8_lossy(&output.stdout).into_owned());
    }
    Err(failure(&output))
}

/// Git's own message for a call that did not succeed.
fn failure(output: &Output) -> Error {
    let stderr = String::from_utf8_lossy(&output.stderr);
    let message = stderr.trim();
    if message.is_empty() {
        return Error::Failed(format!("git failed: {}", output.status));
    }
    Error::Failed(message.to_owned())
}

/// Runs `git -C root args`, whatever its exit status. `ssh` is the whole `GIT_SSH_COMMAND`,
/// for calls that may reach a remote. Git runs in a group of its own, so that on a timeout
/// what it started (ssh, a hook) is killed with it.
async fn execute(root: &Path, args: &[&str], limit: Duration, ssh: Option<&str>) -> Result<Output> {
    let mut command = Command::new("git");
    command
        .arg("-C")
        .arg(root)
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_ASKPASS", "true")
        .env("SSH_ASKPASS_REQUIRE", "never")
        // No translations: `worktree add` writes its lock reason, which is read back, in
        // the language of the messages.
        .env("GIT_TEXTDOMAINDIR", "/nonexistent")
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
    match timeout(limit, child.wait_with_output()).await {
        Ok(Ok(output)) => Ok(output),
        Ok(Err(error)) => Err(Error::Failed(format!("cannot run git: {error}"))),
        Err(_) => {
            if let Some(group) = group {
                // Gone already is fine; git itself is killed by dropping the child.
                let _ = killpg(Pid::from_raw(group as i32), Signal::SIGKILL);
            }
            Err(Error::Timeout)
        }
    }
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
