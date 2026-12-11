//! The job queue. Repositories are temporary and services are short shell commands.

use super::*;

/// Says where it runs, so that the log tells the shared copy from the run folder.
const SERVE: &str = "echo \"at $PWD\"; exec sleep 300";

/// A workspace whose source is the repository `web`, with a worktree for ticket 7 that
/// has a file `marker` of its own.
struct Setup {
    workspace: String,
    source: String,
    services: Vec<String>,
    main: PathBuf,
    worktree: PathBuf,
    run_folder: PathBuf,
}

impl Setup {
    /// `services` are given without `cwd`, which is the repository.
    async fn new(sandbox: &Sandbox, daemon: &Daemon, services: Value) -> Self {
        Self::in_folder(sandbox, daemon, services, "").await
    }

    /// As `new`, with the services in a subfolder of the repository.
    async fn in_folder(sandbox: &Sandbox, daemon: &Daemon, services: Value, folder: &str) -> Self {
        let main = clone_with_origin(sandbox, "web");
        fs::create_dir_all(main.join(folder)).unwrap();
        let workspace = daemon.workspace().await;
        let mut services = services;
        for service in services.as_array_mut().unwrap() {
            service["cwd"] = json!(main.join(folder).components().collect::<PathBuf>());
        }
        let (source, services) = daemon.source(&workspace, &main, services).await;
        let body = json!({"repo": main, "ticket": "7", "base": "main"});
        let (status, created) = daemon.post(WORKTREES, body).await;
        assert_eq!(status, StatusCode::CREATED, "{created}");
        let worktree = PathBuf::from(text(&created["path"]));
        fs::write(worktree.join("marker"), "ticket").unwrap();
        Self {
            workspace,
            source,
            services,
            run_folder: sandbox.home().join("_run/web"),
            main,
            worktree,
        }
    }

    async fn approval(&self, daemon: &Daemon, needed: bool) {
        let path = format!("/api/workspaces/{}/approval", self.workspace);
        let (status, saved) = put(daemon, &path, json!({"needsApproval": needed})).await;
        assert_eq!(status, StatusCode::OK, "{saved}");
        assert_eq!(saved["needsApproval"], needed);
    }

    fn request(&self, ticket: u64, kind: &str) -> Value {
        json!({"workspaceId": self.workspace, "ticket": ticket, "kind": kind,
            "agent": "coder-1",
            "repos": [{"repo": self.main, "worktree": self.worktree}]})
    }

    async fn job(&self, daemon: &Daemon, ticket: u64, kind: &str) -> String {
        let (status, job) = daemon.post("/api/jobs", self.request(ticket, kind)).await;
        assert_eq!(status, StatusCode::CREATED, "{job}");
        text(&job["id"])
    }

    fn shared_line(&self) -> String {
        format!("at {}", self.main.display())
    }

    fn run_line(&self) -> String {
        format!("at {}", self.run_folder.display())
    }

    /// Starts the shared copy of a service and waits until it has said where it is.
    async fn run_shared(&self, daemon: &Daemon, service: &str) {
        self.run_shared_again(daemon, service, 1).await;
    }

    /// As `run_shared`, for the `times`th start of that copy.
    async fn run_shared_again(&self, daemon: &Daemon, service: &str, times: usize) {
        let (status, body) = daemon.action(service, "run").await;
        assert_eq!(status, StatusCode::ACCEPTED, "{body}");
        wait_for_lines(daemon, service, &self.shared_line(), times).await;
    }
}

async fn job_of(daemon: &Daemon, id: &str) -> Value {
    let (status, job) = daemon.get(&format!("/api/jobs/{id}")).await;
    assert_eq!(status, StatusCode::OK, "{job}");
    job
}

async fn wait_for_job(daemon: &Daemon, id: &str, state: &str) -> Value {
    let start = Instant::now();
    loop {
        let job = job_of(daemon, id).await;
        if job["state"] == state {
            return job;
        }
        assert!(start.elapsed() < PATIENCE, "never became {state}: {job}");
        sleep(Duration::from_millis(20)).await;
    }
}

async fn wait_call(daemon: &Daemon, id: &str, seconds: u64) -> Value {
    let path = format!("/api/jobs/{id}/wait?timeout={seconds}");
    let (status, job) = daemon.get(&path).await;
    assert_eq!(status, StatusCode::OK, "{job}");
    job
}

async fn act(daemon: &Daemon, id: &str, action: &str) -> (StatusCode, Value) {
    let path = format!("/api/jobs/{id}/{action}");
    daemon.call(Method::POST, &path, None).await
}

async fn held_by(daemon: &Daemon, service: &str) -> Value {
    let (_, runtimes) = daemon.get("/api/runtime").await;
    runtimes[service]["heldBy"].clone()
}

#[tokio::test]
async fn a_job_waits_for_approval_by_default_and_can_be_rejected_or_cancelled() {
    let sandbox = Sandbox::new();
    let daemon = sandbox.start().await;
    let setup = Setup::new(&sandbox, &daemon, json!([{"name": "web", "run": SERVE}])).await;
    assert_eq!(listed(&daemon).await["needsApproval"], true);

    let first = setup.job(&daemon, 7, "run").await;
    let job = job_of(&daemon, &first).await;
    assert_eq!(job["state"], "awaiting_approval", "{job}");
    assert_eq!(job["services"], json!(setup.services));
    assert_eq!(job["agent"], "coder-1");
    let (_, notifications) = daemon.get("/api/notifications").await;
    assert_eq!(
        notifications[0]["kind"], "job_awaiting_approval",
        "{notifications}"
    );
    assert_eq!(notifications[0]["jobId"], first);
    assert_eq!(notifications[0]["ticket"], 7);

    let asked = Instant::now();
    let waited = wait_call(&daemon, &first, 1).await;
    assert_eq!(waited["state"], "awaiting_approval", "{waited}");
    assert!(asked.elapsed() >= Duration::from_secs(1));
    let (status, error) = act(&daemon, &first, "done").await;
    assert_eq!(status, StatusCode::CONFLICT, "{error}");

    let reject = format!("/api/jobs/{first}/reject");
    let (waited, rejected) = tokio::join!(
        wait_call(&daemon, &first, 10),
        daemon.post(&reject, json!({"reason": "not now"}))
    );
    assert_eq!(rejected.0, StatusCode::OK, "{rejected:?}");
    assert_eq!(waited["state"], "rejected", "{waited}");
    assert_eq!(waited["reason"], "not now");
    for action in ["approve", "cancel"] {
        let (status, error) = act(&daemon, &first, action).await;
        assert_eq!(status, StatusCode::CONFLICT, "{action}: {error}");
    }

    let second = setup.job(&daemon, 8, "run").await;
    let (status, cancelled) = act(&daemon, &second, "cancel").await;
    assert_eq!(status, StatusCode::OK, "{cancelled}");
    assert_eq!(cancelled["state"], "cancelled");

    let third = setup.job(&daemon, 9, "run").await;
    let (status, approved) = act(&daemon, &third, "approve").await;
    assert_eq!(status, StatusCode::OK, "{approved}");
    let ready = wait_call(&daemon, &third, 10).await;
    assert_eq!(ready["state"], "ready", "{ready}");

    // Rejected, cancelled or approved, no row waits to be read; a waiting job's does.
    let fourth = setup.job(&daemon, 10, "run").await;
    let unread = async || {
        let (_, notifications) = daemon.get("/api/notifications").await;
        let rows = notifications.as_array().unwrap().iter();
        let unread = rows.filter(|row| row["readAt"] == Value::Null);
        unread.map(|row| text(&row["jobId"])).collect::<Vec<_>>()
    };
    assert_eq!(unread().await, std::slice::from_ref(&fourth));
    // Removing the workspace cancels it.
    act(&daemon, &third, "done").await;
    wait_for_job(&daemon, &third, "done").await;
    let workspace = format!("/api/workspaces/{}", setup.workspace);
    let (status, body) = daemon.delete(&workspace).await;
    assert!(status.is_success(), "{body}");
    assert_eq!(unread().await, Vec::<String>::new());
    daemon.shut_down().await;
}

#[tokio::test]
async fn the_approval_switch_and_the_jobs_survive_a_restart() {
    let sandbox = Sandbox::new();
    let daemon = sandbox.start().await;
    let setup = Setup::new(&sandbox, &daemon, json!([{"name": "web", "run": SERVE}])).await;
    for ticket in [7, 8, 9] {
        let id = setup.job(&daemon, ticket, "run").await;
        let (status, cancelled) = act(&daemon, &id, "cancel").await;
        assert_eq!(status, StatusCode::OK, "{cancelled}");
    }

    // The switch is saved with the workspace.
    setup.approval(&daemon, false).await;
    daemon.shut_down().await;
    let daemon = sandbox.start().await;
    assert_eq!(listed(&daemon).await["needsApproval"], false);
    let (_, jobs) = daemon
        .get(&format!("/api/jobs?workspaceId={}", setup.workspace))
        .await;
    assert_eq!(jobs.as_array().unwrap().len(), 3, "{jobs}");
    let (_, jobs) = daemon.get("/api/jobs?workspaceId=ws-other").await;
    assert_eq!(jobs, json!([]));
    daemon.shut_down().await;
}

#[tokio::test]
async fn a_run_job_is_ready_after_the_build_holds_its_service_and_done_restores_the_shared_copy() {
    let sandbox = Sandbox::new();
    let daemon = sandbox.start().await;
    let gate = sandbox.root().join("gate");
    // Fails unless run where the ticket's file is.
    let build = format!(
        "test -f marker && while [ ! -f '{}' ]; do sleep 0.05; done",
        gate.display()
    );
    let setup = Setup::new(
        &sandbox,
        &daemon,
        json!([{"name": "web", "run": SERVE, "build": build}]),
    )
    .await;
    setup.approval(&daemon, false).await;
    let service = setup.services[0].clone();
    setup.run_shared(&daemon, &service).await;
    let mut events = daemon.events("").await;

    let id = setup.job(&daemon, 7, "run").await;
    daemon.wait_for_status(&service, "building").await;
    let preparing = wait_call(&daemon, &id, 1).await;
    assert_eq!(preparing["state"], "preparing", "{preparing}");
    assert_eq!(preparing["stoppedShared"], json!([service]));
    events.until("job", |job| job["state"] == "preparing").await;
    events
        .until("status", |data| data["runtime"]["heldBy"]["ticket"] == 7)
        .await;

    let (ready, ()) = tokio::join!(wait_call(&daemon, &id, 10), async {
        fs::write(&gate, "").unwrap();
    });
    assert_eq!(ready["state"], "ready", "{ready}");
    assert_eq!(ready["builds"][0]["ok"], true, "{ready}");
    assert_eq!(
        ready["expiresAt"].as_u64().unwrap() - ready["readyAt"].as_u64().unwrap(),
        30 * 60 * 1000
    );
    wait_for_lines(&daemon, &service, &setup.run_line(), 1).await;
    assert_eq!(daemon.status_of(&service).await, "running");
    assert_eq!(
        held_by(&daemon, &service).await,
        json!({"jobId": id, "ticket": 7})
    );
    for action in ["run", "restart", "build", "build-restart"] {
        let (status, error) = daemon.action(&service, action).await;
        assert_eq!(status, StatusCode::CONFLICT, "{action}: {error}");
        let message = text(&error["message"]);
        assert!(
            message.starts_with(&format!("held by job {id}")),
            "{message}"
        );
    }

    let (status, ending) = act(&daemon, &id, "done").await;
    assert_eq!(status, StatusCode::OK, "{ending}");
    let done = wait_call(&daemon, &id, 10).await;
    assert_eq!(done["state"], "done", "{done}");
    assert_eq!(done["restoreErrors"], json!([]));
    wait_for_lines(&daemon, &service, &setup.shared_line(), 2).await;
    assert_eq!(daemon.status_of(&service).await, "running");
    assert_eq!(held_by(&daemon, &service).await, Value::Null);
    let (status, error) = act(&daemon, &id, "done").await;
    assert_eq!(status, StatusCode::CONFLICT, "{error}");
    daemon.shut_down().await;
}

