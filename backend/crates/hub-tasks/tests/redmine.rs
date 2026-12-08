//! Against a fake Redmine on a random loopback port. No real server is contacted.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use hub_tasks::{Error, ItemKind, ParentIssue, Redmine, Reread, Snapshots, Source, check_token};
use serde_json::{Value, json};

const SINCE: u64 = 1_700_000_000_000; // 2023-11-14
const NEW: &str = "2030-01-02T03:04:05Z";
const OLD: &str = "2000-01-01T00:00:00Z";
const TOKEN: &str = "test-token";

struct Server {
    url: String,
    /// Request targets, each with the token header it came with.
    requests: Arc<Mutex<Vec<(String, String)>>>,
}

/// Serves until the test process ends.
fn serve(answer: impl Fn(&str) -> (u16, Value) + Send + 'static) -> Server {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let requests = Arc::new(Mutex::new(Vec::new()));
    let seen = requests.clone();
    thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut lines = BufReader::new(stream.try_clone().unwrap()).lines();
            let first = lines.next().unwrap().unwrap();
            let target = first.split(' ').nth(1).unwrap().to_owned();
            let mut token = String::new();
            for line in lines {
                let line = line.unwrap();
                if line.is_empty() {
                    break;
                }
                if let Some((name, value)) = line.split_once(':')
                    && name.eq_ignore_ascii_case("x-redmine-api-key")
                {
                    token = value.trim().to_owned();
                }
            }
            let (status, body) = answer(&target);
            seen.lock().unwrap().push((target, token));
            let body = body.to_string();
            let response = format!(
                "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\n\
                 Location: http://127.0.0.1:9/\r\nContent-Length: {}\r\n\
                 Connection: close\r\n\r\n{body}",
                body.len()
            );
            stream.write_all(response.as_bytes()).unwrap();
        }
    });
    Server { url, requests }
}

fn issue(id: u64, created: &str) -> Value {
    json!({
        "id": id, "subject": format!("Issue {id}"), "created_on": created,
        "updated_on": NEW, "project": {"id": 1, "name": "Shop"},
        "author": {"id": 8, "name": "Binh"},
    })
}

fn journal(id: u64, user: u64, notes: &str, status: Option<&str>, created: &str) -> Value {
    let details: Vec<Value> = status
        .map(|new| json!({"property": "attr", "name": "status_id", "old_value": "1", "new_value": new}))
        .into_iter()
        .collect();
    json!({
        "id": id, "user": {"id": user, "name": format!("User {user}")},
        "notes": notes, "created_on": created, "details": details,
    })
}

fn page(issues: Vec<Value>, total: usize) -> Value {
    json!({"issues": issues, "total_count": total, "limit": 100, "offset": 0})
}

fn fake(target: &str) -> (u16, Value) {
    let path = target.split('?').next().unwrap();
    let body = match path {
        "/users/current.json" => json!({"user": {"id": 5, "login": "me"}}),
        "/issue_statuses.json" => json!({"issue_statuses": [{"id": 2, "name": "Resolved"}]}),
        // Two pages of assigned issues, and one issue that two relations return.
        "/issues.json" if target.contains("assigned_to_id=me") => {
            if target.ends_with("offset=0") {
                page(vec![issue(1, OLD)], 2)
            } else {
                page(vec![issue(2, NEW)], 2)
            }
        }
        "/issues.json" if target.contains("author_id=me") => page(vec![issue(1, OLD)], 1),
        "/issues.json" => page(Vec::new(), 0),
        "/issues/1.json" => json!({"issue": {"id": 1, "subject": "Issue 1", "created_on": OLD,
            "project": {"id": 1, "name": "Shop"}, "author": {"id": 8, "name": "Binh"},
            "journals": [
            journal(11, 8, "Please check", Some("2"), NEW),
            journal(12, 5, "My own answer", Some("2"), NEW),
            journal(13, 8, "Long ago", None, OLD),
            journal(14, 9, "", Some("7"), NEW),
        ]}}),
        "/issues/2.json" => json!({"issue": {"id": 2, "journals": []}}),
        _ => return (404, json!({})),
    };
    (200, body)
}

fn client(url: &str) -> Redmine {
    Redmine::new(url, TOKEN, Duration::from_secs(10))
}

