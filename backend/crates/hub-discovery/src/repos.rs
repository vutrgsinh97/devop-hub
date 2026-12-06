use std::path::{Path, PathBuf};

use crate::walk::child_dirs;

const MAX_REPO_DEPTH: usize = 4;

/// Lists the Git repositories in `parent`, up to four levels down, sorted by path.
///
/// `parent` is listed too if it is a repository, and is searched either way. A repository
/// found below it is not searched further.
pub fn find_repos(parent: &Path) -> Vec<PathBuf> {
    let mut repos = Vec::new();
    if is_repo(parent) {
        repos.push(parent.to_owned());
    }
    search(parent, 1, &mut repos);
    repos.sort();
    repos
}

fn search(dir: &Path, depth: usize, repos: &mut Vec<PathBuf>) {
    for child in child_dirs(dir) {
        if is_repo(&child) {
            repos.push(child);
        } else if depth < MAX_REPO_DEPTH {
            search(&child, depth + 1, repos);
        }
    }
}

// `.git` is a folder in a normal clone and a file in a worktree or submodule.
fn is_repo(dir: &Path) -> bool {
    dir.join(".git").exists()
}