#[tokio::test]
async fn cancelling_a_job_during_its_build_or_when_ready_restores_the_shared_copy() {
    let sandbox = Sandbox::new();
    let daemon = sandbox.start().await;
    let gate = sandbox.root().join("gate");
    let build = format!("while [ ! -f '{}' ]; do sleep 0.05; done", gate.display());
    let setup = Setup::new(
        &sandbox,
        &daemon,
        json!([{"name": "web", "run": SERVE, "build": build}]),
    )
    .await;
    setup.approval(&daemon, false).await;
    let service = setup.services[0].clone();
    setup.run_shared(&daemon, &service).await;

    let id = setup.job(&daemon, 7, "run").await;
    daemon.wait_for_status(&service, "building").await;
    let (status, ending) = act(&daemon, &id, "cancel").await;
    assert_eq!(status, StatusCode::OK, "{ending}");
    // The gate stays shut: the build is stopped, not waited out.
    let cancelled = wait_for_job(&daemon, &id, "cancelled").await;
    assert_eq!(cancelled["builds"][0]["interrupted"], true, "{cancelled}");
    assert_eq!(cancelled["builds"][0]["ok"], false, "{cancelled}");
    wait_for_lines(&daemon, &service, &setup.shared_line(), 2).await;
    assert!(!log_of(&daemon, &service).await.contains(&setup.run_line()));
    let (_, notifications) = daemon.get("/api/notifications").await;
    assert_eq!(notifications, json!([]), "a stopped build is no failure");

    fs::write(&gate, "").unwrap();
    let id = setup.job(&daemon, 8, "run").await;
    wait_for_job(&daemon, &id, "ready").await;
    wait_for_lines(&daemon, &service, &setup.run_line(), 1).await;
    act(&daemon, &id, "cancel").await;
    wait_for_job(&daemon, &id, "cancelled").await;
    wait_for_lines(&daemon, &service, &setup.shared_line(), 3).await;
    assert_eq!(daemon.status_of(&service).await, "running");
    daemon.shut_down().await;
}

#[tokio::test]
async fn one_job_at_a_time_per_workspace_in_the_order_they_came() {
    let sandbox = Sandbox::new();
    let daemon = sandbox.start().await;
    let setup = Setup::new(&sandbox, &daemon, json!([{"name": "web", "run": SERVE}])).await;
    setup.approval(&daemon, false).await;
    let service = setup.services[0].clone();

    let mut ids = Vec::new();
    for ticket in [1, 2, 3, 4] {
        ids.push(setup.job(&daemon, ticket, "run").await);
    }
    wait_for_job(&daemon, &ids[0], "ready").await;
    for waiting in &ids[1..] {
        assert_eq!(job_of(&daemon, waiting).await["state"], "queued");
    }
    // A queued job goes at once and holds up nothing.
    let (_, cancelled) = act(&daemon, &ids[2], "cancel").await;
    assert_eq!(cancelled["state"], "cancelled", "{cancelled}");

    act(&daemon, &ids[0], "cancel").await;
    wait_for_job(&daemon, &ids[0], "cancelled").await;
    wait_for_job(&daemon, &ids[1], "ready").await;
    assert_eq!(job_of(&daemon, &ids[3]).await["state"], "queued");
    act(&daemon, &ids[1], "done").await;
    wait_for_job(&daemon, &ids[3], "ready").await;
    act(&daemon, &ids[3], "done").await;
    wait_for_job(&daemon, &ids[3], "done").await;
    // No shared copy ran before any of them, so none runs now.
    assert_eq!(daemon.status_of(&service).await, "stopped");
    daemon.shut_down().await;
}

#[tokio::test]
async fn a_build_job_builds_every_service_and_ends_by_itself() {
    let sandbox = Sandbox::new();
    let daemon = sandbox.start().await;
    let setup = Setup::new(
        &sandbox,
        &daemon,
        json!([
            {"name": "good", "run": SERVE, "build": "test -f marker"},
            {"name": "bad", "run": SERVE, "build": "exit 3"},
            {"name": "plain", "run": SERVE},
        ]),
    )
    .await;
    setup.approval(&daemon, false).await;
    let [good, bad, plain] = [0, 1, 2].map(|index| setup.services[index].clone());
    setup.run_shared(&daemon, &good).await;
    setup.run_shared(&daemon, &plain).await;

    let id = setup.job(&daemon, 7, "build").await;
    let failed = wait_call(&daemon, &id, 10).await;
    assert_eq!(failed["state"], "failed", "{failed}");
    assert_eq!(failed["reason"], "build failed: \"bad\"");
    assert_eq!(failed["services"], json!([good, bad]));
    assert_eq!(failed["builds"][0]["ok"], true, "{failed}");
    assert_eq!(failed["builds"][1]["ok"], false, "{failed}");
    assert_eq!(failed["builds"][1]["code"], 3, "{failed}");
    assert_eq!(failed["readyAt"], Value::Null);
    // The shared copies were never stopped, so they have said where they are only once.
    assert_eq!(failed["stoppedShared"], json!([]));
    assert_eq!(daemon.status_of(&good).await, "running");
    assert_eq!(daemon.status_of(&plain).await, "running");
    assert_eq!(daemon.status_of(&bad).await, "stopped");

    let mut one = setup.request(8, "build");
    one["services"] = json!([good]);
    let (status, job) = daemon.post("/api/jobs", one).await;
    assert_eq!(status, StatusCode::CREATED, "{job}");
    let done = wait_call(&daemon, &text(&job["id"]), 10).await;
    assert_eq!(done["state"], "done", "{done}");
    assert_eq!(daemon.status_of(&good).await, "running");
    let log = log_of(&daemon, &good).await;
    let said = log.iter().filter(|line| **line == setup.shared_line());
    assert_eq!(said.count(), 1, "{log:?}");

    let mut none = setup.request(9, "build");
    none["services"] = json!([plain]);
    let (status, error) = daemon.post("/api/jobs", none).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{error}");
    daemon.shut_down().await;
}

#[tokio::test]
async fn a_changed_file_is_built_again_although_the_worktree_has_an_older_time_for_it() {
    let sandbox = Sandbox::new();
    let daemon = sandbox.start().await;
    // As a build tool that goes by file times: only what is newer than its output.
    let build = "mkdir -p target; if [ ! -e target/out ] || [ marker -nt target/out ]; \
                 then cp marker target/out; echo rebuilt; fi";
    let setup = Setup::new(
        &sandbox,
        &daemon,
        json!([{"name": "web", "run": SERVE, "build": build}]),
    )
    .await;
    setup.approval(&daemon, false).await;
    let service = setup.services[0].clone();
    let built = async |ticket: u64| {
        let id = setup.job(&daemon, ticket, "build").await;
        let done = wait_call(&daemon, &id, 10).await;
        assert_eq!(done["state"], "done", "{done}");
        fs::read_to_string(setup.run_folder.join("target/out")).unwrap()
    };
    let rebuilt = async || {
        let log = log_of(&daemon, &service).await;
        log.iter().filter(|line| *line == "rebuilt").count()
    };
    assert_eq!(built(1).await, "ticket");

    // The same size, and a time from long before the build.
    let marker = setup.worktree.join("marker");
    fs::write(&marker, "tickey").unwrap();
    let long_ago = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000_000);
    let file = fs::File::options().write(true).open(&marker).unwrap();
    file.set_modified(long_ago).unwrap();
    assert_eq!(built(2).await, "tickey");
    assert_eq!(rebuilt().await, 2);

    // What did not change is not copied again.
    assert_eq!(built(3).await, "tickey");
    assert_eq!(rebuilt().await, 2);
    daemon.shut_down().await;
}

#[tokio::test]
async fn a_build_that_takes_too_long_is_stopped_and_fails_the_job() {
    let mut sandbox = Sandbox::new();
    // Long enough for the build to say its pid on a busy machine.
    sandbox.build_timeout = Duration::from_secs(4);
    let daemon = sandbox.start().await;
    let pid_file = sandbox.pid_dir("slow").join("build.pid");
    let build = format!("echo $$ > '{}'; sleep 300", pid_file.display());
    let setup = Setup::new(
        &sandbox,
        &daemon,
        json!([{"name": "web", "run": SERVE, "build": build}]),
    )
    .await;
    setup.approval(&daemon, false).await;
    let service = setup.services[0].clone();
    setup.run_shared(&daemon, &service).await;

    for (kind, shared_runs) in [("run", 2), ("build", 2)] {
        let _ = fs::remove_file(&pid_file);
        let id = setup.job(&daemon, 7, kind).await;
        let build = sandbox.pid("slow", "build").await;
        let failed = wait_call(&daemon, &id, 10).await;
        assert_eq!(failed["state"], "failed", "{kind}: {failed}");
        assert_eq!(
            failed["reason"],
            "the build of \"web\" took longer than 4 s and was stopped"
        );
        assert_eq!(failed["builds"][0]["interrupted"], true, "{failed}");
        wait_until(|| !alive(build)).await;
        wait_for_lines(&daemon, &service, &setup.shared_line(), shared_runs).await;
        assert_eq!(daemon.status_of(&service).await, "running");
    }
    daemon.shut_down().await;
}

#[tokio::test]
async fn cancelling_a_job_that_waits_for_a_build_by_hand_leaves_that_build_alone() {
    let sandbox = Sandbox::new();
    let daemon = sandbox.start().await;
    let gate = sandbox.root().join("gate");
    let build = format!("while [ ! -f '{}' ]; do sleep 0.05; done", gate.display());
    let setup = Setup::new(
        &sandbox,
        &daemon,
        json!([{"name": "web", "run": SERVE, "build": build}]),
    )
    .await;
    setup.approval(&daemon, false).await;
    let service = setup.services[0].clone();
    let (status, body) = daemon.action(&service, "build").await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");

    let id = setup.job(&daemon, 7, "run").await;
    wait_for_job(&daemon, &id, "preparing").await;
    act(&daemon, &id, "cancel").await;
    wait_for_job(&daemon, &id, "cancelled").await;
    assert_eq!(daemon.status_of(&service).await, "building");
    fs::write(&gate, "").unwrap();
    daemon.wait_for_status(&service, "stopped").await;
    daemon.shut_down().await;
}

#[tokio::test]
async fn a_ready_job_times_out_and_the_shared_copy_comes_back() {
    let mut sandbox = Sandbox::new();
    sandbox.job_timeout = Duration::from_secs(1);
    let daemon = sandbox.start().await;
    let setup = Setup::new(&sandbox, &daemon, json!([{"name": "web", "run": SERVE}])).await;
    let service = setup.services[0].clone();
    setup.run_shared(&daemon, &service).await;

    // Waiting for approval does not count.
    let id = setup.job(&daemon, 7, "run").await;
    sleep(Duration::from_millis(1200)).await;
    assert_eq!(job_of(&daemon, &id).await["state"], "awaiting_approval");
    act(&daemon, &id, "approve").await;

    let timed_out = wait_for_job(&daemon, &id, "timed_out").await;
    assert!(timed_out["readyAt"].is_u64(), "{timed_out}");
    wait_for_lines(&daemon, &service, &setup.shared_line(), 2).await;
    assert_eq!(daemon.status_of(&service).await, "running");
    daemon.shut_down().await;
}

#[tokio::test]
async fn stopping_a_held_service_or_its_exit_fails_the_job() {
    let sandbox = Sandbox::new();
    let daemon = sandbox.start().await;
    let crash = sandbox.root().join("crash");
    // Ends with a code once the file is there, but only in the run folder.
    let run = format!(
        "echo \"at $PWD\"; while [ ! -f marker ] || [ ! -f '{}' ]; do sleep 0.05; done; exit 4",
        crash.display()
    );
    let setup = Setup::new(&sandbox, &daemon, json!([{"name": "web", "run": run}])).await;
    setup.approval(&daemon, false).await;
    let service = setup.services[0].clone();
    setup.run_shared(&daemon, &service).await;

    let stop_workspace = format!("/api/workspaces/{}/stop", setup.workspace);
    for (shared_runs, path) in [
        (2, format!("/api/services/{service}/stop")),
        (3, stop_workspace),
    ] {
        let id = setup.job(&daemon, 7, "run").await;
        wait_for_job(&daemon, &id, "ready").await;
        let (status, body) = daemon.call(Method::POST, &path, None).await;
        assert_eq!(status, StatusCode::ACCEPTED, "{body}");
        let failed = wait_for_job(&daemon, &id, "failed").await;
        assert_eq!(failed["reason"], "\"web\" was stopped by the user");
        assert_eq!(daemon.status_of(&service).await, "stopped", "{path}");
        // Started by hand again, for the next job to stop.
        let (status, body) = daemon.action(&service, "run").await;
        assert_eq!(status, StatusCode::ACCEPTED, "{body}");
        wait_for_lines(&daemon, &service, &setup.shared_line(), shared_runs).await;
    }

    let id = setup.job(&daemon, 7, "run").await;
    wait_for_job(&daemon, &id, "ready").await;
    fs::write(&crash, "").unwrap();
    let failed = wait_for_job(&daemon, &id, "failed").await;
    assert_eq!(failed["reason"], "\"web\" exited with code 4");
    wait_for_lines(&daemon, &service, &setup.shared_line(), 4).await;
    assert_eq!(daemon.status_of(&service).await, "running");
    daemon.shut_down().await;
}

