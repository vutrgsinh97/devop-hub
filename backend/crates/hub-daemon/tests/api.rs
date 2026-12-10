//! The API over real loopback connections, with a temporary data folder and the fixture
//! processes from `backend/tests/fixtures`. Everything a test starts is killed again,
//! also when it fails.

use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, mpsc};
use std::time::{Duration, Instant, SystemTime};

use hub_core::{SecretError, SecretStore};
use hub_daemon::{App, Options, TaskOptions, serve};
use hub_tasks::Glab;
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

#[path = "api/jobs.rs"]
mod jobs;

const PATIENCE: Duration = Duration::from_secs(15);

/// Secrets in memory, so that no test touches the Keychain.
#[derive(Default)]
struct MemorySecrets {
    saved: Mutex<BTreeMap<String, String>>,
    /// Makes every use fail, as a refused Keychain prompt does.
    refused: AtomicBool,
    /// Makes the next delete wait for an answer, as an open Keychain prompt does.
    prompt: Mutex<Option<mpsc::Receiver<()>>>,
    prompting: AtomicBool,
}

impl MemorySecrets {
    fn saved(&self) -> BTreeMap<String, String> {
        self.saved.lock().unwrap().clone()
    }

    fn refuse(&self, refused: bool) {
        self.refused.store(refused, Ordering::SeqCst);
    }

    /// The next delete waits until the returned sender is used or dropped.
    fn prompt_on_delete(&self) -> mpsc::Sender<()> {
        let (answer, answered) = mpsc::channel();
        self.prompting.store(false, Ordering::SeqCst);
        *self.prompt.lock().unwrap() = Some(answered);
        answer
    }

    fn open(&self) -> Result<MutexGuard<'_, BTreeMap<String, String>>, SecretError> {
        if self.refused.load(Ordering::SeqCst) {
            return Err(SecretError("access denied".to_owned()));
        }
        Ok(self.saved.lock().unwrap())
    }
}

impl SecretStore for MemorySecrets {
    fn get(&self, account: &str) -> Result<Option<String>, SecretError> {
        Ok(self.open()?.get(account).cloned())
    }

    fn set(&self, account: &str, secret: &str) -> Result<(), SecretError> {
        self.open()?.insert(account.to_owned(), secret.to_owned());
        Ok(())
    }

    fn delete(&self, account: &str) -> Result<(), SecretError> {
        let prompt = self.prompt.lock().unwrap().take();
        if let Some(answered) = prompt {
            self.prompting.store(true, Ordering::SeqCst);
            // A dropped sender answers too, so a failed test does not hang.
            let _ = answered.recv();
        }
        self.open()?.remove(account);
        Ok(())
    }
}

/// A temporary home, data and UI folder. Dropping it kills what was started in it.
struct Sandbox {
    dir: TempDir,
    secrets: Arc<MemorySecrets>,
    job_timeout: Duration,
    build_timeout: Duration,
    /// There is none unless a test writes a fake one.
    pnpm: PathBuf,
    install_timeout: Duration,
}