#[test]
fn new_issues_and_status_changes_are_news_but_my_own_journals_are_not() {
    let server = serve(fake);
    let fetched = client(&server.url)
        .refetch(SINCE, &Snapshots::default())
        .unwrap();

    let found: Vec<(&str, &str)> = fetched
        .items
        .iter()
        .map(|item| (item.id.as_str(), item.reason.as_str()))
        .collect();
    // Ids name the server, so another one with the same numbers never collides.
    let id = |kind: &str, number: u64| format!("redmine:{kind}:{}:{number}", server.url);
    assert_eq!(
        found,
        [
            (id("status", 11).as_str(), "Status → Resolved"),
            (id("status", 14).as_str(), "Status → #7"),
            (id("issue", 2).as_str(), "New issue"),
        ]
    );
    // Notes are not items: the issue carries their ids and authors, without mine and
    // empty ones.
    assert_eq!(
        fetched.issues[0].note_authors,
        BTreeMap::from([(11, "User 8".to_owned()), (13, "User 8".to_owned())])
    );
    assert_eq!(fetched.issues[0].seen_before, 13);
    assert!(fetched.issues[1].note_authors.is_empty());
    let new_issue = &fetched.items[2];
    assert_eq!(new_issue.kind, ItemKind::Issue);
    assert_eq!(new_issue.title, "Issue 2");
    assert_eq!(new_issue.project, "Shop");
    assert_eq!(new_issue.actor.as_deref(), Some("Binh"));
    assert_eq!(new_issue.url, format!("{}/issues/2", server.url));

    let requests = server.requests.lock().unwrap();
    assert!(requests.iter().all(|(_, token)| token == TOKEN));
    assert!(requests.iter().all(|(target, _)| !target.contains(TOKEN)));
    for relation in ["assigned_to_id", "author_id", "watcher_id"] {
        let query = format!(
            "/issues.json?{relation}=me&status_id=*&updated_on=%3E%3D2023-11-14T22:13:20Z&limit=100&offset=0"
        );
        assert!(
            requests.iter().any(|(target, _)| *target == query),
            "{query}"
        );
    }
    let detail = "/issues/1.json?include=journals";
    assert_eq!(
        requests
            .iter()
            .filter(|(target, _)| target == detail)
            .count(),
        1
    );
}

/// An old issue assigned to different people, and a new one that I wrote.
fn assignments(target: &str) -> (u16, Value) {
    let assigned = |id: u64, user: u64, to: &str| {
        json!({
            "id": id, "user": {"id": user, "name": format!("User {user}")},
            "notes": "", "created_on": NEW,
            "details": [{"property": "attr", "name": "assigned_to_id", "new_value": to}],
        })
    };
    let mut mine = issue(2, NEW);
    mine["author"] = json!({"id": 5, "name": "Me"});
    let body = match target.split('?').next().unwrap() {
        "/issues.json" => page(vec![issue(1, OLD), mine], 2),
        "/issues/1.json" => json!({"issue": {"journals": [
            assigned(21, 8, "5"),
            assigned(22, 8, "9"),
            assigned(23, 5, "5"),
        ]}}),
        "/issues/2.json" => json!({"issue": {"journals": []}}),
        _ => return fake(target),
    };
    (200, body)
}

#[test]
fn an_issue_assigned_to_me_is_news_but_one_i_created_is_not() {
    let server = serve(assignments);
    let fetched = client(&server.url)
        .refetch(SINCE, &Snapshots::default())
        .unwrap();

    let [item] = fetched.items.as_slice() else {
        panic!("{:?}", fetched.items);
    };
    assert_eq!(item.id, format!("redmine:assigned:{}:21", server.url));
    assert_eq!(item.reason, "Assigned to you");
    assert_eq!(item.kind, ItemKind::Issue);
    assert_eq!(item.title, "Issue 1");
    assert_eq!(item.actor.as_deref(), Some("User 8"));
}

fn known_parent(id: u64, subject: &str, tracker: Option<&str>) -> ParentIssue {
    ParentIssue {
        id,
        subject: subject.to_owned(),
        tracker: tracker.map(str::to_owned),
    }
}