#[tokio::test]
async fn jobs_keep_their_worktree_and_their_workspace() {
    let sandbox = Sandbox::new();
    let daemon = sandbox.start().await;
    let setup = Setup::new(&sandbox, &daemon, json!([{"name": "web", "run": SERVE}])).await;
    let workspace = format!("/api/workspaces/{}", setup.workspace);
    let remove = json!({"path": setup.worktree});
    // Clean, so that only the job keeps it.
    fs::remove_file(setup.worktree.join("marker")).unwrap();

    let waiting = setup.job(&daemon, 7, "run").await;
    let (status, error) = daemon.post(REMOVE_WORKTREE, remove.clone()).await;
    assert_eq!(status, StatusCode::CONFLICT, "{error}");
    assert!(text(&error["message"]).contains(&waiting), "{error}");
    let (_, listing) = daemon.get(WORKTREES).await;
    let row = row_at(&listing, &setup.worktree);
    assert!(text(&row["removeBlocked"]).contains(&waiting), "{row}");

    let running = setup.job(&daemon, 8, "run").await;
    act(&daemon, &running, "approve").await;
    wait_for_job(&daemon, &running, "ready").await;
    let source = format!("{workspace}/sources/{}", setup.source);
    for path in [&workspace, &source] {
        let (status, error) = daemon.delete(path).await;
        assert_eq!(status, StatusCode::CONFLICT, "{path}: {error}");
        assert!(text(&error["message"]).contains(&running), "{error}");
    }
    act(&daemon, &running, "done").await;
    wait_for_job(&daemon, &running, "done").await;

    let (status, body) = daemon.delete(&workspace).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let cancelled = job_of(&daemon, &waiting).await;
    assert_eq!(cancelled["state"], "cancelled", "{cancelled}");
    daemon.shut_down().await;
}

#[tokio::test]
async fn the_copy_into_the_run_folder_keeps_the_caches_and_takes_none_along() {
    let sandbox = Sandbox::new();
    let daemon = sandbox.start().await;
    let setup = Setup::new(&sandbox, &daemon, json!([{"name": "web", "run": SERVE}])).await;
    setup.approval(&daemon, false).await;
    write(&setup.main.join("node_modules/dep.js"), "main");
    let kept = [
        "sub/node_modules/own",
        ".next/cache",
        "target/classes",
        "build/out",
        "sub/dist/bundle",
        ".git-keep/.next/deep",
    ];
    for path in kept {
        write(&setup.run_folder.join(path), "cache");
    }
    write(&setup.run_folder.join("stale"), "of another ticket");
    write(&setup.worktree.join("build/theirs"), "not copied");
    write(&setup.worktree.join("sub/target/theirs"), "not copied");
    write(&setup.worktree.join("sub/code"), "copied");

    let id = setup.job(&daemon, 7, "run").await;
    wait_for_job(&daemon, &id, "ready").await;
    let run = &setup.run_folder;
    for path in kept {
        assert_eq!(
            fs::read_to_string(run.join(path)).unwrap(),
            "cache",
            "{path}"
        );
    }
    assert!(!run.join("stale").exists());
    for path in ["build/theirs", "sub/target/theirs", ".git"] {
        assert!(!run.join(path).exists(), "{path}");
    }
    assert_eq!(fs::read_to_string(run.join("sub/code")).unwrap(), "copied");
    assert_eq!(fs::read_to_string(run.join("marker")).unwrap(), "ticket");
    assert_eq!(
        fs::read_link(run.join("node_modules")).unwrap(),
        setup.main.join("node_modules")
    );
    act(&daemon, &id, "done").await;
    wait_for_job(&daemon, &id, "done").await;
    assert_eq!(
        fs::read_to_string(setup.main.join("node_modules/dep.js")).unwrap(),
        "main"
    );
    daemon.shut_down().await;
}

/// Makes the daemon of this sandbox install with a script instead of pnpm. It records
/// its calls, and the ticket's code says what it does: `broken` fails, `hang` never ends.
fn fake_pnpm(sandbox: &mut Sandbox) -> PathBuf {
    let calls = sandbox.root().join("pnpm-calls");
    let script = sandbox.root().join("pnpm");
    let child = sandbox.pid_dir("pnpm").join("child.pid");
    write(
        &script,
        &format!(
            "#!/bin/sh\n\
             echo \"$* corepack=$COREPACK_ENABLE_NETWORK\" >> '{}'\n\
             if [ -f broken ]; then\n\
             echo '//registry.example/:_authToken=sekret'\n\
             echo 'ERR_PNPM_NO_OFFLINE_TARBALL left-pad is not in the store' >&2\n\
             exit 1\n\
             fi\n\
             if [ -f hang ]; then sleep 300 & echo $! > '{}'; wait; fi\n\
             test ! -L node_modules || exit 3\n\
             mkdir -p node_modules && printf installed > node_modules/dep.js\n",
            calls.display(),
            child.display()
        ),
    );
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    sandbox.pnpm = script;
    calls
}

#[tokio::test]
async fn a_run_folder_with_a_pnpm_lockfile_is_installed_instead_of_linked() {
    let mut sandbox = Sandbox::new();
    let calls = fake_pnpm(&mut sandbox);
    let daemon = sandbox.start().await;
    let services = json!([{"name": "web", "run": SERVE, "build": "true"}]);
    let setup = Setup::new(&sandbox, &daemon, services).await;
    setup.approval(&daemon, false).await;
    write(&setup.main.join("node_modules/dep.js"), "main");
    write(&setup.main.join("sub/node_modules/dep.js"), "main");
    write(&setup.worktree.join("sub/page"), "ticket");
    let built = async |ticket: u64| {
        let id = setup.job(&daemon, ticket, "build").await;
        let done = wait_call(&daemon, &id, 10).await;
        assert_eq!(done["state"], "done", "{done}");
    };
    let (own, nested) = (
        setup.run_folder.join("node_modules"),
        setup.run_folder.join("sub/node_modules"),
    );

    // Without a lockfile, links as before and no pnpm.
    built(1).await;
    assert!(own.is_symlink() && nested.is_symlink());
    assert!(!calls.exists());

    write(&setup.worktree.join("pnpm-lock.yaml"), "lockfileVersion: 9");
    built(2).await;
    built(3).await;
    assert!(!own.is_symlink() && !nested.exists());
    assert_eq!(fs::read_to_string(own.join("dep.js")).unwrap(), "installed");
    for kept in ["node_modules/dep.js", "sub/node_modules/dep.js"] {
        assert_eq!(fs::read_to_string(setup.main.join(kept)).unwrap(), "main");
    }
    let call = "install --offline --frozen-lockfile corepack=0\n";
    assert_eq!(fs::read_to_string(&calls).unwrap(), call.repeat(2));
    daemon.shut_down().await;
}

#[tokio::test]
async fn a_failed_install_fails_the_job_with_what_pnpm_said_and_no_credential() {
    let mut sandbox = Sandbox::new();
    fake_pnpm(&mut sandbox);
    let daemon = sandbox.start().await;
    let setup = Setup::new(&sandbox, &daemon, json!([{"name": "web", "run": SERVE}])).await;
    setup.approval(&daemon, false).await;
    let service = setup.services[0].clone();
    setup.run_shared(&daemon, &service).await;
    write(&setup.worktree.join("pnpm-lock.yaml"), "lockfileVersion: 9");
    write(&setup.worktree.join("broken"), "");

    let id = setup.job(&daemon, 7, "run").await;
    let failed = wait_for_job(&daemon, &id, "failed").await;
    let reason = text(&failed["reason"]);
    assert!(reason.contains("pnpm install failed"), "{reason}");
    assert!(reason.contains("ERR_PNPM_NO_OFFLINE_TARBALL"), "{reason}");
    let log = sandbox.root().join(format!("data/logs/{id}.log"));
    let log = fs::read_to_string(log).unwrap();
    assert!(log.contains("ERR_PNPM_NO_OFFLINE_TARBALL"), "{log}");
    for said in [&reason, &log] {
        assert!(!said.contains("sekret"), "{said}");
    }
    // The shared copy was never stopped.
    assert_eq!(failed["stoppedShared"], json!([]));
    assert_eq!(daemon.status_of(&service).await, "running");
    daemon.shut_down().await;
}

#[tokio::test]
async fn an_install_ends_with_all_it_started_on_cancel_and_after_its_time() {
    let mut sandbox = Sandbox::new();
    fake_pnpm(&mut sandbox);
    sandbox.install_timeout = Duration::from_secs(4);
    let daemon = sandbox.start().await;
    let setup = Setup::new(&sandbox, &daemon, json!([{"name": "web", "run": SERVE}])).await;
    setup.approval(&daemon, false).await;
    write(&setup.worktree.join("pnpm-lock.yaml"), "lockfileVersion: 9");
    write(&setup.worktree.join("hang"), "");
    let pid_file = sandbox.pid_dir("pnpm").join("child.pid");

    let id = setup.job(&daemon, 7, "run").await;
    let child = sandbox.pid("pnpm", "child").await;
    act(&daemon, &id, "cancel").await;
    wait_for_job(&daemon, &id, "cancelled").await;
    wait_until(|| !alive(child)).await;

    fs::remove_file(&pid_file).unwrap();
    let id = setup.job(&daemon, 8, "run").await;
    let child = sandbox.pid("pnpm", "child").await;
    let failed = wait_call(&daemon, &id, 10).await;
    assert_eq!(failed["state"], "failed", "{failed}");
    let reason = text(&failed["reason"]);
    assert!(
        reason.starts_with("pnpm install took longer than 4 s"),
        "{reason}"
    );
    wait_until(|| !alive(child)).await;
    daemon.shut_down().await;
}

#[tokio::test]
async fn a_folder_of_build_output_makes_way_for_a_link_of_the_ticket() {
    let sandbox = Sandbox::new();
    let daemon = sandbox.start().await;
    let services = json!([{"name": "web", "run": SERVE, "build": "true"}]);
    let setup = Setup::new(&sandbox, &daemon, services).await;
    setup.approval(&daemon, false).await;
    let outside = sandbox.folder("outside");
    write(&outside.join("keep"), "kept");
    fs::create_dir(setup.worktree.join("sub")).unwrap();
    for link in ["thing", "sub/thing"] {
        symlink(&outside, setup.worktree.join(link)).unwrap();
        // Left by an earlier ticket's build, with a link that leads out as well.
        write(&setup.run_folder.join(link).join("dist/out"), "built");
        symlink(&outside, setup.run_folder.join(link).join("out-link")).unwrap();
    }

    let id = setup.job(&daemon, 7, "build").await;
    let done = wait_call(&daemon, &id, 10).await;
    assert_eq!(done["state"], "done", "{done}");
    for link in ["thing", "sub/thing"] {
        assert_eq!(fs::read_link(setup.run_folder.join(link)).unwrap(), outside);
    }
    assert_eq!(fs::read_to_string(outside.join("keep")).unwrap(), "kept");
    assert_eq!(fs::read_dir(&outside).unwrap().count(), 1);

    // The other way round: the next ticket has folders where those links are now.
    for link in ["thing", "sub/thing"] {
        fs::remove_file(setup.worktree.join(link)).unwrap();
        write(&setup.worktree.join(link).join("keep"), "ticket");
    }
    let id = setup.job(&daemon, 8, "build").await;
    let done = wait_call(&daemon, &id, 10).await;
    assert_eq!(done["state"], "done", "{done}");
    for link in ["thing", "sub/thing"] {
        let path = setup.run_folder.join(link);
        assert!(!path.is_symlink());
        assert_eq!(fs::read_to_string(path.join("keep")).unwrap(), "ticket");
    }
    assert_eq!(fs::read_to_string(outside.join("keep")).unwrap(), "kept");
    assert_eq!(fs::read_dir(&outside).unwrap().count(), 1);
    daemon.shut_down().await;
}

#[tokio::test]
async fn a_later_job_of_a_workspace_waits_behind_one_that_waits_for_a_repository() {
    let sandbox = Sandbox::new();
    let daemon = sandbox.start().await;
    let setup = Setup::new(&sandbox, &daemon, json!([{"name": "web", "run": SERVE}])).await;
    setup.approval(&daemon, false).await;

    // Another repository of the same workspace: a second clone of the origin.
    let api = sandbox.home().join("api");
    let origin = sandbox.root().join("origin.git");
    git(&sandbox.home(), &["clone", origin.to_str().unwrap(), "api"]);
    let services = json!([{"name": "api", "run": SERVE, "cwd": api}]);
    daemon.source(&setup.workspace, &api, services).await;
    let body = json!({"repo": api, "ticket": "7", "base": "main"});
    let (status, created) = daemon.post(WORKTREES, body).await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let api_worktree = created["path"].clone();

    // Another workspace with a folder of the first repository.
    let other = daemon.workspace().await;
    let tool = setup.main.join("tool");
    fs::create_dir(&tool).unwrap();
    write(&setup.worktree.join("tool/page"), "ticket");
    let services = json!([{"name": "tool", "run": SERVE, "cwd": tool}]);
    daemon.source(&other, &tool, services).await;
    let approval = format!("/api/workspaces/{other}/approval");
    put(&daemon, &approval, json!({"needsApproval": false})).await;
    let mut theirs = setup.request(1, "run");
    theirs["workspaceId"] = json!(other);

    let (status, theirs) = daemon.post("/api/jobs", theirs).await;
    assert_eq!(status, StatusCode::CREATED, "{theirs}");
    let theirs = text(&theirs["id"]);
    wait_for_job(&daemon, &theirs, "ready").await;

    let first = setup.job(&daemon, 2, "run").await;
    let mut second = setup.request(3, "run");
    second["repos"] = json!([{"repo": api, "worktree": api_worktree}]);
    let (status, second) = daemon.post("/api/jobs", second).await;
    assert_eq!(status, StatusCode::CREATED, "{second}");
    let second = text(&second["id"]);
    assert_eq!(job_of(&daemon, &first).await["state"], "queued");
    assert_eq!(job_of(&daemon, &second).await["state"], "queued");

    act(&daemon, &theirs, "done").await;
    wait_for_job(&daemon, &first, "ready").await;
    assert_eq!(job_of(&daemon, &second).await["state"], "queued");
    act(&daemon, &first, "done").await;
    wait_for_job(&daemon, &second, "ready").await;
    act(&daemon, &second, "done").await;
    wait_for_job(&daemon, &second, "done").await;

    // Cancelling the one that waits for the repository lets the one behind it go.
    let mut theirs = setup.request(4, "run");
    theirs["workspaceId"] = json!(other);
    let (status, theirs) = daemon.post("/api/jobs", theirs).await;
    assert_eq!(status, StatusCode::CREATED, "{theirs}");
    wait_for_job(&daemon, &text(&theirs["id"]), "ready").await;
    let blocked = setup.job(&daemon, 5, "run").await;
    let mut behind = setup.request(6, "run");
    behind["repos"] = json!([{"repo": api, "worktree": api_worktree}]);
    let (status, behind) = daemon.post("/api/jobs", behind).await;
    assert_eq!(status, StatusCode::CREATED, "{behind}");
    let behind = text(&behind["id"]);
    assert_eq!(job_of(&daemon, &behind).await["state"], "queued");
    let (status, cancelled) = act(&daemon, &blocked, "cancel").await;
    assert_eq!(status, StatusCode::OK, "{cancelled}");
    wait_for_job(&daemon, &behind, "ready").await;
    daemon.shut_down().await;
}

