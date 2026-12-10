//! Against a fake `glab`: a script that answers from files next to it. No real GitLab.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::time::Duration;

use hub_tasks::{
    Error, GitLab, Glab, ItemKind, MrRole, MrRoles, Snapshots, Source, TaskItem, now_ms,
};
use serde_json::{Value, json};
use tempfile::TempDir;

const SINCE: u64 = 1_700_000_000_000; // 2023-11-14
const NEW: &str = "2030-01-02T03:04:05.000+07:00";
const LATER: &str = "2030-01-03T03:04:05.000+07:00";
const OLD: &str = "2000-01-01T00:00:00Z";

const SCRIPT: &str = r#"#!/bin/sh
dir=$(dirname "$0")
echo "$* NO_COLOR=$NO_COLOR GLAB_CHECK_UPDATE=$GLAB_CHECK_UPDATE" >> "$dir/calls"
for path; do :; done
case "$path" in
  user) cat "$dir/user.json" ;;
  *"scope=created_by_me&state=opened"*) cat "$dir/open.json" ;;
  *"scope=all&reviewer_username=me&state=opened"*) cat "$dir/review.json" ;;
  *"scope=assigned_to_me&state=opened"*) cat "$dir/assigned.json" ;;
  projects/1/merge_requests/*/notes*) cat "$dir/notes.json" ;;
  projects/1/merge_requests/*)
    [ -e "$dir/mr_${path##*/}.fail" ] && { echo "glab: 403 Forbidden" >&2; exit 1; }
    cat "$dir/mr_${path##*/}.json" 2>/dev/null || echo '{}' ;;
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
        for name in ["open", "review", "assigned", "notes"] {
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

    /// The head pipeline of the merge request `mr(id, ..)`.
    fn pipeline(&self, id: u64, pipeline: u64, status: &str, finished: Option<&str>) {
        let head = json!({"id": pipeline, "status": status, "finished_at": finished});
        self.answer(&format!("mr_{}", id * 10), json!({"head_pipeline": head}));
    }

    fn calls(&self) -> String {
        fs::read_to_string(self.dir.path().join("calls")).unwrap_or_default()
    }

    fn client(&self) -> GitLab {
        let glab = Glab::new(self.program(), Duration::from_secs(10));
        GitLab::new(glab, "gitlab.test")
    }
}

