//! The API over real loopback connections, with a temporary data folder and the fixture
//! processes from `backend/tests/fixtures`. Everything a test starts is killed again,
//! also when it fails.

use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use hub_daemon::{App, Options, serve};
use nix::sys::signal::{Signal, kill, killpg};
use nix::unistd::Pid;
use reqwest::header::{ACCESS_CONTROL_ALLOW_ORIGIN, HOST, ORIGIN};
use reqwest::{Client, Method, StatusCode};
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::net::TcpListener;
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use tokio::time::{sleep, timeout};

const PATIENCE: Duration = Duration::from_secs(15);

/// A temporary home, data and UI folder. Dropping it kills what was started in it.
struct Sandbox {
    dir: TempDir,
}

impl Sandbox {
    fn new() -> Self {
        let sandbox = Self {
            dir: tempfile::tempdir().unwrap(),
        };
        fs::create_dir(sandbox.root().join("home")).unwrap();
        sandbox
    }

    /// Canonical, as the folder browser reports paths.
    fn root(&self) -> PathBuf {
        self.dir.path().canonicalize().unwrap()
    }

    fn home(&self) -> PathBuf {
        self.root().join("home")
    }

    fn folder(&self, relative: &str) -> PathBuf {
        let path = self.home().join(relative);
        fs::create_dir_all(&path).unwrap();
        path
    }

    fn pid_dir(&self, name: &str) -> PathBuf {
        let path = self.root().join("pids").join(name);
        fs::create_dir_all(&path).unwrap();
        path
    }

    /// The run command of a fixture script; its pid files go to `pid_dir(name)`.
    fn fixture(&self, name: &str, script: &str) -> String {
        let script = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures")
            .join(script)
            .canonicalize()
            .unwrap();
        format!(
            "zsh '{}' '{}'",
            script.display(),
            self.pid_dir(name).display()
        )
    }

    async fn pid(&self, name: &str, file: &str) -> u32 {
        let path = self.pid_dir(name).join(format!("{file}.pid"));
        let read = || read_pid(&path);
        wait_until(|| read().is_some()).await;
        read().unwrap()
    }

    async fn start(&self) -> Daemon {
        let app = App::open(Options {
            data_dir: self.root().join("data"),
            home: self.home(),
            ui_dir: self.root().join("ui"),
            supervisor: hub_supervisor::Config {
                stop_timeout: Duration::from_secs(5),
                watch_interval: Duration::from_millis(50),
                metrics_interval: Duration::from_millis(100),
                log_poll_interval: Duration::from_millis(20),
                ..hub_supervisor::Config::default()
            },
        })
        .unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let (stop, stopped) = oneshot::channel::<()>();
        let server = tokio::spawn(serve(listener, app, async {
            let _ = stopped.await;
        }));
        Daemon {
            base,
            client: Client::builder().no_proxy().build().unwrap(),
            stop,
            server,
        }
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let mut pids = Vec::new();
        if let Ok(folders) = fs::read_dir(self.root().join("pids")) {
            for folder in folders.flatten() {
                let files = fs::read_dir(folder.path()).into_iter().flatten().flatten();
                pids.extend(files.filter_map(|file| read_pid(&file.path())));
            }
        }
        // What the supervisor still records, for processes that wrote no pid file.
        let state = fs::read(self.root().join("data/state.json")).unwrap_or_default();
        let state: Value = serde_json::from_slice(&state).unwrap_or_default();
        for section in ["services", "builds"] {
            let recorded = state[section].as_object().into_iter().flatten();
            pids.extend(recorded.filter_map(|(_, id)| id["pid"].as_u64().map(|pid| pid as u32)));
        }
        for pid in pids {
            let pid = Pid::from_raw(pid as i32);
            // Both fail harmlessly for what is already gone.
            let _ = killpg(pid, Signal::SIGKILL);
            let _ = kill(pid, Signal::SIGKILL);
        }
    }
}