#[tokio::test]
async fn a_stop_workspace_that_does_not_fail_a_job_does_not_keep_its_service_stopped() {
    let sandbox = Sandbox::new();
    let daemon = sandbox.start().await;
    let gate = sandbox.root().join("gate");
    let build = format!("while [ ! -f '{}' ]; do sleep 0.05; done", gate.display());
    let setup = Setup::new(
        &sandbox,
        &daemon,
        json!([{"name": "web", "run": SERVE, "build": build}]),
    )
    .await;
    setup.approval(&daemon, false).await;
    let service = setup.services[0].clone();
    let stop_all = format!("/api/workspaces/{}/stop", setup.workspace);
    setup.run_shared(&daemon, &service).await;

    // A build by hand, which the job waits for and the Stop is refused for.
    let (status, body) = daemon.action(&service, "build").await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    let id = setup.job(&daemon, 7, "run").await;
    wait_for_job(&daemon, &id, "preparing").await;
    let (status, error) = daemon.call(Method::POST, &stop_all, None).await;
    assert_eq!(status, StatusCode::CONFLICT, "{error}");
    fs::write(&gate, "").unwrap();
    wait_for_job(&daemon, &id, "ready").await;
    act(&daemon, &id, "done").await;
    wait_for_job(&daemon, &id, "done").await;
    wait_for_lines(&daemon, &service, &setup.shared_line(), 2).await;
    assert_eq!(daemon.status_of(&service).await, "running");
    daemon.shut_down().await;
}

#[tokio::test]
async fn stop_workspace_while_a_job_stops_a_shared_copy() {
    let sandbox = Sandbox::new();
    let daemon = sandbox.start().await;
    let flag = sandbox.root().join("quick");
    // Ignores the request to end until the file is there, so stopping it takes a while.
    let slow = format!("[ -e '{}' ] || trap '' TERM; {SERVE}", flag.display());
    let setup = Setup::new(
        &sandbox,
        &daemon,
        json!([{"name": "web", "run": slow}, {"name": "api", "run": SERVE}]),
    )
    .await;
    setup.approval(&daemon, false).await;
    let (web, api) = (setup.services[0].clone(), setup.services[1].clone());
    let stop_all = format!("/api/workspaces/{}/stop", setup.workspace);

    // The job holds only `web`, so stopping `api` leaves it going and `web` comes back.
    setup.run_shared(&daemon, &web).await;
    setup.run_shared(&daemon, &api).await;
    let mut request = setup.request(7, "run");
    request["services"] = json!([web]);
    let (status, job) = daemon.post("/api/jobs", request).await;
    assert_eq!(status, StatusCode::CREATED, "{job}");
    let id = text(&job["id"]);
    daemon.wait_for_status(&web, "stopping").await;
    let (status, body) = daemon.call(Method::POST, &stop_all, None).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    assert_eq!(body["stopping"], json!([api]), "{body}");
    wait_for_job(&daemon, &id, "ready").await;
    act(&daemon, &id, "done").await;
    wait_for_job(&daemon, &id, "done").await;
    wait_for_lines(&daemon, &web, &setup.shared_line(), 2).await;
    assert_eq!(daemon.status_of(&web).await, "running");
    daemon.call(Method::POST, &stop_all, None).await;
    daemon.wait_for_status(&web, "stopped").await;

    // The job holds both, so stopping `api` fails it, and `web` stays down too.
    setup.run_shared_again(&daemon, &web, 3).await;
    setup.run_shared_again(&daemon, &api, 2).await;
    let id = setup.job(&daemon, 8, "run").await;
    daemon.wait_for_status(&web, "stopping").await;
    let (status, body) = daemon.call(Method::POST, &stop_all, None).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    wait_for_job(&daemon, &id, "failed").await;
    assert_eq!(daemon.status_of(&web).await, "stopped");
    assert_eq!(daemon.status_of(&api).await, "stopped");
    fs::write(&flag, "").unwrap();
    daemon.shut_down().await;
}

#[tokio::test]
async fn stop_fails_a_job_that_is_still_building() {
    let sandbox = Sandbox::new();
    let daemon = sandbox.start().await;
    let gate = sandbox.root().join("gate");
    let build = format!("while [ ! -f '{}' ]; do sleep 0.05; done", gate.display());
    let setup = Setup::new(
        &sandbox,
        &daemon,
        json!([{"name": "web", "run": SERVE, "build": build}]),
    )
    .await;
    setup.approval(&daemon, false).await;
    let service = setup.services[0].clone();
    let stop_one = format!("/api/services/{service}/stop");
    let stop_all = format!("/api/workspaces/{}/stop", setup.workspace);
    setup.run_shared(&daemon, &service).await;

    // The gate stays shut throughout, so every job below is stopped during its build.
    for path in [&stop_one, &stop_all] {
        // A build job leaves the shared copy running, and the Stop stops it.
        let id = setup.job(&daemon, 7, "build").await;
        daemon.wait_for_status(&service, "building").await;
        let (status, body) = daemon.call(Method::POST, path, None).await;
        assert_eq!(status, StatusCode::ACCEPTED, "{path}: {body}");
        let failed = wait_for_job(&daemon, &id, "failed").await;
        assert_eq!(failed["reason"], "\"web\" was stopped by the user");
        assert_eq!(daemon.status_of(&service).await, "stopped", "{path}");
        setup.run_shared(&daemon, &service).await;
    }
    daemon.shut_down().await;
}

#[tokio::test]
async fn what_the_user_stops_stays_stopped_and_the_rest_of_the_job_is_restored() {
    let sandbox = Sandbox::new();
    let daemon = sandbox.start().await;
    let gate = sandbox.root().join("gate");
    let build = format!("while [ ! -f '{}' ]; do sleep 0.05; done", gate.display());
    let setup = Setup::new(
        &sandbox,
        &daemon,
        json!([{"name": "web", "run": SERVE, "build": build}, {"name": "api", "run": SERVE}]),
    )
    .await;
    setup.approval(&daemon, false).await;
    let (web, api) = (setup.services[0].clone(), setup.services[1].clone());
    let stop_one = format!("/api/services/{web}/stop");
    let stop_all = format!("/api/workspaces/{}/stop", setup.workspace);
    // How often each shared copy has been started.
    let mut runs = [0, 0];

    for (ready, path) in [
        (false, &stop_one),
        (false, &stop_all),
        (true, &stop_one),
        (true, &stop_all),
    ] {
        let case = format!("ready {ready}, {path}");
        if ready {
            fs::write(&gate, "").unwrap();
        }
        for (service, runs) in [&web, &api].into_iter().zip(&mut runs) {
            if daemon.status_of(service).await != "running" {
                let (status, body) = daemon.action(service, "run").await;
                assert_eq!(status, StatusCode::ACCEPTED, "{case}: {body}");
                *runs += 1;
                wait_for_lines(&daemon, service, &setup.shared_line(), *runs).await;
            }
        }
        let id = setup.job(&daemon, 7, "run").await;
        if ready {
            wait_for_job(&daemon, &id, "ready").await;
        } else {
            daemon.wait_for_status(&web, "building").await;
        }

        let (status, body) = daemon.call(Method::POST, path, None).await;
        assert_eq!(status, StatusCode::ACCEPTED, "{case}: {body}");
        let failed = wait_for_job(&daemon, &id, "failed").await;
        // Left out of the answer when false.
        let interrupted = failed["builds"][0]["interrupted"] == true;
        assert_eq!(interrupted, !ready, "{failed}");
        assert_eq!(failed["restoreErrors"], json!([]), "{failed}");
        assert_eq!(daemon.status_of(&web).await, "stopped", "{case}");
        if path == &stop_all {
            assert_eq!(daemon.status_of(&api).await, "stopped", "{case}");
        } else {
            runs[1] += 1;
            wait_for_lines(&daemon, &api, &setup.shared_line(), runs[1]).await;
            assert_eq!(daemon.status_of(&api).await, "running", "{case}");
        }
    }

    // What was stopped during one job is restored by the next as before.
    let (status, body) = daemon.action(&web, "run").await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    wait_for_lines(&daemon, &web, &setup.shared_line(), runs[0] + 1).await;
    let id = setup.job(&daemon, 8, "run").await;
    wait_for_job(&daemon, &id, "ready").await;
    act(&daemon, &id, "done").await;
    wait_for_job(&daemon, &id, "done").await;
    wait_for_lines(&daemon, &web, &setup.shared_line(), runs[0] + 2).await;
    daemon.shut_down().await;
}

#[tokio::test]
async fn no_job_begins_until_what_an_interrupted_one_left_running_is_stopped() {
    let sandbox = Sandbox::new();
    let daemon = sandbox.start().await;
    let flag = sandbox.root().join("stubborn");
    // Only the first process ignores the request to end, so it takes a while to stop.
    let run = format!(
        "if [ ! -e '{0}' ]; then touch '{0}'; trap '' TERM; fi; {SERVE}",
        flag.display()
    );
    let setup = Setup::new(&sandbox, &daemon, json!([{"name": "web", "run": run}])).await;
    setup.approval(&daemon, false).await;
    let service = setup.services[0].clone();
    let interrupted = setup.job(&daemon, 1, "run").await;
    wait_for_job(&daemon, &interrupted, "ready").await;
    wait_for_lines(&daemon, &service, &setup.run_line(), 1).await;
    daemon.shut_down().await;

    let daemon = sandbox.start().await;
    let next = setup.job(&daemon, 2, "run").await;
    assert_eq!(job_of(&daemon, &next).await["state"], "queued");
    let ready = wait_call(&daemon, &next, 12).await;
    assert_eq!(ready["state"], "ready", "{ready}");
    assert_eq!(ready["stoppedShared"], json!([]), "{ready}");
    wait_for_lines(&daemon, &service, &setup.run_line(), 2).await;
    daemon.shut_down().await;
}

#[tokio::test]
async fn a_restart_of_the_daemon_during_a_build_fails_the_job_and_ends_the_build() {
    let sandbox = Sandbox::new();
    let daemon = sandbox.start().await;
    let pid_file = sandbox.pid_dir("slow").join("build.pid");
    let build = format!("echo $$ > '{}'; sleep 300", pid_file.display());
    let setup = Setup::new(
        &sandbox,
        &daemon,
        json!([{"name": "web", "run": SERVE, "build": build}]),
    )
    .await;
    setup.approval(&daemon, false).await;
    let service = setup.services[0].clone();
    setup.run_shared(&daemon, &service).await;
    let id = setup.job(&daemon, 7, "run").await;
    let build = sandbox.pid("slow", "build").await;
    assert_eq!(job_of(&daemon, &id).await["state"], "preparing");
    daemon.shut_down().await;

    let daemon = sandbox.start().await;
    let failed = job_of(&daemon, &id).await;
    assert_eq!(failed["state"], "failed", "{failed}");
    assert_eq!(failed["reason"], "daemon restarted");
    wait_until(|| !alive(build)).await;
    daemon.wait_for_status(&service, "stopped").await;
    assert_eq!(held_by(&daemon, &service).await, Value::Null);
    daemon.shut_down().await;
}