/// 150 changed issues, each under its own parent; issue 1 under issue 2, and the
/// server does not show parent 1000.
fn family(target: &str) -> (u16, Value) {
    let path = target.split('?').next().unwrap();
    if target.contains("issue_id=") {
        let ids = target.split("issue_id=").nth(1).unwrap();
        let found: Vec<Value> = ids
            .split('&')
            .next()
            .unwrap()
            .split(',')
            .filter(|id| *id != "1000")
            .map(|id| {
                json!({
                    "id": id.parse::<u64>().unwrap(), "subject": format!("Epic {id}"),
                    "tracker": {"id": 4, "name": "Epic"},
                })
            })
            .collect();
        return (200, json!({"issues": found, "total_count": found.len()}));
    }
    if path == "/issues.json" {
        let issues: Vec<Value> = (1..=150).map(|id| issue(id, OLD)).collect();
        return (200, page(issues, 150));
    }
    let Some(id) = path
        .strip_prefix("/issues/")
        .and_then(|rest| rest.strip_suffix(".json"))
    else {
        return fake(target);
    };
    let id: u64 = id.parse().unwrap();
    let parent = if id == 1 { 2 } else { 998 + id };
    let named = |name: &str| json!({"id": 1, "name": name});
    (
        200,
        json!({"issue": {
            "tracker": named("Bug"), "status": named("Ready for Test"),
            "priority": named("High"), "assigned_to": named("Thiện Vũ"),
            "parent": {"id": parent}, "description": format!("  {}\n", "ũ".repeat(600)),
            "updated_on": NEW, "due_date": "2030-01-09", "journals": [],
        }}),
    )
}

#[test]
fn issue_fields_are_read_and_unknown_parents_are_named_in_batches() {
    let server = serve(family);
    // Parent 1001 is already known; of 1002 only the subject, so it is asked for.
    let known = BTreeMap::from([
        (1001, known_parent(1001, "Known epic", Some("Story"))),
        (1002, known_parent(1002, "Old subject", None)),
    ]);
    let fetched = client(&server.url)
        .with_known_parents(known)
        .refetch(SINCE, &Snapshots::default())
        .unwrap();

    let info = &fetched.issues[1].info;
    assert_eq!(info.id, 2);
    assert_eq!(info.url, format!("{}/issues/2", server.url));
    assert_eq!(info.subject, "Issue 2");
    assert_eq!(info.project, "Shop");
    assert_eq!(info.tracker.as_deref(), Some("Bug"));
    assert_eq!(info.status.as_deref(), Some("Ready for Test"));
    assert_eq!(info.priority.as_deref(), Some("High"));
    assert_eq!(info.assignee.as_deref(), Some("Thiện Vũ"));
    assert_eq!(info.description, Some("ũ".repeat(500)));
    assert_eq!(info.due_date.as_deref(), Some("2030-01-09"));
    assert_eq!(info.updated_on, 1_893_553_445_000);

    let parent = |index: usize| fetched.issues[index].info.parent.clone().unwrap();
    // A parent among the changed issues is not asked for.
    assert_eq!(parent(0).subject, "Issue 2");
    assert_eq!((parent(1).id, parent(1).subject.as_str()), (1000, ""));
    assert_eq!(parent(2), known_parent(1001, "Known epic", Some("Story")));
    assert_eq!(parent(3), known_parent(1002, "Epic 1002", Some("Epic")));
    assert_eq!(parent(0).tracker.as_deref(), Some("Bug"));
    assert_eq!(parent(1).tracker, None);

    // 149 parents less the known one, 100 to a call.
    let requests = server.requests.lock().unwrap();
    let batches: Vec<usize> = requests
        .iter()
        .filter(|(target, _)| target.contains("issue_id="))
        .map(|(target, _)| {
            assert!(target.ends_with("&status_id=*&limit=100"), "{target}");
            target.matches(',').count() + 1
        })
        .collect();
    assert_eq!(batches, [100, 48]);
}

/// Nothing changed; every issue asked for by number is there, under parent 5000.
fn quiet(target: &str) -> (u16, Value) {
    let Some(ids) = target.split("issue_id=").nth(1) else {
        return match target.split('?').next().unwrap() {
            "/issues.json" => (200, page(Vec::new(), 0)),
            _ => fake(target),
        };
    };
    let found: Vec<Value> = ids
        .split('&')
        .next()
        .unwrap()
        .split(',')
        .map(|id| {
            let mut found = issue(id.parse().unwrap(), OLD);
            let named = |name: &str| json!({"id": 1, "name": name});
            found["tracker"] = named("Bug");
            found["status"] = named("New");
            found["priority"] = named("High");
            found["assigned_to"] = named("An");
            found["description"] = json!("Steps");
            found["due_date"] = json!("2030-01-09");
            if id != "5000" {
                found["parent"] = json!({"id": 5000});
            }
            found
        })
        .collect();
    (200, json!({"issues": found, "total_count": found.len()}))
}