fn read_pid(path: &Path) -> Option<u32> {
    fs::read_to_string(path)
        .ok()?
        .strip_suffix('\n')?
        .parse()
        .ok()
}

fn alive(pid: u32) -> bool {
    kill(Pid::from_raw(pid as i32), None).is_ok()
}

async fn wait_until(mut done: impl FnMut() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < PATIENCE, "condition not reached in time");
        sleep(Duration::from_millis(20)).await;
    }
}

struct Daemon {
    base: String,
    client: Client,
    stop: oneshot::Sender<()>,
    server: JoinHandle<std::io::Result<()>>,
}

impl Daemon {
    async fn call(&self, method: Method, path: &str, body: Option<Value>) -> (StatusCode, Value) {
        let mut request = self.client.request(method, format!("{}{path}", self.base));
        if let Some(body) = body {
            request = request.json(&body);
        }
        let response = timeout(PATIENCE, request.send()).await.unwrap().unwrap();
        let status = response.status();
        let text = response.text().await.unwrap();
        let value = serde_json::from_str(&text).unwrap_or(Value::String(text));
        (status, value)
    }

    async fn get(&self, path: &str) -> (StatusCode, Value) {
        self.call(Method::GET, path, None).await
    }

    async fn post(&self, path: &str, body: Value) -> (StatusCode, Value) {
        self.call(Method::POST, path, Some(body)).await
    }

    async fn action(&self, service: &str, action: &str) -> (StatusCode, Value) {
        self.call(
            Method::POST,
            &format!("/api/services/{service}/{action}"),
            None,
        )
        .await
    }

    async fn delete(&self, path: &str) -> (StatusCode, Value) {
        self.call(Method::DELETE, path, None).await
    }

    async fn workspace(&self) -> String {
        let (status, workspace) = self.post("/api/workspaces", json!({"name": "Work"})).await;
        assert_eq!(status, StatusCode::CREATED, "{workspace}");
        text(&workspace["id"])
    }

    /// Adds a source with the given services; returns its id and theirs.
    async fn source(&self, workspace: &str, path: &Path, services: Value) -> (String, Vec<String>) {
        let (status, source) = self
            .post(
                &format!("/api/workspaces/{workspace}/sources"),
                json!({"path": path, "services": services}),
            )
            .await;
        assert_eq!(status, StatusCode::CREATED, "{source}");
        let services = source["services"].as_array().unwrap();
        let ids = services
            .iter()
            .map(|service| text(&service["id"]))
            .collect();
        (text(&source["id"]), ids)
    }

    async fn events(&self, query: &str) -> Events {
        let response = self
            .client
            .get(format!("{}/api/events{query}", self.base))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()["content-type"], "text/event-stream");
        Events {
            response,
            buffer: String::new(),
        }
    }

    async fn status_of(&self, service: &str) -> String {
        let (_, runtimes) = self.get("/api/runtime").await;
        text(&runtimes[service]["status"]["state"])
    }

    async fn wait_for_status(&self, service: &str, expected: &str) {
        let start = Instant::now();
        while self.status_of(service).await != expected {
            assert!(start.elapsed() < PATIENCE, "never became {expected}");
            sleep(Duration::from_millis(20)).await;
        }
    }

    async fn shut_down(self) {
        self.stop.send(()).unwrap();
        timeout(PATIENCE, self.server)
            .await
            .expect("the server did not stop")
            .unwrap()
            .unwrap();
    }
}

struct Events {
    response: reqwest::Response,
    buffer: String,
}