#[tokio::test]
async fn a_job_ends_and_the_queue_goes_on_although_it_cannot_be_saved() {
    let sandbox = Sandbox::new();
    let daemon = sandbox.start().await;
    let setup = Setup::new(&sandbox, &daemon, json!([{"name": "web", "run": SERVE}])).await;
    setup.approval(&daemon, false).await;
    let service = setup.services[0].clone();
    let id = setup.job(&daemon, 7, "run").await;
    wait_for_job(&daemon, &id, "ready").await;

    // A folder where the file belongs, so that no write succeeds.
    let file = sandbox.root().join("data/jobs.json");
    fs::remove_file(&file).unwrap();
    fs::create_dir_all(file.join("in the way")).unwrap();
    act(&daemon, &id, "done").await;
    wait_for_job(&daemon, &id, "done").await;
    assert_eq!(held_by(&daemon, &service).await, Value::Null);

    fs::remove_dir_all(&file).unwrap();
    let next = setup.job(&daemon, 8, "run").await;
    wait_for_job(&daemon, &next, "ready").await;
    daemon.shut_down().await;
}

#[tokio::test]
async fn a_service_in_a_subfolder_runs_there_and_a_failed_restore_is_reported() {
    let sandbox = Sandbox::new();
    let daemon = sandbox.start().await;
    let services = json!([{"name": "web", "run": SERVE}]);
    let setup = Setup::in_folder(&sandbox, &daemon, services, "app").await;
    setup.approval(&daemon, false).await;
    write(&setup.worktree.join("app/page"), "ticket");
    let service = setup.services[0].clone();
    let shared = format!("{}/app", setup.shared_line());
    let (status, body) = daemon.action(&service, "run").await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    wait_for_lines(&daemon, &service, &shared, 1).await;

    let id = setup.job(&daemon, 7, "run").await;
    wait_for_job(&daemon, &id, "ready").await;
    let run = format!("{}/app", setup.run_line());
    wait_for_lines(&daemon, &service, &run, 1).await;

    // The shared copy has nowhere to start from again.
    fs::rename(setup.main.join("app"), setup.main.join("gone")).unwrap();
    act(&daemon, &id, "done").await;
    let done = wait_for_job(&daemon, &id, "done").await;
    assert_eq!(
        done["restoreErrors"].as_array().map(Vec::len),
        Some(1),
        "{done}"
    );
    assert_eq!(daemon.status_of(&service).await, "stopped");
    daemon.shut_down().await;
}

#[tokio::test]
async fn nothing_is_copied_into_a_checkout_or_through_a_link_above_the_run_folder() {
    let sandbox = Sandbox::new();
    let daemon = sandbox.start().await;
    let setup = Setup::new(&sandbox, &daemon, json!([{"name": "web", "run": SERVE}])).await;
    setup.approval(&daemon, false).await;
    let service = setup.services[0].clone();
    setup.run_shared(&daemon, &service).await;
    let runs = sandbox.home().join("_run");
    let refused = async |why: &str| {
        let id = setup.job(&daemon, 7, "run").await;
        let failed = wait_for_job(&daemon, &id, "failed").await;
        assert!(text(&failed["reason"]).contains(why), "{failed}");
        assert_eq!(failed["stoppedShared"], json!([]));
        assert_eq!(daemon.status_of(&service).await, "running");
    };

    for checkout in [&runs, &setup.run_folder] {
        write(&checkout.join(".git"), "gitdir: elsewhere");
        write(&setup.run_folder.join("mine"), "kept");
        refused("a checkout").await;
        assert!(!setup.run_folder.join("marker").exists());
        assert_eq!(
            fs::read_to_string(setup.run_folder.join("mine")).unwrap(),
            "kept"
        );
        fs::remove_dir_all(&runs).unwrap();
    }

    let elsewhere = sandbox.folder("elsewhere");
    write(&elsewhere.join("web/mine"), "kept");
    symlink(&elsewhere, &runs).unwrap();
    refused("not a folder of its own").await;
    assert!(!elsewhere.join("web/marker").exists());
    assert_eq!(
        fs::read_to_string(elsewhere.join("web/mine")).unwrap(),
        "kept"
    );
    daemon.shut_down().await;
}

#[tokio::test]
async fn nothing_is_copied_through_a_link_and_the_shared_copy_stays() {
    let sandbox = Sandbox::new();
    let daemon = sandbox.start().await;
    let setup = Setup::new(&sandbox, &daemon, json!([{"name": "web", "run": SERVE}])).await;
    setup.approval(&daemon, false).await;
    let service = setup.services[0].clone();
    setup.run_shared(&daemon, &service).await;
    let elsewhere = sandbox.folder("elsewhere");
    write(&elsewhere.join("mine"), "kept");
    fs::create_dir_all(sandbox.home().join("_run")).unwrap();
    symlink(&elsewhere, &setup.run_folder).unwrap();

    let id = setup.job(&daemon, 7, "run").await;
    let failed = wait_for_job(&daemon, &id, "failed").await;
    assert!(
        text(&failed["reason"]).contains("not a folder of its own"),
        "{failed}"
    );
    assert_eq!(fs::read_to_string(elsewhere.join("mine")).unwrap(), "kept");
    assert!(!elsewhere.join("marker").exists());
    assert_eq!(daemon.status_of(&service).await, "running");
    assert_eq!(failed["stoppedShared"], json!([]));
    daemon.shut_down().await;
}

#[tokio::test]
async fn a_job_is_not_made_for_a_bad_request() {
    let sandbox = Sandbox::new();
    let daemon = sandbox.start().await;
    let setup = Setup::new(&sandbox, &daemon, json!([{"name": "web", "run": SERVE}])).await;
    let good = setup.request(7, "run");

    let changed = |change: &dyn Fn(&mut Value)| {
        let mut body = good.clone();
        change(&mut body);
        body
    };
    let repo = good["repos"][0].clone();
    let cases = [
        (
            StatusCode::NOT_FOUND,
            changed(&|body| body["workspaceId"] = json!("ws-none")),
        ),
        // The main worktree is no ticket's code.
        (
            StatusCode::NOT_FOUND,
            changed(&|body| body["repos"][0]["worktree"] = json!(setup.main)),
        ),
        (
            StatusCode::NOT_FOUND,
            changed(&|body| body["repos"][0]["repo"] = json!(setup.worktree)),
        ),
        (
            StatusCode::BAD_REQUEST,
            changed(&|body| body["repos"] = json!([])),
        ),
        (
            StatusCode::BAD_REQUEST,
            changed(&|body| body["repos"] = json!([repo, repo])),
        ),
        (
            StatusCode::BAD_REQUEST,
            changed(&|body| body["services"] = json!(["svc-none"])),
        ),
        (
            StatusCode::BAD_REQUEST,
            changed(&|body| body["ticket"] = json!("7a")),
        ),
    ];
    for (expected, body) in cases {
        let (status, error) = daemon.post("/api/jobs", body.clone()).await;
        assert_eq!(status, expected, "{body}: {error}");
    }
    let (_, jobs) = daemon.get("/api/jobs").await;
    assert_eq!(jobs, json!([]));
    let (status, _) = daemon.get("/api/jobs/job-none/wait?timeout=1").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    daemon.shut_down().await;
}

/// A repository without a change of the ticket's, on `uat`, with one service of the
/// workspace.
struct Support {
    main: PathBuf,
    source: String,
    service: String,
}

impl Support {
    /// A further clone of the origin that `Setup` made. `service` is given without `cwd`.
    async fn new(
        sandbox: &Sandbox,
        daemon: &Daemon,
        workspace: &str,
        name: &str,
        mut service: Value,
    ) -> Self {
        let origin = sandbox.root().join("origin.git");
        git(&sandbox.home(), &["clone", origin.to_str().unwrap(), name]);
        let main = sandbox.home().join(name);
        git(&main, &["switch", "uat"]);
        service["cwd"] = json!(main);
        let (source, mut services) = daemon.source(workspace, &main, json!([service])).await;
        Self {
            main,
            source,
            service: services.remove(0),
        }
    }

    fn line(&self) -> String {
        format!("at {}", self.main.display())
    }
}

fn with_support(mut request: Value, support: &[&Support]) -> Value {
    let repos: Vec<Value> = support.iter().map(|s| json!({"repo": s.main})).collect();
    request["support"] = json!(repos);
    request
}

async fn support_job(daemon: &Daemon, request: Value) -> String {
    let (status, job) = daemon.post("/api/jobs", request).await;
    assert_eq!(status, StatusCode::CREATED, "{job}");
    text(&job["id"])
}

async fn done(daemon: &Daemon, id: &str) -> Value {
    let (status, body) = act(daemon, id, "done").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    wait_for_job(daemon, id, "done").await
}

/// A new commit on `uat` of the origin.
fn push_to_uat(sandbox: &Sandbox) {
    let seed = sandbox.root().join("seed");
    git(&seed, &["commit", "--allow-empty", "-m", "next"]);
    let origin = sandbox.root().join("origin.git");
    git(&seed, &["push", origin.to_str().unwrap(), "main:uat"]);
}

