//! Real git in temporary folders: a bare repository as "origin", a clone to work in and a
//! second clone that plays another person. Nothing touches the network.

use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use hub_git::{Branch, Error, Git, Timeouts};
use tempfile::TempDir;

fn git(dir: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .args([
            "-c",
            "user.name=test",
            "-c",
            "user.email=test@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "protocol.file.allow=always",
        ])
        .args(args)
        .current_dir(dir)
        // The user's own configuration must not change what the tests see.
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

fn commit(dir: &Path, file: &str, content: &str) {
    fs::write(dir.join(file), content).unwrap();
    git(dir, &["add", "."]);
    git(dir, &["commit", "-m", file]);
}

struct Fixture {
    _dir: TempDir,
    work: PathBuf,
    other: PathBuf,
}

/// `origin` has `main` with one commit; `work` and `other` are clones of it.
fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().canonicalize().unwrap();
    let origin = base.join("origin.git");
    fs::create_dir(&origin).unwrap();
    git(&origin, &["init", "--bare", "-b", "main"]);

    let seed = base.join("seed");
    fs::create_dir(&seed).unwrap();
    git(&seed, &["init", "-b", "main"]);
    commit(&seed, "first", "1");
    git(&seed, &["push", origin.to_str().unwrap(), "main"]);

    let clone = |name: &str| {
        git(&base, &["clone", origin.to_str().unwrap(), name]);
        base.join(name)
    };
    let work = clone("work");
    let other = clone("other");
    Fixture {
        _dir: dir,
        work,
        other,
    }
}

fn names(branches: &[Branch]) -> Vec<(&str, bool, bool)> {
    branches
        .iter()
        .map(|branch| (branch.name.as_str(), branch.remote, branch.current))
        .collect()
}

#[tokio::test]
async fn status_tells_clean_from_changed_and_untracked() {
    let fixture = fixture();
    let hub = Git::new();
    let status = hub.status(&fixture.work).await.unwrap();
    assert_eq!(status.branch, "main");
    assert!(!status.detached);
    assert_eq!(status.upstream.as_deref(), Some("origin/main"));
    assert_eq!((status.ahead, status.behind, status.changes), (0, 0, 0));

    fs::write(fixture.work.join("first"), "changed").unwrap();
    assert_eq!(hub.status(&fixture.work).await.unwrap().changes, 1);
    fs::write(fixture.work.join("untracked"), "new").unwrap();
    assert_eq!(hub.status(&fixture.work).await.unwrap().changes, 2);
}

#[tokio::test]
async fn ahead_and_behind_follow_the_last_fetch() {
    let fixture = fixture();
    let hub = Git::new();
    commit(&fixture.work, "mine", "1");
    commit(&fixture.other, "theirs", "1");
    git_push(&fixture.other);

    let before = hub.status(&fixture.work).await.unwrap();
    assert_eq!((before.ahead, before.behind), (1, 0));
    let after = hub.fetch(&fixture.work).await.unwrap();
    assert_eq!((after.ahead, after.behind), (1, 1));
}

fn git_push(dir: &Path) {
    git(dir, &["push", "origin", "main"]);
}

#[tokio::test]
async fn a_detached_head_shows_the_start_of_its_commit() {
    let fixture = fixture();
    let sha = git(&fixture.work, &["rev-parse", "HEAD"]);
    git(&fixture.work, &["checkout", "--detach"]);
    let status = Git::new().status(&fixture.work).await.unwrap();
    assert!(status.detached);
    assert_eq!(status.branch, sha[..7]);
    assert_eq!(status.upstream, None);
}

#[tokio::test]
async fn head_is_the_full_id_of_the_commit_and_moves_with_a_pull() {
    let fixture = fixture();
    let hub = Git::new();
    let first = git(&fixture.work, &["rev-parse", "HEAD"]);
    assert_eq!(hub.head(&fixture.work).await, Ok(first.clone()));

    commit(&fixture.other, "theirs", "1");
    git_push(&fixture.other);
    hub.pull(&fixture.work).await.unwrap();
    let pulled = git(&fixture.other, &["rev-parse", "HEAD"]);
    assert_ne!(pulled, first);
    assert_eq!(hub.head(&fixture.work).await, Ok(pulled));
}