impl Events {
    /// The next event; `None` when the stream has ended.
    async fn next(&mut self) -> Option<(String, Value)> {
        loop {
            if let Some(end) = self.buffer.find("\n\n") {
                let block: String = self.buffer.drain(..end + 2).collect();
                let field = |name: &str| {
                    block
                        .lines()
                        .find_map(|line| line.strip_prefix(name))
                        .map(|value| value.trim_start().to_owned())
                };
                // Keep-alive comments have neither field.
                if let (Some(event), Some(data)) = (field("event:"), field("data:")) {
                    return Some((event, serde_json::from_str(&data).unwrap()));
                }
                continue;
            }
            let chunk = timeout(PATIENCE, self.response.chunk())
                .await
                .expect("no event in time")
                .unwrap()?;
            self.buffer.push_str(std::str::from_utf8(&chunk).unwrap());
        }
    }

    /// Skips to the first event of this name that satisfies `wanted`.
    async fn until(&mut self, name: &str, wanted: impl Fn(&Value) -> bool) -> Value {
        let start = Instant::now();
        loop {
            let (event, data) = self.next().await.expect("the stream ended");
            if event == name && wanted(&data) {
                return data;
            }
            assert!(start.elapsed() < PATIENCE, "no matching {name} event");
        }
    }
}

fn text(value: &Value) -> String {
    value.as_str().expect("a string").to_owned()
}

fn state_is(state: &'static str) -> impl Fn(&Value) -> bool {
    move |data| data["runtime"]["status"]["state"] == state
}

fn has_line(line: &'static str) -> impl Fn(&Value) -> bool {
    move |data| data["lines"].as_array().unwrap().iter().any(|l| l == line)
}

#[tokio::test]
async fn a_service_runs_logs_over_the_event_stream_and_stops() {
    let sandbox = Sandbox::new();
    let daemon = sandbox.start().await;
    let source = sandbox.folder("web");
    let workspace = daemon.workspace().await;
    let (_, services) = daemon
        .source(
            &workspace,
            &source,
            json!([{
                "name": "web",
                "cwd": source,
                "run": sandbox.fixture("web", "hubfx-plain.sh"),
                "env": {"GREETING": "hi"},
            }]),
        )
        .await;
    let id = &services[0];

    let (status, saved) = daemon.get("/api/workspaces").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(saved[0]["sources"][0]["name"], "web");
    assert_eq!(saved[0]["sources"][0]["services"][0]["id"], id.as_str());

    let mut events = daemon.events(&format!("?logs={id}")).await;
    let (name, snapshot) = events.next().await.unwrap();
    assert_eq!(name, "snapshot");
    assert_eq!(snapshot["runtimes"][id]["status"]["state"], "stopped");
    let (name, tail) = events.next().await.unwrap();
    assert_eq!(name, "logTail");
    assert_eq!(tail, json!({"serviceId": id, "lines": []}));

    let (status, runtime) = daemon.action(id, "run").await;
    assert_eq!(status, StatusCode::ACCEPTED, "{runtime}");
    assert_eq!(runtime["status"]["state"], "running");
    let pid = sandbox.pid("web", "main").await;

    let running = events.until("status", state_is("running")).await;
    assert_eq!(running["serviceId"], id.as_str());
    let log = events.until("log", has_line("greeting=hi")).await;
    assert_eq!(log["serviceId"], id.as_str());
    let metrics = events
        .until("metrics", |data| data["runtime"]["ramMb"].is_u64())
        .await;
    assert_eq!(metrics["serviceId"], id.as_str());

    let (status, logs) = daemon.get(&format!("/api/services/{id}/logs")).await;
    assert_eq!(status, StatusCode::OK);
    assert!(has_line("greeting=hi")(&logs), "{logs}");
    let (_, last) = daemon.get(&format!("/api/services/{id}/logs?tail=1")).await;
    assert_eq!(last["lines"].as_array().unwrap().len(), 1);

    let (status, refused) = daemon.action(id, "run").await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(refused["error"], "refused");
    assert!(text(&refused["message"]).contains("already running"));

    let (status, stopping) = daemon.action(id, "stop").await;
    assert_eq!(status, StatusCode::ACCEPTED, "{stopping}");
    events.until("status", state_is("stopped")).await;
    wait_until(|| !alive(pid)).await;
    daemon.shut_down().await;
}