fn head_of(repo: &Path) -> String {
    let output = std::process::Command::new("git")
        .args(["rev-parse", "HEAD"])
        .current_dir(repo)
        .output()
        .unwrap();
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

fn recorded(sandbox: &Sandbox, service: &str) -> Value {
    let saved = fs::read(sandbox.root().join("data/support.json")).unwrap();
    let saved: Value = serde_json::from_slice(&saved).unwrap();
    saved[service].clone()
}

/// A service whose builds are counted in the file `builds`.
fn counted(sandbox: &Sandbox) -> Value {
    let builds = sandbox.root().join("builds");
    let build = format!("echo built >> '{}'", builds.display());
    json!({"name": "iam", "run": SERVE, "build": build})
}

fn builds(sandbox: &Sandbox) -> usize {
    fs::read_to_string(sandbox.root().join("builds")).map_or(0, |written| written.lines().count())
}

#[tokio::test]
async fn a_support_service_is_built_and_started_only_when_needed_and_left_running() {
    let sandbox = Sandbox::new();
    let daemon = sandbox.start().await;
    let setup = Setup::new(&sandbox, &daemon, json!([{"name": "web", "run": SERVE}])).await;
    setup.approval(&daemon, false).await;
    let iam = Support::new(
        &sandbox,
        &daemon,
        &setup.workspace,
        "iam",
        counted(&sandbox),
    )
    .await;
    let request = |ticket| with_support(setup.request(ticket, "run"), &[&iam]);

    // Stopped: built and started from the main worktree.
    let id = support_job(&daemon, request(1)).await;
    let ready = wait_for_job(&daemon, &id, "ready").await;
    assert_eq!(ready["services"], json!(setup.services), "{ready}");
    assert_eq!(ready["support"][0]["services"], json!([iam.service]));
    assert_eq!(
        ready["support"][0]["results"],
        json!([{"serviceId": iam.service, "outcome": "started"}])
    );
    assert_eq!(ready["support"][0]["pulled"], false, "{ready}");
    assert_eq!(builds(&sandbox), 1);
    wait_for_lines(&daemon, &iam.service, &iam.line(), 1).await;
    assert_eq!(recorded(&sandbox, &iam.service), head_of(&iam.main));
    assert!(!sandbox.home().join("_run/iam").exists());
    // Held like the job's own services.
    assert_eq!(
        held_by(&daemon, &iam.service).await,
        json!({"jobId": id, "ticket": 1})
    );
    let (status, error) = daemon.action(&iam.service, "restart").await;
    assert_eq!(status, StatusCode::CONFLICT, "{error}");

    let over = done(&daemon, &id).await;
    assert_eq!(over["started"], json!([]), "{over}");
    assert_eq!(daemon.status_of(&iam.service).await, "running");
    assert_eq!(held_by(&daemon, &iam.service).await, Value::Null);
    assert_eq!(daemon.status_of(&setup.services[0]).await, "stopped");

    // Running the commit recorded: reused as it is.
    let id = support_job(&daemon, request(2)).await;
    let ready = wait_for_job(&daemon, &id, "ready").await;
    assert_eq!(ready["support"][0]["results"][0]["outcome"], "reused");
    assert_eq!(ready["builds"], json!([]), "{ready}");
    done(&daemon, &id).await;
    assert_eq!(daemon.status_of(&iam.service).await, "running");
    assert_eq!(builds(&sandbox), 1);
    let lines = log_of(&daemon, &iam.service).await;
    assert_eq!(lines.iter().filter(|line| **line == iam.line()).count(), 1);

    // A new commit on uat: pulled, rebuilt and restarted.
    let before = head_of(&iam.main);
    push_to_uat(&sandbox);
    let id = support_job(&daemon, request(3)).await;
    let ready = wait_for_job(&daemon, &id, "ready").await;
    assert_eq!(ready["support"][0]["pulled"], true, "{ready}");
    assert_eq!(ready["support"][0]["results"][0]["outcome"], "restarted");
    assert_eq!(ready["builds"][0]["serviceId"], iam.service, "{ready}");
    assert_eq!(builds(&sandbox), 2);
    wait_for_lines(&daemon, &iam.service, &iam.line(), 2).await;
    assert_ne!(head_of(&iam.main), before);
    assert_eq!(recorded(&sandbox, &iam.service), head_of(&iam.main));
    done(&daemon, &id).await;
    assert_eq!(daemon.status_of(&iam.service).await, "running");
    daemon.shut_down().await;
}

#[tokio::test]
async fn a_running_support_service_of_unknown_commit_is_rebuilt_and_its_exit_fails_the_job() {
    let sandbox = Sandbox::new();
    let daemon = sandbox.start().await;
    let setup = Setup::new(&sandbox, &daemon, json!([{"name": "web", "run": SERVE}])).await;
    setup.approval(&daemon, false).await;
    let pid_file = sandbox.root().join("iam.pid");
    let mut service = counted(&sandbox);
    service["run"] = json!(format!("echo $$ > '{}'; {SERVE}", pid_file.display()));
    let iam = Support::new(&sandbox, &daemon, &setup.workspace, "iam", service).await;
    let (status, body) = daemon.action(&iam.service, "run").await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    wait_for_lines(&daemon, &iam.service, &iam.line(), 1).await;

    let id = support_job(&daemon, with_support(setup.request(7, "run"), &[&iam])).await;
    let ready = wait_for_job(&daemon, &id, "ready").await;
    assert_eq!(ready["support"][0]["results"][0]["outcome"], "restarted");
    assert_eq!(builds(&sandbox), 1);
    wait_for_lines(&daemon, &iam.service, &iam.line(), 2).await;

    let pid = read_pid(&pid_file).unwrap();
    kill(Pid::from_raw(pid as i32), Signal::SIGKILL).unwrap();
    let failed = wait_for_job(&daemon, &id, "failed").await;
    assert_eq!(failed["reason"], "\"iam\" was ended by SIGKILL", "{failed}");
    let (_, notifications) = daemon.get("/api/notifications").await;
    let told = notifications.as_array().unwrap();
    let told = told.iter().find(|row| row["kind"] == "job_failed").unwrap();
    assert_eq!(told["reason"], failed["reason"], "{notifications}");
    daemon.shut_down().await;
}

#[tokio::test]
async fn a_support_repository_that_is_not_a_clean_uat_fails_the_job_before_anything_is_done() {
    let sandbox = Sandbox::new();
    let daemon = sandbox.start().await;
    let setup = Setup::new(&sandbox, &daemon, json!([{"name": "web", "run": SERVE}])).await;
    setup.approval(&daemon, false).await;
    let web = setup.services[0].clone();
    setup.run_shared(&daemon, &web).await;
    let iam = Support::new(
        &sandbox,
        &daemon,
        &setup.workspace,
        "iam",
        counted(&sandbox),
    )
    .await;
    let billing = json!({"name": "billing", "run": SERVE});
    let billing = Support::new(&sandbox, &daemon, &setup.workspace, "billing", billing).await;
    // `iam` could be pulled, which no refused job may do.
    push_to_uat(&sandbox);
    let before = head_of(&iam.main);

    let cases: [(&[&[&str]], &str); 5] = [
        (&[&["switch", "main"]], "billing: on main, not uat"),
        (
            &[&["switch", "--detach"]],
            "billing: HEAD is detached, not on uat",
        ),
        (
            &[&["branch", "--set-upstream-to", "origin/main"]],
            "billing: uat does not follow origin/uat",
        ),
        // Untracked only.
        (&[], "billing: it has changed or untracked files"),
        (
            &[&["commit", "--allow-empty", "-m", "mine"]],
            "billing: uat has commits that origin/uat has not",
        ),
    ];
    for (ticket, (commands, reason)) in (1..).zip(cases) {
        for command in commands {
            git(&billing.main, command);
        }
        if commands.is_empty() {
            write(&billing.main.join("untracked"), "new");
        }
        let request = with_support(setup.request(ticket, "run"), &[&iam, &billing]);
        let id = support_job(&daemon, request).await;
        let failed = wait_for_job(&daemon, &id, "failed").await;
        let why = text(&failed["reason"]);
        assert!(why.starts_with(reason), "{why}");
        assert_eq!(failed["support"][1]["refused"], why, "{failed}");
        assert_eq!(failed["support"][0]["refused"], Value::Null);
        assert_eq!(failed["stoppedShared"], json!([]), "{failed}");
        assert_eq!(failed["builds"], json!([]), "{failed}");
        let (_, notifications) = daemon.get("/api/notifications").await;
        assert_eq!(notifications[0]["kind"], "job_failed", "{notifications}");
        assert_eq!(notifications[0]["jobId"], id);
        assert_eq!(notifications[0]["ticket"], ticket);
        assert_eq!(notifications[0]["reason"], why);

        let _ = fs::remove_file(billing.main.join("untracked"));
        git(&billing.main, &["switch", "uat"]);
        git(&billing.main, &["reset", "--hard", "origin/uat"]);
        git(
            &billing.main,
            &["branch", "--set-upstream-to", "origin/uat"],
        );
    }
    assert!(!sandbox.home().join("_run").exists());
    assert_eq!(head_of(&iam.main), before);
    assert_eq!(builds(&sandbox), 0);
    assert_eq!(daemon.status_of(&iam.service).await, "stopped");
    assert_eq!(daemon.status_of(&web).await, "running");
    let lines = log_of(&daemon, &web).await;
    let shared = setup.shared_line();
    assert_eq!(lines.iter().filter(|line| **line == shared).count(), 1);
    daemon.shut_down().await;
}

#[tokio::test]
async fn a_job_with_support_is_not_made_for_a_bad_request() {
    let sandbox = Sandbox::new();
    let daemon = sandbox.start().await;
    let setup = Setup::new(&sandbox, &daemon, json!([{"name": "web", "run": SERVE}])).await;
    let iam = Support::new(
        &sandbox,
        &daemon,
        &setup.workspace,
        "iam",
        counted(&sandbox),
    )
    .await;
    let origin = sandbox.root().join("origin.git");
    // Known through its source, but with no service of the workspace.
    git(
        &sandbox.home(),
        &["clone", origin.to_str().unwrap(), "docs"],
    );
    let docs = sandbox.home().join("docs");
    daemon.source(&setup.workspace, &docs, json!([])).await;

    let support = |support: Value| {
        let mut body = setup.request(7, "run");
        body["support"] = support;
        body
    };
    let entry = json!({"repo": iam.main});
    let mut build = with_support(setup.request(7, "build"), &[&iam]);
    build["repos"] = json!([{"repo": setup.main, "worktree": setup.worktree}]);
    let cases = [
        support(json!([{"repo": setup.main}])),
        support(json!([entry, entry])),
        support(json!([{"repo": sandbox.home().join("nowhere")}])),
        support(json!([{"repo": "iam"}])),
        support(json!([{"repo": docs}])),
        support(json!([{"repo": iam.main, "services": []}])),
        support(json!([{"repo": iam.main, "services": setup.services}])),
        build,
    ];
    for body in cases {
        let (status, error) = daemon.post("/api/jobs", body.clone()).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}: {error}");
    }
    let (_, jobs) = daemon.get("/api/jobs").await;
    assert_eq!(jobs, json!([]));
    daemon.shut_down().await;
}

#[tokio::test]
async fn a_job_waits_while_another_uses_its_support_repository() {
    let sandbox = Sandbox::new();
    let daemon = sandbox.start().await;
    let setup = Setup::new(&sandbox, &daemon, json!([{"name": "web", "run": SERVE}])).await;
    setup.approval(&daemon, false).await;
    let service = json!({"name": "iam", "run": SERVE});
    let iam = Support::new(&sandbox, &daemon, &setup.workspace, "iam", service).await;

    // Another workspace with a repository of its own and the same support repository.
    let other = daemon.workspace().await;
    let approval = format!("/api/workspaces/{other}/approval");
    put(&daemon, &approval, json!({"needsApproval": false})).await;
    let origin = sandbox.root().join("origin.git");
    git(&sandbox.home(), &["clone", origin.to_str().unwrap(), "api"]);
    let api = sandbox.home().join("api");
    let services = json!([{"name": "api", "run": SERVE, "cwd": api}]);
    daemon.source(&other, &api, services).await;
    // A folder is a source once, so theirs is one inside; empty, it is no change to git.
    let tool = iam.main.join("tool");
    fs::create_dir(&tool).unwrap();
    let services = json!([{"name": "tool", "run": SERVE, "cwd": tool}]);
    daemon.source(&other, &tool, services).await;
    let mut worktrees = Vec::new();
    for repo in [&api, &iam.main] {
        let body = json!({"repo": repo, "ticket": "7", "base": "main"});
        let (status, created) = daemon.post(WORKTREES, body).await;
        assert_eq!(status, StatusCode::CREATED, "{created}");
        worktrees.push(created["path"].clone());
    }
    write(&Path::new(&text(&worktrees[1])).join("tool/page"), "ticket");
    let theirs = |repo: &Path, worktree: &Value| {
        let mut body = setup.request(2, "run");
        body["workspaceId"] = json!(other);
        body["repos"] = json!([{"repo": repo, "worktree": worktree}]);
        body
    };

    let first = support_job(&daemon, with_support(setup.request(1, "run"), &[&iam])).await;
    wait_for_job(&daemon, &first, "ready").await;
    let sharing = support_job(&daemon, with_support(theirs(&api, &worktrees[0]), &[&iam])).await;
    assert_eq!(job_of(&daemon, &sharing).await["state"], "queued");
    done(&daemon, &first).await;
    wait_for_job(&daemon, &sharing, "ready").await;

    // The same for a job with a change in that repository, whose copy it would replace.
    let changing = support_job(&daemon, theirs(&iam.main, &worktrees[1])).await;
    assert_eq!(job_of(&daemon, &changing).await["state"], "queued");
    done(&daemon, &sharing).await;
    wait_for_job(&daemon, &changing, "ready").await;
    daemon.shut_down().await;
}

#[tokio::test]
async fn cancelling_a_job_during_a_support_build_leaves_the_service_running_from_its_checkout() {
    let sandbox = Sandbox::new();
    let daemon = sandbox.start().await;
    let setup = Setup::new(&sandbox, &daemon, json!([{"name": "web", "run": SERVE}])).await;
    setup.approval(&daemon, false).await;
    let pid_file = sandbox.root().join("iam.pid");
    let take_down = sandbox.root().join("take-down");
    // Never ends. If told to, it ends the running service first, as a build that replaces
    // what that runs from may.
    let build = format!(
        "[ -f '{}' ] && kill \"$(cat '{}')\"; exec sleep 300",
        take_down.display(),
        pid_file.display()
    );
    let run = format!("echo $$ > '{}'; {SERVE}", pid_file.display());
    let service = json!({"name": "iam", "run": run, "build": build});
    let iam = Support::new(&sandbox, &daemon, &setup.workspace, "iam", service).await;
    let (status, body) = daemon.action(&iam.service, "run").await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    wait_for_lines(&daemon, &iam.service, &iam.line(), 1).await;
    let first_pid = read_pid(&pid_file).unwrap();

    for (ticket, starts) in [(1, 1), (2, 2)] {
        if ticket == 2 {
            write(&take_down, "");
        }
        let id = support_job(&daemon, with_support(setup.request(ticket, "run"), &[&iam])).await;
        daemon.wait_for_status(&iam.service, "building").await;
        if ticket == 2 {
            wait_until(|| !alive(first_pid)).await;
        }
        act(&daemon, &id, "cancel").await;
        let cancelled = wait_for_job(&daemon, &id, "cancelled").await;
        assert_eq!(cancelled["builds"][0]["interrupted"], true, "{cancelled}");
        assert_eq!(cancelled["support"][0]["results"], json!([]));
        assert_eq!(cancelled["restoreErrors"], json!([]));
        wait_for_lines(&daemon, &iam.service, &iam.line(), starts).await;
        daemon.wait_for_status(&iam.service, "running").await;
        let lines = log_of(&daemon, &iam.service).await;
        let started = lines.iter().filter(|line| **line == iam.line()).count();
        assert_eq!(started, starts, "{lines:?}");
    }
    assert!(!setup.run_folder.exists());
    daemon.shut_down().await;
}

async fn failed_support_job(daemon: &Daemon, setup: &Setup, support: &[&Support]) -> Value {
    let id = support_job(daemon, with_support(setup.request(7, "run"), support)).await;
    let failed = wait_for_job(daemon, &id, "failed").await;
    let (_, notifications) = daemon.get("/api/notifications").await;
    let told = notifications.as_array().unwrap();
    let told = told.iter().find(|row| row["jobId"] == id).unwrap();
    assert_eq!(told["kind"], "job_failed", "{notifications}");
    assert_eq!(told["reason"], failed["reason"], "{notifications}");
    failed
}

async fn starts_of(daemon: &Daemon, support: &Support) -> usize {
    let lines = log_of(daemon, &support.service).await;
    lines.iter().filter(|line| **line == support.line()).count()
}

async fn stop_service(daemon: &Daemon, service: &str) {
    let (status, body) = daemon.action(service, "stop").await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    daemon.wait_for_status(service, "stopped").await;
}