#[test]
fn issues_to_backfill_are_read_in_batches_without_their_journals() {
    let server = serve(quiet);
    let fetched = client(&server.url)
        .with_backfill((1..=103).collect())
        .refetch(SINCE, &Snapshots::default())
        .unwrap();

    assert!(fetched.items.is_empty());
    assert!(fetched.issues.is_empty());
    assert_eq!(fetched.backfilled.len(), 103);
    let info = &fetched.backfilled[0];
    assert_eq!(info.url, format!("{}/issues/1", server.url));
    assert_eq!(info.tracker.as_deref(), Some("Bug"));
    assert_eq!(info.status.as_deref(), Some("New"));
    assert_eq!(info.priority.as_deref(), Some("High"));
    assert_eq!(info.assignee.as_deref(), Some("An"));
    assert_eq!(info.description.as_deref(), Some("Steps"));
    assert_eq!(info.due_date.as_deref(), Some("2030-01-09"));
    assert_eq!(info.updated_on, 1_893_553_445_000);
    assert_eq!(info.parent.as_ref().unwrap().subject, "Issue 5000");

    let requests = server.requests.lock().unwrap();
    let batches: Vec<usize> = requests
        .iter()
        .filter(|(target, _)| target.contains("issue_id="))
        .map(|(target, _)| {
            assert!(target.ends_with("&status_id=*&limit=100"), "{target}");
            target.matches(',').count() + 1
        })
        .collect();
    // Two batches of issues, then their one parent.
    assert_eq!(batches, [100, 3, 1]);
    assert!(
        requests
            .iter()
            .all(|(target, _)| !target.contains("include=journals"))
    );
}

/// `quiet`, where issue 2 has notes and the server no longer shows issue 3.
fn saved_earlier(target: &str) -> (u16, Value) {
    if target.starts_with("/issues/2.json") {
        let journals = [
            journal(21, 8, "Please check", None, OLD),
            journal(22, 5, "Mine", None, OLD),
            journal(23, 9, "", Some("2"), OLD),
        ];
        return (200, json!({"issue": {"journals": journals}}));
    }
    let (status, mut body) = quiet(target);
    if target.contains("issue_id=") {
        body["issues"]
            .as_array_mut()
            .unwrap()
            .retain(|issue| issue["id"] != 3);
    }
    (status, body)
}

#[test]
fn saved_issues_are_read_again_in_a_batch_and_for_authors_one_by_one() {
    let server = serve(saved_earlier);
    let fetched = client(&server.url)
        .with_reread(Reread {
            due_dates: vec![1],
            authors: vec![2, 3],
            parents: vec![4],
        })
        .refetch(SINCE, &Snapshots::default())
        .unwrap();

    let [info, child] = fetched.reread.as_slice() else {
        panic!("{:?}", fetched.reread);
    };
    assert_eq!((info.id, child.id), (1, 4));
    assert_eq!(info.due_date.as_deref(), Some("2030-01-09"));
    for issue in [info, child] {
        let parent = issue.parent.as_ref().unwrap();
        assert_eq!(parent, &known_parent(5000, "Issue 5000", Some("Bug")));
    }
    assert!(fetched.backfilled.is_empty());
    assert_eq!(
        fetched.reread_authors,
        BTreeMap::from([(
            format!("{}/issues/2", server.url),
            BTreeMap::from([(21, "User 8".to_owned())]),
        )])
    );

    let requests = server.requests.lock().unwrap();
    let asked: Vec<&str> = requests
        .iter()
        .map(|(target, _)| target.as_str())
        .filter(|target| target.contains("issue_id=") || target.contains("include=journals"))
        .collect();
    assert_eq!(
        asked,
        [
            "/issues.json?issue_id=1,2,3,4&status_id=*&limit=100",
            "/issues/2.json?include=journals",
            "/issues.json?issue_id=5000&status_id=*&limit=100",
        ]
    );
}

#[test]
fn a_changed_issue_is_not_backfilled_and_notes_count_from_its_backfill() {
    let server = serve(fake);
    // Issue 1 was backfilled at a time after all its notes.
    let until = BTreeMap::from([(1, u64::MAX)]);
    let redmine = client(&server.url)
        .with_backfill(vec![1])
        .with_seen_until(until);
    let fetched = redmine.refetch(SINCE, &Snapshots::default()).unwrap();
    assert!(fetched.backfilled.is_empty());
    assert_eq!(fetched.issues[0].seen_before, 13);
    assert!(
        redmine
            .details(1, Some(0))
            .unwrap()
            .notes
            .iter()
            .all(|note| !note.is_new)
    );
}