#[tokio::test]
async fn nothing_that_is_running_or_building_can_be_removed() {
    let sandbox = Sandbox::new();
    let daemon = sandbox.start().await;
    let source = sandbox.folder("app");
    let flag = sandbox.root().join("finish-build");
    let build = format!(
        "echo $$ > '{}'; while [ ! -f '{}' ]; do sleep 0.05; done; exit 3",
        sandbox.pid_dir("build").join("build.pid").display(),
        flag.display()
    );
    let workspace = daemon.workspace().await;
    let (source_id, services) = daemon
        .source(
            &workspace,
            &source,
            json!([
                {"name": "tree", "cwd": source, "run": sandbox.fixture("tree", "hubfx-tree.sh"),
                 "build": build},
                {"name": "other", "cwd": source,
                 "run": sandbox.fixture("other", "hubfx-plain.sh")},
            ]),
        )
        .await;
    let (tree, other) = (&services[0], &services[1]);
    let workspace_path = format!("/api/workspaces/{workspace}");
    let source_path = format!("{workspace_path}/sources/{source_id}");
    let (_, saved) = daemon.get("/api/workspaces").await;
    let saved_source = saved[0]["sources"][0].clone();
    let mut without_tree = saved_source.clone();
    without_tree["services"].as_array_mut().unwrap().remove(0);

    daemon.action(tree, "run").await;
    let mut pids = Vec::new();
    for file in ["main", "child", "grandchild", "escaped"] {
        pids.push(sandbox.pid("tree", file).await);
    }
    for path in [&workspace_path, &source_path] {
        let (status, body) = daemon.delete(path).await;
        assert_eq!(status, StatusCode::CONFLICT, "{body}");
        assert!(text(&body["message"]).contains("\"tree\""), "{body}");
    }
    let (status, body) = daemon
        .call(Method::PUT, &source_path, Some(without_tree.clone()))
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    // A running service may be edited; only removing it is refused.
    let (status, body) = daemon
        .call(Method::PUT, &source_path, Some(saved_source))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    // The build request returns while the build is still running.
    let (status, building) = daemon.action(tree, "build").await;
    assert_eq!(status, StatusCode::ACCEPTED, "{building}");
    assert_eq!(building["status"]["state"], "building");
    let (status, body) = daemon.action(tree, "stop").await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert!(text(&body["message"]).contains("building"));
    let (status, body) = daemon.delete(&workspace_path).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");

    // Stopping the workspace: an error if nothing can be stopped, otherwise a list.
    let stop_path = format!("{workspace_path}/stop");
    let (status, body) = daemon.call(Method::POST, &stop_path, None).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    daemon.action(other, "run").await;
    let other_pid = sandbox.pid("other", "main").await;
    let (status, body) = daemon.call(Method::POST, &stop_path, None).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    assert_eq!(body["stopping"], json!([other]));
    assert_eq!(body["refused"][0]["serviceId"], tree.as_str());
    daemon.wait_for_status(other, "stopped").await;
    wait_until(|| !alive(other_pid)).await;

    fs::write(&flag, "").unwrap();
    daemon.wait_for_status(tree, "running").await;
    let (_, runtimes) = daemon.get("/api/runtime").await;
    assert_eq!(runtimes[tree]["lastBuild"]["ok"], false);
    assert_eq!(runtimes[tree]["lastBuild"]["code"], 3);

    let (status, body) = daemon.call(Method::POST, &stop_path, None).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    assert_eq!(body, json!({"stopping": [tree], "refused": []}));
    daemon.wait_for_status(tree, "stopped").await;
    wait_until(|| pids.iter().all(|pid| !alive(*pid))).await;

    let (status, updated) = daemon
        .call(Method::PUT, &source_path, Some(without_tree))
        .await;
    assert_eq!(status, StatusCode::OK, "{updated}");
    assert_eq!(updated["services"].as_array().unwrap().len(), 1);
    assert_eq!(daemon.delete(&source_path).await.0, StatusCode::NO_CONTENT);
    assert_eq!(
        daemon.delete(&workspace_path).await.0,
        StatusCode::NO_CONTENT
    );
    assert_eq!(daemon.get("/api/workspaces").await.1, json!([]));
    daemon.shut_down().await;
}