fn mr(id: u64, state: &str, notes: u64) -> Value {
    json!({
        "id": id, "iid": id * 10, "project_id": 1, "title": format!("MR {id}"),
        "state": state, "user_notes_count": notes, "updated_at": NEW,
        "web_url": format!("https://gitlab.test/g/p/-/merge_requests/{id}"),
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
fn comments_are_news_but_my_own_and_system_notes_are_not() {
    let fake = Fake::new(SCRIPT);
    fake.answer("open", json!([mr(1, "opened", 4)]));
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
        ["New comment by AN", "New comment by BOT"]
    );
    let comment = &first.items[0];
    assert_eq!(comment.id, "gitlab:note:gitlab.test:1:10:101");
    assert_eq!(comment.kind, ItemKind::Comment);
    assert_eq!(comment.project, "g/p");
    assert_eq!(comment.actor.as_deref(), Some("AN"));
    assert_eq!(
        comment.url,
        "https://gitlab.test/g/p/-/merge_requests/1#note_101"
    );
    client.refetch(SINCE, &first.snapshots).unwrap();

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
    for filter in [
        "scope=created_by_me",
        "scope=all&reviewer_username=me",
        "scope=assigned_to_me",
    ] {
        let path = format!("merge_requests?{filter}&state=opened&per_page=100 ");
        assert!(calls.contains(&path), "{path}: {calls}");
    }
    // Merged and closed ones are not read.
    assert!(!calls.contains("state=all"), "{calls}");
    assert!(!calls.contains("updated_after"), "{calls}");
}

#[test]
fn a_merge_request_to_review_gets_a_request_a_pipeline_and_comment_rows() {
    let fake = Fake::new(SCRIPT);
    let client = fake.client();
    fake.answer("review", json!([mr(1, "opened", 1)]));
    fake.answer("notes", json!([note(101, "an", false, NEW)]));
    fake.pipeline(1, 7, "failed", Some(NEW));

    let first = client.refetch(SINCE, &Snapshots::default()).unwrap();
    assert_eq!(
        reasons(&first.items),
        ["Review requested", "Pipeline failed", "New comment by AN"]
    );
    let request = &first.items[0];
    assert_eq!(request.kind, ItemKind::Review);
    assert_eq!(request.url, "https://gitlab.test/g/p/-/merge_requests/1");
    assert!(
        first
            .items
            .iter()
            .all(|item| item.role == Some(MrRole::Reviewer))
    );

    fake.answer("notes", json!([]));
    let second = client.refetch(SINCE, &first.snapshots).unwrap();
    assert!(second.items.is_empty());
}

#[test]
fn a_review_request_is_news_again_only_after_it_was_taken_away() {
    let fake = Fake::new(SCRIPT);
    let client = fake.client();
    fake.answer("open", json!([mr(1, "opened", 0)]));
    let first = client.refetch(SINCE, &Snapshots::default()).unwrap();
    assert!(first.items.is_empty());

    fake.answer("review", json!([mr(1, "opened", 0)]));
    let asked = client.refetch(SINCE, &first.snapshots).unwrap();
    assert_eq!(reasons(&asked.items), ["Review requested"]);
    assert_eq!(asked.items[0].role, Some(MrRole::Reviewer));
    assert_eq!(asked.snapshots.merge_requests.len(), 1);

    // Off, it is not asked and nothing is forgotten.
    let off = fake.client().with_roles(MrRoles {
        reviewer: false,
        ..MrRoles::default()
    });
    let unasked = off.refetch(SINCE, &asked.snapshots).unwrap();
    let on_again = client.refetch(SINCE, &unasked.snapshots).unwrap();
    assert!(on_again.items.is_empty());

    // Also for one that is on no list for a while.
    fake.answer("open", json!([]));
    fake.answer("review", json!([]));
    let gone = client.refetch(SINCE, &on_again.snapshots).unwrap();
    fake.answer("review", json!([mr(1, "opened", 0)]));
    let back = client.refetch(SINCE, &gone.snapshots).unwrap();
    assert_eq!(reasons(&back.items), ["Review requested"]);
}

#[test]
fn a_merge_request_on_several_lists_is_read_once() {
    let fake = Fake::new(SCRIPT);
    for list in ["open", "assigned"] {
        fake.answer(list, json!([mr(1, "opened", 0)]));
    }
    fake.answer("review", json!([mr(1, "opened", 0), mr(3, "opened", 0)]));
    fake.pipeline(1, 7, "success", Some(NEW));
    fake.pipeline(3, 8, "success", Some(NEW));

    let fetched = fake.client().refetch(SINCE, &Snapshots::default()).unwrap();
    assert_eq!(
        reasons(&fetched.items),
        [
            "Review requested",
            "Pipeline passed",
            "Review requested",
            "Pipeline passed"
        ]
    );
    // The request is tagged as such; other rows of my own one as authored.
    assert_eq!(fetched.items[0].role, Some(MrRole::Reviewer));
    assert_eq!(fetched.items[1].role, Some(MrRole::Author));
    assert_eq!(
        fetched.snapshots.merge_requests[&1].roles,
        [MrRole::Author, MrRole::Reviewer, MrRole::Assignee].into()
    );
}

#[test]
fn a_role_that_is_off_is_not_asked_for() {
    let fake = Fake::new(SCRIPT);
    fake.answer("assigned", json!([mr(1, "opened", 0)]));
    fake.pipeline(1, 7, "failed", Some(NEW));
    let client = fake.client().with_roles(MrRoles {
        author: false,
        reviewer: false,
        assignee: true,
    });

    let fetched = client.refetch(SINCE, &Snapshots::default()).unwrap();
    assert_eq!(reasons(&fetched.items), ["Pipeline failed"]);
    assert_eq!(fetched.items[0].role, Some(MrRole::Assignee));
    let calls = fake.calls();
    assert!(!calls.contains("created_by_me"), "{calls}");
    assert!(!calls.contains("reviewer_username"), "{calls}");
}

#[test]
fn a_head_pipeline_reaching_a_final_status_is_news_once() {
    let fake = Fake::new(SCRIPT);
    let client = fake.client();
    fake.answer("open", json!([mr(1, "opened", 0)]));
    let mut snapshots = Snapshots::default();
    let mut refetch = |pipeline: u64, status: &str, finished: Option<&str>| {
        fake.pipeline(1, pipeline, status, finished);
        let fetched = client.refetch(SINCE, &snapshots).unwrap();
        snapshots = fetched.snapshots;
        fetched.items
    };

    for status in ["created", "pending", "running"] {
        assert!(refetch(7, status, None).is_empty(), "{status}");
    }
    let passed = refetch(7, "success", Some(NEW));
    assert_eq!(reasons(&passed), ["Pipeline passed"]);
    assert_eq!(passed[0].kind, ItemKind::Pipeline);
    assert_eq!(
        passed[0].id,
        format!("gitlab:pipeline:gitlab.test:1:7:success:{NEW}")
    );
    assert_eq!(
        passed[0].url,
        "https://gitlab.test/g/p/-/merge_requests/1#pipeline_7"
    );
    assert_eq!(passed[0].title, "MR 1");
    assert!(refetch(7, "success", Some(NEW)).is_empty());

    // Another head pipeline that ends the same way is news again.
    assert_eq!(
        reasons(&refetch(8, "success", Some(NEW))),
        ["Pipeline passed"]
    );
    assert_eq!(
        reasons(&refetch(9, "failed", Some(NEW))),
        ["Pipeline failed"]
    );
    // So is a retry, under an id of its own.
    assert!(refetch(9, "running", None).is_empty());
    let retried = refetch(9, "failed", Some(LATER));
    assert_eq!(
        retried[0].id,
        format!("gitlab:pipeline:gitlab.test:1:9:failed:{LATER}")
    );
    assert_eq!(
        reasons(&refetch(10, "canceled", Some(NEW))),
        ["Pipeline canceled"]
    );
    for status in ["skipped", "manual"] {
        assert!(refetch(11, status, Some(NEW)).is_empty(), "{status}");
    }
}

#[test]
fn a_first_read_pipeline_is_news_only_if_it_finished_since_the_cursor() {
    let fake = Fake::new(SCRIPT);
    let client = fake.client();
    let open: Vec<Value> = [1, 3, 4, 5].map(|id| mr(id, "opened", 0)).into();
    fake.answer("open", json!(open));
    fake.pipeline(1, 7, "success", Some(OLD));
    fake.pipeline(3, 8, "failed", Some(NEW));
    fake.pipeline(4, 9, "running", None);
    fake.pipeline(5, 10, "canceled", None);

    let first = client.refetch(SINCE, &Snapshots::default()).unwrap();
    assert_eq!(reasons(&first.items), ["Pipeline failed"]);
    assert_eq!(first.items[0].title, "MR 3");

    let second = client.refetch(SINCE, &first.snapshots).unwrap();
    assert!(second.items.is_empty());
}

/// Merge request 1 as saved by the code that did not read pipelines.
fn saved_without_pipeline() -> Snapshots {
    serde_json::from_value(json!({
        "mergeRequests": {"1": {
            "state": "opened", "draft": false, "detailedMergeStatus": "mergeable",
            "userNotesCount": 0,
        }},
        "reviewIds": [2],
    }))
    .unwrap()
}

#[test]
fn snapshots_saved_before_pipelines_were_read_still_load() {
    let fake = Fake::new(SCRIPT);
    fake.answer("open", json!([mr(1, "opened", 0)]));
    fake.pipeline(1, 7, "success", Some(OLD));

    let fetched = fake
        .client()
        .refetch(SINCE, &saved_without_pipeline())
        .unwrap();
    assert!(fetched.items.is_empty());
    let pipeline = fetched.snapshots.merge_requests[&1].pipeline.as_ref();
    assert_eq!(pipeline.map(|pipeline| pipeline.id), Some(7));
}

#[test]
fn an_old_snapshot_gets_a_row_for_a_pipeline_finished_since_the_cursor() {
    let fake = Fake::new(SCRIPT);
    fake.answer("open", json!([mr(1, "opened", 0)]));
    fake.pipeline(1, 7, "success", Some(NEW));

    let fetched = fake
        .client()
        .refetch(SINCE, &saved_without_pipeline())
        .unwrap();
    assert_eq!(reasons(&fetched.items), ["Pipeline passed"]);
}

#[test]
fn a_known_pipeline_is_news_again_only_when_its_status_changes() {
    let fake = Fake::new(SCRIPT);
    let client = fake.client();
    fake.answer("open", json!([mr(1, "opened", 0)]));
    fake.pipeline(1, 7, "failed", Some(NEW));
    let first = client.refetch(SINCE, &Snapshots::default()).unwrap();

    // A retry that started and ended between two refetches is not noticed.
    fake.pipeline(1, 7, "failed", Some(LATER));
    let second = client.refetch(SINCE, &first.snapshots).unwrap();
    assert!(second.items.is_empty());

    fake.pipeline(1, 7, "success", Some(LATER));
    let third = client.refetch(SINCE, &second.snapshots).unwrap();
    assert_eq!(reasons(&third.items), ["Pipeline passed"]);
}

#[test]
fn a_merge_request_that_cannot_be_read_keeps_its_pipeline_and_spares_the_rest() {
    let fake = Fake::new(SCRIPT);
    let client = fake.client();
    fake.answer("open", json!([mr(1, "opened", 0), mr(3, "opened", 0)]));
    fake.pipeline(1, 7, "running", None);
    fake.pipeline(3, 8, "running", None);
    let first = client.refetch(SINCE, &Snapshots::default()).unwrap();

    let failure = fake.dir.path().join("mr_10.fail");
    fs::write(&failure, "").unwrap();
    fake.pipeline(1, 7, "success", Some(NEW));
    fake.pipeline(3, 8, "failed", Some(NEW));
    fake.answer("notes", json!([note(101, "an", false, NEW)]));
    let second = client.refetch(SINCE, &first.snapshots).unwrap();
    assert_eq!(
        reasons(&second.items),
        ["Pipeline failed", "New comment by AN", "New comment by AN"]
    );
    assert_eq!(second.items[0].title, "MR 3");
    assert_eq!(
        second.snapshots.merge_requests[&1],
        first.snapshots.merge_requests[&1]
    );

    fs::rename(&failure, fake.dir.path().join("mr_10.recovered")).unwrap();
    fake.answer("notes", json!([]));
    let third = client.refetch(SINCE, &second.snapshots).unwrap();
    assert_eq!(reasons(&third.items), ["Pipeline passed"]);
    assert_eq!(third.items[0].title, "MR 1");
}

#[test]
fn an_answer_without_a_head_pipeline_keeps_what_was_known() {
    let fake = Fake::new(SCRIPT);
    let client = fake.client();
    fake.answer("open", json!([mr(1, "opened", 0)]));
    fake.pipeline(1, 7, "success", Some(NEW));
    let first = client.refetch(SINCE, &Snapshots::default()).unwrap();

    fake.answer("mr_10", json!({"head_pipeline": null}));
    let second = client.refetch(SINCE, &first.snapshots).unwrap();
    assert!(second.items.is_empty());
    assert_eq!(second.snapshots, first.snapshots);
}

#[test]
fn a_changed_note_count_reads_the_notes_even_without_a_newer_time() {
    let fake = Fake::new(SCRIPT);
    let client = fake.client();
    let after_all = 4_000_000_000_000;
    fake.answer("open", json!([mr(1, "opened", 1)]));
    let before = client.refetch(after_all, &Snapshots::default()).unwrap();
    assert!(!fake.calls().contains("/notes"));

    fake.answer("open", json!([mr(1, "opened", 2)]));
    client.refetch(after_all, &before.snapshots).unwrap();
    assert!(
        fake.calls()
            .contains("projects/1/merge_requests/10/notes?sort=desc&order_by=created_at")
    );
}

/// `mr`, but last updated before every cursor used here.
fn untouched(notes: u64) -> Value {
    let mut value = mr(1, "opened", notes);
    value["updated_at"] = json!(OLD);
    value
}

#[test]
fn my_open_merge_requests_are_compared_even_when_their_time_did_not_move() {
    let fake = Fake::new(SCRIPT);
    let client = fake.client();
    fake.answer("open", json!([untouched(0)]));
    fake.pipeline(1, 7, "running", None);
    let first = client.refetch(SINCE, &Snapshots::default()).unwrap();
    assert!(first.items.is_empty());
    assert!(!fake.calls().contains("/notes"));

    fake.answer("open", json!([untouched(1)]));
    fake.answer("notes", json!([note(101, "an", false, NEW)]));
    // Without a finish time it is dated when it was noticed.
    fake.pipeline(1, 7, "failed", None);
    let started = now_ms();
    let second = client.refetch(SINCE, &first.snapshots).unwrap();
    assert_eq!(
        reasons(&second.items),
        ["Pipeline failed", "New comment by AN"]
    );
    assert!((started..=now_ms()).contains(&second.items[0].occurred_at));
}

#[test]
fn pages_printed_as_separate_arrays_are_joined() {
    let fake = Fake::new(SCRIPT);
    let pages = format!("[{}][{}]", mr(2, "opened", 0), mr(5, "opened", 0));
    fs::write(fake.dir.path().join("open.json"), pages).unwrap();
    let fetched = fake.client().refetch(SINCE, &Snapshots::default()).unwrap();
    assert_eq!(fetched.snapshots.merge_requests.len(), 2);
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