#[tokio::test]
async fn branches_include_remote_only_ones_and_skip_origin_head() {
    let fixture = fixture();
    git(&fixture.other, &["push", "origin", "HEAD:refs/heads/uat"]);
    git(&fixture.work, &["branch", "local-only"]);
    let hub = Git::new();
    hub.fetch(&fixture.work).await.unwrap();

    let branches = hub.branches(&fixture.work).await.unwrap();
    assert_eq!(
        names(&branches),
        [
            ("local-only", false, false),
            ("main", false, true),
            ("uat", true, false),
        ]
    );
}

#[tokio::test]
async fn checkout_of_a_remote_only_branch_creates_the_tracking_branch() {
    let fixture = fixture();
    git(&fixture.other, &["push", "origin", "HEAD:refs/heads/uat"]);
    let hub = Git::new();
    hub.fetch(&fixture.work).await.unwrap();

    let status = hub.checkout(&fixture.work, "uat").await.unwrap();
    assert_eq!(status.branch, "uat");
    assert_eq!(status.upstream.as_deref(), Some("origin/uat"));
    let branches = hub.branches(&fixture.work).await.unwrap();
    assert_eq!(
        names(&branches),
        [("main", false, false), ("uat", false, true)]
    );
}

#[tokio::test]
async fn checkout_is_refused_for_changes_and_for_unknown_branches() {
    let fixture = fixture();
    git(&fixture.work, &["branch", "other"]);
    let hub = Git::new();

    for name in ["nope", "-c", "--force", "origin/main", "HEAD~1"] {
        let result = hub.checkout(&fixture.work, name).await;
        assert_eq!(result, Err(Error::UnknownBranch(name.to_owned())), "{name}");
    }

    // An untracked file already counts.
    fs::write(fixture.work.join("untracked"), "x").unwrap();
    assert_eq!(
        hub.checkout(&fixture.work, "other").await,
        Err(Error::Dirty)
    );
    assert_eq!(hub.status(&fixture.work).await.unwrap().branch, "main");
}

#[tokio::test]
async fn pull_fast_forwards_only() {
    let fixture = fixture();
    let hub = Git::new();
    commit(&fixture.other, "theirs", "1");
    git_push(&fixture.other);
    hub.fetch(&fixture.work).await.unwrap();

    let status = hub.pull(&fixture.work).await.unwrap();
    assert_eq!((status.ahead, status.behind), (0, 0));
    assert!(fixture.work.join("theirs").exists());

    // Both sides moved on: not a fast-forward.
    commit(&fixture.other, "theirs2", "1");
    git_push(&fixture.other);
    commit(&fixture.work, "mine", "1");
    hub.fetch(&fixture.work).await.unwrap();
    let head = git(&fixture.work, &["rev-parse", "HEAD"]);
    let Err(Error::Failed(message)) = hub.pull(&fixture.work).await else {
        panic!("a diverged pull must fail");
    };
    assert!(!message.is_empty());
    assert_eq!(git(&fixture.work, &["rev-parse", "HEAD"]), head);
}

#[tokio::test]
async fn pull_is_refused_when_dirty_or_without_upstream() {
    let fixture = fixture();
    let hub = Git::new();
    git(&fixture.work, &["switch", "-c", "local"]);
    assert_eq!(hub.pull(&fixture.work).await, Err(Error::NoUpstream));

    fs::write(fixture.work.join("untracked"), "x").unwrap();
    assert_eq!(hub.pull(&fixture.work).await, Err(Error::Dirty));
}