#[tokio::test]
async fn a_failure_after_the_answer_arrives_as_an_event() {
    let sandbox = Sandbox::new();
    let daemon = sandbox.start().await;
    let source = sandbox.folder("app");
    let cwd = sandbox.folder("app/sub");
    let workspace = daemon.workspace().await;
    let (_, services) = daemon
        .source(
            &workspace,
            &source,
            json!([{"name": "sub", "cwd": cwd, "run": sandbox.fixture("sub", "hubfx-plain.sh")}]),
        )
        .await;
    let id = &services[0];
    daemon.action(id, "run").await;
    let pid = sandbox.pid("sub", "main").await;
    fs::remove_dir(&cwd).unwrap();
    let mut events = daemon.events("").await;

    let (status, body) = daemon.action(id, "restart").await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    let failure = events.until("actionError", |_| true).await;

    assert_eq!(failure["serviceId"], id.as_str());
    assert_eq!(failure["action"], "restart");
    assert!(text(&failure["message"]).contains("cannot start"));
    wait_until(|| !alive(pid)).await;
    // Known at once, so it is the answer to the request.
    let (status, body) = daemon.action(id, "run").await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{body}");
    assert_eq!(body["error"], "internal");
    daemon.shut_down().await;
}

#[tokio::test]
async fn shutting_down_leaves_services_running_and_they_are_found_again() {
    let sandbox = Sandbox::new();
    let daemon = sandbox.start().await;
    let source = sandbox.folder("web");
    let workspace = daemon.workspace().await;
    let (_, services) = daemon
        .source(
            &workspace,
            &source,
            json!([{"name": "web", "cwd": source,
                    "run": sandbox.fixture("web", "hubfx-plain.sh")}]),
        )
        .await;
    let id = &services[0];
    daemon.action(id, "run").await;
    let pid = sandbox.pid("web", "main").await;
    let mut events = daemon.events(&format!("?logs={id}")).await;

    // An open event stream must not keep the server alive.
    let started = Instant::now();
    daemon.shut_down().await;
    assert!(started.elapsed() < Duration::from_secs(2));
    while events.next().await.is_some() {}
    assert!(alive(pid));

    let daemon = sandbox.start().await;
    assert_eq!(daemon.status_of(id).await, "running");
    assert_eq!(daemon.action(id, "stop").await.0, StatusCode::ACCEPTED);
    daemon.wait_for_status(id, "stopped").await;
    daemon.shut_down().await;
}

#[tokio::test]
async fn requests_for_another_host_name_are_refused() {
    let sandbox = Sandbox::new();
    let daemon = sandbox.start().await;
    let send = async |method: Method, path: &str, host: &str| {
        let response = daemon
            .client
            .request(method, format!("{}{path}", daemon.base))
            .header(HOST, host)
            .send()
            .await
            .unwrap();
        (response.status(), response.text().await.unwrap())
    };

    for (method, path) in [
        (Method::GET, "/api/workspaces"),
        (Method::GET, "/api/events"),
        (Method::POST, "/api/services/x/run"),
        (Method::GET, "/"),
    ] {
        let (status, body) = send(method, path, "evil.example:7788").await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{path}");
        assert!(body.contains("\"forbiddenHost\""), "{body}");
    }
    for host in ["localhost:5173", "127.0.0.1"] {
        let (status, _) = send(Method::GET, "/api/workspaces", host).await;
        assert_eq!(status, StatusCode::OK, "{host}");
    }
    daemon.shut_down().await;
}

