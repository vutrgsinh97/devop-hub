//! The Tasks API over real loopback connections, with a fake `glab` script, a fake Redmine
//! on a random loopback port and secrets in memory. No real server and no Keychain.

use std::collections::HashMap;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::Router;
use axum::http::StatusCode as FakeStatus;
use hub_core::{SecretError, SecretStore};
use hub_daemon::{App, Options, TaskOptions, serve};
use hub_tasks::Glab;
use reqwest::{Client, Method, StatusCode};
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::net::TcpListener;
use tokio::time::sleep;

const TOKEN: &str = "test-token";

/// Answers from files next to it. A file `fail` makes it fail; while `hold` exists it
/// does not answer.
const GLAB: &str = r#"#!/bin/sh
dir=$(dirname "$0")
touch "$dir/started"
while [ -f "$dir/hold" ]; do sleep 0.05; done
[ -f "$dir/fail" ] && { echo 'glab: 401 Unauthorized' >&2; exit 1; }
for path; do :; done
case "$path" in
  user) echo '{"username": "me", "name": "Me"}' ;;
  *scope=created_by_me\&state=opened*) cat "$dir/open.json" ;;
  projects/1/merge_requests/20) cat "$dir/mr.json" ;;
  *) echo '[]' ;;
esac
"#;

#[derive(Default)]
struct MemorySecrets {
    saved: Mutex<HashMap<String, String>>,
    /// Makes reading fail, as a refused Keychain prompt does.
    refused: AtomicBool,
    reads: AtomicUsize,
}

impl SecretStore for MemorySecrets {
    fn get(&self, account: &str) -> Result<Option<String>, SecretError> {
        self.reads.fetch_add(1, Ordering::SeqCst);
        if self.refused.load(Ordering::SeqCst) {
            return Err(SecretError("access denied".to_owned()));
        }
        Ok(self.saved.lock().unwrap().get(account).cloned())
    }

    fn set(&self, account: &str, secret: &str) -> Result<(), SecretError> {
        let mut secrets = self.saved.lock().unwrap();
        secrets.insert(account.to_owned(), secret.to_owned());
        Ok(())
    }

    fn delete(&self, account: &str) -> Result<(), SecretError> {
        self.saved.lock().unwrap().remove(account);
        Ok(())
    }
}

struct Daemon {
    dir: TempDir,
    secrets: Arc<MemorySecrets>,
    base: String,
    client: Client,
}

impl Daemon {
    async fn start() -> Self {
        Self::start_with_items(None).await
    }

    /// `items` is the content of a saved items file.
    async fn start_with_items(items: Option<Value>) -> Self {
        let dir = tempfile::tempdir().unwrap();
        if let Some(items) = items {
            fs::create_dir(dir.path().join("data")).unwrap();
            fs::write(dir.path().join("data/task-items.json"), items.to_string()).unwrap();
        }
        let glab = dir.path().join("glab");
        fs::write(&glab, GLAB).unwrap();
        fs::set_permissions(&glab, fs::Permissions::from_mode(0o755)).unwrap();
        let open = json!([{
            "id": 2, "iid": 20, "project_id": 1, "title": "Add login", "state": "opened",
            "updated_at": "2030-01-02T03:04:05Z",
            "web_url": "https://gitlab.test/g/p/-/merge_requests/20",
        }]);
        fs::write(dir.path().join("open.json"), open.to_string()).unwrap();
        let detail = json!({"head_pipeline": {
            "id": 7, "status": "failed", "finished_at": "2030-01-02T03:04:05Z",
        }});
        fs::write(dir.path().join("mr.json"), detail.to_string()).unwrap();

        let secrets = Arc::new(MemorySecrets::default());
        let app = App::open(Options {
            data_dir: dir.path().join("data"),
            home: dir.path().to_owned(),
            ui_dir: dir.path().join("ui"),
            supervisor: hub_supervisor::Config::default(),
            git_timeouts: hub_git::Timeouts::default(),
            job_timeout: hub_daemon::JOB_TIMEOUT,
            build_timeout: hub_daemon::BUILD_TIMEOUT,
            pnpm: "/nonexistent/pnpm".into(),
            install_timeout: hub_daemon::INSTALL_TIMEOUT,
            tasks: TaskOptions {
                glab: Glab::new(glab, Duration::from_secs(20)),
                secrets: secrets.clone(),
                redmine_timeout: Duration::from_secs(10),
            },
        })
        .unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        // Ends with the test's runtime.
        tokio::spawn(serve(listener, app, std::future::pending()));
        Self {
            dir,
            secrets,
            base,
            client: Client::builder().no_proxy().build().unwrap(),
        }
    }

