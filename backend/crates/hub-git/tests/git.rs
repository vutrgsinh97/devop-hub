//! Real git in temporary folders: a bare repository as "origin", a clone to work in and a
//! second clone that plays another person. Nothing touches the network.

use std::fs;
use std::os::unix::fs::PermissionsExt;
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