#[tokio::test]
async fn requests_from_pages_of_another_origin_are_refused() {
    let sandbox = Sandbox::new();
    let daemon = sandbox.start().await;
    let port = daemon.base.rsplit_once(':').unwrap().1;
    let send = async |method: Method, path: &str, origin: Option<&str>| {
        let mut request = daemon
            .client
            .request(method.clone(), format!("{}{path}", daemon.base));
        if let Some(origin) = origin {
            request = request.header(ORIGIN, origin);
        }
        if method == Method::POST && path == "/api/workspaces" {
            request = request.json(&json!({"name": "Work"}));
        }
        let response = request.send().await.unwrap();
        assert!(!response.headers().contains_key(ACCESS_CONTROL_ALLOW_ORIGIN));
        (response.status(), response.text().await.unwrap())
    };

    for (method, path) in [
        (Method::GET, "/api/workspaces"),
        (Method::GET, "/api/events"),
        (Method::POST, "/api/workspaces"),
        (Method::POST, "/api/services/x/run"),
        (Method::OPTIONS, "/api/workspaces"),
        (Method::GET, "/"),
    ] {
        for origin in ["http://evil.example", "http://localhost:3000", "null"] {
            let (status, body) = send(method.clone(), path, Some(origin)).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{method} {path} {origin}");
            let body: Value = serde_json::from_str(&body).unwrap();
            assert_eq!(body["error"], "forbiddenOrigin");
            assert!(body["message"].is_string());
        }
    }
    assert_eq!(daemon.get("/api/workspaces").await.1, json!([]));

    let allowed = [
        Some(format!("http://127.0.0.1:{port}")),
        Some(format!("http://localhost:{port}")),
        Some("http://localhost:5173".to_owned()),
        Some("http://127.0.0.1:5173".to_owned()),
        None,
    ];
    for origin in allowed {
        let (status, body) = send(Method::POST, "/api/workspaces", origin.as_deref()).await;
        assert_eq!(status, StatusCode::CREATED, "{origin:?}: {body}");
        let (status, _) = send(Method::GET, "/api/workspaces", origin.as_deref()).await;
        assert_eq!(status, StatusCode::OK, "{origin:?}");
    }
    daemon.shut_down().await;
}

#[tokio::test]
async fn errors_are_json_with_a_fitting_status() {
    let sandbox = Sandbox::new();
    let daemon = sandbox.start().await;
    let source = sandbox.folder("shared");
    let first = daemon.workspace().await;
    let second = daemon.workspace().await;
    daemon.source(&first, &source, json!([])).await;

    let (status, body) = daemon
        .post(
            &format!("/api/workspaces/{second}/sources"),
            json!({"path": source}),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["error"], "conflict");
    assert!(text(&body["message"]).contains("already added"));

    let (status, renamed) = daemon
        .call(
            Method::PUT,
            &format!("/api/workspaces/{second}"),
            Some(json!({"name": "Home"})),
        )
        .await;
    assert_eq!((status, &renamed["name"]), (StatusCode::OK, &json!("Home")));

    let cases = [
        (
            Method::POST,
            "/api/workspaces",
            Some(json!({"name": " "})),
            400,
        ),
        (Method::POST, "/api/workspaces", Some(json!({})), 400),
        // Without a JSON body, as a form on another web site would send it.
        (Method::POST, "/api/workspaces", None, 400),
        (Method::DELETE, "/api/workspaces/nope", None, 404),
        (Method::POST, "/api/workspaces/nope/stop", None, 404),
        (Method::POST, "/api/services/nope/run", None, 404),
        (Method::GET, "/api/services/nope/logs", None, 404),
        (Method::GET, "/api/events?logs=nope", None, 404),
        (Method::GET, "/api/events?tail=x", None, 400),
        (Method::GET, "/api/nope", None, 404),
        (Method::GET, "/api/workspaces/a/b/c", None, 404),
        (Method::PATCH, "/api/workspaces", None, 405),
    ];
    for (method, path, body, expected) in cases {
        let (status, answer) = daemon.call(method.clone(), path, body).await;
        assert_eq!(status.as_u16(), expected, "{method} {path}: {answer}");
        assert!(answer["error"].is_string(), "{method} {path}: {answer}");
        assert!(answer["message"].is_string(), "{method} {path}: {answer}");
    }
    daemon.shut_down().await;
}

