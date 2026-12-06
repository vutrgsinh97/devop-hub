//! The checked-out branch, read from the files of a repository. Git is never run and
//! nothing is written.

use std::fs::{self, File};
use std::io::{ErrorKind, Read};
use std::path::{Path, PathBuf};

const SHORT_SHA: usize = 7;
/// Far more than a `HEAD` or `.git` file needs.
const MAX_FILE: u64 = 4096;

/// The branch of the repository that `path` is in: the nearest `.git` going up from
/// `path`, not above `home`. A detached `HEAD` gives the start of its commit id, a ref
/// that is not a branch the text after `refs/`. `None` without a repository, or if its
/// files cannot be read.
pub fn current_branch(path: &Path, home: &Path) -> Option<String> {
    branch_at(&repository_root(path, home)?)
}

/// Like `current_branch` for the folder `path` inside `source`, but only if it is in
/// another repository than `source` itself, such as a repository nested in it.
pub fn nested_branch(path: &Path, source: &Path, home: &Path) -> Option<String> {
    let root = repository_root(path, home)?;
    if repository_root(source, home).as_ref() == Some(&root) {
        return None;
    }
    branch_at(&root)
}

/// The nearest folder going up from `path` that has a `.git`, readable or not: a broken
/// one must not pass for the repository around it.
pub fn repository_root(path: &Path, home: &Path) -> Option<PathBuf> {
    let path = path.canonicalize().ok()?;
    let home = home.canonicalize().unwrap_or_else(|_| home.to_owned());
    for dir in path.ancestors() {
        // The link itself, so that a broken one is seen.
        match fs::symlink_metadata(dir.join(".git")) {
            Err(error)
                if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {}
            _ => return Some(dir.to_owned()),
        }
        if dir == home {
            break;
        }
    }
    None
}

/// `.git` is the repository folder, or in a worktree or submodule a file naming it.
fn branch_at(root: &Path) -> Option<String> {
    let dot_git = root.join(".git");
    if dot_git.is_dir() {
        return head_name(&read_small(&dot_git.join("HEAD"))?);
    }
    let pointer = read_small(&dot_git)?;
    let git_dir = pointer.strip_prefix("gitdir:")?.trim();
    // A relative entry counts from the folder of the `.git` file; an absolute one
    // replaces it.
    head_name(&read_small(&root.join(git_dir).join("HEAD"))?)
}

fn read_small(path: &Path) -> Option<String> {
    // Opening something else, such as a pipe, could wait forever.
    if !fs::metadata(path).ok()?.is_file() {
        return None;
    }
    let mut text = String::new();
    File::open(path)
        .ok()?
        .take(MAX_FILE)
        .read_to_string(&mut text)
        .ok()?;
    Some(text.trim().to_owned())
}

/// Only the first line of `HEAD` is looked at; a name with control characters in it is
/// no branch name.
fn head_name(text: &str) -> Option<String> {
    let head = text.lines().next()?.trim();
    if head.chars().any(char::is_control) {
        return None;
    }
    if let Some(target) = head.strip_prefix("ref:") {
        let name = target.trim().strip_prefix("refs/")?;
        let name = name.strip_prefix("heads/").unwrap_or(name);
        return (!name.is_empty()).then(|| name.to_owned());
    }
    // SHA-1 ids have 40 digits, SHA-256 ids 64.
    let is_commit = head.len() >= 40 && head.bytes().all(|byte| byte.is_ascii_hexdigit());
    is_commit.then(|| head[..SHORT_SHA].to_owned())
}
