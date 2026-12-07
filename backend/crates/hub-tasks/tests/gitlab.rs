//! Against a fake `glab`: a script that answers from files next to it. No real GitLab.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::time::Duration;

use hub_tasks::{Error, GitLab, Glab, ItemKind, Snapshots, Source, TaskItem, now_ms};
use serde_json::{Value, json};
use tempfile::TempDir;

const SINCE: u64 = 1_700_000_000_000; // 2023-11-14
const NEW: &str = "2030-01-02T03:04:05.000+07:00";
const OLD: &str = "2000-01-01T00:00:00Z";

const SCRIPT: &str = r#"#!/bin/sh
dir=$(dirname "$0")
echo "$* NO_COLOR=$NO_COLOR GLAB_CHECK_UPDATE=$GLAB_CHECK_UPDATE" >> "$dir/calls"
for path; do :; done
case "$path" in
  user) cat "$dir/user.json" ;;
  *"scope=created_by_me&state=opened"*) cat "$dir/open.json" ;;
  *scope=created_by_me*) cat "$dir/created.json" ;;
  *scope=reviews_for_me*) cat "$dir/reviews.json" ;;
  projects/1/merge_requests/*/notes*) cat "$dir/notes.json" ;;
  *) echo "glab: 404 Not Found" >&2; exit 1 ;;
esac
"#;

struct Fake {
    dir: TempDir,
}

impl Fake {
    fn new(script: &str) -> Self {
        let fake = Self {
            dir: tempfile::tempdir().unwrap(),
        };
        fs::write(fake.program(), script).unwrap();
        fs::set_permissions(fake.program(), fs::Permissions::from_mode(0o755)).unwrap();
        fake.answer("user", json!({"username": "me", "name": "Me"}));
        for name in ["created", "open", "reviews", "notes"] {
            fake.answer(name, json!([]));
        }
        fake
    }

    fn program(&self) -> PathBuf {
        self.dir.path().join("glab")
    }

    fn answer(&self, name: &str, body: Value) {
        let path = self.dir.path().join(format!("{name}.json"));
        fs::write(path, body.to_string()).unwrap();
    }

    fn calls(&self) -> String {
        fs::read_to_string(self.dir.path().join("calls")).unwrap_or_default()
    }

    fn client(&self) -> GitLab {
        let glab = Glab::new(self.program(), Duration::from_secs(10));
        GitLab::new(glab, "gitlab.test")
    }
}

fn mr(id: u64, state: &str, draft: bool, status: &str, notes: u64) -> Value {
    json!({
        "id": id, "iid": id * 10, "project_id": 1, "title": format!("MR {id}"),
        "state": state, "draft": draft, "detailed_merge_status": status,
        "user_notes_count": notes, "updated_at": NEW,
        "web_url": format!("https://gitlab.test/g/p/-/merge_requests/{id}"),
        "author": {"username": "an", "name": "An"},
        "references": {"full": format!("g/p!{id}")},
    })
}

fn note(id: u64, username: &str, system: bool, created: &str) -> Value {
    json!({
        "id": id, "system": system, "created_at": created, "body": "text",
        "author": {"username": username, "name": username.to_uppercase()},
    })
}

fn reasons(items: &[TaskItem]) -> Vec<&str> {
    items.iter().map(|item| item.reason.as_str()).collect()
}

#[test]
fn review_requests_and_comments_are_news_but_my_own_and_system_notes_are_not() {
    let fake = Fake::new(SCRIPT);
    fake.answer("created", json!([mr(1, "opened", false, "mergeable", 4)]));
    fake.answer("reviews", json!([mr(2, "opened", false, "mergeable", 0)]));
    fake.answer(
        "notes",
        json!([
            note(101, "an", false, NEW),
            note(102, "me", false, NEW),
            note(103, "an", true, NEW),
            note(104, "bot", false, NEW),
            note(105, "an", false, OLD),
        ]),
    );
    let client = fake.client();

    let first = client.refetch(SINCE, &Snapshots::default()).unwrap();
    assert_eq!(
        reasons(&first.items),
        [
            "Review requested",
            "New comment by AN",
            "New comment by BOT"
        ]
    );
    let review = &first.items[0];
    assert_eq!(review.id, "gitlab:review:gitlab.test:2");
    assert_eq!(review.kind, ItemKind::Review);
    assert_eq!(review.project, "g/p");
    assert_eq!(review.actor.as_deref(), Some("An"));
    let comment = &first.items[1];
    assert_eq!(comment.id, "gitlab:note:gitlab.test:1:10:101");
    assert_eq!(
        comment.url,
        "https://gitlab.test/g/p/-/merge_requests/1#note_101"
    );
    assert!(first.snapshots.review_ids.contains(&2));
    assert_eq!(first.snapshots.merge_requests.len(), 2);

    // The same review request is not news twice.
    let second = client.refetch(SINCE, &first.snapshots).unwrap();
    assert!(
        second
            .items
            .iter()
            .all(|item| item.kind != ItemKind::Review)
    );

    let calls = fake.calls();
    assert_eq!(
        calls.lines().filter(|line| line.contains(" user ")).count(),
        1,
        "the user name is asked once: {calls}"
    );
    for line in calls.lines() {
        assert!(
            line.starts_with("api --hostname gitlab.test --paginate --output json "),
            "{line}"
        );
        assert!(
            line.ends_with("NO_COLOR=1 GLAB_CHECK_UPDATE=false"),
            "{line}"
        );
    }
    assert!(calls.contains(
        "merge_requests?scope=created_by_me&state=all&updated_after=2023-11-14T22:13:20Z&per_page=100"
    ));
    assert!(calls.contains("merge_requests?scope=created_by_me&state=opened&per_page=100 "));
}

#[test]
fn changes_of_state_draft_and_merge_status_are_news() {
    let fake = Fake::new(SCRIPT);
    let client = fake.client();
    fake.answer(
        "created",
        json!([
            mr(1, "opened", true, "draft_status", 0),
            mr(3, "opened", false, "mergeable", 0),
            mr(4, "opened", false, "mergeable", 0),
        ]),
    );
    // Notes of merge request 3 and 4 are not served by the fake: ask from after them.
    let after_all = 4_000_000_000_000;
    let before = client.refetch(after_all, &Snapshots::default()).unwrap();
    assert!(before.items.is_empty(), "first sight is not a change");

    fake.answer(
        "created",
        json!([
            mr(1, "opened", false, "mergeable", 0),
            mr(3, "merged", false, "not_open", 0),
            mr(4, "opened", false, "need_rebase", 0),
        ]),
    );
    let after = client.refetch(after_all, &before.snapshots).unwrap();
    assert_eq!(
        reasons(&after.items),
        ["Draft off, Mergeable", "Merged", "Needs rebase"]
    );
    assert_eq!(
        after.items[1].id,
        format!("gitlab:status:gitlab.test:3:{NEW}:merged:false:not_open")
    );
    assert!(after.items.iter().all(|item| item.kind == ItemKind::Status));
}

#[test]
fn a_changed_note_count_reads_the_notes_even_without_a_newer_time() {
    let fake = Fake::new(SCRIPT);
    let client = fake.client();
    let after_all = 4_000_000_000_000;
    fake.answer("created", json!([mr(1, "opened", false, "mergeable", 1)]));
    let before = client.refetch(after_all, &Snapshots::default()).unwrap();
    assert!(!fake.calls().contains("/notes"));

    fake.answer("created", json!([mr(1, "opened", false, "mergeable", 2)]));
    client.refetch(after_all, &before.snapshots).unwrap();
    assert!(
        fake.calls()
            .contains("projects/1/merge_requests/10/notes?sort=desc&order_by=created_at")
    );
}

/// `mr`, but last updated before every cursor used here.
fn untouched(status: &str, notes: u64) -> Value {
    let mut value = mr(1, "opened", false, status, notes);
    value["updated_at"] = json!(OLD);
    value
}

#[test]
fn my_open_merge_requests_are_compared_even_when_their_time_did_not_move() {
    let fake = Fake::new(SCRIPT);
    let client = fake.client();
    fake.answer("open", json!([untouched("mergeable", 0)]));
    let first = client.refetch(SINCE, &Snapshots::default()).unwrap();
    assert!(first.items.is_empty());
    assert!(!fake.calls().contains("/notes"));

    fake.answer("open", json!([untouched("need_rebase", 1)]));
    fake.answer("notes", json!([note(101, "an", false, NEW)]));
    let started = now_ms();
    let second = client.refetch(SINCE, &first.snapshots).unwrap();
    assert_eq!(
        reasons(&second.items),
        ["Needs rebase", "New comment by AN"]
    );
    // Dated when it was noticed, not with the old `updated_at`, which stays in the id.
    assert!((started..=now_ms()).contains(&second.items[0].occurred_at));
    assert_eq!(
        second.items[0].id,
        format!("gitlab:status:gitlab.test:1:{OLD}:opened:false:need_rebase")
    );

    fake.answer("open", json!([untouched("conflict", 1)]));
    let third = client.refetch(SINCE, &second.snapshots).unwrap();
    assert_eq!(reasons(&third.items), ["Has conflicts"]);
    assert_ne!(second.items[0].id, third.items[0].id);
}

#[test]
fn a_merge_or_close_since_the_cursor_is_news_even_for_one_never_seen() {
    let fake = Fake::new(SCRIPT);
    let ended = |id, state: &str, field: &str, at: &str| {
        let mut value = mr(id, state, false, "not_open", 0);
        value[field] = json!(at);
        value
    };
    fake.answer(
        "created",
        json!([
            ended(1, "merged", "merged_at", NEW),
            ended(3, "closed", "closed_at", NEW),
            ended(4, "merged", "merged_at", OLD),
            ended(5, "closed", "closed_at", OLD),
        ]),
    );
    let client = fake.client();

    let first = client.refetch(SINCE, &Snapshots::default()).unwrap();
    assert_eq!(reasons(&first.items), ["Merged", "Closed"]);
    assert!(first.items.iter().all(|item| item.kind == ItemKind::Status));

    let second = client.refetch(SINCE, &first.snapshots).unwrap();
    assert!(second.items.is_empty());
}

#[test]
fn only_an_open_merge_request_asks_for_a_review() {
    let fake = Fake::new(SCRIPT);
    fake.answer(
        "reviews",
        json!([
            mr(2, "merged", false, "not_open", 0),
            mr(3, "closed", false, "not_open", 0),
            mr(4, "locked", false, "not_open", 0),
            mr(5, "opened", false, "mergeable", 0),
        ]),
    );
    let fetched = fake.client().refetch(SINCE, &Snapshots::default()).unwrap();
    assert_eq!(reasons(&fetched.items), ["Review requested"]);
    assert_eq!(fetched.items[0].title, "MR 5");
    assert!(fetched.snapshots.review_ids.iter().eq([&5]));
}

#[test]
fn a_merge_status_still_being_checked_is_not_news() {
    let fake = Fake::new(SCRIPT);
    let client = fake.client();
    let after_all = 4_000_000_000_000;
    let mut snapshots = Snapshots::default();
    let mut refetch = |first: &str, second: &str| {
        fake.answer(
            "created",
            json!([
                mr(1, "opened", false, first, 0),
                mr(3, "opened", false, second, 0),
            ]),
        );
        let fetched = client.refetch(after_all, &snapshots).unwrap();
        snapshots = fetched.snapshots;
        let found: Vec<(String, String)> = fetched
            .items
            .into_iter()
            .map(|item| (item.title, item.reason))
            .collect();
        found
    };

    // The second one is first seen while being checked.
    assert!(refetch("mergeable", "checking").is_empty());
    for transient in ["checking", "unchecked", "preparing"] {
        assert!(refetch(transient, "mergeable").is_empty(), "{transient}");
    }
    assert_eq!(
        refetch("need_rebase", "mergeable"),
        [("MR 1".to_owned(), "Needs rebase".to_owned())]
    );
}

#[test]
fn pages_printed_as_separate_arrays_are_joined() {
    let fake = Fake::new(SCRIPT);
    let pages = format!(
        "[{}][{}]",
        mr(2, "opened", false, "mergeable", 0),
        mr(5, "opened", false, "mergeable", 0)
    );
    fs::write(fake.dir.path().join("reviews.json"), pages).unwrap();
    let fetched = fake.client().refetch(SINCE, &Snapshots::default()).unwrap();
    assert_eq!(fetched.items.len(), 2);
}

#[test]
fn a_missing_failing_or_hanging_glab_is_explained() {
    let message = |client: GitLab| match client.refetch(SINCE, &Snapshots::default()) {
        Err(Error::Fetch(message)) => message,
        other => panic!("{other:?}"),
    };

    let missing = Glab::new("/nonexistent/glab", Duration::from_secs(1));
    assert!(message(GitLab::new(missing, "gitlab.test")).contains("glab was not found"));

    let failing = Fake::new("#!/bin/sh\necho 'glab: 401 Unauthorized' >&2\nexit 1\n");
    let text = message(failing.client());
    assert!(text.contains("401 Unauthorized"), "{text}");
    assert!(
        text.contains("glab auth status --hostname gitlab.test"),
        "{text}"
    );

    let hanging = Fake::new("#!/bin/sh\nsleep 30\n");
    let glab = Glab::new(hanging.program(), Duration::from_millis(200));
    assert_eq!(message(GitLab::new(glab, "gitlab.test")), "glab timed out");

    let garbled = Fake::new("#!/bin/sh\necho '<html>'\n");
    assert!(message(garbled.client()).contains("unexpected answer"));
}