#[tokio::test]
async fn sources_come_with_the_current_branch_which_is_not_saved() {
    let sandbox = Sandbox::new();
    let daemon = sandbox.start().await;
    let repo = sandbox.folder("mono");
    let head = sandbox.folder("mono/.git").join("HEAD");
    fs::write(&head, "ref: refs/heads/main\n").unwrap();
    let nested = sandbox.folder("mono/apps/web");
    let plain = sandbox.folder("plain");
    let workspace = daemon.workspace().await;
    let sources = format!("/api/workspaces/{workspace}/sources");

    let own = sandbox.folder("mono/apps/web/own");
    let own_head = sandbox.folder("mono/apps/web/own/.git").join("HEAD");
    fs::write(&own_head, "ref: refs/heads/uat\n").unwrap();
    let services = json!([
        {"name": "web", "cwd": nested, "run": "true"},
        {"name": "own", "cwd": own, "run": "true"},
    ]);
    let (status, added) = daemon
        .post(&sources, json!({"path": nested, "services": services}))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{added}");
    assert_eq!(added["branch"], "main");
    assert_eq!(added["services"][0].get("branch"), Some(&Value::Null));
    assert_eq!(added["services"][1]["branch"], "uat");
    assert_eq!(added["services"][1]["name"], "own");
    let (_, other) = daemon.post(&sources, json!({"path": plain})).await;
    assert_eq!(other.get("branch"), Some(&Value::Null), "{other}");

    // Read again for every answer, whatever a client sends back.
    fs::write(&head, "ref: refs/heads/feature/x\n").unwrap();
    fs::write(&own_head, "ref: refs/heads/fix/y\n").unwrap();
    let (_, saved) = daemon.get("/api/workspaces").await;
    assert_eq!(saved[0]["sources"][0]["branch"], "feature/x");
    assert_eq!(saved[0]["sources"][0]["services"][1]["branch"], "fix/y");
    assert_eq!(saved[0]["sources"][0]["path"], json!(nested));
    assert_eq!(saved[0]["sources"][1]["branch"], Value::Null);
    let source_path = format!("{sources}/{}", text(&added["id"]));
    let mut stale = added.clone();
    stale["branch"] = json!("made-up");
    stale["services"][1]["branch"] = json!("made-up");
    let (_, updated) = daemon.call(Method::PUT, &source_path, Some(stale)).await;
    assert_eq!(updated["branch"], "feature/x", "{updated}");
    assert_eq!(updated["services"][1]["branch"], "fix/y", "{updated}");
    let (_, renamed) = daemon
        .call(
            Method::PUT,
            &format!("/api/workspaces/{workspace}"),
            Some(json!({"name": "Mono"})),
        )
        .await;
    assert_eq!(renamed["sources"][0]["branch"], "feature/x", "{renamed}");

    let registry = fs::read_to_string(sandbox.root().join("data/workspaces.json")).unwrap();
    assert!(!registry.contains("branch"), "{registry}");
    assert_eq!(fs::read_dir(repo.join(".git")).unwrap().count(), 1);
    daemon.shut_down().await;
}