impl Sandbox {
    fn new() -> Self {
        let sandbox = Self {
            dir: tempfile::tempdir().unwrap(),
            secrets: Arc::default(),
            job_timeout: hub_daemon::JOB_TIMEOUT,
            build_timeout: hub_daemon::BUILD_TIMEOUT,
            pnpm: "/nonexistent/pnpm".into(),
            install_timeout: hub_daemon::INSTALL_TIMEOUT,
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
        self.start_with(hub_git::Timeouts::default()).await
    }

    async fn start_with(&self, git_timeouts: hub_git::Timeouts) -> Daemon {
        let app = App::open(Options {
            git_timeouts,
            job_timeout: self.job_timeout,
            build_timeout: self.build_timeout,
            pnpm: self.pnpm.clone(),
            install_timeout: self.install_timeout,
            tasks: TaskOptions {
                glab: Glab::new("/nonexistent/glab", Duration::from_secs(1)),
                secrets: self.secrets.clone(),
                redmine_timeout: Duration::from_secs(1),
            },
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

#[tokio::test]
async fn info_names_the_version_the_port_and_the_data_folder() {
    let sandbox = Sandbox::new();
    let daemon = sandbox.start().await;
    let port: u16 = daemon.base.rsplit(':').next().unwrap().parse().unwrap();

    let (status, info) = daemon.get("/api/info").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        info,
        json!({
            "version": env!("CARGO_PKG_VERSION"),
            "port": port,
            "dataDir": sandbox.root().join("data"),
        })
    );
    daemon.shut_down().await;
}

fn git(dir: &Path, args: &[&str]) {
    let output = std::process::Command::new("git")
        .args([
            "-c",
            "user.name=test",
            "-c",
            "user.email=test@example.invalid",
        ])
        .args(["-c", "commit.gpgsign=false"])
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// A clone of a local bare repository in the home folder, as `home/<name>`.
fn clone_with_origin(sandbox: &Sandbox, name: &str) -> PathBuf {
    let origin = sandbox.root().join("origin.git");
    let seed = sandbox.root().join("seed");
    fs::create_dir_all(&origin).unwrap();
    fs::create_dir_all(&seed).unwrap();
    git(&origin, &["init", "--bare", "-b", "main"]);
    git(&seed, &["init", "-b", "main"]);
    fs::write(seed.join("file"), "1").unwrap();
    git(&seed, &["add", "."]);
    git(&seed, &["commit", "-m", "first"]);
    git(
        &seed,
        &["push", origin.to_str().unwrap(), "main:main", "main:uat"],
    );
    git(&sandbox.home(), &["clone", origin.to_str().unwrap(), name]);
    sandbox.home().join(name)
}

#[tokio::test]
async fn git_status_branches_and_actions_per_source() {
    let sandbox = Sandbox::new();
    let daemon = sandbox.start().await;
    let repo = clone_with_origin(&sandbox, "repo");
    let plain = sandbox.folder("plain");
    let workspace = daemon.workspace().await;
    let (source, _) = daemon.source(&workspace, &repo, json!([])).await;
    let (no_repo, _) = daemon.source(&workspace, &plain, json!([])).await;
    let base = format!("/api/workspaces/{workspace}/sources/{source}/git");

    let (status, all) = daemon
        .get(&format!("/api/workspaces/{workspace}/git"))
        .await;
    assert_eq!(status, StatusCode::OK, "{all}");
    let clean = json!({
        "branch": "main", "detached": false, "upstream": "origin/main",
        "ahead": 0, "behind": 0, "changes": 0,
    });
    assert_eq!(
        all,
        json!({"sources": {source.as_str(): clean, no_repo.as_str(): null}, "services": {}})
    );

    let (status, branches) = daemon.get(&format!("{base}/branches")).await;
    assert_eq!(status, StatusCode::OK, "{branches}");
    assert_eq!(
        branches,
        json!({"branches": [
            {"name": "main", "remote": false, "current": true},
            {"name": "uat", "remote": true, "current": false},
        ]})
    );

    let (status, fetched) = daemon.post(&format!("{base}/fetch"), json!(null)).await;
    assert_eq!((status, &fetched), (StatusCode::OK, &clean));
    let (status, pulled) = daemon.post(&format!("{base}/pull"), json!(null)).await;
    assert_eq!((status, &pulled), (StatusCode::OK, &clean));

    // A change blocks checkout and pull.
    fs::write(repo.join("untracked"), "x").unwrap();
    for (action, body) in [
        ("checkout", json!({"branch": "uat"})),
        ("pull", json!(null)),
    ] {
        let (status, error) = daemon.post(&format!("{base}/{action}"), body).await;
        assert_eq!(status, StatusCode::CONFLICT, "{action}: {error}");
        assert_eq!(error["error"], "refused");
        assert_eq!(error["message"], "Commit or stash your changes first");
    }
    let (_, all) = daemon
        .get(&format!("/api/workspaces/{workspace}/git"))
        .await;
    assert_eq!(all["sources"][&source]["changes"], 1);
    fs::remove_file(repo.join("untracked")).unwrap();

    let (status, error) = daemon
        .post(&format!("{base}/checkout"), json!({"branch": "nope"}))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{error}");
    assert_eq!(error["error"], "badRequest");
    let (status, _) = daemon.post(&format!("{base}/checkout"), json!({})).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    let (status, switched) = daemon
        .post(&format!("{base}/checkout"), json!({"branch": "uat"}))
        .await;
    assert_eq!(status, StatusCode::OK, "{switched}");
    assert_eq!(switched["branch"], "uat");
    assert_eq!(switched["upstream"], "origin/uat");
    // The plain branch read of the workspace list follows.
    let (_, listed) = daemon.get("/api/workspaces").await;
    assert_eq!(listed[0]["sources"][0]["branch"], "uat");

    // No upstream.
    git(&repo, &["switch", "-c", "local"]);
    let (status, error) = daemon.post(&format!("{base}/pull"), json!(null)).await;
    assert_eq!(status, StatusCode::CONFLICT, "{error}");
    assert_eq!(error["error"], "refused");
    assert_eq!(error["message"], "No upstream branch");
    daemon.shut_down().await;
}

#[tokio::test]
async fn git_routes_answer_404_without_a_repository_workspace_or_source() {
    let sandbox = Sandbox::new();
    let daemon = sandbox.start().await;
    let plain = sandbox.folder("plain");
    let workspace = daemon.workspace().await;
    let (source, _) = daemon.source(&workspace, &plain, json!([])).await;
    let base = format!("/api/workspaces/{workspace}/sources/{source}/git");

    let (status, error) = daemon.get(&format!("{base}/branches")).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{error}");
    assert_eq!(error["error"], "notFound");
    for action in ["fetch", "pull", "checkout"] {
        let (status, error) = daemon
            .post(&format!("{base}/{action}"), json!({"branch": "main"}))
            .await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{action}: {error}");
        assert_eq!(error["error"], "notFound");
    }

    let unknown = [
        "/api/workspaces/nope/git".to_owned(),
        format!("/api/workspaces/nope/sources/{source}/git/branches"),
        format!("/api/workspaces/{workspace}/sources/nope/git/branches"),
    ];
    for path in unknown {
        let (status, error) = daemon.get(&path).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{path}: {error}");
        assert_eq!(error["error"], "notFound");
    }
    daemon.shut_down().await;
}

/// Makes `repo` fetch through an ssh command that writes the returned `started` file and
/// then waits until the returned `release` file exists, when it fails. It gives up after
/// about 30 seconds, so a test that fails before the release leaves nothing running.
fn gated_ssh(sandbox: &Sandbox, repo: &Path, name: &str) -> (PathBuf, PathBuf) {
    let started = sandbox.root().join(format!("{name}.started"));
    let release = sandbox.root().join(format!("{name}.release"));
    let script = sandbox.root().join(format!("{name}-ssh.sh"));
    fs::write(
        &script,
        format!(
            "#!/bin/sh\necho $$ > '{}'\ni=0\nwhile [ ! -e '{}' ] && [ $i -lt 600 ]; do sleep 0.05; i=$((i+1)); done\nexit 1\n",
            started.display(),
            release.display()
        ),
    )
    .unwrap();
    fs::set_permissions(&script, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    git(
        repo,
        &["config", "core.sshCommand", script.to_str().unwrap()],
    );
    git(
        repo,
        &["remote", "set-url", "origin", "ssh://example.invalid/repo"],
    );
    (started, release)
}

/// Waits up to 5 seconds, and not longer than needed.
async fn wait_for_file(path: &Path) {
    let start = Instant::now();
    while !path.exists() {
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "{} never appeared",
            path.display()
        );
        sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test]
async fn a_second_git_action_on_a_source_is_a_conflict() {
    let sandbox = Sandbox::new();
    let daemon = sandbox.start().await;
    let repo = clone_with_origin(&sandbox, "repo");
    let (started, release) = gated_ssh(&sandbox, &repo, "busy");
    let workspace = daemon.workspace().await;
    let (source, _) = daemon.source(&workspace, &repo, json!([])).await;
    let fetch = format!("/api/workspaces/{workspace}/sources/{source}/git/fetch");

    let first = daemon.post(&fetch, json!(null));
    let second = async {
        wait_for_file(&started).await;
        let busy = daemon.post(&fetch, json!(null)).await;
        // The first action ends once it is let go.
        fs::write(&release, "").unwrap();
        busy
    };
    let ((status, failed), (busy_status, busy)) = tokio::join!(first, second);

    assert_eq!(busy_status, StatusCode::CONFLICT, "{busy}");
    assert_eq!(busy["error"], "conflict");
    assert_eq!(busy["message"], "Another Git action is running");
    assert_eq!(status, StatusCode::CONFLICT, "{failed}");
    assert_eq!(failed["error"], "refused");
    daemon.shut_down().await;
}

#[tokio::test]
async fn a_git_action_that_takes_too_long_is_refused_as_timed_out() {
    let sandbox = Sandbox::new();
    let daemon = sandbox
        .start_with(hub_git::Timeouts {
            fetch: Duration::from_millis(500),
            ..hub_git::Timeouts::default()
        })
        .await;
    let repo = clone_with_origin(&sandbox, "repo");
    // Never released: only the timeout ends it.
    gated_ssh(&sandbox, &repo, "slow");
    let workspace = daemon.workspace().await;
    let (source, _) = daemon.source(&workspace, &repo, json!([])).await;

    let (status, error) = daemon
        .post(
            &format!("/api/workspaces/{workspace}/sources/{source}/git/fetch"),
            json!(null),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{error}");
    assert_eq!(error["error"], "refused");
    assert_eq!(error["message"], "git timed out");
    daemon.shut_down().await;
}

#[tokio::test]
async fn services_in_one_own_repository_share_the_git_lock() {
    let sandbox = Sandbox::new();
    let daemon = sandbox.start().await;
    // Two services in folders of the same repository, which is nested in the source's.
    let parent = clone_with_origin(&sandbox, "parent");
    let own = parent.join("own");
    fs::create_dir_all(own.join("sub")).unwrap();
    git(&own, &["init", "-b", "main"]);
    git(
        &own,
        &["remote", "add", "origin", "ssh://example.invalid/own"],
    );
    let (started, release) = gated_ssh(&sandbox, &own, "shared");
    let workspace = daemon.workspace().await;
    let (_, services) = daemon
        .source(
            &workspace,
            &parent,
            json!([
                {"name": "a", "cwd": own, "run": "true"},
                {"name": "b", "cwd": own.join("sub"), "run": "true"},
            ]),
        )
        .await;
    let first_path = format!("/api/services/{}/git/fetch", services[0]);
    let second_path = format!("/api/services/{}/git/fetch", services[1]);

    let first = daemon.post(&first_path, json!(null));
    let second = async {
        wait_for_file(&started).await;
        let busy = daemon.post(&second_path, json!(null)).await;
        fs::write(&release, "").unwrap();
        busy
    };
    let ((status, _), (busy_status, busy)) = tokio::join!(first, second);

    assert_eq!(busy_status, StatusCode::CONFLICT, "{busy}");
    assert_eq!(busy["error"], "conflict");
    assert_eq!(status, StatusCode::CONFLICT);
    daemon.shut_down().await;
}

#[tokio::test]
async fn services_with_a_repository_of_their_own_have_git_too() {
    let sandbox = Sandbox::new();
    let daemon = sandbox.start().await;
    // `parent` is a repository holding the services `api` (own repository, with the
    // branch uat on origin) and `shared` (just a folder of the parent repository).
    let parent = clone_with_origin(&sandbox, "parent");
    let own = parent.join("api");
    fs::create_dir(&own).unwrap();
    let own_origin = sandbox.root().join("own-origin.git");
    fs::create_dir(&own_origin).unwrap();
    git(&own_origin, &["init", "--bare", "-b", "main"]);
    git(&own, &["init", "-b", "main"]);
    fs::write(own.join("file"), "1").unwrap();
    git(&own, &["add", "."]);
    git(&own, &["commit", "-m", "first"]);
    git(
        &own,
        &["remote", "add", "origin", own_origin.to_str().unwrap()],
    );
    git(&own, &["push", "-u", "origin", "main", "main:uat"]);
    let shared = parent.join("shared");
    fs::create_dir(&shared).unwrap();

    let workspace = daemon.workspace().await;
    let (source, services) = daemon
        .source(
            &workspace,
            &parent,
            json!([
                {"name": "api", "cwd": own, "run": "true"},
                {"name": "shared", "cwd": shared, "run": "true"},
            ]),
        )
        .await;
    let (api, shared) = (&services[0], &services[1]);

    let (status, all) = daemon
        .get(&format!("/api/workspaces/{workspace}/git"))
        .await;
    assert_eq!(status, StatusCode::OK, "{all}");
    assert_eq!(all["sources"][&source]["branch"], "main");
    // `api` is untracked in the parent repository: one change there, none of its own.
    assert_eq!(all["sources"][&source]["changes"], 1);
    assert_eq!(all["services"][api]["branch"], "main");
    assert_eq!(all["services"][api]["changes"], 0);
    assert!(all["services"].get(shared).is_none(), "{all}");

    let base = format!("/api/services/{api}/git");
    let (status, branches) = daemon.get(&format!("{base}/branches")).await;
    assert_eq!(status, StatusCode::OK, "{branches}");
    assert_eq!(branches["branches"][0]["name"], "main");
    let (status, fetched) = daemon.post(&format!("{base}/fetch"), json!(null)).await;
    assert_eq!(
        (status, &fetched["branch"]),
        (StatusCode::OK, &json!("main"))
    );
    let (status, switched) = daemon
        .post(&format!("{base}/checkout"), json!({"branch": "uat"}))
        .await;
    assert_eq!(status, StatusCode::OK, "{switched}");
    assert_eq!(switched["branch"], "uat");
    let (status, pulled) = daemon.post(&format!("{base}/pull"), json!(null)).await;
    assert_eq!((status, &pulled["branch"]), (StatusCode::OK, &json!("uat")));

    // A change in its own repository blocks it.
    fs::write(own.join("untracked"), "x").unwrap();
    let (_, all) = daemon
        .get(&format!("/api/workspaces/{workspace}/git"))
        .await;
    assert_eq!(all["services"][api]["changes"], 1);
    for (action, body) in [
        ("checkout", json!({"branch": "main"})),
        ("pull", json!(null)),
    ] {
        let (status, error) = daemon.post(&format!("{base}/{action}"), body).await;
        assert_eq!(status, StatusCode::CONFLICT, "{action}: {error}");
        assert_eq!(error["error"], "refused");
        assert_eq!(error["message"], "Commit or stash your changes first");
    }

    // No repository of its own, or no such service.
    let shared_base = format!("/api/services/{shared}/git");
    let (status, error) = daemon.get(&format!("{shared_base}/branches")).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{error}");
    assert_eq!(error["error"], "notFound");
    assert_eq!(
        error["message"],
        "This service has no repository of its own"
    );
    for action in ["fetch", "pull", "checkout"] {
        let (status, error) = daemon
            .post(
                &format!("{shared_base}/{action}"),
                json!({"branch": "main"}),
            )
            .await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{action}: {error}");
    }
    let (status, error) = daemon.get("/api/services/nope/git/branches").await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{error}");
    daemon.shut_down().await;
}

#[tokio::test]
async fn exits_and_failed_builds_are_notified_and_kept_but_a_stop_is_not() {
    let sandbox = Sandbox::new();
    let daemon = sandbox.start().await;
    let source = sandbox.folder("app");
    let workspace = daemon.workspace().await;
    let (_, services) = daemon
        .source(
            &workspace,
            &source,
            json!([
                {"name": "stopped", "cwd": source, "run": "sleep 30"},
                {"name": "broken", "cwd": source, "run": "exit 3", "build": "exit 4"},
            ]),
        )
        .await;
    let (stopped, broken) = (&services[0], &services[1]);
    let mut events = daemon.events("").await;

    daemon.action(stopped, "run").await;
    daemon.wait_for_status(stopped, "running").await;
    daemon.action(stopped, "stop").await;
    daemon.wait_for_status(stopped, "stopped").await;

    daemon.action(broken, "run").await;
    let exit = events.until("notification", |_| true).await;
    assert_eq!(exit["kind"], "service_exited");
    assert_eq!(exit["serviceId"], broken.as_str());
    assert_eq!(exit["serviceName"], "broken");
    assert_eq!(exit["workspaceId"], workspace.as_str());
    assert_eq!(exit["detail"], json!({"code": 3}));
    assert_eq!(exit["readAt"], Value::Null);

    // The service stays exited after the build, which is not a second exit.
    daemon.action(broken, "build").await;
    let build = events.until("notification", |_| true).await;
    assert_eq!(build["kind"], "build_failed");
    assert_eq!(build["detail"], json!({"code": 4}));

    let (status, listed) = daemon.get("/api/notifications").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(listed, json!([build, exit]));

    let (status, error) = daemon.post("/api/notifications/read", json!({})).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{error}");
    let (status, body) = daemon
        .post("/api/notifications/read", json!({"ids": [exit["id"]]}))
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let (_, listed) = daemon.get("/api/notifications").await;
    assert_eq!(listed[0]["readAt"], Value::Null);
    assert!(listed[1]["readAt"].is_u64(), "{listed}");
    daemon
        .post("/api/notifications/read", json!({"all": true}))
        .await;
    let (_, read) = daemon.get("/api/notifications").await;
    assert!(read[0]["readAt"].is_u64(), "{read}");
    drop(events);
    daemon.shut_down().await;

    let daemon = sandbox.start().await;
    let (_, reloaded) = daemon.get("/api/notifications").await;
    assert_eq!(reloaded, read);
    daemon.shut_down().await;
}

const SECRET: &str = "hush-7f3a";

/// The saved workspace, as the listing shows it.
async fn listed(daemon: &Daemon) -> Value {
    let (status, workspaces) = daemon.get("/api/workspaces").await;
    assert_eq!(status, StatusCode::OK, "{workspaces}");
    workspaces[0].clone()
}

async fn put(daemon: &Daemon, path: &str, body: Value) -> (StatusCode, Value) {
    daemon.call(Method::PUT, path, Some(body)).await
}

async fn log_of(daemon: &Daemon, service: &str) -> Vec<String> {
    let (_, log) = daemon.get(&format!("/api/services/{service}/logs")).await;
    let lines = log["lines"].as_array().unwrap();
    lines.iter().map(text).collect()
}

async fn wait_for_lines(daemon: &Daemon, service: &str, line: &str, count: usize) {
    let start = Instant::now();
    loop {
        let lines = log_of(daemon, service).await;
        if lines.iter().filter(|found| *found == line).count() >= count {
            return;
        }
        assert!(start.elapsed() < PATIENCE, "no {line:?} in {lines:?}");
        sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test]
async fn shared_env_and_secrets_are_saved_without_ever_answering_a_value() {
    let sandbox = Sandbox::new();
    let daemon = sandbox.start().await;
    let workspace = daemon.workspace().await;
    let base = format!("/api/workspaces/{workspace}");
    let account = format!("env:{workspace}:GATEWAY_SECRET");

    let (status, view) = put(&daemon, &format!("{base}/env"), json!({"env": {"A": "1"}})).await;
    assert_eq!(status, StatusCode::OK, "{view}");
    assert_eq!(view["sharedEnv"], json!({"A": "1"}));
    assert_eq!(view["secretEnvKeys"], json!([]));

    let secret = format!("{base}/secrets/GATEWAY_SECRET");
    let (status, view) = put(&daemon, &secret, json!({"value": SECRET})).await;
    assert_eq!(status, StatusCode::OK, "{view}");
    assert_eq!(view["secretEnvKeys"], json!(["GATEWAY_SECRET"]));
    assert!(!view.to_string().contains(SECRET), "{view}");
    assert_eq!(sandbox.secrets.saved()[&account], SECRET);

    assert!(!listed(&daemon).await.to_string().contains(SECRET));
    let saved = fs::read_to_string(sandbox.root().join("data/workspaces.json")).unwrap();
    assert!(saved.contains("GATEWAY_SECRET"), "{saved}");
    assert!(!saved.contains(SECRET), "{saved}");

    // A body that cannot be read is not repeated back.
    for body in [
        json!({"value": 90817263}),
        json!({"valu": SECRET}),
        json!(SECRET),
    ] {
        let (status, error) = put(&daemon, &secret, body).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{error}");
        assert_eq!(error["message"], "expected {\"value\": text}");
    }
    let (status, error) = put(&daemon, &secret, json!({"value": ""})).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{error}");

    // One name is a plain value or a secret, never both.
    for (path, body) in [
        (format!("{base}/secrets/A"), json!({"value": SECRET})),
        (format!("{base}/secrets/not-a-name"), json!({"value": "x"})),
        (
            format!("{base}/env"),
            json!({"env": {"GATEWAY_SECRET": "x"}}),
        ),
        (format!("{base}/env"), json!({"env": {"1A": "x"}})),
    ] {
        let (status, error) = put(&daemon, &path, body).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{path}: {error}");
        assert!(!error.to_string().contains(SECRET), "{error}");
    }
    assert_eq!(sandbox.secrets.saved().len(), 1);

    // A store that refuses leaves no name behind, and keeps the one it cannot delete.
    sandbox.secrets.refuse(true);
    let (status, error) = put(
        &daemon,
        &format!("{base}/secrets/OTHER"),
        json!({"value": SECRET}),
    )
    .await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{error}");
    assert!(!error.to_string().contains(SECRET), "{error}");
    let (status, error) = daemon.delete(&secret).await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{error}");
    assert_eq!(
        listed(&daemon).await["secretEnvKeys"],
        json!(["GATEWAY_SECRET"])
    );
    sandbox.secrets.refuse(false);

    let (status, _) = daemon.delete(&secret).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(sandbox.secrets.saved(), BTreeMap::new());
    assert_eq!(listed(&daemon).await["secretEnvKeys"], json!([]));
    assert_eq!(listed(&daemon).await["sharedEnv"], json!({"A": "1"}));

    let (status, _) = put(&daemon, "/api/workspaces/nope/env", json!({"env": {}})).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = daemon.delete("/api/workspaces/nope/secrets/A").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    daemon.shut_down().await;
}

#[tokio::test]
async fn services_start_with_the_shared_env_and_their_own_values_win() {
    let sandbox = Sandbox::new();
    let daemon = sandbox.start().await;
    let source = sandbox.folder("api");
    let workspace = daemon.workspace().await;
    let base = format!("/api/workspaces/{workspace}");
    // The tests run with CARGO_PKG_NAME and CARGO_PKG_VERSION set, as the daemon's own
    // environment.
    let print =
        r#"print -r -- "$ONLY_SHARED $ONLY_SECRET $BOTH $OWN $CARGO_PKG_NAME $CARGO_PKG_VERSION""#;
    let (_, services) = daemon
        .source(
            &workspace,
            &source,
            json!([{
                "name": "api",
                "cwd": source,
                "run": format!("{print}; exec sleep 30"),
                "build": print,
                "env": {"BOTH": "service", "OWN": "service"},
            }]),
        )
        .await;
    let id = &services[0];
    let shared = json!({"env": {
        "ONLY_SHARED": "shared",
        "OWN": "shared",
        "CARGO_PKG_NAME": "shared",
    }});
    let (status, view) = put(&daemon, &format!("{base}/env"), shared).await;
    assert_eq!(status, StatusCode::OK, "{view}");
    for key in ["ONLY_SECRET", "BOTH"] {
        let path = format!("{base}/secrets/{key}");
        let (status, view) = put(&daemon, &path, json!({"value": "secret"})).await;
        assert_eq!(status, StatusCode::OK, "{view}");
    }

    let expected = format!(
        "shared secret service service shared {}",
        env!("CARGO_PKG_VERSION")
    );
    let (status, runtime) = daemon.action(id, "build").await;
    assert_eq!(status, StatusCode::ACCEPTED, "{runtime}");
    wait_for_lines(&daemon, id, &expected, 1).await;
    daemon.wait_for_status(id, "stopped").await;

    let (status, runtime) = daemon.action(id, "run").await;
    assert_eq!(status, StatusCode::ACCEPTED, "{runtime}");
    wait_for_lines(&daemon, id, &expected, 2).await;

    // Secrets are read when the action is asked for, not when the service first ran.
    let path = format!("{base}/secrets/ONLY_SECRET");
    put(&daemon, &path, json!({"value": "changed"})).await;
    let changed = expected.replacen("secret", "changed", 1);
    let (status, runtime) = daemon.action(id, "restart").await;
    assert_eq!(status, StatusCode::ACCEPTED, "{runtime}");
    wait_for_lines(&daemon, id, &changed, 1).await;
    daemon.wait_for_status(id, "running").await;
    let (status, runtime) = daemon.action(id, "build-restart").await;
    assert_eq!(status, StatusCode::ACCEPTED, "{runtime}");
    // Once from the build and once from the new process.
    wait_for_lines(&daemon, id, &changed, 3).await;
    daemon.wait_for_status(id, "running").await;

    // The service's own env is still only its own.
    assert_eq!(
        listed(&daemon).await["sources"][0]["services"][0]["env"],
        json!({"BOTH": "service", "OWN": "service"})
    );
    let state = fs::read_to_string(sandbox.root().join("data/state.json")).unwrap();
    assert!(!state.contains("changed"), "{state}");

    daemon.action(id, "stop").await;
    daemon.wait_for_status(id, "stopped").await;
    daemon.shut_down().await;
}

#[tokio::test]
async fn nothing_starts_without_every_shared_secret() {
    let sandbox = Sandbox::new();
    let daemon = sandbox.start().await;
    let source = sandbox.folder("api");
    let workspace = daemon.workspace().await;
    let (_, services) = daemon
        .source(
            &workspace,
            &source,
            json!([{"name": "api", "cwd": source, "run": "sleep 30", "build": "echo built"}]),
        )
        .await;
    let id = &services[0];
    let path = format!("/api/workspaces/{workspace}/secrets/GATEWAY_SECRET");
    put(&daemon, &path, json!({"value": SECRET})).await;
    let refused = |status: StatusCode, error: Value| {
        assert_eq!(status, StatusCode::CONFLICT, "{error}");
        assert_eq!(
            error["message"],
            "cannot read the shared secret GATEWAY_SECRET; save it again in the shared env of the workspace"
        );
    };

    // Missing from the store.
    sandbox.secrets.saved.lock().unwrap().clear();
    for action in ["run", "build", "build-restart"] {
        let (status, error) = daemon.action(id, action).await;
        refused(status, error);
    }
    // The store refusing is no different.
    put(&daemon, &path, json!({"value": SECRET})).await;
    sandbox.secrets.refuse(true);
    let (status, error) = daemon.action(id, "run").await;
    refused(status, error);
    assert_eq!(log_of(&daemon, id).await, Vec::<String>::new());

    sandbox.secrets.refuse(false);
    daemon.action(id, "run").await;
    daemon.wait_for_status(id, "running").await;
    let (_, before) = daemon.get("/api/runtime").await;
    sandbox.secrets.refuse(true);
    let (status, error) = daemon.action(id, "restart").await;
    refused(status, error);
    let (_, after) = daemon.get("/api/runtime").await;
    assert_eq!(after[id]["pid"], before[id]["pid"]);

    // Stopping needs no secret.
    let (status, runtime) = daemon.action(id, "stop").await;
    assert_eq!(status, StatusCode::ACCEPTED, "{runtime}");
    daemon.wait_for_status(id, "stopped").await;
    daemon.shut_down().await;
}

#[tokio::test]
async fn removing_a_workspace_removes_its_secrets() {
    let sandbox = Sandbox::new();
    let daemon = sandbox.start().await;
    let workspace = daemon.workspace().await;
    let other = daemon.workspace().await;
    for (id, key) in [(&workspace, "A"), (&workspace, "B"), (&other, "A")] {
        let path = format!("/api/workspaces/{id}/secrets/{key}");
        let (status, view) = put(&daemon, &path, json!({"value": SECRET})).await;
        assert_eq!(status, StatusCode::OK, "{view}");
    }

    sandbox.secrets.refuse(true);
    let path = format!("/api/workspaces/{workspace}");
    let (status, error) = daemon.delete(&path).await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{error}");
    assert_eq!(listed(&daemon).await["secretEnvKeys"], json!(["A", "B"]));

    sandbox.secrets.refuse(false);
    let (status, _) = daemon.delete(&path).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(
        sandbox.secrets.saved().keys().collect::<Vec<_>>(),
        [&format!("env:{other}:A")]
    );
    assert_eq!(listed(&daemon).await["id"], json!(other));
    daemon.shut_down().await;
}

#[tokio::test]
async fn nothing_starts_while_its_workspace_is_being_removed() {
    let sandbox = Sandbox::new();
    let daemon = sandbox.start().await;
    let source = sandbox.folder("api");
    let workspace = daemon.workspace().await;
    let (_, services) = daemon
        .source(
            &workspace,
            &source,
            json!([{"name": "api", "cwd": source, "run": "sleep 30", "build": "echo built"}]),
        )
        .await;
    let id = &services[0];
    let path = format!("/api/workspaces/{workspace}");
    let secret = format!("{path}/secrets/GATEWAY_SECRET");
    put(&daemon, &secret, json!({"value": SECRET})).await;

    // The removal waits on the Keychain, and then is refused.
    let answer = sandbox.secrets.prompt_on_delete();
    let (removal, ()) = tokio::join!(daemon.delete(&path), async {
        wait_until(|| sandbox.secrets.prompting.load(Ordering::SeqCst)).await;
        for action in ["run", "restart", "build", "build-restart"] {
            let (status, error) = daemon.action(id, action).await;
            assert_eq!(status, StatusCode::CONFLICT, "{action}: {error}");
            assert_eq!(
                error["message"],
                "the workspace is being removed; nothing of it can be started or built"
            );
        }
        sandbox.secrets.refuse(true);
        answer.send(()).unwrap();
    });
    assert_eq!(removal.0, StatusCode::INTERNAL_SERVER_ERROR, "{removal:?}");
    assert!(!removal.1.to_string().contains(SECRET), "{removal:?}");
    assert_eq!(log_of(&daemon, id).await, Vec::<String>::new());

    // A removal that failed holds nothing back.
    sandbox.secrets.refuse(false);
    let (status, runtime) = daemon.action(id, "run").await;
    assert_eq!(status, StatusCode::ACCEPTED, "{runtime}");
    daemon.wait_for_status(id, "running").await;
    daemon.action(id, "stop").await;
    daemon.wait_for_status(id, "stopped").await;

    // A Run during the wait no longer keeps a workspace whose secrets are gone.
    let answer = sandbox.secrets.prompt_on_delete();
    let (removal, ()) = tokio::join!(daemon.delete(&path), async {
        wait_until(|| sandbox.secrets.prompting.load(Ordering::SeqCst)).await;
        let (status, error) = daemon.action(id, "run").await;
        assert_eq!(status, StatusCode::CONFLICT, "{error}");
        answer.send(()).unwrap();
    });
    assert_eq!(removal.0, StatusCode::NO_CONTENT, "{removal:?}");
    assert_eq!(sandbox.secrets.saved(), BTreeMap::new());
    let (_, workspaces) = daemon.get("/api/workspaces").await;
    assert_eq!(workspaces, json!([]));
    daemon.shut_down().await;
}

#[tokio::test]
async fn the_runtime_has_the_time_of_the_last_run_once_it_ran() {
    let sandbox = Sandbox::new();
    let daemon = sandbox.start().await;
    let source = sandbox.folder("web");
    let workspace = daemon.workspace().await;
    let (_, services) = daemon
        .source(
            &workspace,
            &source,
            json!([{"name": "web", "cwd": source, "run": "sleep 30"}]),
        )
        .await;
    let id = &services[0];

    let (_, runtime) = daemon.get("/api/runtime").await;
    assert!(runtime[id].get("lastRunAt").is_none(), "{runtime}");
    let (status, accepted) = daemon.action(id, "run").await;
    assert_eq!(status, StatusCode::ACCEPTED, "{accepted}");
    daemon.wait_for_status(id, "running").await;
    let (_, runtime) = daemon.get("/api/runtime").await;
    assert!(runtime[id]["lastRunAt"].as_u64().unwrap() > 0, "{runtime}");
    daemon.action(id, "stop").await;
    daemon.wait_for_status(id, "stopped").await;
    daemon.shut_down().await;
}

const WORKTREES: &str = "/api/worktrees";
const REMOVE_WORKTREE: &str = "/api/worktrees/remove";
const WATCHED_REPOS: &str = "/api/worktrees/repos";

#[tokio::test]
async fn watched_repos_are_checked_saved_and_kept() {
    let sandbox = Sandbox::new();
    let daemon = sandbox.start().await;
    let main = clone_with_origin(&sandbox, "web");
    let inside = sandbox.folder("web/src");
    let plain = sandbox.folder("plain");
    fs::write(plain.join("file"), "").unwrap();

    let (status, saved) = daemon.get(WATCHED_REPOS).await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    assert_eq!(saved, json!({"repos": []}));

    for folder in [
        plain.clone(),
        plain.join("file"),
        sandbox.home().join("missing"),
        PathBuf::from("web"),
    ] {
        let body = json!({"repos": [main, folder]});
        let (status, error) = put(&daemon, WATCHED_REPOS, body).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{error}");
        assert!(
            text(&error["message"]).contains("Git repository"),
            "{error}"
        );
    }
    // A refused list saves nothing.
    assert_eq!(daemon.get(WATCHED_REPOS).await.1, json!({"repos": []}));

    let body = json!({"repos": [inside, main, inside]});
    let (status, saved) = put(&daemon, WATCHED_REPOS, body).await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    assert_eq!(saved, json!({"repos": [inside, main]}));
    daemon.shut_down().await;

    let daemon = sandbox.start().await;
    assert_eq!(
        daemon.get(WATCHED_REPOS).await.1,
        json!({"repos": [inside, main]})
    );
    // Both are in one repository.
    let (_, listed) = daemon.get(WORKTREES).await;
    assert_eq!(listed["repos"].as_array().unwrap().len(), 1, "{listed}");
    assert_eq!(listed["repos"][0]["root"], json!(main));
    assert_eq!(listed["repos"][0]["watched"], true);
    assert_eq!(listed["repos"][0]["fromSource"], false);

    // A saved folder that is gone is listed with the reason and does not block a change.
    fs::remove_dir(&inside).unwrap();
    let gone = sandbox.home().join("web/src");
    let (_, listed) = daemon.get(WORKTREES).await;
    let failed = listed["repos"]
        .as_array()
        .unwrap()
        .iter()
        .find(|repo| repo["root"] == json!(gone))
        .unwrap();
    assert!(failed["error"].is_string(), "{listed}");
    let (status, saved) = put(&daemon, WATCHED_REPOS, json!({"repos": [inside]})).await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    let (status, saved) = put(&daemon, WATCHED_REPOS, json!({"repos": []})).await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    assert_eq!(
        daemon.get(WORKTREES).await.1,
        json!({"repos": [], "gone": []})
    );
    daemon.shut_down().await;
}

/// The row of the worktree at `path`, whichever repository it is of.
fn row_at<'a>(listed: &'a Value, path: &Path) -> &'a Value {
    listed["repos"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|repo| repo["worktrees"].as_array().unwrap())
        .find(|row| row["path"] == json!(path))
        .unwrap_or_else(|| panic!("{} is not listed: {listed}", path.display()))
}

#[tokio::test]
async fn one_ticket_gets_a_worktree_per_repository_and_keeps_its_records() {
    let sandbox = Sandbox::new();
    let daemon = sandbox.start().await;
    let web = clone_with_origin(&sandbox, "web");
    let origin = sandbox.root().join("origin.git");
    git(&sandbox.home(), &["clone", origin.to_str().unwrap(), "api"]);
    let api = sandbox.home().join("api");
    // One repository is a source, the other is watched.
    let workspace = daemon.workspace().await;
    daemon.source(&workspace, &web, json!([])).await;
    put(&daemon, WATCHED_REPOS, json!({"repos": [api]})).await;
    // A commit that only the fetch before the creation can bring.
    let seed = sandbox.root().join("seed");
    fs::write(seed.join("file"), "2").unwrap();
    git(&seed, &["commit", "-am", "second"]);
    git(&seed, &["push", origin.to_str().unwrap(), "main:uat"]);

    let first = sandbox.home().join("_wt-4338/web");
    let (status, created) = daemon
        .post(
            WORKTREES,
            json!({"repo": web, "ticket": "4338", "base": "origin/uat", "agent": "coder-1"}),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    assert_eq!(created["path"], json!(first));
    assert_eq!(created["detached"], true);
    assert_eq!(created["origin"], "hub");
    assert_eq!(created["ticket"], 4338);
    assert_eq!(created["ticketSource"], "record");
    assert_eq!(created["agent"], "coder-1");
    assert!(created["createdAt"].as_u64().unwrap() > 0, "{created}");
    assert_eq!(fs::read_to_string(first.join("file")).unwrap(), "2");

    let second = sandbox.home().join("_wt-4338/api");
    let (status, created) = daemon
        .post(
            WORKTREES,
            json!({"repo": api, "ticket": 4338, "base": "origin/uat", "branch": "fix/#1-form"}),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    assert_eq!(created["path"], json!(second));
    assert_eq!(created["branch"], "fix/#1-form");
    assert_eq!(created["detached"], false);
    // The record wins over the number in the branch name.
    assert_eq!(created["ticket"], 4338);
    assert_eq!(created["agent"], Value::Null);

    // Made outside the hub: grouped by what the names tell.
    let by_branch = sandbox.home().join("_wt-7");
    git(
        &web,
        &[
            "worktree",
            "add",
            "-b",
            "topic/#12",
            by_branch.to_str().unwrap(),
        ],
    );
    let by_folder = sandbox.home().join("_wt-9/web");
    add_detached_worktree(&web, &by_folder);
    let (_, listed) = daemon.get(WORKTREES).await;
    let row = row_at(&listed, &by_branch);
    assert_eq!(
        (&row["ticket"], &row["ticketSource"]),
        (&json!(12), &json!("branch"))
    );
    assert_eq!(row["origin"], "agent");
    assert_eq!(row["agent"], Value::Null);
    assert_eq!(row["createdAt"], Value::Null);
    let row = row_at(&listed, &by_folder);
    assert_eq!(
        (&row["ticket"], &row["ticketSource"]),
        (&json!(9), &json!("folder"))
    );
    daemon.shut_down().await;

    let daemon = sandbox.start().await;
    let (_, listed) = daemon.get(WORKTREES).await;
    assert_eq!(row_at(&listed, &first)["agent"], "coder-1");
    assert_eq!(row_at(&listed, &second)["origin"], "hub");
    assert_eq!(listed["gone"], json!([]));

    // Removed through the hub: no trace. Removed behind its back: gone.
    let (status, body) = daemon.post(REMOVE_WORKTREE, json!({"path": first})).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    git(&api, &["worktree", "remove", second.to_str().unwrap()]);
    let (_, listed) = daemon.get(WORKTREES).await;
    let gone = listed["gone"].as_array().unwrap();
    assert_eq!(gone.len(), 1, "{listed}");
    assert_eq!(gone[0]["path"], json!(second));
    assert_eq!(gone[0]["repo"], json!(api));
    assert_eq!(gone[0]["ticket"], 4338);
    assert_eq!(gone[0]["base"], "origin/uat");
    let saved = fs::read(sandbox.root().join("data/worktree-records.json")).unwrap();
    let saved: Value = serde_json::from_slice(&saved).unwrap();
    assert_eq!(saved.as_array().unwrap().len(), 1, "{saved}");
    daemon.shut_down().await;
}

#[tokio::test]
async fn a_worktree_is_not_created_for_a_bad_request() {
    let sandbox = Sandbox::new();
    let daemon = sandbox.start().await;
    let main = clone_with_origin(&sandbox, "web");
    let linked = sandbox.home().join("linked");
    add_detached_worktree(&main, &linked);

    let body = |repo: &Path| json!({"repo": repo, "ticket": "1", "base": "origin/main"});
    // Neither a source nor watched yet.
    let (status, error) = daemon.post(WORKTREES, body(&main)).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{error}");
    put(&daemon, WATCHED_REPOS, json!({"repos": [main]})).await;
    for repo in [&linked, &sandbox.home(), &PathBuf::from("web")] {
        let (status, error) = daemon.post(WORKTREES, body(repo)).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{error}");
    }

    let with = |field: &str, value: Value| {
        let mut body = body(&main);
        body[field] = value;
        body
    };
    let bad = StatusCode::BAD_REQUEST;
    let refused = StatusCode::CONFLICT;
    for (request, expected) in [
        (with("ticket", json!("12a")), bad),
        (with("ticket", json!("+1")), bad),
        (with("ticket", json!("")), bad),
        (with("ticket", json!("../1")), bad),
        (with("ticket", json!(-1)), bad),
        (with("base", json!("origin/nothing")), bad),
        (with("base", json!("-")), bad),
        (with("base", json!("HEAD:file")), bad),
        (with("branch", json!("a b")), bad),
        (with("branch", json!("-x")), bad),
        (with("branch", json!("@{-1}")), bad),
        (with("branch", json!("")), bad),
        (with("branch", json!("main")), refused),
        // Only on the remote.
        (with("branch", json!("uat")), refused),
        // Already means something to git.
        (with("branch", json!("origin/uat")), bad),
        (with("branch", json!("@")), bad),
        (with("agent", json!("é".repeat(101))), bad),
    ] {
        let (status, error) = daemon.post(WORKTREES, request.clone()).await;
        assert_eq!(status, expected, "{request}: {error}");
    }
    assert!(!sandbox.home().join("_wt-1").exists());

    let folder = sandbox.folder("_wt-1/web");
    let (status, error) = daemon.post(WORKTREES, body(&main)).await;
    assert_eq!(status, refused, "{error}");
    assert!(text(&error["message"]).contains("exists"), "{error}");
    assert_eq!(fs::read_dir(&folder).unwrap().count(), 0);

    // As agents name theirs today: the ticket's folder is a worktree itself.
    add_detached_worktree(&main, &sandbox.home().join("_wt-2"));
    let (status, error) = daemon.post(WORKTREES, with("ticket", json!("2"))).await;
    assert_eq!(status, refused, "{error}");
    assert!(!sandbox.home().join("_wt-2/web").exists());

    // The longest label that is taken.
    let mut request = with("ticket", json!("3"));
    request["agent"] = json!("é".repeat(100));
    let (status, created) = daemon.post(WORKTREES, request).await;
    assert_eq!(status, StatusCode::CREATED, "{created}");

    git(
        &main,
        &["remote", "set-url", "origin", "/nonexistent/origin.git"],
    );
    let (status, error) = daemon.post(WORKTREES, with("ticket", json!("4"))).await;
    assert_eq!(status, refused, "{error}");
    assert!(text(&error["message"]).contains("fetch"), "{error}");
    assert!(!sandbox.home().join("_wt-4").exists());
    daemon.shut_down().await;
}

#[tokio::test]
async fn asking_again_writes_a_missing_exclude_line_back() {
    let sandbox = Sandbox::new();
    let daemon = sandbox.start().await;
    let main = app_with_modules(&sandbox, &daemon, "node_modules/\n.env*\n").await;
    let body = json!({"repo": main, "ticket": "1", "base": "main"});
    let (status, created) = daemon.post(WORKTREES, body.clone()).await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let exclude = main.join(".git/info/exclude");
    fs::write(&exclude, "# mine\n").unwrap();

    let (status, found) = daemon.post(WORKTREES, body.clone()).await;
    assert_eq!(status, StatusCode::OK, "{found}");
    assert_eq!(found["setup"], json!([]));
    assert_eq!(found["status"]["changes"], 0, "{found}");
    assert_eq!(
        fs::read_to_string(&exclude).unwrap(),
        "# mine\n/node_modules\n"
    );

    // A line that cannot be written is told again.
    fs::write(&exclude, "# mine\n").unwrap();
    fs::set_permissions(&exclude, fs::Permissions::from_mode(0o444)).unwrap();
    let (status, found) = daemon.post(WORKTREES, body).await;
    assert_eq!(status, StatusCode::OK, "{found}");
    assert_eq!(found["setup"][0]["kind"], "exclude", "{found}");
    assert_eq!(found["setup"][0]["ok"], false, "{found}");
    daemon.shut_down().await;
}

#[tokio::test]
async fn asking_again_for_a_ticket_answers_the_same_worktree() {
    let sandbox = Sandbox::new();
    let daemon = sandbox.start().await;
    let main = clone_with_origin(&sandbox, "web");
    put(&daemon, WATCHED_REPOS, json!({"repos": [main]})).await;
    let body = json!({"repo": main, "ticket": "5", "base": "origin/main", "branch": "topic",
        "agent": "coder-1"});
    let (status, created) = daemon.post(WORKTREES, body.clone()).await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    assert_eq!(created["setup"], json!([]));
    let folder = sandbox.home().join("_wt-5/web");

    // Neither fetched nor added again, so an unreachable remote does not matter.
    git(
        &main,
        &["remote", "set-url", "origin", "/nonexistent/origin.git"],
    );
    let again = json!({"repo": main, "ticket": 5, "base": "origin/nothing", "agent": "coder-2"});
    let (status, found) = daemon.post(WORKTREES, again).await;
    assert_eq!(status, StatusCode::OK, "{found}");
    for field in ["path", "branch", "head", "agent", "createdAt", "origin"] {
        assert_eq!(found[field], created[field], "{field}: {found}");
    }
    assert_eq!(found["setup"], json!([]));

    // Deleted by hand: git keeps the stale entry, which only `git worktree prune` drops.
    fs::remove_dir_all(&folder).unwrap();
    let (status, error) = daemon.post(WORKTREES, body).await;
    assert_eq!(status, StatusCode::CONFLICT, "{error}");
    assert!(text(&error["message"]).contains("registered"), "{error}");
    assert!(!folder.exists());
    daemon.shut_down().await;
}

#[tokio::test]
async fn a_removed_folder_is_added_again_from_the_ticket_branch() {
    let sandbox = Sandbox::new();
    let daemon = sandbox.start().await;
    let main = clone_with_origin(&sandbox, "web");
    put(&daemon, WATCHED_REPOS, json!({"repos": [main]})).await;
    let body = json!({"repo": main, "ticket": "5", "base": "origin/main", "branch": "topic",
        "agent": "coder-1"});
    let (status, created) = daemon.post(WORKTREES, body).await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let folder = sandbox.home().join("_wt-5/web");
    fs::write(folder.join("file"), "work").unwrap();
    git(&folder, &["commit", "-am", "work"]);
    // Behind the hub's back, so the record stays and git drops its entry.
    git(&main, &["worktree", "remove", folder.to_str().unwrap()]);

    let again = json!({"repo": main, "ticket": "5", "base": "origin/main", "branch": "topic",
        "agent": "coder-2"});
    let (status, restored) = daemon.post(WORKTREES, again).await;
    assert_eq!(status, StatusCode::CREATED, "{restored}");
    assert_eq!(restored["path"], json!(folder));
    assert_eq!(restored["branch"], "topic");
    assert_eq!(restored["agent"], "coder-1");
    assert_eq!(restored["createdAt"], created["createdAt"]);
    assert_eq!(fs::read_to_string(folder.join("file")).unwrap(), "work");

    // Without a branch that is there, it is made from the base as a new one is.
    git(&main, &["worktree", "remove", folder.to_str().unwrap()]);
    let detached = json!({"repo": main, "ticket": "5", "base": "origin/main", "agent": "coder-2"});
    let (status, made) = daemon.post(WORKTREES, detached).await;
    assert_eq!(status, StatusCode::CREATED, "{made}");
    assert_eq!(made["detached"], true);
    assert_eq!(made["agent"], "coder-2");
    assert_eq!(fs::read_to_string(folder.join("file")).unwrap(), "1");

    git(&main, &["worktree", "remove", folder.to_str().unwrap()]);
    let other = json!({"repo": main, "ticket": "5", "base": "origin/main", "branch": "next"});
    let (status, made) = daemon.post(WORKTREES, other).await;
    assert_eq!(status, StatusCode::CREATED, "{made}");
    assert_eq!(made["branch"], "next");
    let saved = fs::read(sandbox.root().join("data/worktree-records.json")).unwrap();
    let saved: Value = serde_json::from_slice(&saved).unwrap();
    assert_eq!(saved.as_array().unwrap().len(), 1, "{saved}");
    daemon.shut_down().await;
}

fn write(path: &Path, content: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, content).unwrap();
}

#[tokio::test]
async fn setup_links_modules_and_copies_ignored_env_files_without_overwriting() {
    let sandbox = Sandbox::new();
    let daemon = sandbox.start().await;
    let main = clone_with_origin(&sandbox, "web");
    put(&daemon, WATCHED_REPOS, json!({"repos": [main]})).await;
    // `.env.example` is tracked although a pattern matches it.
    write(&main.join(".gitignore"), "node_modules\n.env*\nbuild\n");
    write(&main.join(".env.example"), "A=");
    write(&main.join("apps/ui/package.json"), "{}");
    git(
        &main,
        &[
            "add",
            "-f",
            ".gitignore",
            ".env.example",
            "apps/ui/package.json",
        ],
    );
    git(&main, &["commit", "-m", "app"]);
    write(&main.join("node_modules/dep/index.js"), "");
    write(&main.join("node_modules/dep/node_modules/.env"), "");
    write(&main.join("apps/ui/node_modules/dep.js"), "");
    write(&main.join(".env.local"), "TOKEN=top-secret");
    write(&main.join("apps/ui/.env"), "B=2");
    // Not in the new worktree, or not searched.
    write(&main.join("only-here/node_modules/dep.js"), "");
    write(&main.join("only-here/.env"), "");
    write(&main.join("build/.env"), "");

    let body = json!({"repo": main, "ticket": "1", "base": "main", "setup": false});
    let (status, created) = daemon.post(WORKTREES, body.clone()).await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    assert_eq!(created["setup"], json!([]));
    let folder = sandbox.home().join("_wt-1/web");
    for missing in ["node_modules", "apps/ui/node_modules", ".env.local"] {
        assert!(
            folder.join(missing).symlink_metadata().is_err(),
            "{missing}"
        );
    }

    write(&folder.join("apps/ui/.env"), "B=mine");
    let mut body = body;
    body.as_object_mut().unwrap().remove("setup");
    let (status, found) = daemon.post(WORKTREES, body.clone()).await;
    assert_eq!(status, StatusCode::OK, "{found}");
    assert_eq!(
        found["setup"],
        json!([
            {"path": "apps/ui/node_modules", "kind": "link", "ok": true},
            {"path": "node_modules", "kind": "link", "ok": true},
            {"path": ".env.local", "kind": "copy", "ok": true},
        ])
    );
    assert!(!found.to_string().contains("top-secret"), "{found}");
    for linked in ["node_modules", "apps/ui/node_modules"] {
        assert_eq!(
            fs::read_link(folder.join(linked)).unwrap(),
            main.join(linked)
        );
    }
    assert!(!folder.join(".env.local").is_symlink());
    assert_eq!(
        fs::read_to_string(folder.join(".env.local")).unwrap(),
        "TOKEN=top-secret"
    );
    assert_eq!(
        fs::read_to_string(folder.join("apps/ui/.env")).unwrap(),
        "B=mine"
    );
    assert!(!folder.join("only-here").exists());
    assert!(!folder.join("build").exists());
    // What was added is ignored, so the worktree stays clean and can be removed.
    assert_eq!(found["status"]["changes"], 0, "{found}");

    // A step that fails is reported, and the worktree is answered all the same.
    let locked = fs::Permissions::from_mode(0o000);
    fs::set_permissions(main.join(".env.local"), locked).unwrap();
    fs::remove_file(folder.join(".env.local")).unwrap();
    let (status, found) = daemon.post(WORKTREES, body).await;
    assert_eq!(status, StatusCode::OK, "{found}");
    let steps = found["setup"].as_array().unwrap();
    assert_eq!(steps.len(), 1, "{found}");
    assert_eq!(steps[0]["ok"], false, "{found}");
    assert!(!text(&steps[0]["error"]).is_empty(), "{found}");
    assert!(!folder.join(".env.local").exists());
    daemon.shut_down().await;
}

/// A clone whose committed `.gitignore` has `ignored`, watched, with `node_modules` and
/// an `.env.local` in its main worktree.
async fn app_with_modules(sandbox: &Sandbox, daemon: &Daemon, ignored: &str) -> PathBuf {
    let main = clone_with_origin(sandbox, "web");
    put(daemon, WATCHED_REPOS, json!({"repos": [main]})).await;
    write(&main.join(".gitignore"), ignored);
    git(&main, &["add", ".gitignore"]);
    git(&main, &["commit", "-m", "ignore"]);
    write(&main.join("node_modules/dep.js"), "kept");
    write(&main.join(".env.local"), "A=1");
    main
}

fn assert_main_intact(main: &Path) {
    let read = |name: &str| fs::read_to_string(main.join(name)).unwrap();
    assert_eq!(read("node_modules/dep.js"), "kept");
    assert_eq!(read(".env.local"), "A=1");
}

#[tokio::test]
async fn the_links_of_setup_do_not_keep_a_worktree_from_being_removed() {
    let sandbox = Sandbox::new();
    let daemon = sandbox.start().await;
    // The slash keeps the pattern from matching a link.
    let main = app_with_modules(&sandbox, &daemon, "node_modules/\n.env*\n").await;
    let body = json!({"repo": main, "ticket": "1", "base": "main", "branch": "topic",
        "agent": "coder-1"});
    let (status, created) = daemon.post(WORKTREES, body).await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    assert_eq!(
        created["setup"],
        json!([
            {"path": "node_modules", "kind": "link", "ok": true},
            {"path": ".env.local", "kind": "copy", "ok": true},
        ])
    );
    // The pattern does not match the link, so the hub excluded it.
    assert_eq!(created["status"]["changes"], 0, "{created}");
    assert_eq!(created["removeBlocked"], Value::Null, "{created}");
    let folder = sandbox.home().join("_wt-1/web");
    daemon.shut_down().await;

    // Which links are the hub's is saved.
    let daemon = sandbox.start().await;
    write(&folder.join("notes"), "mine");
    let (status, error) = daemon.post(REMOVE_WORKTREE, json!({"path": folder})).await;
    assert_eq!(status, StatusCode::CONFLICT, "{error}");
    assert!(folder.join("node_modules").is_symlink());
    fs::remove_file(folder.join("notes")).unwrap();
    let (status, body) = daemon.post(REMOVE_WORKTREE, json!({"path": folder})).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    assert!(!folder.exists());
    assert_main_intact(&main);

    // The ticket's branch is checked out again, as a new worktree of the hub.
    let again = json!({"repo": main, "ticket": "1", "base": "main", "branch": "topic",
        "agent": "coder-2", "setup": false});
    let (status, made) = daemon.post(WORKTREES, again).await;
    assert_eq!(status, StatusCode::CREATED, "{made}");
    assert_eq!(made["branch"], "topic");
    assert_eq!(made["agent"], "coder-2");

    // Another ticket gets no such leave to take a branch that exists.
    let other = json!({"repo": main, "ticket": "2", "base": "main", "branch": "main"});
    let (status, error) = daemon.post(WORKTREES, other).await;
    assert_eq!(status, StatusCode::CONFLICT, "{error}");
    daemon.shut_down().await;
}

#[tokio::test]
async fn setup_excludes_its_links_once_and_keeps_the_other_lines() {
    let sandbox = Sandbox::new();
    let daemon = sandbox.start().await;
    let main = app_with_modules(&sandbox, &daemon, "node_modules/\n.env*\n").await;
    write(&main.join("apps/ui/package.json"), "{}");
    git(&main, &["add", "apps"]);
    git(&main, &["commit", "-m", "ui"]);
    write(&main.join("apps/ui/node_modules/dep.js"), "");
    // Without an end of line, which the first appended line must not join.
    let exclude = main.join(".git/info/exclude");
    write(&exclude, "# mine\n*.log");

    for ticket in ["1", "2"] {
        let body = json!({"repo": main, "ticket": ticket, "base": "main"});
        let (status, created) = daemon.post(WORKTREES, body).await;
        assert_eq!(status, StatusCode::CREATED, "{created}");
        let steps = created["setup"].as_array().unwrap();
        assert!(steps.iter().all(|step| step["ok"] == true), "{created}");
        assert_eq!(created["status"]["changes"], 0, "{created}");
        assert_eq!(created["removeBlocked"], Value::Null, "{created}");
    }
    assert_eq!(
        fs::read_to_string(&exclude).unwrap(),
        "# mine\n*.log\n/apps/ui/node_modules\n/node_modules\n"
    );

    // A nested link of the hub does not keep its worktree either.
    let folder = sandbox.home().join("_wt-1/web");
    assert!(folder.join("apps/ui/node_modules").is_symlink());
    let (status, body) = daemon.post(REMOVE_WORKTREE, json!({"path": folder})).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    assert!(!folder.exists());
    assert_main_intact(&main);
    assert!(main.join("apps/ui/node_modules/dep.js").exists());
    daemon.shut_down().await;
}

#[tokio::test]
async fn a_change_next_to_the_links_of_setup_or_in_their_place_keeps_the_worktree() {
    let sandbox = Sandbox::new();
    let daemon = sandbox.start().await;
    let main = app_with_modules(&sandbox, &daemon, "node_modules/\n.env*\n").await;
    let body = json!({"repo": main, "ticket": "1", "base": "main"});
    let (status, created) = daemon.post(WORKTREES, body.clone()).await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let folder = sandbox.home().join("_wt-1/web");
    let link = folder.join("node_modules");

    let refused = async |what: &str| {
        let (status, error) = daemon.post(REMOVE_WORKTREE, json!({"path": folder})).await;
        assert_eq!(status, StatusCode::CONFLICT, "{what}: {error}");
        assert!(folder.exists(), "{what}");
        assert_main_intact(&main);
    };

    write(&folder.join(".gitignore"), "node_modules/\n.env*\nmore\n");
    refused("a modified file").await;
    assert!(link.is_symlink());
    git(&folder, &["checkout", "--", ".gitignore"]);

    write(&folder.join("added"), "mine");
    git(&folder, &["add", "added"]);
    refused("a staged file").await;
    assert!(link.is_symlink());
    git(&folder, &["rm", "-f", "added"]);

    fs::remove_file(&link).unwrap();
    write(&link.join("own.js"), "mine");
    refused("a folder in place of the link").await;
    assert!(link.join("own.js").exists());
    let (status, found) = daemon.post(WORKTREES, body).await;
    assert_eq!(status, StatusCode::OK, "{found}");
    assert!(!found["removeBlocked"].is_null(), "{found}");

    fs::remove_dir_all(&link).unwrap();
    symlink(sandbox.home(), &link).unwrap();
    refused("a link that leads elsewhere").await;
    daemon.shut_down().await;
}

#[tokio::test]
async fn an_exclude_file_that_cannot_be_written_is_a_failed_step() {
    let sandbox = Sandbox::new();
    let daemon = sandbox.start().await;
    let main = app_with_modules(&sandbox, &daemon, "node_modules/\n.env*\n").await;
    let exclude = main.join(".git/info/exclude");
    write(&exclude, "# mine\n");
    fs::set_permissions(&exclude, fs::Permissions::from_mode(0o444)).unwrap();

    let body = json!({"repo": main, "ticket": "1", "base": "main"});
    let (status, created) = daemon.post(WORKTREES, body).await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let steps = created["setup"].as_array().unwrap();
    let step = steps.iter().find(|step| step["kind"] == "exclude").unwrap();
    assert_eq!(step["path"], "node_modules");
    assert_eq!(step["ok"], false, "{created}");
    assert!(!text(&step["error"]).is_empty(), "{created}");
    // The link is there and known as the hub's, so only git's status counts it.
    assert_eq!(created["status"]["changes"], 1, "{created}");
    assert_eq!(created["removeBlocked"], Value::Null, "{created}");
    daemon.shut_down().await;
}

#[tokio::test]
async fn a_branch_only_on_the_remote_is_refused_after_a_removal_too() {
    let sandbox = Sandbox::new();
    let daemon = sandbox.start().await;
    let main = clone_with_origin(&sandbox, "web");
    put(&daemon, WATCHED_REPOS, json!({"repos": [main]})).await;
    let body = json!({"repo": main, "ticket": "1", "base": "origin/main"});
    let (status, created) = daemon.post(WORKTREES, body.clone()).await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let folder = sandbox.home().join("_wt-1/web");
    let (status, removed) = daemon.post(REMOVE_WORKTREE, json!({"path": folder})).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{removed}");

    let mut body = body;
    body["branch"] = json!("uat");
    let (status, error) = daemon.post(WORKTREES, body).await;
    assert_eq!(status, StatusCode::CONFLICT, "{error}");
    assert!(!folder.exists());
    daemon.shut_down().await;
}

#[tokio::test]
async fn an_env_file_the_new_worktree_does_not_ignore_is_not_copied() {
    let sandbox = Sandbox::new();
    let daemon = sandbox.start().await;
    // Committed locally only, so a worktree of `origin/main` has no pattern for it.
    let main = app_with_modules(&sandbox, &daemon, "node_modules\n.env*\n").await;
    let body = json!({"repo": main, "ticket": "1", "base": "origin/main"});
    let (status, created) = daemon.post(WORKTREES, body).await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let steps = created["setup"].as_array().unwrap();
    let copy = steps.iter().find(|step| step["kind"] == "copy").unwrap();
    assert_eq!(copy["path"], ".env.local");
    assert_eq!(copy["ok"], false, "{created}");
    assert!(
        text(&copy["error"]).contains("does not ignore"),
        "{created}"
    );
    assert!(!sandbox.home().join("_wt-1/web/.env.local").exists());
    daemon.shut_down().await;
}

#[tokio::test]
async fn a_second_call_for_a_ticket_waits_and_gets_the_same_worktree() {
    let sandbox = Sandbox::new();
    let daemon = sandbox.start().await;
    let main = clone_with_origin(&sandbox, "web");
    put(&daemon, WATCHED_REPOS, json!({"repos": [main]})).await;
    // The first call is held at the end of its checkout.
    let started = sandbox.root().join("hook.started");
    let release = sandbox.root().join("hook.release");
    let hooks = sandbox.folder("hooks");
    let hook = hooks.join("post-checkout");
    fs::write(
        &hook,
        format!(
            "#!/bin/sh\ntouch '{}'\ni=0\nwhile [ ! -e '{}' ] && [ $i -lt 600 ]; do sleep 0.05; i=$((i+1)); done\n",
            started.display(),
            release.display()
        ),
    )
    .unwrap();
    fs::set_permissions(&hook, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    git(
        &main,
        &["config", "core.hooksPath", hooks.to_str().unwrap()],
    );

    let body = json!({"repo": main, "ticket": "1", "base": "origin/main"});
    let let_go = async {
        wait_for_file(&started).await;
        // Long enough for the second call to be waiting; it would else be answered 200 too.
        sleep(Duration::from_millis(500)).await;
        fs::write(&release, "").unwrap();
    };
    let second = async {
        wait_for_file(&started).await;
        let answer = daemon.post(WORKTREES, body.clone()).await;
        assert!(
            release.exists(),
            "answered before the first one: {answer:?}"
        );
        answer
    };
    let (first, second, ()) = tokio::join!(daemon.post(WORKTREES, body.clone()), second, let_go);
    assert_eq!(first.0, StatusCode::CREATED, "{first:?}");
    assert_eq!(second.0, StatusCode::OK, "{second:?}");
    assert_eq!(first.1["path"], second.1["path"]);
    daemon.shut_down().await;
}

#[tokio::test]
async fn a_half_made_worktree_is_not_answered_or_set_up() {
    let sandbox = Sandbox::new();
    let daemon = sandbox
        .start_with(hub_git::Timeouts {
            remove_worktree: Duration::from_secs(2),
            ..hub_git::Timeouts::default()
        })
        .await;
    let main = app_with_modules(&sandbox, &daemon, "node_modules\n.env*\n").await;
    write(&main.join(".gitattributes"), "file filter=slow\n");
    git(&main, &["add", ".gitattributes"]);
    git(&main, &["commit", "-m", "filter"]);
    // The checkout of the new worktree never ends, so git is killed in the middle of it.
    git(&main, &["config", "filter.slow.smudge", "sleep 30"]);

    let body = json!({"repo": main, "ticket": "1", "base": "main"});
    let (status, error) = daemon.post(WORKTREES, body.clone()).await;
    assert_eq!(status, StatusCode::CONFLICT, "{error}");
    assert!(text(&error["message"]).contains("recorded"), "{error}");

    let (status, error) = daemon.post(WORKTREES, body).await;
    assert_eq!(status, StatusCode::CONFLICT, "{error}");
    assert!(text(&error["message"]).contains("half made"), "{error}");
    let folder = sandbox.home().join("_wt-1/web");
    assert!(folder.join("node_modules").symlink_metadata().is_err());
    daemon.shut_down().await;
}

#[tokio::test]
async fn a_worktree_being_removed_is_not_answered_or_set_up() {
    let sandbox = Sandbox::new();
    let daemon = sandbox.start().await;
    let main = app_with_modules(&sandbox, &daemon, "node_modules\n.env*\n").await;
    let body = json!({"repo": main, "ticket": "1", "base": "main", "setup": false});
    let (status, created) = daemon.post(WORKTREES, body.clone()).await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let folder = sandbox.home().join("_wt-1/web");

    // `git status` asks this hook, so the removal waits in its own check until released.
    let waiting = sandbox.root().join("waiting");
    let release = sandbox.root().join("release");
    let hook = sandbox.root().join("gate.sh");
    fs::write(
        &hook,
        format!(
            "#!/bin/sh\ntouch '{}'\ni=0\nwhile [ ! -f '{}' ] && [ $i -lt 600 ]; do sleep 0.05; i=$((i+1)); done\nexit 1\n",
            waiting.display(),
            release.display()
        ),
    )
    .unwrap();
    fs::set_permissions(&hook, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    git(&main, &["config", "core.fsmonitor", hook.to_str().unwrap()]);

    let mut with_setup = body;
    with_setup.as_object_mut().unwrap().remove("setup");
    let (removal, ()) = tokio::join!(
        daemon.post(REMOVE_WORKTREE, json!({"path": folder})),
        async {
            wait_for_file(&waiting).await;
            let (status, error) = daemon.post(WORKTREES, with_setup).await;
            assert_eq!(status, StatusCode::CONFLICT, "{error}");
            assert!(text(&error["message"]).contains("being removed"), "{error}");
            assert!(folder.join("node_modules").symlink_metadata().is_err());
            fs::write(&release, "").unwrap();
        }
    );
    assert_eq!(removal.0, StatusCode::NO_CONTENT, "{removal:?}");
    assert!(!folder.exists());
    assert_main_intact(&main);
    daemon.shut_down().await;
}

#[tokio::test]
async fn a_worktree_left_by_a_failing_hook_is_recorded() {
    let sandbox = Sandbox::new();
    let daemon = sandbox.start().await;
    let main = clone_with_origin(&sandbox, "web");
    put(&daemon, WATCHED_REPOS, json!({"repos": [main]})).await;
    let hooks = main.join(".git/hooks");
    fs::create_dir_all(&hooks).unwrap();
    let hook = hooks.join("post-checkout");
    fs::write(&hook, "#!/bin/sh\necho hook says no >&2\nexit 1\n").unwrap();
    fs::set_permissions(&hook, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    // The user's own `core.hooksPath` must not hide it.
    git(
        &main,
        &["config", "core.hooksPath", hooks.to_str().unwrap()],
    );

    let body = json!({"repo": main, "ticket": "1", "base": "origin/main", "agent": "coder-1"});
    let (status, error) = daemon.post(WORKTREES, body).await;
    assert_eq!(status, StatusCode::CONFLICT, "{error}");
    let folder = sandbox.home().join("_wt-1/web");
    let message = text(&error["message"]);
    for part in [
        folder.to_str().unwrap(),
        "exists",
        "recorded",
        "hook says no",
    ] {
        assert!(message.contains(part), "{part}: {error}");
    }

    let (_, listed) = daemon.get(WORKTREES).await;
    let row = row_at(&listed, &folder);
    assert_eq!(row["origin"], "hub");
    assert_eq!(row["ticket"], 1);
    assert_eq!(row["agent"], "coder-1");
    daemon.shut_down().await;
}

#[tokio::test]
async fn creating_while_the_repository_is_busy_is_a_conflict() {
    let sandbox = Sandbox::new();
    let daemon = sandbox.start().await;
    let main = clone_with_origin(&sandbox, "web");
    put(&daemon, WATCHED_REPOS, json!({"repos": [main]})).await;
    let (started, gate) = gated_ssh(&sandbox, &main, "create");
    let request = daemon
        .client
        .post(format!("{}{WORKTREES}", daemon.base))
        .json(&json!({"repo": main, "ticket": "1", "base": "origin/main"}));
    let first = tokio::spawn(request.send());
    wait_for_file(&started).await;

    let body = json!({"repo": main, "ticket": "2", "base": "origin/main"});
    let (status, error) = daemon.post(WORKTREES, body).await;
    assert_eq!(status, StatusCode::CONFLICT, "{error}");
    assert_eq!(error["error"], "conflict");

    // The gated fetch then fails, which stops the first one too.
    fs::write(gate, "").unwrap();
    let response = timeout(PATIENCE, first).await.unwrap().unwrap().unwrap();
    assert_eq!(response.status(), StatusCode::CONFLICT);
    assert!(!sandbox.home().join("_wt-1").exists());
    daemon.shut_down().await;
}

#[tokio::test]
async fn a_worktree_of_a_watched_repo_is_removed_only_while_it_is_known() {
    let sandbox = Sandbox::new();
    let daemon = sandbox.start().await;
    let main = clone_with_origin(&sandbox, "web");
    let wt = main.join(".claude/worktrees/kind-1a");
    add_detached_worktree(&main, &wt);

    // Neither a source nor watched yet.
    let (status, error) = daemon.post(REMOVE_WORKTREE, json!({"path": wt})).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{error}");
    assert!(wt.exists());

    // Watched and a source at once: listed once.
    let (status, saved) = put(&daemon, WATCHED_REPOS, json!({"repos": [wt]})).await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    let workspace = daemon.workspace().await;
    daemon.source(&workspace, &main, json!([])).await;
    let (_, listed) = daemon.get(WORKTREES).await;
    assert_eq!(listed["repos"].as_array().unwrap().len(), 1, "{listed}");
    assert_eq!(listed["repos"][0]["fromSource"], true);
    assert_eq!(listed["repos"][0]["watched"], true);
    assert_eq!(listed["repos"][0]["worktrees"][1]["origin"], "claude");

    let (status, body) = daemon.post(REMOVE_WORKTREE, json!({"path": wt})).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    assert!(!wt.exists());
    daemon.shut_down().await;
}

#[tokio::test]
async fn worktrees_are_listed_with_their_services_and_removed_once_those_are_idle() {
    let sandbox = Sandbox::new();
    let daemon = sandbox.start().await;
    // A source that is no repository itself, holding a repository and a worktree of it.
    let source = sandbox.folder("apps");
    let main = clone_with_origin(&sandbox, "apps/web");
    let wt = source.join("_wt-4377-reopen");
    git(
        &main,
        &[
            "worktree",
            "add",
            "--detach",
            wt.to_str().unwrap(),
            "origin/main",
        ],
    );
    let workspace = daemon.workspace().await;
    let (_, services) = daemon
        .source(
            &workspace,
            &source,
            json!([
                {"name": "web", "cwd": main, "run": "true"},
                {"name": "ticket", "cwd": wt,
                 "run": sandbox.fixture("ticket", "hubfx-plain.sh")},
            ]),
        )
        .await;
    let ticket = &services[1];

    let (status, listed) = daemon.get(WORKTREES).await;
    assert_eq!(status, StatusCode::OK, "{listed}");
    assert_eq!(listed["repos"].as_array().unwrap().len(), 1, "{listed}");
    assert_eq!(listed["repos"][0]["root"], json!(main));
    assert_eq!(listed["repos"][0]["fromSource"], true);
    assert_eq!(listed["repos"][0]["watched"], false);
    let rows = &listed["repos"][0]["worktrees"];
    assert_eq!(rows[0]["isMain"], true);
    assert_eq!(rows[0]["origin"], "main");
    assert_eq!(rows[0]["ticket"], Value::Null);
    assert_eq!(rows[1]["origin"], "agent");
    assert!(rows[1]["lastCommitAt"].as_u64().unwrap() > 0, "{listed}");
    assert_eq!(
        rows[0]["removeBlocked"],
        "The main worktree cannot be removed"
    );
    assert_eq!(rows[1]["path"], json!(wt));
    assert_eq!(rows[1]["ticket"], 4377);
    assert_eq!(rows[1]["detached"], true);
    assert_eq!(rows[1]["status"]["changes"], 0);
    assert_eq!(rows[1]["removeBlocked"], Value::Null);
    assert_eq!(
        rows[1]["services"],
        json!([{"id": ticket, "name": "ticket", "status": {"state": "stopped"}, "ports": []}])
    );

    daemon.action(ticket, "run").await;
    let pid = sandbox.pid("ticket", "main").await;
    let (_, listed) = daemon.get(WORKTREES).await;
    let row = &listed["repos"][0]["worktrees"][1];
    assert_eq!(row["services"][0]["status"]["state"], "running");
    assert!(text(&row["removeBlocked"]).contains("\"ticket\""), "{row}");
    let (status, error) = daemon.post(REMOVE_WORKTREE, json!({"path": wt})).await;
    assert_eq!(status, StatusCode::CONFLICT, "{error}");
    assert_eq!(error["error"], "refused");
    assert!(wt.exists());
    daemon.action(ticket, "stop").await;
    daemon.wait_for_status(ticket, "stopped").await;
    wait_until(|| !alive(pid)).await;

    for path in [sandbox.home(), source.clone(), wt.join(".."), main.clone()] {
        let (status, error) = daemon.post(REMOVE_WORKTREE, json!({"path": path})).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{error}");
    }
    assert!(main.exists());
    let (status, _) = daemon.post(REMOVE_WORKTREE, json!({})).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // The fixture's pid files are elsewhere, so the worktree is still clean.
    let (status, body) = daemon.post(REMOVE_WORKTREE, json!({"path": wt})).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    assert!(!wt.exists());
    let (_, listed) = daemon.get(WORKTREES).await;
    assert_eq!(
        listed["repos"][0]["worktrees"].as_array().unwrap().len(),
        1,
        "{listed}"
    );
    // The entry of the service stays.
    let (_, saved) = daemon.get("/api/workspaces").await;
    assert_eq!(saved[0]["sources"][0]["services"][1]["id"], ticket.as_str());
    daemon.shut_down().await;
}

fn add_detached_worktree(repo: &Path, path: &Path) {
    let path = path.to_str().unwrap();
    git(repo, &["worktree", "add", "--detach", path, "origin/main"]);
}

/// A source `apps` with the repository `apps/web` and one service in `cwd`; returns the
/// id of the service.
async fn service_in_worktree(daemon: &Daemon, source: &Path, service: Value) -> String {
    let workspace = daemon.workspace().await;
    // The source is no repository: its own is found through the service.
    let (_, services) = daemon.source(&workspace, source, json!([service])).await;
    services[0].clone()
}

/// Git lists `listed_path`, which is another spelling of the folder the service is in.
async fn assert_running_service_keeps(
    sandbox: &Sandbox,
    daemon: &Daemon,
    service: &str,
    listed_path: &Path,
) {
    daemon.action(service, "run").await;
    let pid = sandbox.pid("ticket", "main").await;

    let (_, listed) = daemon.get(WORKTREES).await;
    let row = &listed["repos"][0]["worktrees"][1];
    assert_eq!(row["path"], json!(listed_path), "{listed}");
    assert_eq!(row["services"][0]["id"], service, "{listed}");
    assert!(text(&row["removeBlocked"]).contains("\"ticket\""), "{row}");
    let (status, error) = daemon
        .post(REMOVE_WORKTREE, json!({"path": listed_path}))
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{error}");
    assert!(text(&error["message"]).contains("\"ticket\""), "{error}");
    assert!(listed_path.exists());

    daemon.action(service, "stop").await;
    daemon.wait_for_status(service, "stopped").await;
    wait_until(|| !alive(pid)).await;
}

#[tokio::test]
async fn a_worktree_git_knows_by_a_link_keeps_its_running_services() {
    let sandbox = Sandbox::new();
    let daemon = sandbox.start().await;
    let source = sandbox.folder("apps");
    let main = clone_with_origin(&sandbox, "apps/web");
    let listed_path = source.join("real/_wt-1");
    add_detached_worktree(&main, &listed_path);
    fs::rename(source.join("real"), source.join("moved")).unwrap();
    symlink(source.join("moved"), source.join("real")).unwrap();
    let service = service_in_worktree(
        &daemon,
        &source,
        json!({"name": "ticket", "cwd": source.join("moved/_wt-1"),
               "run": sandbox.fixture("ticket", "hubfx-plain.sh")}),
    )
    .await;

    assert_running_service_keeps(&sandbox, &daemon, &service, &listed_path).await;
    daemon.shut_down().await;
}

#[tokio::test]
async fn a_worktree_git_knows_in_another_letter_case_keeps_its_running_services() {
    let sandbox = Sandbox::new();
    let daemon = sandbox.start().await;
    let source = sandbox.folder("apps");
    let main = clone_with_origin(&sandbox, "apps/web");
    sandbox.folder("apps/Parent");
    if !source.join("PARENT").exists() {
        eprintln!("skipped: the file system tells letter cases apart");
        return;
    }
    let listed_path = source.join("PARENT/_wt-1");
    add_detached_worktree(&main, &listed_path);
    let service = service_in_worktree(
        &daemon,
        &source,
        json!({"name": "ticket", "cwd": source.join("Parent/_wt-1"),
               "run": sandbox.fixture("ticket", "hubfx-plain.sh")}),
    )
    .await;

    assert_running_service_keeps(&sandbox, &daemon, &service, &listed_path).await;
    daemon.shut_down().await;
}

#[tokio::test]
async fn a_worktree_is_not_removed_while_a_service_in_it_is_building() {
    let sandbox = Sandbox::new();
    let daemon = sandbox.start().await;
    let source = sandbox.folder("apps");
    let main = clone_with_origin(&sandbox, "apps/web");
    let wt = source.join("_wt-1");
    add_detached_worktree(&main, &wt);
    let flag = sandbox.root().join("finish-build");
    let build = format!(
        "echo $$ > '{}'; while [ ! -f '{}' ]; do sleep 0.05; done",
        sandbox.pid_dir("build").join("build.pid").display(),
        flag.display()
    );
    let service = service_in_worktree(
        &daemon,
        &source,
        json!({"name": "ticket", "cwd": wt, "run": "true", "build": build}),
    )
    .await;

    let (status, building) = daemon.action(&service, "build").await;
    assert_eq!(status, StatusCode::ACCEPTED, "{building}");
    assert_eq!(building["status"]["state"], "building");
    let (status, error) = daemon.post(REMOVE_WORKTREE, json!({"path": wt})).await;
    assert_eq!(status, StatusCode::CONFLICT, "{error}");
    assert!(text(&error["message"]).contains("\"ticket\""), "{error}");
    assert!(wt.exists());

    fs::write(&flag, "").unwrap();
    daemon.wait_for_status(&service, "stopped").await;
    daemon.shut_down().await;
}

#[tokio::test]
async fn nothing_starts_in_a_worktree_while_it_is_being_removed() {
    let sandbox = Sandbox::new();
    let daemon = sandbox.start().await;
    let source = sandbox.folder("apps");
    let main = clone_with_origin(&sandbox, "apps/web");
    // Git knows the worktree by a link, as in the test above.
    let listed_path = source.join("real/_wt-1");
    add_detached_worktree(&main, &listed_path);
    fs::rename(source.join("real"), source.join("moved")).unwrap();
    symlink(source.join("moved"), source.join("real")).unwrap();

    // `git status` asks this hook, so the removal waits in its own check until released.
    let waiting = sandbox.root().join("waiting");
    let release = sandbox.root().join("release");
    let hook = sandbox.root().join("gate.sh");
    fs::write(
        &hook,
        format!(
            "#!/bin/sh\ntouch '{}'\nwhile [ ! -f '{}' ]; do sleep 0.05; done\nexit 1\n",
            waiting.display(),
            release.display()
        ),
    )
    .unwrap();
    fs::set_permissions(&hook, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    git(&main, &["config", "core.fsmonitor", hook.to_str().unwrap()]);

    let service = service_in_worktree(
        &daemon,
        &source,
        json!({"name": "ticket", "cwd": source.join("moved/_wt-1"),
               "run": "sleep 30", "build": "echo built"}),
    )
    .await;
    let (removal, ()) = tokio::join!(
        daemon.post(REMOVE_WORKTREE, json!({"path": listed_path})),
        async {
            wait_for_file(&waiting).await;
            for action in ["run", "restart", "build", "build-restart"] {
                let (status, error) = daemon.action(&service, action).await;
                assert_eq!(status, StatusCode::CONFLICT, "{action}: {error}");
                assert_eq!(
                    error["message"],
                    "the worktree is being removed; nothing in it can be started or built"
                );
            }
            fs::write(&release, "").unwrap();
        }
    );
    assert_eq!(removal.0, StatusCode::NO_CONTENT, "{removal:?}");
    assert!(!listed_path.exists());
    assert_eq!(log_of(&daemon, &service).await, Vec::<String>::new());
    daemon.shut_down().await;
}