#[test]
fn notes_are_read_on_demand_and_only_unseen_ones_by_others_are_new() {
    let server = serve(fake);
    let notes = client(&server.url).details(1, Some(11)).unwrap().notes;
    let found: Vec<(u64, bool)> = notes.iter().map(|note| (note.id, note.is_new)).collect();
    // The entry without text is not a note.
    assert_eq!(found, [(11, false), (12, false), (13, true)]);
    assert_eq!(notes[0].author, "User 8");
    assert_eq!(notes[0].text, "Please check");
    assert_eq!(notes[0].created_on, 1_893_553_445_000);

    let unsaved = client(&server.url).details(1, None).unwrap().notes;
    assert!(unsaved.iter().all(|note| !note.is_new));
}

/// Issue 7 has every field of its details, issue 8 only the ones Redmine always sends.
fn complete(target: &str) -> (u16, Value) {
    let named = |name: &str| json!({"id": 1, "name": name});
    let base = |id: u64| {
        json!({
            "id": id, "subject": format!("Issue {id}"), "created_on": OLD,
            "project": named("Shop"), "author": named("Binh"),
        })
    };
    let body = match target.split('?').next().unwrap() {
        "/issues/7.json" => {
            let mut issue = base(7);
            issue["tracker"] = named("Bug");
            issue["status"] = named("New");
            issue["priority"] = named("High");
            issue["assigned_to"] = named("An");
            issue["category"] = named("Checkout");
            issue["fixed_version"] = named("1.2");
            issue["parent"] = json!({"id": 2});
            issue["updated_on"] = json!(NEW);
            issue["start_date"] = json!("2030-01-02");
            issue["due_date"] = json!("2030-01-09");
            issue["done_ratio"] = json!(40);
            issue["estimated_hours"] = json!(1.5);
            issue["description"] = json!(format!("  {}\n", "ũ".repeat(600)));
            json!({"issue": issue})
        }
        "/issues/8.json" => json!({"issue": base(8)}),
        "/issues.json" => {
            json!({"issues": [{"id": 2, "subject": "Epic", "tracker": named("Feature")}]})
        }
        _ => return fake(target),
    };
    (200, body)
}

#[test]
fn the_details_of_an_issue_are_read_with_or_without_the_optional_fields() {
    let server = serve(complete);
    let full = client(&server.url).details(7, None).unwrap();
    assert_eq!(
        serde_json::to_value(&full).unwrap(),
        json!({
            "id": 7, "subject": "Issue 7", "project": "Shop", "author": "Binh",
            "createdOn": 946_684_800_000_u64, "updatedOn": 1_893_553_445_000_u64,
            "tracker": "Bug", "status": "New", "priority": "High", "assignee": "An",
            "category": "Checkout", "targetVersion": "1.2",
            "parent": {"id": 2, "subject": "Epic", "tracker": "Feature"},
            "startDate": "2030-01-02", "dueDate": "2030-01-09",
            "doneRatio": 40, "estimatedHours": 1.5,
            "description": "ũ".repeat(600), "notes": [],
        })
    );

    let bare = client(&server.url).details(8, None).unwrap();
    assert_eq!(
        serde_json::to_value(&bare).unwrap(),
        json!({
            "id": 8, "subject": "Issue 8", "project": "Shop", "author": "Binh",
            "createdOn": 946_684_800_000_u64, "updatedOn": 946_684_800_000_u64,
            "notes": [],
        })
    );

    // A known parent is not asked for.
    let known = BTreeMap::from([(2, known_parent(2, "Known epic", Some("Epic")))]);
    server.requests.lock().unwrap().clear();
    let full = client(&server.url)
        .with_known_parents(known)
        .details(7, None)
        .unwrap();
    assert_eq!(full.parent.unwrap().subject, "Known epic");
    let requests = server.requests.lock().unwrap();
    assert!(
        requests
            .iter()
            .all(|(target, _)| !target.contains("issue_id="))
    );
}