#[tokio::test]
async fn the_folder_browser_stays_in_the_home_folder() {
    let sandbox = Sandbox::new();
    let daemon = sandbox.start().await;
    let home = sandbox.home();
    sandbox.folder("alpha/inner");
    sandbox.folder("Beta/.git");
    sandbox.folder(".hidden");
    fs::write(home.join("file.txt"), "").unwrap();
    let outside = sandbox.root().join("outside");
    fs::create_dir(&outside).unwrap();
    symlink(&outside, home.join("link")).unwrap();
    let browse = async |path: &Path| {
        daemon
            .get(&format!("/api/fs/dirs?path={}", path.display()))
            .await
    };

    let expected = json!({
        "path": home,
        "parent": null,
        "dirs": [{"name": "alpha", "isGitRepo": false}, {"name": "Beta", "isGitRepo": true}],
    });
    assert_eq!(browse(&home).await, (StatusCode::OK, expected.clone()));
    assert_eq!(daemon.get("/api/fs/dirs").await.1, expected);
    let (status, inner) = browse(&home.join("alpha")).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(inner["parent"], json!(home));
    assert_eq!(inner["dirs"][0]["name"], "inner");

    for path in [
        outside.clone(),
        sandbox.root(),
        PathBuf::from("/"),
        PathBuf::from("/no-such-folder"),
        home.join("link"),
        home.join("../outside"),
        home.join("missing/../../outside"),
        PathBuf::from("alpha"),
        home.join("file.txt"),
    ] {
        let (status, body) = browse(&path).await;
        assert_eq!(
            status,
            StatusCode::BAD_REQUEST,
            "{}: {body}",
            path.display()
        );
    }
    assert_eq!(browse(&home.join("missing")).await.0, StatusCode::NOT_FOUND);
    daemon.shut_down().await;
}

#[tokio::test]
async fn folders_are_scanned_without_saving_anything() {
    let sandbox = Sandbox::new();
    let daemon = sandbox.start().await;
    let parent = sandbox.folder("code");
    let repo = sandbox.folder("code/shop");
    sandbox.folder("code/shop/.git");
    fs::write(repo.join("package.json"), r#"{"scripts":{"dev":"vite"}}"#).unwrap();

    let (status, services) = daemon.post("/api/scan", json!({"path": repo})).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        services,
        json!([{"id": "", "name": "shop", "cwd": repo, "run": "npm run dev"}])
    );
    let (status, repos) = daemon
        .post("/api/find-repos", json!({"path": parent}))
        .await;
    assert_eq!((status, repos), (StatusCode::OK, json!([repo])));
    for path in ["/api/scan", "/api/find-repos"] {
        let missing = json!({"path": parent.join("missing")});
        assert_eq!(daemon.post(path, missing).await.0, StatusCode::BAD_REQUEST);
    }
    assert_eq!(daemon.get("/api/workspaces").await.1, json!([]));
    daemon.shut_down().await;
}

#[tokio::test]
async fn the_built_ui_is_served_once_it_exists() {
    let sandbox = Sandbox::new();
    let daemon = sandbox.start().await;
    assert_eq!(daemon.get("/").await.0, StatusCode::NOT_FOUND);

    let ui = sandbox.root().join("ui");
    fs::create_dir_all(ui.join("assets")).unwrap();
    fs::write(ui.join("index.html"), "<p>hub</p>").unwrap();
    fs::write(ui.join("assets/app.js"), "run()").unwrap();

    for path in ["/", "/workspaces/abc", "/logs"] {
        let (status, body) = daemon.get(path).await;
        assert_eq!(
            (status, body),
            (StatusCode::OK, json!("<p>hub</p>")),
            "{path}"
        );
    }
    assert_eq!(daemon.get("/assets/app.js").await.1, json!("run()"));
    for path in ["/api", "/api/", "/api/nope", "/api/workspaces/a/b/c"] {
        let (status, body) = daemon.get(path).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{path}: {body}");
        assert_eq!(body["error"], "notFound", "{path}");
    }
    daemon.shut_down().await;
}
