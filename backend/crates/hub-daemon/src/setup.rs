//! What a worktree needs from the main one that git does not bring: links to its
//! `node_modules` folders and copies of its ignored `.env*` files. Only what is missing is
//! made, nothing is overwritten, and no content is logged or answered.

use std::ffi::OsStr;
use std::fs::{self, File, OpenOptions};
use std::io::{self, ErrorKind};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt, symlink};
use std::path::{Path, PathBuf};

use hub_git::Git;
use serde::Serialize;

use crate::error::{ApiResult, blocking};

const MODULES: &str = "node_modules";
const ENV_PREFIX: &[u8] = b".env";
const NOT_IGNORED_THERE: &str = "not copied: git does not ignore this path in the new worktree";
/// Not searched: git's own folder and build output.
const SKIPPED_DIRS: [&str; 7] = [
    ".git", ".next", "target", "build", "dist", "out", "coverage",
];
/// How many folders below the main worktree are searched.
const MAX_DEPTH: usize = 6;

#[derive(Debug, Clone, Copy, Serialize, utoipa::ToSchema)]
#[serde(rename_all = "lowercase")]
#[schema(as = StepKind)]
enum Kind {
    Link,
    Copy,
    /// Only reported when it fails: the line that makes git ignore a link.
    Exclude,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub(crate) struct Step {
    /// Relative to the worktree.
    #[schema(value_type = String)]
    path: PathBuf,
    kind: Kind,
    ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    error: Option<String>,
}

impl Step {
    /// Why the step failed, with its path.
    pub(crate) fn failure(&self) -> Option<String> {
        let error = self.error.as_ref()?;
        Some(format!("{}: {error}", self.path.display()))
    }

    /// The path of the link this step made.
    pub(crate) fn linked(&self) -> Option<&Path> {
        (self.ok && matches!(self.kind, Kind::Link)).then_some(self.path.as_path())
    }