    fn file(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    async fn call(&self, method: Method, path: &str, body: Option<Value>) -> (StatusCode, Value) {
        let mut request = self
            .client
            .request(method, format!("{}/api/tasks{path}", self.base))
            .timeout(Duration::from_secs(15));
        if let Some(body) = body {
            request = request.json(&body);
        }
        let response = request.send().await.unwrap();
        let status = response.status();
        let text = response.text().await.unwrap();
        let value = serde_json::from_str(&text).unwrap_or(Value::String(text));
        (status, value)
    }

    async fn get(&self, path: &str) -> Value {
        let (status, value) = self.call(Method::GET, path, None).await;
        assert_eq!(status, StatusCode::OK, "{value}");
        value
    }

    async fn enable_gitlab(&self) {
        let body = json!({"enabled": true, "host": "gitlab.test"});
        let (status, view) = self.call(Method::PUT, "/sources/gitlab", Some(body)).await;
        assert_eq!(status, StatusCode::OK, "{view}");
    }

    async fn refetch(&self, source: &str) -> (StatusCode, Value) {
        self.call(Method::POST, &format!("/sources/{source}/refetch"), None)
            .await
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn gitlab_news_stay_until_seen_and_a_failed_refetch_keeps_the_cursor() {
    let daemon = Daemon::start().await;
    let sources = daemon.get("/sources").await;
    assert_eq!(
        sources[0],
        json!({
            "source": "gitlab", "enabled": false, "host": "", "unseen": 0,
            "roles": {"author": true, "reviewer": true, "assignee": true},
        })
    );
    assert_eq!(
        sources[1],
        json!({"source": "redmine", "enabled": false, "url": "", "tokenSet": false, "unseen": 0})
    );

    daemon.enable_gitlab().await;
    let (status, body) = daemon.refetch("gitlab").await;
    assert_eq!((status, body), (StatusCode::OK, json!({"newItems": 1})));
    let (_, again) = daemon.refetch("gitlab").await;
    assert_eq!(again, json!({"newItems": 0}));
    let cursor = daemon.get("/sources").await[0]["lastRefetchAt"].clone();
    assert!(cursor.is_u64());

    fs::write(daemon.file("fail"), "").unwrap();
    let (status, body) = daemon.refetch("gitlab").await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["error"], "refused");
    let view = daemon.get("/sources").await[0].clone();
    assert_eq!(view["lastRefetchAt"], cursor);
    assert_eq!(view["unseen"], 1);
    assert!(
        view["lastError"].as_str().unwrap().contains("401"),
        "{view}"
    );

    let items = daemon.get("/items?source=gitlab&seen=false").await;
    let id = "gitlab:pipeline:gitlab.test:2:7:failed:2030-01-02T03:04:05Z";
    assert_eq!(items[0]["id"], id);
    assert_eq!(items[0]["reason"], "Pipeline failed");
    assert_eq!(daemon.get("/items?source=redmine").await, json!([]));
    let body = json!({"ids": [id]});
    let (status, _) = daemon.call(Method::POST, "/items/seen", Some(body)).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(daemon.get("/items?seen=false").await, json!([]));
    assert!(daemon.get("/items?seen=true").await[0]["seenAt"].is_u64());
    let body = json!({"source": "gitlab"});
    let (status, _) = daemon
        .call(Method::POST, "/items/seen-all", Some(body))
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
}

#[tokio::test(flavor = "multi_thread")]
async fn gitlab_roles_are_saved_and_a_role_that_is_off_is_not_read() {
    let daemon = Daemon::start().await;
    let roles = json!({"author": false, "reviewer": true, "assignee": false});
    let body = json!({"enabled": true, "host": "gitlab.test", "roles": roles});
    let (status, view) = daemon
        .call(Method::PUT, "/sources/gitlab", Some(body))
        .await;
    assert_eq!(status, StatusCode::OK, "{view}");
    assert_eq!(view["roles"], roles);
    assert_eq!(daemon.get("/sources").await[0]["roles"], roles);

    // The only merge request of the fake is one I wrote.
    let (_, body) = daemon.refetch("gitlab").await;
    assert_eq!(body, json!({"newItems": 0}));

    daemon.enable_gitlab().await;
    let (_, body) = daemon.refetch("gitlab").await;
    assert_eq!(body, json!({"newItems": 1}));
    assert_eq!(daemon.get("/items").await[0]["role"], "author");
}

#[tokio::test(flavor = "multi_thread")]
async fn wrong_requests_are_400_404_or_409() {
    let daemon = Daemon::start().await;
    let cases = [
        (
            Method::PUT,
            "/sources/gitlab",
            Some(json!({"enabled": true, "host": "-x"})),
            400,
        ),
        (
            Method::PUT,
            "/sources/redmine",
            Some(json!({"enabled": true, "url": "x"})),
            400,
        ),
        (Method::PUT, "/sources/gitlab", Some(json!({})), 400),
        (
            Method::PUT,
            "/sources/redmine/token",
            Some(json!({"token": TOKEN})),
            400,
        ),
        (Method::GET, "/items?source=jira", None, 400),
        (Method::POST, "/items/seen", Some(json!({"ids": 1})), 400),
        (
            Method::POST,
            "/items/seen-all",
            Some(json!({"source": "jira"})),
            400,
        ),
        (
            Method::PUT,
            "/sources/jira",
            Some(json!({"enabled": false})),
            404,
        ),
        (Method::POST, "/sources/jira/refetch", None, 404),
        (
            Method::PUT,
            "/sources/gitlab/token",
            Some(json!({"token": TOKEN})),
            404,
        ),
        (Method::GET, "/todos", None, 404),
        // Not enabled yet.
        (Method::POST, "/sources/gitlab/refetch", None, 409),
    ];
    for (method, path, body, expected) in cases {
        let (status, answer) = daemon.call(method.clone(), path, body).await;
        assert_eq!(status.as_u16(), expected, "{method} {path}: {answer}");
        assert!(answer["message"].is_string(), "{answer}");
    }

    // The parser must not repeat a mistyped token back.
    let body = json!({"token": 987654321});
    let (status, answer) = daemon
        .call(Method::PUT, "/sources/redmine/token", Some(body))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(!answer.to_string().contains("987654321"), "{answer}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_second_refetch_or_a_change_while_one_runs_is_a_conflict() {
    let daemon = Arc::new(Daemon::start().await);
    daemon.enable_gitlab().await;
    fs::write(daemon.file("hold"), "").unwrap();
    let first = tokio::spawn({
        let daemon = daemon.clone();
        async move { daemon.refetch("gitlab").await }
    });
    let start = Instant::now();
    while !daemon.file("started").exists() {
        assert!(start.elapsed() < Duration::from_secs(10), "glab not run");
        sleep(Duration::from_millis(20)).await;
    }

    let (status, body) = daemon.refetch("gitlab").await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["error"], "conflict");
    let change = json!({"enabled": true, "host": "other.test"});
    let (status, body) = daemon
        .call(Method::PUT, "/sources/gitlab", Some(change))
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    // The rest of the API is not blocked meanwhile.
    daemon.get("/items").await;

    fs::remove_file(daemon.file("hold")).unwrap();
    assert_eq!(first.await.unwrap().0, StatusCode::OK);
    assert_eq!(daemon.refetch("gitlab").await.0, StatusCode::OK);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_keychain_read_is_shown_and_not_retried_until_token_or_url_change() {
    let daemon = Daemon::start().await;
    daemon.secrets.refused.store(true, Ordering::SeqCst);
    let reads = || daemon.secrets.reads.load(Ordering::SeqCst);
    let configure = |url: &str| {
        let body = json!({"enabled": true, "url": url});
        daemon.call(Method::PUT, "/sources/redmine", Some(body))
    };

    // Nothing is listening there; nothing needs to.
    let (status, view) = configure("http://127.0.0.1:9").await;
    assert_eq!(status, StatusCode::OK, "{view}");
    assert_eq!(view["tokenSet"], false);
    assert_eq!(view["lastError"], "Keychain: access denied");

    daemon.get("/sources").await;
    let (status, body) = daemon.refetch("redmine").await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{body}");
    assert_eq!(body["message"], "Keychain: access denied");
    let view = daemon.get("/sources").await[1].clone();
    assert_eq!(view["lastError"], "Keychain: access denied");
    assert_eq!(reads(), 1);

    let (_, view) = configure("http://127.0.0.1:9/other").await;
    assert_eq!(view["lastError"], "Keychain: access denied");
    assert_eq!(reads(), 2);

    daemon.secrets.refused.store(false, Ordering::SeqCst);
    let body = json!({"token": TOKEN});
    let (status, _) = daemon
        .call(Method::PUT, "/sources/redmine/token", Some(body))
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let view = daemon.get("/sources").await[1].clone();
    assert_eq!(view["tokenSet"], true);
    assert_eq!(view.get("lastError"), None);
}

#[tokio::test(flavor = "multi_thread")]
async fn redmine_notes_are_counted_loaded_on_demand_and_marked_seen() {
    let url = fake_redmine().await;
    let daemon = Daemon::start().await;
    let settings = json!({"enabled": true, "url": url});
    daemon
        .call(Method::PUT, "/sources/redmine", Some(settings))
        .await;
    let (status, body) = daemon.call(Method::GET, "/redmine/issues/3", None).await;
    assert_eq!(status, StatusCode::CONFLICT, "no token yet: {body}");
    let body = json!({"token": TOKEN});
    daemon
        .call(Method::PUT, "/sources/redmine/token", Some(body))
        .await;
    assert_eq!(daemon.refetch("redmine").await.1, json!({"newItems": 1}));

    // One unseen item and one issue with new notes.
    assert_eq!(daemon.get("/sources").await[1]["unseen"], 2);
    let items = daemon.get("/items?source=redmine").await;
    assert_eq!(items.as_array().unwrap().len(), 1, "{items}");
    assert_eq!(items[0]["kind"], "issue");
    let cards = daemon.get("/redmine/issues").await;
    assert_eq!(cards[0]["id"], 3);
    assert_eq!(cards[0]["subject"], "Broken page");
    assert_eq!(cards[0]["tracker"], "Bug");
    assert_eq!(cards[0]["newNotes"], 1);
    assert_eq!(cards[0]["newNoteAuthors"], json!(["Binh"]));
    assert_eq!(cards[0]["dueDate"], "2030-01-09");
    assert_eq!(cards[0]["items"][0]["reason"], "New issue");

    let detail = daemon.get("/redmine/issues/3").await;
    assert_eq!(detail["subject"], "Broken page");
    assert_eq!(detail["dueDate"], "2030-01-09");
    let parent = json!({"id": 2, "subject": "Epic", "tracker": "Feature"});
    assert_eq!(detail["parent"], parent);
    assert_eq!(
        detail["notes"],
        json!([{
            "id": 31, "author": "Binh", "createdOn": 1_893_553_445_000_u64,
            "text": "Please check", "isNew": true,
        }])
    );
    // Reading them does not mark them.
    assert_eq!(daemon.get("/sources").await[1]["unseen"], 2);
    let body = json!({"noteId": 31});
    let (status, _) = daemon
        .call(Method::POST, "/redmine/issues/3/notes/seen", Some(body))
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(daemon.get("/sources").await[1]["unseen"], 1);
    assert_eq!(
        daemon.get("/redmine/issues/3").await["notes"][0]["isNew"],
        false
    );
    assert_eq!(
        daemon.get("/redmine/issues").await[0]["newNoteAuthors"],
        json!([])
    );

    let body = json!({"source": "redmine"});
    daemon
        .call(Method::POST, "/items/seen-all", Some(body))
        .await;
    // Seen does not hide.
    let listed = daemon.get("/redmine/issues").await;
    assert_eq!(listed[0]["newNotes"], 0);
    assert_eq!(listed[0]["hidden"], false);
    assert!(listed[0]["items"][0]["seenAt"].is_u64());

    let card = json!({"source": "redmine", "url": format!("{url}/issues/3")});
    let (status, _) = daemon
        .call(Method::POST, "/cards/hide", Some(card.clone()))
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(daemon.get("/redmine/issues").await, json!([]));
    let all = daemon.get("/redmine/issues?includeHidden=true").await;
    assert_eq!(all[0]["hidden"], true);
    assert_eq!(daemon.get("/items?source=redmine").await[0]["hidden"], true);
    let (status, _) = daemon.call(Method::POST, "/cards/unhide", Some(card)).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(daemon.get("/redmine/issues").await[0]["hidden"], false);

    let (status, body) = daemon.call(Method::GET, "/redmine/issues/x", None).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");

    // Redmine does not show the issue.
    for refused in [403, 404] {
        let path = format!("/redmine/issues/{refused}");
        let (status, body) = daemon.call(Method::GET, &path, None).await;
        assert_eq!(status, StatusCode::CONFLICT, "{body}");
        assert_eq!(
            body["message"],
            format!("Redmine: HTTP {refused} for /issues/{refused}.json")
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_saved_parent_is_not_asked_for_again() {
    let (url, parent_calls) = counting_redmine().await;
    let daemon = Daemon::start().await;
    let settings = json!({"enabled": true, "url": url});
    daemon
        .call(Method::PUT, "/sources/redmine", Some(settings))
        .await;
    let body = json!({"token": TOKEN});
    daemon
        .call(Method::PUT, "/sources/redmine/token", Some(body))
        .await;

    for _ in 0..2 {
        let (status, body) = daemon.refetch("redmine").await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let cards = daemon.get("/redmine/issues").await;
        let parent = json!({"id": 2, "subject": "Epic", "tracker": "Feature"});
        assert_eq!(cards[0]["parent"], parent);
    }
    assert_eq!(parent_calls.load(Ordering::SeqCst), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refetch_fills_the_cards_of_saved_items_without_adding_rows() {
    let url = fake_redmine().await;
    // As left by an earlier version: an item of issue 2, and no saved issue.
    let issue = format!("{url}/issues/2");
    let saved = json!({"version": 1, "items": [{
        "id": "old", "source": "redmine", "kind": "status", "title": "Epic",
        "reason": "Status → New", "url": issue, "project": "Shop", "occurredAt": 1,
    }]});
    let daemon = Daemon::start_with_items(Some(saved)).await;
    let settings = json!({"enabled": true, "url": url});
    daemon
        .call(Method::PUT, "/sources/redmine", Some(settings))
        .await;
    let body = json!({"token": TOKEN});
    daemon
        .call(Method::PUT, "/sources/redmine/token", Some(body))
        .await;

    let (status, body) = daemon.refetch("redmine").await;
    assert_eq!((status, body), (StatusCode::OK, json!({"newItems": 1})));
    let cards = daemon.get("/redmine/issues").await;
    let card = cards
        .as_array()
        .unwrap()
        .iter()
        .find(|card| card["url"] == issue.as_str())
        .unwrap();
    assert_eq!(card["tracker"], "Feature", "{cards}");
    assert_eq!(card["newNotes"], 0);
    assert_eq!(card["items"].as_array().unwrap().len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn redmine_is_searched_live_and_nothing_is_saved() {
    let url = fake_redmine().await;
    let daemon = Daemon::start().await;
    for path in [
        "/redmine/search",
        "/redmine/search?q=",
        "/redmine/search?q=%20",
    ] {
        let (status, body) = daemon.call(Method::GET, path, None).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{path}: {body}");
    }
    let (status, body) = daemon
        .call(Method::GET, "/redmine/search?q=page", None)
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "not enabled: {body}");

    let settings = json!({"enabled": true, "url": url});
    daemon
        .call(Method::PUT, "/sources/redmine", Some(settings))
        .await;
    let body = json!({"token": TOKEN});
    daemon
        .call(Method::PUT, "/sources/redmine/token", Some(body))
        .await;

    let found = daemon.get("/redmine/search?q=broken%20page").await;
    assert_eq!(found[0]["id"], 3, "{found}");
    assert_eq!(found[0]["subject"], "Broken page");
    assert_eq!(found[0]["url"], format!("{url}/issues/3"));
    let children = daemon.get("/redmine/issues/2/children").await;
    assert_eq!(children[0]["id"], 3, "{children}");
    let (status, body) = daemon
        .call(Method::GET, "/redmine/issues/x/children", None)
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");

    assert_eq!(daemon.get("/redmine/issues").await, json!([]));
    assert!(!daemon.file("data/redmine-issues.json").exists());
}

/// A Redmine with one issue; it accepts only `TOKEN`.
async fn fake_redmine() -> String {
    counting_redmine().await.0
}

/// `fake_redmine`, also counting how often the parent's subject is asked for.
async fn counting_redmine() -> (String, Arc<AtomicUsize>) {
    let parent_calls = Arc::new(AtomicUsize::new(0));
    let counter = parent_calls.clone();
    let app = Router::new().fallback(move |request: axum::extract::Request| async move {
        let key = request.headers().get("x-redmine-api-key");
        if key.and_then(|value| value.to_str().ok()) != Some(TOKEN) {
            return (FakeStatus::UNAUTHORIZED, String::new());
        }
        let query = request.uri().query().unwrap_or_default();
        let body = match request.uri().path() {
            "/users/current.json" => json!({"user": {"id": 5}}),
            "/issue_statuses.json" => json!({"issue_statuses": []}),
            "/issues.json" if query.starts_with("issue_id=") => {
                counter.fetch_add(1, Ordering::SeqCst);
                json!({"issues": [{
                    "id": 2, "subject": "Epic", "created_on": "2030-01-02T03:04:05Z",
                    "project": {"id": 1, "name": "Shop"}, "author": {"id": 8, "name": "Binh"},
                    "tracker": {"id": 2, "name": "Feature"},
                }]})
            }
            "/issues.json" => json!({"total_count": 1, "issues": [{
                "id": 3, "subject": "Broken page", "created_on": "2030-01-02T03:04:05Z",
                "project": {"id": 1, "name": "Shop"}, "author": {"id": 8, "name": "Binh"},
            }]}),
            "/issues/403.json" => return (FakeStatus::FORBIDDEN, String::new()),
            "/issues/404.json" => return (FakeStatus::NOT_FOUND, String::new()),
            _ => json!({"issue": {
                "id": 3, "subject": "Broken page", "created_on": "2030-01-02T03:04:05Z",
                "project": {"id": 1, "name": "Shop"}, "author": {"id": 8, "name": "Binh"},
                "due_date": "2030-01-09",
                "tracker": {"id": 1, "name": "Bug"},
                "parent": {"id": 2},
                "journals": [{
                    "id": 31, "user": {"id": 8, "name": "Binh"}, "notes": "Please check",
                    "created_on": "2030-01-02T03:04:05Z",
                }],
            }}),
        };
        (FakeStatus::OK, body.to_string())
    });
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await });
    (url, parent_calls)
}

#[tokio::test(flavor = "multi_thread")]
async fn the_redmine_token_is_kept_in_the_secret_store_only() {
    let url = fake_redmine().await;
    let daemon = Daemon::start().await;
    let settings = json!({"enabled": true, "url": format!("{url}/")});
    let (status, view) = daemon
        .call(Method::PUT, "/sources/redmine", Some(settings))
        .await;
    assert_eq!(status, StatusCode::OK, "{view}");
    assert_eq!(view["url"], url.as_str());
    assert_eq!(view["tokenSet"], false);
    let (status, body) = daemon.refetch("redmine").await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");

    let put = |token: &str| {
        let body = json!({"token": token});
        daemon.call(Method::PUT, "/sources/redmine/token", Some(body))
    };
    assert_eq!(put(TOKEN).await.0, StatusCode::NO_CONTENT);
    let account = format!("redmine:{url}");
    assert_eq!(
        daemon.secrets.get(&account).unwrap().as_deref(),
        Some(TOKEN)
    );
    let (status, body) = daemon.refetch("redmine").await;
    assert_eq!((status, body), (StatusCode::OK, json!({"newItems": 1})));
    let view = daemon.get("/sources").await[1].clone();
    assert_eq!(view["tokenSet"], true);
    let cursor = view["lastRefetchAt"].clone();

    // A rejected token keeps the cursor.
    assert_eq!(put("wrong-token").await.0, StatusCode::NO_CONTENT);
    let (status, body) = daemon.refetch("redmine").await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert!(body["message"].as_str().unwrap().contains("token rejected"));
    let view = daemon.get("/sources").await[1].clone();
    assert_eq!(view["lastRefetchAt"], cursor);
    assert!(!view.to_string().contains("wrong-token"));

    for name in [
        "data/task-items.json",
        "data/task-sources.json",
        "data/redmine-issues.json",
    ] {
        let saved = fs::read_to_string(daemon.file(name)).unwrap();
        assert!(
            !saved.contains(TOKEN) && !saved.contains("wrong-token"),
            "{name}"
        );
    }

    let (status, _) = daemon
        .call(Method::DELETE, "/sources/redmine/token", None)
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(daemon.secrets.get(&account).unwrap(), None);
    assert_eq!(daemon.get("/sources").await[1]["tokenSet"], false);
}