#[tokio::test]
async fn a_checkout_that_changes_during_a_support_build_is_neither_started_nor_recorded() {
    let sandbox = Sandbox::new();
    let daemon = sandbox.start().await;
    let setup = Setup::new(&sandbox, &daemon, json!([{"name": "web", "run": SERVE}])).await;
    setup.approval(&daemon, false).await;
    // What happens to the checkout while it builds.
    let meanwhile = sandbox.root().join("meanwhile");
    let build = format!("if [ -f '{0}' ]; then sh '{0}'; fi", meanwhile.display());
    let service = json!({"name": "iam", "run": SERVE, "build": build});
    let iam = Support::new(&sandbox, &daemon, &setup.workspace, "iam", service).await;
    let request = |ticket| with_support(setup.request(ticket, "run"), &[&iam]);

    let id = support_job(&daemon, request(1)).await;
    wait_for_job(&daemon, &id, "ready").await;
    done(&daemon, &id).await;
    wait_for_lines(&daemon, &iam.service, &iam.line(), 1).await;
    // For the next job to build it again.
    push_to_uat(&sandbox);

    let cases = [
        ("git switch -q -c feature-x", "now on feature-x"),
        ("git switch -q --detach", "HEAD is now detached"),
        (
            "git branch -q --set-upstream-to origin/main",
            "uat no longer follows origin/uat",
        ),
        ("touch left-over", "it now has changed or untracked files"),
        (
            "git -c user.name=test -c user.email=test@example.invalid -c commit.gpgsign=false \
             commit -q --allow-empty -m mine",
            "uat is now at another commit",
        ),
    ];
    let restore = || {
        let _ = fs::remove_file(iam.main.join("left-over"));
        git(&iam.main, &["switch", "uat"]);
        git(&iam.main, &["reset", "--hard", "origin/uat"]);
        git(&iam.main, &["branch", "--set-upstream-to", "origin/uat"]);
    };
    for (command, what) in cases {
        write(&meanwhile, command);
        let failed = failed_support_job(&daemon, &setup, &[&iam]).await;
        let why = format!("iam: changed during the build ({what}); run the job again");
        assert_eq!(failed["reason"], why, "{failed}");
        assert_eq!(failed["support"][0]["refused"], why, "{failed}");
        assert_eq!(failed["support"][0]["results"], json!([]), "{failed}");
        assert_eq!(recorded(&sandbox, &iam.service), Value::Null, "{command}");
        // What ran before runs on.
        assert_eq!(daemon.status_of(&iam.service).await, "running");
        assert_eq!(starts_of(&daemon, &iam).await, 1, "{command}");
        restore();
    }

    // One that was stopped stays stopped.
    stop_service(&daemon, &iam.service).await;
    write(&meanwhile, "git switch -q main");
    failed_support_job(&daemon, &setup, &[&iam]).await;
    assert_eq!(daemon.status_of(&iam.service).await, "stopped");
    assert_eq!(recorded(&sandbox, &iam.service), Value::Null);
    daemon.shut_down().await;
}

#[tokio::test]
async fn a_support_checkout_that_changes_after_its_check_is_refused_at_the_pull() {
    let sandbox = Sandbox::new();
    let daemon = sandbox.start().await;
    let setup = Setup::new(&sandbox, &daemon, json!([{"name": "web", "run": SERVE}])).await;
    setup.approval(&daemon, false).await;
    let iam = Support::new(
        &sandbox,
        &daemon,
        &setup.workspace,
        "iam",
        counted(&sandbox),
    )
    .await;
    let billing = json!({"name": "billing", "run": SERVE});
    let billing = Support::new(&sandbox, &daemon, &setup.workspace, "billing", billing).await;
    // Run by every fetch of the repository: a change of `iam` at a set moment.
    let on_fetch = |repo: &Path, command: String| {
        let upload = format!("{command} >&2; git-upload-pack");
        git(repo, &["config", "remote.origin.uploadpack", &upload]);
    };

    // Switched while the next repository is checked, so before its own pull.
    on_fetch(
        &billing.main,
        format!("git -C '{}' switch -q main", iam.main.display()),
    );
    let failed = failed_support_job(&daemon, &setup, &[&iam, &billing]).await;
    let why = text(&failed["reason"]);
    assert!(why.starts_with("iam: on main, not uat"), "{why}");
    assert_eq!(failed["support"][0]["refused"], why, "{failed}");
    git(
        &billing.main,
        &["config", "--unset", "remote.origin.uploadpack"],
    );
    git(&iam.main, &["switch", "uat"]);

    // Changed during the pull: the first fetch is the check's, the second the pull's.
    let checked = sandbox.root().join("checked");
    on_fetch(
        &iam.main,
        format!(
            "if [ -f '{0}' ]; then touch '{1}'; fi; touch '{0}'",
            checked.display(),
            iam.main.join("left-over").display()
        ),
    );
    let failed = failed_support_job(&daemon, &setup, &[&iam]).await;
    let why = text(&failed["reason"]);
    assert!(
        why.starts_with("iam: it has changed or untracked files"),
        "{why}"
    );

    assert_eq!(builds(&sandbox), 0);
    assert_eq!(daemon.status_of(&iam.service).await, "stopped");
    daemon.shut_down().await;
}

#[tokio::test]
async fn what_support_services_were_built_from_is_kept_over_a_restart_of_the_daemon() {
    let sandbox = Sandbox::new();
    let daemon = sandbox.start().await;
    let setup = Setup::new(&sandbox, &daemon, json!([{"name": "web", "run": SERVE}])).await;
    setup.approval(&daemon, false).await;
    let iam = Support::new(
        &sandbox,
        &daemon,
        &setup.workspace,
        "iam",
        counted(&sandbox),
    )
    .await;
    let request = |ticket| with_support(setup.request(ticket, "run"), &[&iam]);
    let id = support_job(&daemon, request(1)).await;
    wait_for_job(&daemon, &id, "ready").await;
    done(&daemon, &id).await;
    daemon.shut_down().await;

    // The new daemon has the service running again, so only the record decides.
    let daemon = sandbox.start().await;
    daemon.wait_for_status(&iam.service, "running").await;
    let id = support_job(&daemon, request(2)).await;
    let ready = wait_for_job(&daemon, &id, "ready").await;
    assert_eq!(
        ready["support"][0]["results"][0]["outcome"], "reused",
        "{ready}"
    );
    assert_eq!(builds(&sandbox), 1);
    daemon.shut_down().await;
}

#[tokio::test]
async fn a_failed_support_build_is_skipped_with_a_warning_and_the_job_goes_on() {
    let sandbox = Sandbox::new();
    let daemon = sandbox.start().await;
    let web = json!([{"name": "web", "run": SERVE, "build": "test -f marker"}]);
    let setup = Setup::new(&sandbox, &daemon, web).await;
    setup.approval(&daemon, false).await;
    let broken = sandbox.root().join("broken");
    let build = format!("test ! -f '{}'", broken.display());
    let service = json!({"name": "iam", "run": SERVE, "build": build});
    let iam = Support::new(&sandbox, &daemon, &setup.workspace, "iam", service).await;
    let id = support_job(&daemon, with_support(setup.request(1, "run"), &[&iam])).await;
    wait_for_job(&daemon, &id, "ready").await;
    done(&daemon, &id).await;
    wait_for_lines(&daemon, &iam.service, &iam.line(), 1).await;
    assert_eq!(recorded(&sandbox, &iam.service), head_of(&iam.main));
    push_to_uat(&sandbox);
    write(&broken, "");

    // The only support build fails: the job's own service is still built and served.
    let cases = [
        (
            2,
            "running",
            "iam: build failed, running the previous build",
        ),
        (3, "stopped", "iam: build failed, not running"),
    ];
    for (ticket, expected, warning) in cases {
        if expected == "stopped" {
            stop_service(&daemon, &iam.service).await;
        }
        let id = support_job(&daemon, with_support(setup.request(ticket, "run"), &[&iam])).await;
        let (status, ready) = daemon.get(&format!("/api/jobs/{id}/wait")).await;
        assert_eq!(status, StatusCode::OK, "{ready}");
        assert_eq!(ready["state"], "ready", "{ready}");
        assert_eq!(ready["warnings"], json!([warning]), "{ready}");
        assert_eq!(
            ready["support"][0]["results"],
            json!([{"serviceId": iam.service, "outcome": "build_failed"}])
        );
        assert_eq!(ready["support"][0]["refused"], Value::Null);
        assert_eq!(ready["builds"][0]["ok"], false, "{ready}");
        assert_eq!(ready["builds"][1]["ok"], true, "{ready}");
        assert_eq!(daemon.status_of(&setup.services[0]).await, "running");
        assert_eq!(held_by(&daemon, &iam.service).await, Value::Null);
        assert_eq!(daemon.status_of(&iam.service).await, expected);
        assert_eq!(recorded(&sandbox, &iam.service), Value::Null);

        // Not the job's: a Stop of the user, or its exit, leaves the job ready.
        if expected == "running" {
            stop_service(&daemon, &iam.service).await;
            assert_eq!(job_of(&daemon, &id).await["state"], "ready");
            let (status, body) = daemon.action(&iam.service, "run").await;
            assert_eq!(status, StatusCode::ACCEPTED, "{body}");
            daemon.wait_for_status(&iam.service, "running").await;
        }
        let over = done(&daemon, &id).await;
        assert_eq!(over["warnings"], json!([warning]), "{over}");
        assert_eq!(over["restoreErrors"], json!([]), "{over}");
        assert_eq!(daemon.status_of(&iam.service).await, expected);
    }
    daemon.shut_down().await;
}

#[tokio::test]
async fn the_support_services_after_a_failed_build_are_started_or_reused_as_usual() {
    let sandbox = Sandbox::new();
    let daemon = sandbox.start().await;
    let setup = Setup::new(&sandbox, &daemon, json!([{"name": "web", "run": SERVE}])).await;
    setup.approval(&daemon, false).await;
    let broken = json!({"name": "iam", "run": SERVE, "build": "false"});
    let iam = Support::new(&sandbox, &daemon, &setup.workspace, "iam", broken).await;
    let billing = json!({"name": "billing", "run": SERVE});
    let billing = Support::new(&sandbox, &daemon, &setup.workspace, "billing", billing).await;

    for (ticket, outcome) in [(1, "started"), (2, "reused")] {
        let request = with_support(setup.request(ticket, "run"), &[&iam, &billing]);
        let id = support_job(&daemon, request).await;
        let ready = wait_for_job(&daemon, &id, "ready").await;
        assert_eq!(ready["support"][0]["results"][0]["outcome"], "build_failed");
        assert_eq!(ready["support"][1]["results"][0]["outcome"], outcome);
        assert_eq!(held_by(&daemon, &iam.service).await, Value::Null);
        assert_eq!(
            held_by(&daemon, &billing.service).await,
            json!({"jobId": id, "ticket": ticket})
        );
        if ticket == 1 {
            done(&daemon, &id).await;
        } else {
            act(&daemon, &id, "cancel").await;
            wait_for_job(&daemon, &id, "cancelled").await;
        }
        assert_eq!(daemon.status_of(&iam.service).await, "stopped");
        assert_eq!(daemon.status_of(&billing.service).await, "running");
    }
    assert_eq!(starts_of(&daemon, &iam).await, 0);
    daemon.shut_down().await;
}

#[tokio::test]
async fn a_support_build_that_takes_too_long_is_skipped() {
    let mut sandbox = Sandbox::new();
    sandbox.build_timeout = Duration::from_secs(1);
    let daemon = sandbox.start().await;
    let setup = Setup::new(&sandbox, &daemon, json!([{"name": "web", "run": SERVE}])).await;
    setup.approval(&daemon, false).await;
    let slow = json!({"name": "iam", "run": SERVE, "build": "exec sleep 300"});
    let iam = Support::new(&sandbox, &daemon, &setup.workspace, "iam", slow).await;

    // Stopped before the job, then running.
    let cases = [
        (1, "stopped", "iam: build took longer than 1 s, not running"),
        (
            2,
            "running",
            "iam: build took longer than 1 s, running the previous build",
        ),
    ];
    for (ticket, expected, warning) in cases {
        if expected == "running" {
            let (status, body) = daemon.action(&iam.service, "run").await;
            assert_eq!(status, StatusCode::ACCEPTED, "{body}");
            wait_for_lines(&daemon, &iam.service, &iam.line(), 1).await;
        }
        let id = support_job(&daemon, with_support(setup.request(ticket, "run"), &[&iam])).await;
        let ready = wait_for_job(&daemon, &id, "ready").await;
        assert_eq!(ready["support"][0]["results"][0]["outcome"], "build_failed");
        assert_eq!(ready["warnings"], json!([warning]), "{ready}");
        assert_eq!(ready["builds"][0]["interrupted"], true, "{ready}");
        assert_eq!(daemon.status_of(&iam.service).await, expected);

        // One row in the bell for each of these builds, and no failed job.
        let (_, notifications) = daemon.get("/api/notifications").await;
        let rows = notifications.as_array().unwrap();
        assert_eq!(rows.len(), ticket as usize, "{notifications}");
        assert_eq!(rows[0]["kind"], "build_failed", "{notifications}");
        assert_eq!(rows[0]["serviceId"], iam.service);
        assert_eq!(rows[0]["serviceName"], "iam");
        done(&daemon, &id).await;
    }
    assert_eq!(starts_of(&daemon, &iam).await, 1);
    daemon.shut_down().await;
}

