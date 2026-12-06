use std::fs::{self, Permissions};
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::Path;

use hub_discovery::{current_branch, nested_branch};
use tempfile::TempDir;

const SHA: &str = "0123456789abcdef0123456789abcdef01234567";

fn tree(files: &[(&str, &str)]) -> TempDir {
    let root = TempDir::new().unwrap();
    for (path, content) in files {
        let path = root.path().join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }
    root
}

/// The branch of `folder` below `root`, which stands for the home folder.
fn branch(root: &Path, folder: &str) -> Option<String> {
    fs::create_dir_all(root.join(folder)).unwrap();
    current_branch(&root.join(folder), root)
}

#[test]
fn head_gives_the_branch_ref_or_short_commit() {
    for (head, expected) in [
        ("ref: refs/heads/main\n", Some("main")),
        (
            "ref: refs/heads/feature/PROJ-1/login\n",
            Some("feature/PROJ-1/login"),
        ),
        ("ref: refs/remotes/origin/uat\n", Some("remotes/origin/uat")),
        (SHA, Some("0123456")),
        ("ref: refs/heads/\n", None),
        ("ref: elsewhere\n", None),
        ("0123456\n", None),
        ("not a head", None),
        ("", None),
    ] {
        let root = tree(&[("app/.git/HEAD", head)]);

        assert_eq!(branch(root.path(), "app").as_deref(), expected, "{head:?}");
    }
}

#[test]
fn a_folder_inside_a_repository_has_the_nearest_repositorys_branch() {
    let root = tree(&[
        ("mono/.git/HEAD", "ref: refs/heads/main"),
        ("mono/vendor/lib/.git/HEAD", "ref: refs/heads/lib"),
    ]);

    assert_eq!(
        branch(root.path(), "mono/apps/web").as_deref(),
        Some("main")
    );
    assert_eq!(
        branch(root.path(), "mono/vendor/lib/src").as_deref(),
        Some("lib")
    );
}

#[test]
fn a_git_file_leads_to_the_worktrees_head() {
    let root = tree(&[
        ("repo/.git/worktrees/one/HEAD", "ref: refs/heads/one"),
        ("repo/.git/worktrees/two/HEAD", SHA),
        ("one/.git", "gitdir: ../repo/.git/worktrees/one\n"),
        ("broken/.git", "gitdir: ../nowhere\n"),
        ("odd/.git", "something else\n"),
    ]);
    let absolute = format!(
        "gitdir: {}\n",
        root.path().join("repo/.git/worktrees/two").display()
    );
    fs::create_dir(root.path().join("two")).unwrap();
    fs::write(root.path().join("two/.git"), absolute).unwrap();

    assert_eq!(branch(root.path(), "one/src").as_deref(), Some("one"));
    assert_eq!(branch(root.path(), "two").as_deref(), Some("0123456"));
    assert_eq!(branch(root.path(), "broken"), None);
    assert_eq!(branch(root.path(), "odd"), None);
}

#[test]
fn nothing_above_the_home_folder_counts() {
    let outer = tree(&[(".git/HEAD", "ref: refs/heads/outer")]);
    let home = outer.path().join("home");

    assert_eq!(branch(&home, "code/app"), None);

    fs::create_dir(home.join(".git")).unwrap();
    fs::write(home.join(".git/HEAD"), "ref: refs/heads/dotfiles").unwrap();
    assert_eq!(branch(&home, "code/app").as_deref(), Some("dotfiles"));
}

/// The branch shown for the service folder `service` of the source `source`.
fn nested(root: &Path, source: &str, service: &str) -> Option<String> {
    fs::create_dir_all(root.join(service)).unwrap();
    nested_branch(&root.join(service), &root.join(source), root)
}

#[test]
fn a_service_has_a_branch_only_in_another_repository_than_its_source() {
    let root = tree(&[
        ("mono/.git/HEAD", "ref: refs/heads/master"),
        ("mono/analytics/.git/HEAD", "ref: refs/heads/uat"),
        (
            "mono/.git/worktrees/wt/HEAD",
            "ref: refs/heads/feat/#44-app",
        ),
        ("mono/_wt/.git", "gitdir: ../.git/worktrees/wt\n"),
    ]);
    let of = |service| nested(root.path(), "mono", service);

    assert_eq!(of("mono/analytics").as_deref(), Some("uat"));
    assert_eq!(of("mono/analytics/web").as_deref(), Some("uat"));
    assert_eq!(of("mono/_wt").as_deref(), Some("feat/#44-app"));
    assert_eq!(of("mono"), None);
    assert_eq!(of("mono/libs/core"), None);
    // A source that is itself inside the nested repository shares it.
    assert_eq!(
        nested(root.path(), "mono/analytics/web", "mono/analytics/web/api"),
        None
    );
}

#[test]
fn a_service_repository_below_a_source_without_one_counts() {
    let root = tree(&[("code/app/.git/HEAD", SHA)]);

    assert_eq!(
        nested(root.path(), "code", "code/app").as_deref(),
        Some("0123456")
    );
    assert_eq!(nested(root.path(), "code", "code/notes"), None);
    assert_eq!(
        nested_branch(&root.path().join("gone"), root.path(), root.path()),
        None
    );
}

#[test]
fn a_broken_git_entry_is_not_replaced_by_the_outer_repository() {
    let root = tree(&[(".git/HEAD", "ref: refs/heads/outer")]);
    fs::create_dir(root.path().join("moved")).unwrap();
    symlink(root.path().join("nowhere"), root.path().join("moved/.git")).unwrap();
    // A link to itself cannot be followed at all.
    fs::create_dir(root.path().join("looped")).unwrap();
    symlink(".git", root.path().join("looped/.git")).unwrap();

    for folder in ["moved", "moved/src", "looped"] {
        assert_eq!(branch(root.path(), folder), None, "{folder}");
        assert_eq!(nested(root.path(), "", folder), None, "{folder}");
    }

    // A folder that may not be searched may hide a `.git`.
    let locked = root.path().join("locked");
    fs::create_dir(&locked).unwrap();
    fs::set_permissions(&locked, Permissions::from_mode(0o600)).unwrap();
    let found = current_branch(&locked, root.path());
    fs::set_permissions(&locked, Permissions::from_mode(0o700)).unwrap();
    assert_eq!(found, None);
}

#[test]
fn only_a_clean_first_line_of_head_is_used() {
    for (head, expected) in [
        ("ref: refs/heads/main\nsecret", Some("main")),
        ("ref: refs/heads/main\r\nsecret\r\n", Some("main")),
        ("ref: refs/tags/v1\n\nmore", Some("tags/v1")),
        (
            "0123456789abcdef0123456789abcdef01234567\nx",
            Some("0123456"),
        ),
        ("ref: refs/heads/ma\u{1b}[31min", None),
        ("ref: refs/heads/ma\tin", None),
        ("ref: refs/heads/ma\rin", None),
        ("ref: refs/heads/ma\0in\n", None),
        ("ref:\nrefs/heads/main", None),
    ] {
        let root = tree(&[("app/.git/HEAD", head)]);

        assert_eq!(branch(root.path(), "app").as_deref(), expected, "{head:?}");
    }
}

#[test]
fn a_repository_without_a_head_or_a_missing_folder_gives_nothing() {
    let root = tree(&[
        (".git/HEAD", "ref: refs/heads/main"),
        ("empty/.git/config", ""),
    ]);

    // The nearest repository counts, even if it cannot be read.
    assert_eq!(branch(root.path(), "empty"), None);
    assert_eq!(
        current_branch(&root.path().join("missing"), root.path()),
        None
    );
}