/// Issue 7, its 101 children in two pages, and one hit for any text. Parent 2 of issue 7
/// is named when asked for.
fn searchable(target: &str) -> (u16, Value) {
    let child = |id: u64, parent: u64| {
        let mut found = issue(id, OLD);
        found["parent"] = json!({"id": parent});
        found["tracker"] = json!({"id": 1, "name": "Task"});
        found["status"] = json!({"id": 1, "name": "New"});
        found["assigned_to"] = json!({"id": 1, "name": "An"});
        found
    };
    let body = if target.contains("issue_id=7&") {
        page(vec![child(7, 2)], 1)
    } else if target.contains("issue_id=2&") {
        page(vec![issue(2, OLD)], 1)
    } else if target.contains("parent_id=7&") {
        if target.ends_with("offset=0") {
            page((100..200).map(|id| child(id, 7)).collect(), 101)
        } else {
            page(vec![child(200, 7)], 101)
        }
    } else if target.contains("subject=") {
        page(vec![issue(9, OLD)], 300)
    } else {
        return fake(target);
    };
    (200, body)
}

fn targets(server: &Server) -> Vec<String> {
    let requests = server.requests.lock().unwrap();
    requests.iter().map(|(target, _)| target.clone()).collect()
}

#[test]
fn a_number_is_searched_as_the_issue_followed_by_its_children() {
    for query in ["7", " #7 "] {
        let server = serve(searchable);
        let found = client(&server.url).search(query).unwrap();

        assert_eq!(found.len(), 102);
        assert_eq!((found[0].id, found[1].id, found[101].id), (7, 100, 200));
        assert_eq!(found[0].url, format!("{}/issues/7", server.url));
        assert_eq!(found[0].parent.as_ref().unwrap().subject, "Issue 2");
        assert_eq!(found[1].parent.as_ref().unwrap().subject, "Issue 7");
        assert_eq!(found[1].status.as_deref(), Some("New"));
        assert_eq!(found[1].assignee.as_deref(), Some("An"));
        assert_eq!(
            targets(&server),
            [
                "/issues.json?issue_id=7&status_id=*&limit=100",
                "/issues.json?parent_id=7&status_id=*&limit=100&offset=0",
                "/issues.json?parent_id=7&status_id=*&limit=100&offset=100",
                "/issues.json?issue_id=2&status_id=*&limit=100",
            ]
        );
    }
}

#[test]
fn text_is_searched_in_subjects_with_its_characters_encoded() {
    let server = serve(searchable);
    let found = client(&server.url).search(" lỗi a&b=#1 +% ").unwrap();

    assert_eq!(found.len(), 1);
    assert_eq!(found[0].id, 9);
    // One page only, whatever the total.
    assert_eq!(
        targets(&server),
        [
            "/issues.json?subject=~l%E1%BB%97i%20a%26b%3D%231%20%2B%25&status_id=*&sort=updated_on:desc&limit=50"
        ]
    );
}

#[test]
fn all_pages_of_the_children_are_read() {
    let server = serve(searchable);
    let found = client(&server.url)
        .with_known_parents(BTreeMap::from([(
            7,
            known_parent(7, "Known", Some("Epic")),
        )]))
        .children(7)
        .unwrap();

    assert_eq!(found.len(), 101);
    assert_eq!(found[100].parent.as_ref().unwrap().subject, "Known");
    assert_eq!(
        targets(&server),
        [
            "/issues.json?parent_id=7&status_id=*&limit=100&offset=0",
            "/issues.json?parent_id=7&status_id=*&limit=100&offset=100",
        ]
    );
}

#[test]
fn refusals_are_explained_without_the_token() {
    for (status, expected) in [
        (401, "token rejected"),
        (403, "REST API is disabled"),
        (404, "REST API is disabled"),
        (302, "redirected"),
        (500, "HTTP 500 for /users/current.json"),
    ] {
        let server = serve(move |_| (status, json!({})));
        let result = client(&server.url).refetch(SINCE, &Snapshots::default());
        let Err(Error::Fetch(message)) = result else {
            panic!("{status}: {result:?}");
        };
        assert!(message.contains(expected), "{status}: {message}");
        assert!(!message.contains(TOKEN), "{message}");
    }
}

#[test]
fn only_a_plain_token_is_accepted() {
    assert_eq!(check_token(" abc123 \n").unwrap(), "abc123");
    for wrong in ["", "  ", "a b", "a\r\nX-Other: 1", "tökén"] {
        assert!(
            matches!(check_token(wrong), Err(Error::InvalidToken)),
            "{wrong:?}"
        );
    }
}