#[tokio::test]
async fn a_support_service_that_exits_during_its_failed_build_is_started_again() {
    let sandbox = Sandbox::new();
    let daemon = sandbox.start().await;
    let setup = Setup::new(&sandbox, &daemon, json!([{"name": "web", "run": SERVE}])).await;
    setup.approval(&daemon, false).await;
    let pid_file = sandbox.root().join("iam.pid");
    let then = sandbox.root().join("then");
    // Ends the running service, with time for that to be seen, and fails.
    let build = format!(
        "kill \"$(cat '{}')\"; sleep 0.5; [ -f '{1}' ] && sh '{1}'; exit 1",
        pid_file.display(),
        then.display()
    );
    let run = format!("echo $$ > '{}'; {SERVE}", pid_file.display());
    let service = json!({"name": "iam", "run": run, "build": build});
    let iam = Support::new(&sandbox, &daemon, &setup.workspace, "iam", service).await;
    let (status, body) = daemon.action(&iam.service, "run").await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    wait_for_lines(&daemon, &iam.service, &iam.line(), 1).await;

    let id = support_job(&daemon, with_support(setup.request(1, "run"), &[&iam])).await;
    let ready = wait_for_job(&daemon, &id, "ready").await;
    assert_eq!(
        ready["warnings"],
        json!(["iam: build failed, started again with the previous build"]),
        "{ready}"
    );
    assert_eq!(ready["support"][0]["results"][0]["outcome"], "build_failed");
    assert_eq!(held_by(&daemon, &iam.service).await, Value::Null);
    wait_for_lines(&daemon, &iam.service, &iam.line(), 2).await;
    daemon.wait_for_status(&iam.service, "running").await;
    // A later Stop of the user is not undone by the end of the job.
    stop_service(&daemon, &iam.service).await;
    let over = done(&daemon, &id).await;
    assert_eq!(over["restoreErrors"], json!([]), "{over}");
    assert_eq!(daemon.status_of(&iam.service).await, "stopped");

    // It cannot be started again once its folder is gone: the job goes on all the same.
    let (status, body) = daemon.action(&iam.service, "run").await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    wait_for_lines(&daemon, &iam.service, &iam.line(), 3).await;
    write(&then, "mv \"$PWD\" \"$PWD.gone\"");
    let id = support_job(&daemon, with_support(setup.request(2, "run"), &[&iam])).await;
    let ready = wait_for_job(&daemon, &id, "ready").await;
    let warning = text(&ready["warnings"][0]);
    assert!(
        warning.starts_with("iam: build failed, not running (cannot start it again: "),
        "{warning}"
    );
    done(&daemon, &id).await;
    daemon.shut_down().await;
}

#[tokio::test]
async fn the_stream_tells_that_the_hold_of_a_skipped_support_service_has_ended() {
    let sandbox = Sandbox::new();
    let daemon = sandbox.start().await;
    let setup = Setup::new(&sandbox, &daemon, json!([{"name": "web", "run": SERVE}])).await;
    setup.approval(&daemon, false).await;
    let broken = json!({"name": "iam", "run": SERVE, "build": "false"});
    let iam = Support::new(&sandbox, &daemon, &setup.workspace, "iam", broken).await;
    let mut events = daemon.events("").await;

    support_job(&daemon, with_support(setup.request(1, "run"), &[&iam])).await;
    events
        .until("status", |data| {
            data["serviceId"] == iam.service && data["runtime"]["heldBy"]["ticket"] == 1
        })
        .await;
    events
        .until("job", |job| job["warnings"][0].is_string())
        .await;
    events
        .until("status", |data| {
            data["serviceId"] == iam.service && data["runtime"]["heldBy"].is_null()
        })
        .await;
    daemon.shut_down().await;
}

#[tokio::test]
async fn jobs_saved_without_warnings_still_load() {
    let sandbox = Sandbox::new();
    let daemon = sandbox.start().await;
    let setup = Setup::new(&sandbox, &daemon, json!([{"name": "web", "run": SERVE}])).await;
    let id = setup.job(&daemon, 7, "run").await;
    let (status, cancelled) = act(&daemon, &id, "cancel").await;
    assert_eq!(status, StatusCode::OK, "{cancelled}");
    daemon.shut_down().await;

    let path = sandbox.root().join("data/jobs.json");
    let mut saved: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let job = saved[0].as_object_mut().unwrap();
    assert!(job.remove("warnings").is_some());
    fs::write(&path, saved.to_string()).unwrap();

    let daemon = sandbox.start().await;
    assert_eq!(job_of(&daemon, &id).await["warnings"], json!([]));
    daemon.shut_down().await;
}

#[tokio::test]
async fn a_failed_build_of_the_jobs_own_service_still_fails_it_after_a_skipped_support() {
    let sandbox = Sandbox::new();
    let daemon = sandbox.start().await;
    let web = json!([{"name": "web", "run": SERVE, "build": "false"}]);
    let setup = Setup::new(&sandbox, &daemon, web).await;
    setup.approval(&daemon, false).await;
    let broken = json!({"name": "iam", "run": SERVE, "build": "false"});
    let iam = Support::new(&sandbox, &daemon, &setup.workspace, "iam", broken).await;

    let failed = failed_support_job(&daemon, &setup, &[&iam]).await;
    assert_eq!(failed["reason"], "build failed: \"web\"", "{failed}");
    assert_eq!(
        failed["warnings"],
        json!(["iam: build failed, not running"])
    );
    daemon.shut_down().await;
}

#[tokio::test]
async fn a_support_service_the_user_stops_during_its_job_stays_stopped() {
    let sandbox = Sandbox::new();
    let daemon = sandbox.start().await;
    let setup = Setup::new(&sandbox, &daemon, json!([{"name": "web", "run": SERVE}])).await;
    setup.approval(&daemon, false).await;
    let gate = sandbox.root().join("gate");
    let build = format!("while [ ! -f '{}' ]; do sleep 0.05; done", gate.display());
    let service = json!({"name": "iam", "run": SERVE, "build": build});
    let iam = Support::new(&sandbox, &daemon, &setup.workspace, "iam", service).await;

    // During its build, running or not before the job; then while the job is ready.
    for (ticket, runs_before, ready) in [(1, true, false), (2, false, false), (3, false, true)] {
        if runs_before {
            let (status, body) = daemon.action(&iam.service, "run").await;
            assert_eq!(status, StatusCode::ACCEPTED, "{body}");
            wait_for_lines(&daemon, &iam.service, &iam.line(), 1).await;
        }
        if ready {
            write(&gate, "");
        }
        let id = support_job(&daemon, with_support(setup.request(ticket, "run"), &[&iam])).await;
        if ready {
            wait_for_job(&daemon, &id, "ready").await;
        } else {
            daemon.wait_for_status(&iam.service, "building").await;
        }
        let (status, body) = daemon.action(&iam.service, "stop").await;
        assert_eq!(status, StatusCode::ACCEPTED, "{ticket}: {body}");
        let failed = wait_for_job(&daemon, &id, "failed").await;
        assert_eq!(failed["reason"], "\"iam\" was stopped by the user");
        assert_eq!(failed["restoreErrors"], json!([]), "{failed}");
        assert_eq!(daemon.status_of(&iam.service).await, "stopped", "{ticket}");
    }
    daemon.shut_down().await;
}

#[tokio::test]
async fn cancelling_a_support_build_of_a_stopped_service_leaves_it_stopped() {
    let sandbox = Sandbox::new();
    let daemon = sandbox.start().await;
    let setup = Setup::new(&sandbox, &daemon, json!([{"name": "web", "run": SERVE}])).await;
    setup.approval(&daemon, false).await;
    let service = json!({"name": "iam", "run": SERVE, "build": "exec sleep 300"});
    let iam = Support::new(&sandbox, &daemon, &setup.workspace, "iam", service).await;

    let id = support_job(&daemon, with_support(setup.request(1, "run"), &[&iam])).await;
    daemon.wait_for_status(&iam.service, "building").await;
    act(&daemon, &id, "cancel").await;
    let cancelled = wait_for_job(&daemon, &id, "cancelled").await;
    assert_eq!(cancelled["builds"][0]["interrupted"], true, "{cancelled}");
    assert_eq!(cancelled["restoreErrors"], json!([]), "{cancelled}");
    assert_eq!(daemon.status_of(&iam.service).await, "stopped");
    assert_eq!(starts_of(&daemon, &iam).await, 0);
    daemon.shut_down().await;
}

#[tokio::test]
async fn a_support_repository_that_git_cannot_fetch_fails_the_job() {
    let sandbox = Sandbox::new();
    let daemon = sandbox.start().await;
    let setup = Setup::new(&sandbox, &daemon, json!([{"name": "web", "run": SERVE}])).await;
    setup.approval(&daemon, false).await;
    let iam = Support::new(
        &sandbox,
        &daemon,
        &setup.workspace,
        "iam",
        counted(&sandbox),
    )
    .await;

    // Another Git action of the hub is under way: a fetch that waits for the gate.
    let (fetching, gate) = (sandbox.root().join("fetching"), sandbox.root().join("gate"));
    let upload = format!(
        "touch '{}'; while [ ! -f '{}' ]; do sleep 0.05; done; git-upload-pack",
        fetching.display(),
        gate.display()
    );
    git(&iam.main, &["config", "remote.origin.uploadpack", &upload]);
    let fetch = format!(
        "/api/workspaces/{}/sources/{}/git/fetch",
        setup.workspace, iam.source
    );
    let (fetched, failed) = tokio::join!(daemon.post(&fetch, json!(null)), async {
        wait_until(|| fetching.exists()).await;
        let failed = failed_support_job(&daemon, &setup, &[&iam]).await;
        write(&gate, "");
        failed
    });
    assert_eq!(fetched.0, StatusCode::OK, "{fetched:?}");
    let why = text(&failed["reason"]);
    assert!(
        why.starts_with("iam: git fetch failed: Another Git action"),
        "{why}"
    );

    git(
        &iam.main,
        &["config", "--unset", "remote.origin.uploadpack"],
    );
    let gone = sandbox.root().join("gone.git");
    git(
        &iam.main,
        &["remote", "set-url", "origin", gone.to_str().unwrap()],
    );
    let failed = failed_support_job(&daemon, &setup, &[&iam]).await;
    let why = text(&failed["reason"]);
    assert!(why.starts_with("iam: git fetch failed: "), "{why}");
    assert_eq!(failed["support"][0]["refused"], why, "{failed}");
    assert!(!setup.run_folder.exists());
    assert_eq!(builds(&sandbox), 0);
    daemon.shut_down().await;
}

#[tokio::test]
async fn a_restart_of_the_daemon_fails_the_job_under_way_and_keeps_the_waiting_ones() {
    let sandbox = Sandbox::new();
    let daemon = sandbox.start().await;
    let setup = Setup::new(&sandbox, &daemon, json!([{"name": "web", "run": SERVE}])).await;
    let service = setup.services[0].clone();
    setup.run_shared(&daemon, &service).await;
    setup.approval(&daemon, false).await;
    let under_way = setup.job(&daemon, 1, "run").await;
    let queued = setup.job(&daemon, 2, "run").await;
    setup.approval(&daemon, true).await;
    let awaiting = setup.job(&daemon, 3, "run").await;
    wait_for_job(&daemon, &under_way, "ready").await;
    wait_for_lines(&daemon, &service, &setup.run_line(), 1).await;
    daemon.shut_down().await;

    let daemon = sandbox.start().await;
    let failed = job_of(&daemon, &under_way).await;
    assert_eq!(failed["state"], "failed", "{failed}");
    assert_eq!(failed["reason"], "daemon restarted");
    let (_, notifications) = daemon.get("/api/notifications").await;
    assert_eq!(notifications[0]["kind"], "job_failed", "{notifications}");
    assert_eq!(notifications[0]["jobId"], under_way);
    assert_eq!(notifications[0]["reason"], "daemon restarted");
    assert_eq!(
        job_of(&daemon, &awaiting).await["state"],
        "awaiting_approval"
    );
    // What the failed job left running is stopped before the next one starts it anew.
    let next = wait_for_job(&daemon, &queued, "ready").await;
    assert_eq!(next["stoppedShared"], json!([]), "{next}");
    wait_for_lines(&daemon, &service, &setup.run_line(), 2).await;
    act(&daemon, &queued, "done").await;
    wait_for_job(&daemon, &queued, "done").await;
    assert_eq!(daemon.status_of(&service).await, "stopped");
    let shared = setup.shared_line();
    let lines = log_of(&daemon, &service).await;
    assert_eq!(lines.iter().filter(|line| **line == shared).count(), 1);
    daemon.shut_down().await;
}
