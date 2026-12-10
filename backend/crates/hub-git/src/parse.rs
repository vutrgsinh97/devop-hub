//! Reads the output of the git commands in `lib.rs`.

use std::collections::BTreeMap;
use std::path::PathBuf;

use crate::{Branch, GitStatus, Worktree};

const SHORT_SHA: usize = 7;

/// `git status --porcelain=v2 --branch`. `changes` counts its entries: changed, renamed,
/// unmerged and untracked ones, an untracked folder as one.
pub(crate) fn status(output: &str) -> GitStatus {
    let mut status = GitStatus {
        branch: String::new(),
        detached: false,
        upstream: None,
        ahead: 0,
        behind: 0,
        changes: 0,
    };
    let mut oid = "";
    for line in output.lines() {
        if let Some(header) = line.strip_prefix("# ") {
            let (key, value) = header.split_once(' ').unwrap_or((header, ""));
            match key {
                "branch.oid" => oid = value,
                "branch.head" => value.clone_into(&mut status.branch),
                "branch.upstream" => status.upstream = Some(value.to_owned()),
                "branch.ab" => (status.ahead, status.behind) = ahead_behind(value),
                _ => {}
            }
        // Changed, renamed, unmerged and untracked entries; ignored ones start with `!`.
        } else if line.starts_with(['1', '2', 'u', '?']) {
            status.changes += 1;
        }
    }
    if status.branch == "(detached)" {
        status.detached = true;
        status.branch = oid.chars().take(SHORT_SHA).collect();
    }
    status
}

/// `+<ahead> -<behind>`.
fn ahead_behind(value: &str) -> (u32, u32) {
    let number = |part: Option<&str>| {
        part.and_then(|part| part.get(1..))
            .and_then(|digits| digits.parse().ok())
            .unwrap_or(0)
    };
    let mut parts = value.split(' ');
    (number(parts.next()), number(parts.next()))
}

/// `git worktree list --porcelain`: one block of `key value` lines per worktree, the main
/// one first.
pub(crate) fn worktrees(output: &str) -> Vec<Worktree> {
    let mut found: Vec<Worktree> = Vec::new();
    for line in output.lines() {
        let (key, value) = line.split_once(' ').unwrap_or((line, ""));
        if key == "worktree" {
            found.push(Worktree {
                path: PathBuf::from(value),
                head: String::new(),
                branch: None,
                detached: false,
                locked: false,
                initializing: false,
                prunable: false,
                is_main: found.is_empty(),
            });
            continue;
        }
        let Some(worktree) = found.last_mut() else {
            continue;
        };
        match key {
            "HEAD" => worktree.head = value.chars().take(SHORT_SHA).collect(),
            "branch" => {
                let name = value.strip_prefix("refs/heads/").unwrap_or(value);
                worktree.branch = Some(name.to_owned());
            }
            "detached" => worktree.detached = true,
            // Both may be followed by a reason.
            "locked" => {
                worktree.locked = true;
                worktree.initializing = value == "initializing";
            }
            "prunable" => worktree.prunable = true,
            _ => {}
        }
    }
    found
}

/// `git for-each-ref --format=%(HEAD)%(refname)` over `refs/heads` and the remote's refs.
pub(crate) fn branches(output: &str, remote: &str) -> Vec<Branch> {
    let remote_prefix = format!("refs/remotes/{remote}/");
    let mut found = BTreeMap::new();
    for line in output.lines() {
        let current = line.starts_with('*');
        let reference = line.trim_start_matches(['*', ' ']);
        if let Some(name) = reference.strip_prefix("refs/heads/") {
            found.insert(
                name.to_owned(),
                Branch {
                    name: name.to_owned(),
                    remote: false,
                    current,
                },
            );
        } else if let Some(name) = reference.strip_prefix(&remote_prefix)
            && name != "HEAD"
        {
            found.entry(name.to_owned()).or_insert_with(|| Branch {
                name: name.to_owned(),
                remote: true,
                current: false,
            });
        }
    }
    // A name that starts with `-` would pass for an option of `git switch`.
    found.retain(|name, _| !name.starts_with('-'));
    found.into_values().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_counts_changes_and_reads_the_branch_header() {
        let output = "\
# branch.oid 0123456789abcdef
# branch.head main
# branch.upstream origin/main
# branch.ab +2 -3
1 .M N... 100644 100644 100644 a b file
? new.txt
! ignored.txt
u UU N... 1 2 3 4 a b c conflict.txt
";
        assert_eq!(
            status(output),
            GitStatus {
                branch: "main".into(),
                detached: false,
                upstream: Some("origin/main".into()),
                ahead: 2,
                behind: 3,
                changes: 3,
            }
        );
    }

    #[test]
    fn a_detached_head_shows_the_start_of_its_commit() {
        let output = "# branch.oid 0123456789abcdef\n# branch.head (detached)\n";
        let status = status(output);
        assert!(status.detached);
        assert_eq!(status.branch, "0123456");
        assert_eq!(status.upstream, None);
    }

    #[test]
    fn worktrees_are_read_block_by_block() {
        let output = "\
worktree /repo
HEAD 0123456789abcdef
branch refs/heads/feature/x

worktree /repo/with space
HEAD fedcba9876543210
detached
locked kept for later

worktree /gone
HEAD fedcba9876543210
detached
prunable gitdir file points to non-existent location
";
        let found = worktrees(output);
        assert_eq!(
            found[0],
            Worktree {
                path: "/repo".into(),
                head: "0123456".into(),
                branch: Some("feature/x".into()),
                detached: false,
                locked: false,
                initializing: false,
                prunable: false,
                is_main: true,
            }
        );
        assert_eq!(found[1].path, PathBuf::from("/repo/with space"));
        assert!(found[1].detached && found[1].locked && !found[1].is_main);
        assert_eq!(found[1].branch, None);
        assert!(found[2].prunable && !found[2].locked);
        assert_eq!(found.len(), 3);
    }

    #[test]
    fn names_that_start_with_a_dash_are_dropped() {
        let output = " refs/heads/-c\n refs/heads/ok\n refs/remotes/origin/--force\n";
        let found: Vec<_> = branches(output, "origin")
            .into_iter()
            .map(|branch| branch.name)
            .collect();
        assert_eq!(found, ["ok"]);
    }

    #[test]
    fn remote_branches_are_listed_only_without_a_local_one() {
        let output = "\
 refs/heads/b
*refs/heads/a
 refs/remotes/origin/HEAD
 refs/remotes/origin/a
 refs/remotes/origin/feature/x
";
        let names: Vec<_> = branches(output, "origin")
            .into_iter()
            .map(|branch| (branch.name, branch.remote, branch.current))
            .collect();
        assert_eq!(
            names,
            [
                ("a".to_owned(), false, true),
                ("b".to_owned(), false, false),
                ("feature/x".to_owned(), true, false),
            ]
        );
    }
}