    fn new(path: PathBuf, kind: Kind, error: Option<String>) -> Self {
        Self {
            path,
            kind,
            ok: error.is_none(),
            error,
        }
    }
}

/// What the main worktree has and the other one lacks, relative to both.
#[derive(Default)]
struct Missing {
    modules: Vec<PathBuf>,
    env_files: Vec<PathBuf>,
}

/// A step that fails is reported and does not stop the others.
pub(crate) async fn run(git: &Git, main: &Path, worktree: &Path) -> ApiResult<Vec<Step>> {
    let (from, to) = (main.to_owned(), worktree.to_owned());
    let missing = blocking(move || {
        let mut missing = Missing::default();
        search(&from, &to, Path::new(""), 0, &mut missing);
        missing.modules.sort();
        missing.env_files.sort();
        Ok(missing)
    })
    .await?;

    let mut failed = Vec::new();
    let mut ignored = Vec::new();
    for path in missing.env_files {
        let refusal = match git.is_ignored(main, &main.join(&path)).await {
            Ok(false) => continue,
            // A copy that git does not ignore there could end up in a commit.
            Ok(true) => match git.is_ignored(worktree, &worktree.join(&path)).await {
                Ok(true) => None,
                Ok(false) => Some(NOT_IGNORED_THERE.to_owned()),
                Err(error) => Some(error.to_string()),
            },
            Err(error) => Some(error.to_string()),
        };
        match refusal {
            None => ignored.push(path),
            Some(why) => failed.push(Step::new(path, Kind::Copy, Some(why))),
        }
    }

    let (from, to) = (main.to_owned(), worktree.to_owned());
    let mut steps = blocking(move || {
        let links = missing.modules.into_iter().map(|path| (path, Kind::Link));
        let copies = ignored.into_iter().map(|path| (path, Kind::Copy));
        let mut steps = Vec::new();
        for (path, kind) in links.chain(copies) {
            let (source, target) = (from.join(&path), to.join(&path));
            let made = match kind {
                Kind::Link => symlink(source, target),
                _ => copy_new(&source, &target),
            };
            match made {
                Ok(()) => steps.push(Step::new(path, kind, None)),
                // Made by someone else in the meantime, so nothing was missing.
                Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
                Err(error) => steps.push(Step::new(path, kind, Some(error.to_string()))),
            }
        }
        steps.append(&mut failed);
        Ok(steps)
    })
    .await?;

    // A pattern such as `node_modules/` matches the folder but not a link to it.
    let linked: Vec<PathBuf> = steps
        .iter()
        .filter_map(Step::linked)
        .map(Path::to_owned)
        .collect();
    for path in linked {
        if let Err(error) = git.exclude(main, &path).await {
            steps.push(Step::new(path, Kind::Exclude, Some(error.to_string())));
        }
    }
    Ok(steps)
}

/// Only the `node_modules` links, for a run folder: it is not a checkout, so there is
/// nothing to exclude, and its `.env*` files come with the copy of the worktree.
pub(crate) fn link_modules(main: &Path, folder: &Path) -> Vec<Step> {
    let mut missing = Missing::default();
    search(main, folder, Path::new(""), 0, &mut missing);
    missing.modules.sort();
    let mut steps = Vec::new();
    for path in missing.modules {
        match symlink(main.join(&path), folder.join(&path)) {
            Ok(()) => steps.push(Step::new(path, Kind::Link, None)),
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
            Err(error) => steps.push(Step::new(path, Kind::Link, Some(error.to_string()))),
        }
    }
    steps
}

/// Removes the `node_modules` links of a run folder, never what they lead to. It looks
/// where `link_modules` makes them.
pub(crate) fn unlink_modules(folder: &Path) -> Result<(), String> {
    unlink_below(folder, 0)
}

fn unlink_below(folder: &Path, depth: usize) -> Result<(), String> {
    let unread = |error| format!("cannot read {}: {error}", folder.display());
    for entry in fs::read_dir(folder).map_err(unread)? {
        let entry = entry.map_err(unread)?;
        let name = entry.file_name();
        // Of the entry itself: a link is not a folder here.
        let kind = entry.file_type().map_err(unread)?;
        let path = entry.path();
        if name == MODULES {
            if kind.is_symlink() {
                fs::remove_file(&path)
                    .map_err(|error| format!("cannot unlink {}: {error}", path.display()))?;
            }
        } else if kind.is_dir() && depth < MAX_DEPTH && !is_skipped(&name) {
            unlink_below(&path, depth + 1)?;
        }
    }
    Ok(())
}

/// Writes the exclude line of each link made before that is still there, in case it
/// could not be written then or was taken out since. Failures are returned as steps.
pub(crate) async fn exclude_again(
    git: &Git,
    main: &Path,
    worktree: &Path,
    links: &[PathBuf],
) -> Vec<Step> {
    let mut failed = Vec::new();
    for path in links {
        if !worktree.join(path).is_symlink() {
            continue;
        }
        if let Err(error) = git.exclude(main, path).await {
            failed.push(Step::new(
                path.clone(),
                Kind::Exclude,
                Some(error.to_string()),
            ));
        }
    }
    failed
}

/// Searches the folder `relative` of the main worktree. Only folders that the other
/// worktree has as real ones are entered, so nothing is written through a link there.
fn search(main: &Path, worktree: &Path, relative: &Path, depth: usize, missing: &mut Missing) {
    // What cannot be read is left out.
    let Ok(entries) = fs::read_dir(main.join(relative)) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let path = relative.join(&name);
        let source = entry.path();
        // Of a link too, even one that leads nowhere.
        let absent = || worktree.join(&path).symlink_metadata().is_err();
        if name == MODULES {
            if source.is_dir() && absent() {
                missing.modules.push(path);
            }
        } else if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            let wanted = depth < MAX_DEPTH
                && !is_skipped(&name)
                // Another repository or worktree, such as `.claude/worktrees/<name>`.
                && source.join(".git").symlink_metadata().is_err()
                && worktree.join(&path).symlink_metadata().is_ok_and(|found| found.is_dir());
            if wanted {
                search(main, worktree, &path, depth + 1, missing);
            }
        } else if name.as_encoded_bytes().starts_with(ENV_PREFIX) && source.is_file() && absent() {
            missing.env_files.push(path);
        }
    }
}

fn is_skipped(name: &OsStr) -> bool {
    SKIPPED_DIRS.iter().any(|skipped| name == *skipped)
}

/// Copies `source` to a new file with the same permissions.
fn copy_new(source: &Path, target: &Path) -> io::Result<()> {
    let mut from = File::open(source)?;
    let mode = from.metadata()?.permissions().mode();
    let mut to = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(mode)
        .open(target)?;
    if let Err(error) = io::copy(&mut from, &mut to) {
        // A part of a file would never be filled in later.
        let _ = fs::remove_file(target);
        return Err(error);
    }
    Ok(())
}
