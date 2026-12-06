use std::fs;
use std::path::PathBuf;

use hub_discovery::find_repos;
use tempfile::TempDir;

/// A temp folder containing a `.git` folder in each of `repos`; `""` is the folder itself.
fn tree(repos: &[&str]) -> TempDir {
    let root = TempDir::new().unwrap();
    for repo in repos {
        fs::create_dir_all(root.path().join(repo).join(".git")).unwrap();
    }
    root
}

fn found(root: &TempDir) -> Vec<PathBuf> {
    find_repos(root.path())
}

fn below(root: &TempDir, paths: &[&str]) -> Vec<PathBuf> {
    paths.iter().map(|path| root.path().join(path)).collect()
}

#[test]
fn repos_are_found_down_to_depth_four_and_sorted() {
    let root = tree(&[
        "tools",
        "applications/group/app/service",
        "applications/group/lib",
        "a/b/c/d/too-deep",
    ]);

    assert_eq!(
        found(&root),
        below(
            &root,
            &[
                "applications/group/app/service",
                "applications/group/lib",
                "tools"
            ]
        )
    );
}

#[test]
fn depth_five_is_ignored() {
    let root = tree(&["a/b/c/d/e"]);

    assert!(found(&root).is_empty());
}

#[test]
fn a_parent_that_is_a_repo_is_listed_first_and_still_searched() {
    let root = tree(&["", "cicd", "applications/group/team/app"]);

    assert_eq!(
        found(&root),
        [
            root.path().to_owned(),
            root.path().join("applications/group/team/app"),
            root.path().join("cicd"),
        ]
    );
}

#[test]
fn a_repo_below_the_parent_is_not_searched() {
    let root = tree(&["app", "app/vendor/inner"]);

    assert_eq!(found(&root), below(&root, &["app"]));
}

#[test]
fn dependency_output_and_hidden_folders_are_skipped() {
    let root = tree(&[
        "node_modules/dep",
        "target/out",
        "web/dist/site",
        "build",
        "web/out",
        "coverage/report",
        ".hidden/repo",
        // The parent is a repo; what lies inside its `.git` is not one.
        "",
        ".git/modules/sub",
    ]);

    assert_eq!(found(&root), [root.path().to_owned()]);
}

#[test]
fn a_git_file_marks_a_worktree() {
    let root = TempDir::new().unwrap();
    let worktree = root.path().join("_wt/service");
    fs::create_dir_all(&worktree).unwrap();
    fs::write(worktree.join(".git"), "gitdir: /elsewhere\n").unwrap();

    assert_eq!(found(&root), [worktree]);
}

#[test]
fn symlinked_folders_are_not_followed() {
    let outside = tree(&["repo"]);
    let root = TempDir::new().unwrap();
    std::os::unix::fs::symlink(outside.path(), root.path().join("link")).unwrap();

    assert!(found(&root).is_empty());
}

#[test]
fn missing_parent_gives_nothing() {
    let root = TempDir::new().unwrap();

    assert!(find_repos(&root.path().join("missing")).is_empty());
}