#[tokio::test]
async fn a_second_action_on_the_same_repository_is_busy() {
    let fixture = fixture();
    let hub = Git::new();
    let (first, second) = tokio::join!(hub.fetch(&fixture.work), hub.fetch(&fixture.work));
    assert!(first.is_ok());
    assert_eq!(second, Err(Error::Busy));
    // The lock is released again.
    assert!(hub.fetch(&fixture.work).await.is_ok());
    // Another repository is not held up.
    let (first, second) = tokio::join!(hub.fetch(&fixture.work), hub.fetch(&fixture.other));
    assert!(first.is_ok() && second.is_ok());
}

/// Makes `work` fetch through a "remote" whose ssh command writes its pid to the returned
/// file and then sleeps. Returns that file.
fn sleeping_ssh(fixture: &Fixture) -> PathBuf {
    let dir = fixture.work.parent().unwrap();
    let pid_file = dir.join("ssh.pid");
    let script = dir.join("slow-ssh.sh");
    fs::write(
        &script,
        format!(
            "#!/bin/sh\necho $$ > '{}'\nexec sleep 60\n",
            pid_file.display()
        ),
    )
    .unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    git(
        &fixture.work,
        &["config", "core.sshCommand", script.to_str().unwrap()],
    );
    git(
        &fixture.work,
        &["remote", "set-url", "origin", "ssh://example.invalid/repo"],
    );
    pid_file
}

/// The pid in the file, waiting up to 5 seconds for the file to appear.
async fn wait_for_pid(file: &Path) -> Option<String> {
    for _ in 0..100 {
        if let Ok(text) = fs::read_to_string(file)
            && !text.trim().is_empty()
        {
            return Some(text.trim().to_owned());
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    None
}

fn alive(pid: &str) -> bool {
    Command::new("kill")
        .args(["-0", pid])
        .output()
        .unwrap()
        .status
        .success()
}

#[tokio::test]
async fn a_call_that_takes_too_long_times_out_and_leaves_no_child_behind() {
    let fixture = fixture();
    let pid_file = sleeping_ssh(&fixture);
    let hub = Git::with_timeouts(Timeouts {
        fetch: Duration::from_millis(1500),
        ..Timeouts::default()
    });
    // On a slow machine git may not have reached the ssh command before the timeout;
    // then the call is repeated, so the test needs no long timeout.
    let mut pid = None;
    for _ in 0..4 {
        assert_eq!(hub.fetch(&fixture.work).await, Err(Error::Timeout));
        pid = wait_for_pid(&pid_file).await;
        if pid.is_some() {
            break;
        }
    }
    let pid = pid.expect("the ssh command never started");

    // What git started, not only git itself, is gone.
    for _ in 0..50 {
        if !alive(&pid) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(!alive(&pid), "the ssh child {pid} is still running");
    // A timeout releases the lock.
    assert_eq!(hub.fetch(&fixture.work).await, Err(Error::Timeout));
}

#[tokio::test]
async fn the_ssh_command_of_the_repository_is_used_with_batch_mode() {
    let fixture = fixture();
    let dir = fixture.work.parent().unwrap();
    let log = dir.join("ssh.args");
    let script = dir.join("log-ssh.sh");
    fs::write(
        &script,
        format!("#!/bin/sh\necho \"$@\" > '{}'\nexit 1\n", log.display()),
    )
    .unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    git(
        &fixture.work,
        &["config", "core.sshCommand", script.to_str().unwrap()],
    );
    git(
        &fixture.work,
        &["remote", "set-url", "origin", "ssh://example.invalid/repo"],
    );

    assert!(matches!(
        Git::new().fetch(&fixture.work).await,
        Err(Error::Failed(_))
    ));
    let args = fs::read_to_string(&log).unwrap();
    assert!(args.starts_with("-o BatchMode=yes"), "{args}");
}

#[tokio::test]
async fn a_repository_without_commits_has_a_status() {
    let dir = tempfile::tempdir().unwrap();
    git(dir.path(), &["init", "-b", "main"]);
    let hub = Git::new();
    let status = hub.status(dir.path()).await.unwrap();
    assert_eq!(status.branch, "main");
    assert_eq!((status.upstream, status.changes), (None, 0));
    fs::write(dir.path().join("new"), "x").unwrap();
    assert_eq!(hub.status(dir.path()).await.unwrap().changes, 1);
    assert_eq!(hub.branches(dir.path()).await.unwrap(), []);
}

#[tokio::test]
async fn a_gone_upstream_still_has_a_status_and_pull_reports_gits_error() {
    let fixture = fixture();
    git(&fixture.other, &["push", "origin", "HEAD:refs/heads/feat"]);
    git(&fixture.work, &["fetch"]);
    git(&fixture.work, &["switch", "feat"]);
    git(&fixture.other, &["push", "origin", "--delete", "feat"]);
    git(&fixture.work, &["fetch", "--prune"]);

    let hub = Git::new();
    let status = hub.status(&fixture.work).await.unwrap();
    assert_eq!(status.branch, "feat");
    assert_eq!((status.ahead, status.behind), (0, 0));
    let Err(Error::Failed(message)) = hub.pull(&fixture.work).await else {
        panic!("pulling from a gone upstream must fail");
    };
    assert!(!message.is_empty());
}

#[tokio::test]
async fn a_rename_is_one_change() {
    let fixture = fixture();
    git(&fixture.work, &["mv", "first", "renamed"]);
    assert_eq!(Git::new().status(&fixture.work).await.unwrap().changes, 1);
}

/// A detached worktree of `work` on `origin/main`, next to it.
fn add_worktree(fixture: &Fixture, name: &str) -> PathBuf {
    let path = fixture.work.parent().unwrap().join(name);
    git(
        &fixture.work,
        &[
            "worktree",
            "add",
            "--detach",
            path.to_str().unwrap(),
            "origin/main",
        ],
    );
    path
}

#[tokio::test]
async fn worktrees_are_listed_with_the_main_one_first_from_any_of_them() {
    let fixture = fixture();
    let detached = add_worktree(&fixture, "_wt-1");
    let named = fixture.work.parent().unwrap().join("_wt-2");
    git(
        &fixture.work,
        &["worktree", "add", "-b", "topic", named.to_str().unwrap()],
    );
    let sha = git(&fixture.work, &["rev-parse", "HEAD"]);

    let hub = Git::new();
    let found = hub.worktrees(&fixture.work).await.unwrap();
    let seen: Vec<_> = found
        .iter()
        .map(|w| (&w.path, w.branch.as_deref(), w.detached, w.is_main))
        .collect();
    assert_eq!(
        seen,
        [
            (&fixture.work, Some("main"), false, true),
            (&detached, None, true, false),
            (&named, Some("topic"), false, false),
        ]
    );
    assert!(found.iter().all(|w| w.head == sha[..7]));
    assert!(found.iter().all(|w| !w.locked && !w.prunable));
    assert_eq!(hub.worktrees(&detached).await.unwrap(), found);
}

#[tokio::test]
async fn the_last_commit_time_is_the_one_of_head() {
    let fixture = fixture();
    // Also when signatures are to be shown with every log.
    git(&fixture.work, &["config", "log.showSignature", "true"]);
    let made = git(
        &fixture.work,
        &["log", "-1", "--no-show-signature", "--format=%ct"],
    );
    let path = add_worktree(&fixture, "_wt-1");

    let hub = Git::new();
    assert_eq!(hub.last_commit_at(&path).await, Ok(made.parse().unwrap()));
    // Nothing to give without a commit.
    git(&fixture.work, &["switch", "--orphan", "empty"]);
    assert!(hub.last_commit_at(&fixture.work).await.is_err());
}

#[tokio::test]
async fn a_worktree_is_added_detached_or_on_a_new_branch() {
    let fixture = fixture();
    let base = fixture.work.parent().unwrap();
    // A commit and a branch that only the fetch brings.
    commit(&fixture.other, "second", "2");
    git(&fixture.other, &["push", "origin", "main:uat"]);
    let hub = Git::new();

    let detached = base.join("_wt-1/work");
    hub.add_worktree(&fixture.work, &detached, "origin/uat", None)
        .await
        .unwrap();
    assert!(detached.join("second").exists());
    let named = base.join("_wt-2/work");
    hub.add_worktree(&fixture.work, &named, "origin/uat", Some("topic/a"))
        .await
        .unwrap();

    let listed = hub.worktrees(&fixture.work).await.unwrap();
    let of = |path: &Path| listed.iter().find(|found| found.path == path).unwrap();
    assert!(of(&detached).detached);
    assert_eq!(of(&named).branch.as_deref(), Some("topic/a"));
    // Not tracking the remote base, though git would by default.
    assert_eq!(hub.status(&named).await.unwrap().upstream, None);

    // `topic` is only the start of an existing name, which git itself then refuses.
    let error = hub
        .add_worktree(
            &fixture.work,
            &base.join("_wt-3/work"),
            "main",
            Some("topic"),
        )
        .await;
    assert!(matches!(error, Err(Error::Failed(_))), "{error:?}");
}

#[tokio::test]
async fn a_worktree_is_not_added_over_a_folder_a_branch_or_a_missing_base() {
    let fixture = fixture();
    let base = fixture.work.parent().unwrap();
    let target = base.join("_wt-1/work");
    let hub = Git::new();
    let add = |path: PathBuf, from: &'static str, branch: Option<&'static str>| {
        let (hub, root) = (hub.clone(), fixture.work.clone());
        async move { hub.add_worktree(&root, &path, from, branch).await }
    };
    let text = str::to_owned;

    assert_eq!(
        add(target.clone(), "nothing", None).await,
        Err(Error::UnknownBase(text("nothing")))
    );
    assert_eq!(
        add(target.clone(), "main", Some("main")).await,
        Err(Error::BranchExists(text("main")))
    );
    assert_eq!(
        add(target.clone(), "main", Some("a..b")).await,
        Err(Error::InvalidBranch(text("a..b")))
    );
    assert!(!base.join("_wt-1").exists());

    // Even an empty folder, which git would take.
    fs::create_dir_all(&target).unwrap();
    assert_eq!(
        add(target.clone(), "main", None).await,
        Err(Error::FolderExists(target.display().to_string()))
    );
    // A link that leads nowhere is there too.
    let link = base.join("_wt-1/link");
    symlink(base.join("nowhere"), &link).unwrap();
    assert_eq!(
        add(link.clone(), "main", None).await,
        Err(Error::FolderExists(link.display().to_string()))
    );
    assert_eq!(
        add(fixture.work.join("inside"), "main", None).await,
        Err(Error::InsideCheckout(fixture.work.display().to_string()))
    );
    assert_eq!(hub.worktrees(&fixture.work).await.unwrap().len(), 1);
}

#[tokio::test]
async fn a_new_branch_name_that_already_resolves_is_refused() {
    let fixture = fixture();
    let target = fixture.work.parent().unwrap().join("_wt-1/work");
    git(&fixture.work, &["tag", "v1"]);
    let hub = Git::new();

    for name in ["origin/main", "@", "origin", "v1"] {
        assert_eq!(
            hub.add_worktree(&fixture.work, &target, "main", Some(name))
                .await,
            Err(Error::ResolvingBranch(name.to_owned())),
        );
    }
    assert_eq!(hub.worktrees(&fixture.work).await.unwrap().len(), 1);
}

#[tokio::test]
async fn a_worktree_is_not_added_where_git_still_has_one_registered() {
    let fixture = fixture();
    let base = fixture.work.parent().unwrap();
    let target = base.join("_wt-1/work");
    let hub = Git::new();
    hub.add_worktree(&fixture.work, &target, "main", None)
        .await
        .unwrap();
    // Prunable from now on.
    fs::rename(&target, base.join("moved-away")).unwrap();

    assert_eq!(
        hub.add_worktree(&fixture.work, &target, "main", Some("topic"))
            .await,
        Err(Error::Registered(target.display().to_string())),
    );
    assert_eq!(git(&fixture.work, &["branch", "--list", "topic"]), "");
}

#[tokio::test]
async fn a_failed_add_names_the_branch_it_left_behind() {
    let fixture = fixture();
    let around = fixture.work.parent().unwrap().join("_wt-1");
    // Git makes the branch first and then cannot make the folder.
    fs::create_dir(&around).unwrap();
    fs::set_permissions(&around, fs::Permissions::from_mode(0o500)).unwrap();
    let hub = Git::new();

    let error = hub
        .add_worktree(&fixture.work, &around.join("work"), "main", Some("topic"))
        .await;
    fs::set_permissions(&around, fs::Permissions::from_mode(0o700)).unwrap();

    assert!(
        matches!(&error, Err(Error::BranchLeft { branch, .. }) if branch == "topic"),
        "{error:?}"
    );
    assert_ne!(git(&fixture.work, &["branch", "--list", "topic"]), "");
}

#[tokio::test]
async fn a_clean_worktree_is_removed_with_its_ignored_files() {
    let fixture = fixture();
    commit(&fixture.work, ".gitignore", ".env\n");
    git_push(&fixture.work);
    let path = add_worktree(&fixture, "_wt-1");
    fs::write(path.join(".env"), "SECRET=1").unwrap();

    let hub = Git::new();
    assert_eq!(hub.remove_worktree(&fixture.work, &path, &[]).await, Ok(()));
    assert!(!path.exists());
    assert_eq!(hub.worktrees(&fixture.work).await.unwrap().len(), 1);
}

/// The refusal, after checking that nothing was removed.
async fn refused(fixture: &Fixture, path: &Path) -> Error {
    let hub = Git::new();
    let before = hub.worktrees(&fixture.work).await.unwrap();
    let error = hub
        .remove_worktree(&fixture.work, path, &[])
        .await
        .expect_err("the removal must be refused");
    assert_eq!(hub.worktrees(&fixture.work).await.unwrap(), before);
    error
}

#[tokio::test]
async fn the_main_worktree_is_not_removed() {
    let fixture = fixture();
    let path = add_worktree(&fixture, "_wt-1");
    assert_eq!(refused(&fixture, &fixture.work).await, Error::MainWorktree);
    // Also when asked from another worktree.
    assert_eq!(
        Git::new().remove_worktree(&path, &fixture.work, &[]).await,
        Err(Error::MainWorktree)
    );
}

#[tokio::test]
async fn a_folder_that_is_not_listed_is_not_removed() {
    let fixture = fixture();
    let path = add_worktree(&fixture, "_wt-1");
    // Another repository, the folder around the worktree and a folder that does not exist.
    for unlisted in [fixture.other.clone(), path.join(".."), path.join("nope")] {
        let error = refused(&fixture, &unlisted).await;
        assert!(matches!(error, Error::UnknownWorktree(_)), "{error:?}");
    }
    assert!(fixture.other.exists() && path.exists());
}

#[tokio::test]
async fn a_locked_worktree_is_not_removed() {
    let fixture = fixture();
    let path = add_worktree(&fixture, "_wt-1");
    git(&fixture.work, &["worktree", "lock", path.to_str().unwrap()]);
    assert_eq!(refused(&fixture, &path).await, Error::Locked);
}

#[tokio::test]
async fn a_worktree_with_changes_is_not_removed() {
    let fixture = fixture();
    let path = add_worktree(&fixture, "_wt-1");
    fs::write(path.join("untracked"), "x").unwrap();
    assert_eq!(refused(&fixture, &path).await, Error::Dirty);
    assert!(path.join("untracked").exists());
}

#[tokio::test]
async fn untracked_files_are_kept_even_if_status_is_set_to_hide_them() {
    let fixture = fixture();
    let path = add_worktree(&fixture, "_wt-1");
    git(
        &fixture.work,
        &["config", "status.showUntrackedFiles", "no"],
    );
    fs::write(path.join("untracked"), "x").unwrap();
    let error = refused(&fixture, &path).await;
    assert!(matches!(error, Error::Failed(_)), "{error:?}");
    assert!(path.join("untracked").exists());
}

#[tokio::test]
async fn only_the_links_named_by_the_caller_to_the_main_worktree_are_no_changes() {
    let fixture = fixture();
    // The slash keeps the pattern from matching a link.
    commit(&fixture.work, ".gitignore", "node_modules/\n");
    git_push(&fixture.work);
    let path = add_worktree(&fixture, "_wt-1");
    let modules = fixture.work.join("node_modules");
    fs::create_dir_all(&modules).unwrap();
    fs::write(modules.join("dep.js"), "kept").unwrap();
    let link = path.join("node_modules");
    let named = [PathBuf::from("node_modules")];
    let hub = Git::new();
    let remove = |links: &'static [&str]| {
        let links: Vec<PathBuf> = links.iter().map(PathBuf::from).collect();
        let (hub, root, path) = (hub.clone(), fixture.work.clone(), path.clone());
        async move { hub.remove_worktree(&root, &path, &links).await }
    };

    symlink(&modules, &link).unwrap();
    assert_eq!(remove(&[]).await, Err(Error::Dirty));
    assert_eq!(remove(&["other"]).await, Err(Error::Dirty));

    // A link that leads elsewhere is not the hub's, and is named in the refusal.
    fs::remove_file(&link).unwrap();
    symlink(&fixture.other, &link).unwrap();
    assert_eq!(
        remove(&["node_modules"]).await,
        Err(Error::NotHubLink("node_modules".into()))
    );
    fs::remove_file(&link).unwrap();
    symlink(&modules, &link).unwrap();

    fs::write(path.join("untracked"), "x").unwrap();
    assert_eq!(remove(&["node_modules"]).await, Err(Error::Dirty));

    // Git refuses here after the link was taken away, which must then come back.
    git(
        &fixture.work,
        &["config", "status.showUntrackedFiles", "no"],
    );
    let refused = remove(&["node_modules"]).await;
    assert!(matches!(refused, Err(Error::Failed(_))), "{refused:?}");
    assert_eq!(fs::read_link(&link).unwrap(), modules);

    fs::remove_file(path.join("untracked")).unwrap();
    assert_eq!(
        hub.remove_worktree(&fixture.work, &path, &named).await,
        Ok(())
    );
    assert!(!path.exists());
    assert_eq!(fs::read_to_string(modules.join("dep.js")).unwrap(), "kept");
}

#[tokio::test]
async fn a_path_is_excluded_in_every_worktree_even_with_pattern_characters() {
    let fixture = fixture();
    let path = add_worktree(&fixture, "_wt-1");
    let info = fixture.work.join(".git/info");
    fs::remove_dir_all(&info).unwrap();
    let hub = Git::new();
    let odd = Path::new("[id]/node_modules");

    // Asked from either worktree, the one file of the repository is written.
    hub.exclude(&fixture.work, odd).await.unwrap();
    hub.exclude(&path, odd).await.unwrap();
    assert_eq!(
        fs::read_to_string(info.join("exclude")).unwrap(),
        "/\\[id]/node_modules\n"
    );
    assert!(hub.is_ignored(&path, &path.join(odd)).await.unwrap());
    // Neither what the brackets would match nor the same name deeper down.
    for other in ["i/node_modules", "deeper/[id]/node_modules"] {
        assert!(!hub.is_ignored(&path, &path.join(other)).await.unwrap());
    }
}

#[tokio::test]
async fn a_detached_head_that_no_ref_contains_is_not_removed() {
    let fixture = fixture();
    let path = add_worktree(&fixture, "_wt-1");
    commit(&path, "only-here", "1");
    assert_eq!(refused(&fixture, &path).await, Error::UnreachableHead);

    git(&path, &["branch", "kept"]);
    assert_eq!(
        Git::new().remove_worktree(&fixture.work, &path, &[]).await,
        Ok(())
    );
}

#[tokio::test]
async fn a_worktree_whose_folder_is_gone_is_not_removed() {
    let fixture = fixture();
    let path = add_worktree(&fixture, "_wt-1");
    fs::rename(&path, path.with_extension("moved")).unwrap();
    assert_eq!(refused(&fixture, &path).await, Error::Prunable);
}

#[tokio::test]
async fn a_worktree_with_another_one_inside_is_not_removed() {
    let fixture = fixture();
    commit(&fixture.work, ".gitignore", ".worktrees/\n");
    git_push(&fixture.work);
    let outer = add_worktree(&fixture, "_wt-outer");
    let inner = outer.join(".worktrees/inner");
    git(
        &fixture.work,
        &["worktree", "add", "-b", "inner", inner.to_str().unwrap()],
    );
    fs::write(inner.join("unsaved"), "x").unwrap();
    git(
        &fixture.work,
        &["worktree", "lock", inner.to_str().unwrap()],
    );

    let nested = Error::Nested(inner.display().to_string());
    assert_eq!(refused(&fixture, &outer).await, nested);
    assert!(inner.join("unsaved").exists());

    // The list shows the same reason.
    let hub = Git::new();
    let listed = hub.worktrees(&fixture.work).await.unwrap();
    let row = listed.iter().find(|w| w.path == outer).unwrap();
    assert_eq!(hub.inspect(row, &listed, &[]).await.refusal, Some(nested));
}

#[tokio::test]
async fn a_worktree_inside_is_found_when_git_knows_it_by_a_link() {
    let fixture = fixture();
    commit(&fixture.work, ".gitignore", ".worktrees/\n");
    git_push(&fixture.work);
    let outer = add_worktree(&fixture, "_wt-outer");
    let elsewhere = fixture.work.parent().unwrap().join("elsewhere");
    let inner = elsewhere.join("inner");
    git(
        &fixture.work,
        &["worktree", "add", "--detach", inner.to_str().unwrap()],
    );
    // Moved into the other worktree and linked back: git still lists the old path.
    fs::rename(&elsewhere, outer.join(".worktrees")).unwrap();
    symlink(outer.join(".worktrees"), &elsewhere).unwrap();

    assert_eq!(
        refused(&fixture, &outer).await,
        Error::Nested(inner.display().to_string())
    );
    assert!(inner.exists());
}

#[tokio::test]
async fn a_linked_folder_is_removed_as_a_link_and_its_target_stays() {
    let fixture = fixture();
    commit(&fixture.work, ".gitignore", "node_modules\n");
    git_push(&fixture.work);
    let path = add_worktree(&fixture, "_wt-1");
    let shared = fixture.work.parent().unwrap().join("shared_modules");
    fs::create_dir_all(shared.join("pkg")).unwrap();
    fs::write(shared.join("pkg/index.js"), "kept").unwrap();
    symlink(&shared, path.join("node_modules")).unwrap();

    assert_eq!(
        Git::new().remove_worktree(&fixture.work, &path, &[]).await,
        Ok(())
    );
    assert!(!path.exists());
    assert_eq!(
        fs::read_to_string(shared.join("pkg/index.js")).unwrap(),
        "kept"
    );
}

#[tokio::test]
async fn a_folder_that_is_not_a_repository_fails_with_gits_message() {
    let dir = tempfile::tempdir().unwrap();
    // A parent folder with a repository would make this one a part of it.
    let result = Git::new().status(dir.path()).await;
    let Err(Error::Failed(message)) = result else {
        panic!("expected a failure, got {result:?}");
    };
    assert!(message.contains("not a git repository"), "{message}");
}
