//! Tests with real processes from `backend/tests/fixtures`. Every process they start is
//! killed again, also when a test fails.

use std::cell::RefCell;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use hub_core::{ExitReason, Service, ServiceStatus, Source, Workspace};
use hub_supervisor::{Action, Config, Error, Event, Refusal, STATE_FILE, Supervisor};
use nix::sys::signal::{Signal, kill, killpg};
use nix::unistd::{Pid, getpgid};
use tempfile::TempDir;
use tokio::time::{sleep, timeout};

const PATIENCE: Duration = Duration::from_secs(15);
const SLEEP: &str = "sleep 60.7771";

/// A temporary data and service folder that kills what was started in it.
struct Sandbox {
    dir: TempDir,
    started: RefCell<Vec<u32>>,
}

impl Sandbox {
    fn new() -> Self {
        Self {
            dir: tempfile::tempdir().unwrap(),
            started: RefCell::default(),
        }
    }

    fn path(&self) -> &Path {
        self.dir.path()
    }

    fn data(&self) -> PathBuf {
        self.path().join("data")
    }

    fn open(&self) -> Supervisor {
        self.open_with(config())
    }

    fn open_with(&self, config: Config) -> Supervisor {
        Supervisor::open(self.data(), config).unwrap()
    }

    fn service(&self, id: &str, run: impl Into<String>) -> Service {
        Service {
            id: id.into(),
            name: id.into(),
            cwd: self.path().to_owned(),
            run: run.into(),
            ..Service::default()
        }
    }

    /// A service running a fixture script, which writes its pid files into a folder of
    /// its own.
    fn fixture(&self, id: &str, script: &str) -> Service {
        let script = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures")
            .join(script)
            .canonicalize()
            .unwrap();
        let pids = self.path().join(id);
        fs::create_dir_all(&pids).unwrap();
        self.service(
            id,
            format!("zsh '{}' '{}'", script.display(), pids.display()),
        )
    }

    /// Waits for a pid file of a fixture.
    async fn pid(&self, service: &Service, name: &str) -> u32 {
        let path = self.path().join(&service.id).join(format!("{name}.pid"));
        let read = || {
            let text = fs::read_to_string(&path).ok()?;
            text.strip_suffix('\n')?.parse().ok()
        };
        wait_until(|| read().is_some()).await;
        let pid = read().unwrap();
        self.started.borrow_mut().push(pid);
        pid
    }

    /// The pid of a running service.
    fn running(&self, supervisor: &Supervisor, id: &str) -> u32 {
        let pid = supervisor.runtime(id).pid.expect("service has a process");
        self.started.borrow_mut().push(pid);
        pid
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        for pid in self.started.borrow().iter() {
            let pid = Pid::from_raw(*pid as i32);
            // Both fail harmlessly for what is already gone.
            let _ = killpg(pid, Signal::SIGKILL);
            let _ = kill(pid, Signal::SIGKILL);
        }
    }
}

fn config() -> Config {
    Config {
        stop_timeout: Duration::from_secs(5),
        watch_interval: Duration::from_millis(50),
        metrics_interval: Duration::from_millis(100),
        log_poll_interval: Duration::from_millis(20),
        ..Config::default()
    }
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

async fn wait_gone(pids: &[u32]) {
    wait_until(|| pids.iter().all(|pid| !alive(*pid))).await;
}

fn refusal<T: std::fmt::Debug>(result: Result<T, Error>) -> (Action, Refusal) {
    match result {
        Err(Error::Refused { action, reason, .. }) => (action, reason),
        other => panic!("expected a refusal, got {other:?}"),
    }
}

fn exited(reason: ExitReason) -> ServiceStatus {
    ServiceStatus::Exited { reason }
}

#[tokio::test]
async fn run_starts_the_command_with_env_cwd_and_log() {
    let sandbox = Sandbox::new();
    let supervisor = sandbox.open();
    let mut events = supervisor.subscribe();
    let mut service = sandbox.fixture("web", "hubfx-plain.sh");
    service.env.insert("GREETING".into(), "hello".into());
    let (_, mut new_lines) = supervisor.follow_log("web", 10).unwrap();

    supervisor.run(&service).await.unwrap();

    let pid = sandbox.running(&supervisor, "web");
    assert_eq!(sandbox.pid(&service, "main").await, pid);
    assert!(alive(pid));
    // The service leads its own process group.
    assert_eq!(
        getpgid(Some(Pid::from_raw(pid as i32))).unwrap().as_raw(),
        pid as i32
    );
    assert_eq!(supervisor.runtime("web").status, ServiceStatus::Running);
    assert!(
        fs::read_to_string(sandbox.data().join(STATE_FILE))
            .unwrap()
            .contains(&pid.to_string())
    );

    let cwd = format!("cwd={}", sandbox.path().canonicalize().unwrap().display());
    let mut followed = Vec::new();
    while !followed.iter().any(|line| line == "oops") {
        followed.push(timeout(PATIENCE, new_lines.recv()).await.unwrap().unwrap());
    }
    let tail = supervisor.log_tail("web", 1000).unwrap();
    for expected in ["greeting=hello", "oops"] {
        assert!(tail.iter().any(|line| line == expected), "{tail:?}");
        assert!(followed.iter().any(|line| line == expected), "{followed:?}");
    }
    assert!(
        tail.iter()
            .any(|line| line == &cwd || line == &format!("cwd={}", sandbox.path().display())),
        "{tail:?}"
    );

    let mut statuses = Vec::new();
    loop {
        match timeout(PATIENCE, events.recv()).await.unwrap().unwrap() {
            Event::Status { runtime, .. } => statuses.push(runtime.status),
            Event::Metrics {
                service_id,
                runtime,
            } => {
                assert_eq!(service_id, "web");
                if runtime.ram_mb > 0 {
                    assert!(runtime.ports.is_empty());
                    break;
                }
            }
        }
    }
    assert_eq!(statuses, [ServiceStatus::Starting, ServiceStatus::Running]);

    assert_eq!(
        refusal(supervisor.run(&service).await),
        (Action::Run, Refusal::AlreadyRunning)
    );
    supervisor.stop("web").await.unwrap();
    assert!(!alive(pid));
}

#[tokio::test]
async fn stop_ends_the_child_the_grandchild_and_one_that_left_the_group() {
    let sandbox = Sandbox::new();
    let supervisor = sandbox.open();
    let service = sandbox.fixture("tree", "hubfx-tree.sh");
    supervisor.run(&service).await.unwrap();
    let main = sandbox.running(&supervisor, "tree");
    let child = sandbox.pid(&service, "child").await;
    let grandchild = sandbox.pid(&service, "grandchild").await;
    let escaped = sandbox.pid(&service, "escaped").await;
    sandbox.pid(&service, "main").await;
    let group = |pid: u32| getpgid(Some(Pid::from_raw(pid as i32))).unwrap().as_raw();
    wait_until(|| group(escaped) == escaped as i32).await;
    assert_eq!(group(grandchild), main as i32);

    supervisor.stop("tree").await.unwrap();

    wait_gone(&[main, child, grandchild, escaped]).await;
    let runtime = supervisor.runtime("tree");
    assert_eq!(runtime.status, ServiceStatus::Stopped);
    assert_eq!(runtime.pid, None);
    assert_eq!(
        refusal(supervisor.stop("tree").await),
        (Action::Stop, Refusal::NotRunning)
    );
}

#[tokio::test]
async fn a_process_that_ignores_sigterm_is_killed_after_the_timeout() {
    let sandbox = Sandbox::new();
    let stop_timeout = Duration::from_millis(600);
    let supervisor = sandbox.open_with(Config {
        stop_timeout,
        ..config()
    });
    let service = sandbox.fixture("stubborn", "hubfx-stubborn.sh");
    supervisor.run(&service).await.unwrap();
    let pid = sandbox.running(&supervisor, "stubborn");
    sandbox.pid(&service, "main").await;

    let start = Instant::now();
    supervisor.stop("stubborn").await.unwrap();

    assert!(start.elapsed() >= stop_timeout);
    wait_gone(&[pid]).await;
    assert_eq!(
        supervisor.runtime("stubborn").status,
        ServiceStatus::Stopped
    );
}

#[tokio::test]
async fn a_stop_finishes_even_if_the_caller_gives_up() {
    let sandbox = Sandbox::new();
    let supervisor = sandbox.open_with(Config {
        stop_timeout: Duration::from_millis(400),
        ..config()
    });
    let service = sandbox.fixture("stubborn", "hubfx-stubborn.sh");
    supervisor.run(&service).await.unwrap();
    let pid = sandbox.running(&supervisor, "stubborn");
    sandbox.pid(&service, "main").await;

    let gave_up = timeout(Duration::from_millis(100), supervisor.stop("stubborn")).await;
    assert!(gave_up.is_err());
    assert_eq!(
        supervisor.runtime("stubborn").status,
        ServiceStatus::Stopping
    );
    assert_eq!(
        refusal(supervisor.restart(&service).await),
        (Action::Restart, Refusal::Stopping)
    );

    wait_until(|| supervisor.runtime("stubborn").status == ServiceStatus::Stopped).await;
    wait_gone(&[pid]).await;
}

#[tokio::test]
async fn restart_replaces_the_process() {
    let sandbox = Sandbox::new();
    let supervisor = sandbox.open();
    let service = sandbox.service("web", SLEEP);
    supervisor.run(&service).await.unwrap();
    let first = sandbox.running(&supervisor, "web");

    supervisor.restart(&service).await.unwrap();

    let second = sandbox.running(&supervisor, "web");
    assert_ne!(first, second);
    wait_gone(&[first]).await;
    assert!(alive(second));
    supervisor.stop("web").await.unwrap();
    wait_gone(&[second]).await;
}

#[tokio::test]
async fn a_crash_also_stops_the_child_left_behind() {
    let sandbox = Sandbox::new();
    let supervisor = sandbox.open();
    let mut service = sandbox.fixture("web", "hubfx-orphan.sh");
    supervisor.run(&service).await.unwrap();
    sandbox.running(&supervisor, "web");
    let child = sandbox.pid(&service, "child").await;
    let main = sandbox.pid(&service, "main").await;

    wait_until(|| supervisor.runtime("web").status == exited(ExitReason::Code(3))).await;

    wait_gone(&[main, child]).await;
    assert_eq!(supervisor.runtime("web").pid, None);
    let tail = supervisor.log_tail("web", 10).unwrap();
    assert_eq!(tail, ["stopped 1 leftover process"]);
    service.run = SLEEP.into();
    supervisor.run(&service).await.unwrap();
    sandbox.running(&supervisor, "web");
    supervisor.stop("web").await.unwrap();
}

#[tokio::test]
async fn nothing_can_be_started_while_stubborn_leftovers_are_being_stopped() {
    let sandbox = Sandbox::new();
    let supervisor = sandbox.open_with(Config {
        stop_timeout: Duration::from_millis(600),
        ..config()
    });
    // The child inherits the ignored SIGTERM, so only SIGKILL ends it.
    let service = sandbox.service("web", format!("trap '' TERM; {SLEEP} & exit 3"));
    supervisor.run(&service).await.unwrap();
    let group = Pid::from_raw(sandbox.running(&supervisor, "web") as i32);

    wait_until(|| supervisor.runtime("web").status == ServiceStatus::Stopping).await;
    assert_eq!(
        refusal(supervisor.run(&service).await),
        (Action::Run, Refusal::Stopping)
    );

    wait_until(|| supervisor.runtime("web").status == exited(ExitReason::Code(3))).await;
    wait_until(|| killpg(group, None).is_err()).await;
}

// Not a Tokio test: shutting down the first runtime is how the first supervisor "stops"
// in the middle of a build.
#[test]
fn a_build_left_over_from_an_earlier_supervisor_is_stopped_as_interrupted() {
    let sandbox = Sandbox::new();
    let fixture = sandbox.fixture("web", "hubfx-child.sh");
    let mut service = sandbox.service("web", SLEEP);
    service.build = Some(fixture.run);
    let runtime = || {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
    };
    let state = || fs::read_to_string(sandbox.data().join(STATE_FILE)).unwrap();

    let first = runtime();
    let pids = first.block_on(async {
        let supervisor = sandbox.open();
        let (builder, built) = (supervisor.clone(), service.clone());
        tokio::spawn(async move { builder.build(&built).await });
        let main = sandbox.pid(&service, "child").await;
        let child = sandbox.pid(&service, "grandchild").await;
        [main, child]
    });
    drop(first);
    assert!(pids.iter().all(|pid| alive(*pid)));
    assert!(state().contains("builds"));

    runtime().block_on(async {
        let supervisor = sandbox.open();
        assert_eq!(supervisor.runtime("web").status, ServiceStatus::Building);
        assert_eq!(
            refusal(supervisor.build(&service).await),
            (Action::Build, Refusal::Building)
        );

        wait_until(|| supervisor.runtime("web").last_build.is_some()).await;

        let result = supervisor.runtime("web").last_build.unwrap();
        assert!(!result.ok && result.interrupted);
        assert_eq!(result.reason, None);
        assert_eq!(supervisor.runtime("web").status, ServiceStatus::Stopped);
        wait_gone(&pids).await;
        assert!(!state().contains("builds"));
    });
}

#[tokio::test]
async fn a_recorded_build_that_is_already_gone_counts_as_interrupted() {
    let sandbox = Sandbox::new();
    fs::create_dir_all(sandbox.data()).unwrap();
    fs::write(
        sandbox.data().join(STATE_FILE),
        r#"{"version":1,"services":{},"builds":{"web":{"pid":99999999,"startTime":1}}}"#,
    )
    .unwrap();

    let supervisor = sandbox.open();

    let runtime = supervisor.runtime("web");
    assert_eq!(runtime.status, ServiceStatus::Stopped);
    assert!(runtime.last_build.unwrap().interrupted);
}

#[tokio::test]
async fn a_process_that_ends_on_its_own_reports_its_code_or_signal() {
    let sandbox = Sandbox::new();
    let supervisor = sandbox.open();

    supervisor
        .run(&sandbox.service("code", "exit 3"))
        .await
        .unwrap();
    supervisor
        .run(&sandbox.service("signal", "kill -KILL $$"))
        .await
        .unwrap();

    wait_until(|| supervisor.runtime("code").status == exited(ExitReason::Code(3))).await;
    wait_until(|| {
        supervisor.runtime("signal").status == exited(ExitReason::Signal("SIGKILL".into()))
    })
    .await;
    assert_eq!(supervisor.runtime("code").pid, None);
    assert_eq!(
        fs::read_to_string(sandbox.data().join(STATE_FILE))
            .unwrap()
            .matches("pid")
            .count(),
        0
    );
}

#[tokio::test]
async fn a_failed_start_leaves_the_service_stopped() {
    let sandbox = Sandbox::new();
    let supervisor = sandbox.open();
    let mut service = sandbox.service("web", SLEEP);
    service.cwd = sandbox.path().join("missing");

    let result = supervisor.run(&service).await;

    assert!(matches!(result, Err(Error::Spawn { .. })), "{result:?}");
    assert_eq!(supervisor.runtime("web").status, ServiceStatus::Stopped);
    let unsafe_id = sandbox.service("../web", SLEEP);
    assert!(matches!(
        supervisor.run(&unsafe_id).await,
        Err(Error::InvalidId(_))
    ));
}

#[tokio::test]
async fn a_running_process_is_adopted_by_a_new_supervisor() {
    let sandbox = Sandbox::new();
    let first = sandbox.open();
    let service = sandbox.fixture("tree", "hubfx-tree.sh");
    first.run(&service).await.unwrap();
    let pid = sandbox.running(&first, "tree");
    let grandchild = sandbox.pid(&service, "grandchild").await;
    let escaped = sandbox.pid(&service, "escaped").await;
    sandbox.pid(&service, "main").await;
    drop(first);
    assert!(alive(pid));

    let second = sandbox.open();

    let runtime = second.runtime("tree");
    assert_eq!(runtime.status, ServiceStatus::Running);
    assert_eq!(runtime.pid, Some(pid));
    assert_eq!(
        refusal(second.run(&service).await),
        (Action::Run, Refusal::AlreadyRunning)
    );
    second.stop("tree").await.unwrap();
    wait_gone(&[pid, grandchild, escaped]).await;
}

#[tokio::test]
async fn an_adopted_process_that_ends_becomes_stopped() {
    let sandbox = Sandbox::new();
    let first = sandbox.open();
    first.run(&sandbox.service("web", SLEEP)).await.unwrap();
    let pid = sandbox.running(&first, "web");
    drop(first);
    let second = sandbox.open();
    assert_eq!(second.runtime("web").pid, Some(pid));

    kill(Pid::from_raw(pid as i32), Signal::SIGKILL).unwrap();

    wait_until(|| second.runtime("web").status == ServiceStatus::Stopped).await;
    assert_eq!(second.runtime("web").pid, None);
}

#[tokio::test]
async fn a_stale_pid_in_the_state_file_is_not_adopted() {
    let sandbox = Sandbox::new();
    // Alive, but not the process that was recorded: its start time differs.
    let mut bystander = Command::new("sleep").arg("60.7771").spawn().unwrap();
    sandbox.started.borrow_mut().push(bystander.id());
    fs::create_dir_all(sandbox.data()).unwrap();
    fs::write(
        sandbox.data().join(STATE_FILE),
        format!(
            r#"{{"version":1,"services":{{"reused":{{"pid":{},"startTime":1}},"gone":{{"pid":99999999,"startTime":1}}}}}}"#,
            bystander.id()
        ),
    )
    .unwrap();

    let supervisor = sandbox.open();

    for id in ["reused", "gone"] {
        assert_eq!(supervisor.runtime(id).status, ServiceStatus::Stopped);
        assert_eq!(supervisor.runtime(id).pid, None);
    }
    assert!(bystander.try_wait().unwrap().is_none());
    assert!(
        !fs::read_to_string(sandbox.data().join(STATE_FILE))
            .unwrap()
            .contains("reused")
    );
    bystander.kill().unwrap();
    bystander.wait().unwrap();
}

#[tokio::test]
async fn what_a_build_leaves_behind_is_stopped_when_it_ends() {
    let sandbox = Sandbox::new();
    let supervisor = sandbox.open();
    // As a build command this fails and leaves a child in the background.
    let build = sandbox.fixture("build", "hubfx-orphan.sh");
    let mut service = sandbox.service("web", SLEEP);
    service.build = Some(build.run.clone());
    supervisor.run(&service).await.unwrap();
    let first = sandbox.running(&supervisor, "web");

    let result = supervisor.build(&service).await.unwrap();

    let main = sandbox.pid(&build, "main").await;
    let child = sandbox.pid(&build, "child").await;
    assert!(!result.ok);
    assert_eq!(result.reason, Some(ExitReason::Code(3)));
    wait_gone(&[main, child]).await;
    let runtime = supervisor.runtime("web");
    assert_eq!(runtime.status, ServiceStatus::Running);
    assert_eq!(runtime.pid, Some(first));
    assert_eq!(runtime.last_build, Some(result));
    assert!(alive(first));
    let note = "stopped 1 leftover build process";
    assert_eq!(supervisor.log_tail("web", 10).unwrap(), [note]);

    // A good build is cleaned up the same way before the restart.
    let pid_file = sandbox.path().join("build/background.pid");
    service.build = Some(format!("{SLEEP} & echo $! > '{}'", pid_file.display()));

    let result = supervisor.build_restart(&service).await.unwrap();

    let background = sandbox.pid(&build, "background").await;
    let second = sandbox.running(&supervisor, "web");
    assert!(result.ok);
    assert_ne!(first, second);
    wait_gone(&[first, background]).await;
    assert!(alive(second));
    assert_eq!(supervisor.runtime("web").last_build, Some(result));
    assert_eq!(supervisor.log_tail("web", 10).unwrap(), [note, note]);
    assert!(
        !fs::read_to_string(sandbox.data().join(STATE_FILE))
            .unwrap()
            .contains("builds")
    );
    supervisor.stop("web").await.unwrap();
}

#[tokio::test]
async fn a_failed_build_leaves_the_running_process_alone() {
    let sandbox = Sandbox::new();
    let supervisor = sandbox.open();
    let mut service = sandbox.service("web", SLEEP);
    service.build = Some("sleep 0.5; echo compiling; exit 3".into());
    supervisor.run(&service).await.unwrap();
    let pid = sandbox.running(&supervisor, "web");

    let building = tokio::spawn({
        let (supervisor, service) = (supervisor.clone(), service.clone());
        async move { supervisor.build(&service).await }
    });
    wait_until(|| supervisor.runtime("web").status == ServiceStatus::Building).await;
    assert_eq!(supervisor.runtime("web").pid, Some(pid));
    assert_eq!(
        refusal(supervisor.stop("web").await),
        (Action::Stop, Refusal::Building)
    );
    assert_eq!(
        refusal(supervisor.build(&service).await),
        (Action::Build, Refusal::Building)
    );
    let result = building.await.unwrap().unwrap();

    assert!(!result.ok);
    assert_eq!(result.reason, Some(ExitReason::Code(3)));
    assert!(result.finished_at > 0);
    let runtime = supervisor.runtime("web");
    assert_eq!(runtime.status, ServiceStatus::Running);
    assert_eq!(runtime.pid, Some(pid));
    assert_eq!(runtime.last_build, Some(result));
    assert!(alive(pid));
    assert!(
        supervisor
            .log_tail("web", 10)
            .unwrap()
            .contains(&"compiling".to_owned())
    );

    // Build + Restart does not restart after a failure either.
    assert!(!supervisor.build_restart(&service).await.unwrap().ok);
    assert_eq!(supervisor.runtime("web").pid, Some(pid));

    // The next run forgets the result.
    supervisor.restart(&service).await.unwrap();
    sandbox.running(&supervisor, "web");
    assert_eq!(supervisor.runtime("web").last_build, None);
    supervisor.stop("web").await.unwrap();
}

#[tokio::test]
async fn build_and_restart_starts_the_service_after_a_good_build() {
    let sandbox = Sandbox::new();
    let supervisor = sandbox.open();
    let mut service = sandbox.service("web", SLEEP);
    service.build = Some("true".into());

    // Not running yet: it is started.
    assert!(supervisor.build_restart(&service).await.unwrap().ok);
    let first = sandbox.running(&supervisor, "web");

    assert!(supervisor.build_restart(&service).await.unwrap().ok);

    let second = sandbox.running(&supervisor, "web");
    assert_ne!(first, second);
    wait_gone(&[first]).await;
    let runtime = supervisor.runtime("web");
    assert_eq!(runtime.status, ServiceStatus::Running);
    assert!(runtime.last_build.unwrap().ok);
    supervisor.stop("web").await.unwrap();
    wait_gone(&[second]).await;

    // A plain build of a stopped service leaves it stopped.
    assert!(supervisor.build(&service).await.unwrap().ok);
    assert_eq!(supervisor.runtime("web").status, ServiceStatus::Stopped);
    assert_eq!(supervisor.runtime("web").pid, None);
}

#[tokio::test]
async fn stopping_a_workspace_stops_every_running_service() {
    let sandbox = Sandbox::new();
    let supervisor = sandbox.open();
    let services = vec![
        sandbox.service("a", SLEEP),
        sandbox.service("b", SLEEP),
        sandbox.service("idle", SLEEP),
    ];
    let mut pids = Vec::new();
    for service in &services[..2] {
        supervisor.run(service).await.unwrap();
        pids.push(sandbox.running(&supervisor, &service.id));
    }
    let workspace = Workspace {
        sources: vec![Source {
            services,
            ..Source::default()
        }],
        ..Workspace::default()
    };

    let outcomes = supervisor.stop_workspace(&workspace).await;

    let stopped: Vec<&str> = outcomes.iter().map(|(id, _)| id.as_str()).collect();
    assert_eq!(stopped, ["a", "b"]);
    assert!(outcomes.iter().all(|(_, outcome)| outcome.is_ok()));
    wait_gone(&pids).await;
}

#[tokio::test]
async fn logs_are_rotated_while_the_service_runs() {
    let sandbox = Sandbox::new();
    let cap = 300;
    let supervisor = sandbox.open_with(Config {
        log_cap: cap,
        ..config()
    });
    let service = sandbox.service(
        "chatty",
        format!("for i in {{1..120}}; do echo line-$i; sleep 0.01; done; echo done; {SLEEP}"),
    );
    supervisor.run(&service).await.unwrap();
    sandbox.running(&supervisor, "chatty");
    let log = sandbox.data().join("logs/chatty.log");
    let older = sandbox.data().join("logs/chatty.log.1");

    wait_until(|| supervisor.log_tail("chatty", 1).unwrap() == ["done"]).await;
    wait_until(|| fs::metadata(&log).unwrap().len() <= cap).await;

    assert!(fs::metadata(&older).unwrap().len() <= cap);
    assert!(!sandbox.data().join("logs/chatty.log.2").exists());
    supervisor.stop("chatty").await.unwrap();
}

#[tokio::test]
async fn the_time_of_the_last_run_is_set_by_run_restart_and_build_restart_only() {
    let sandbox = Sandbox::new();
    let supervisor = sandbox.open();
    let mut service = sandbox.service("web", SLEEP);
    service.build = Some("true".into());
    assert_eq!(supervisor.runtime("web").last_run_at, None);

    // A build alone does not count.
    assert!(supervisor.build(&service).await.unwrap().ok);
    assert_eq!(supervisor.runtime("web").last_run_at, None);

    supervisor.run(&service).await.unwrap();
    let after_run = supervisor.runtime("web").last_run_at.expect("set by run");
    sleep(Duration::from_millis(5)).await;
    supervisor.restart(&service).await.unwrap();
    let after_restart = supervisor.runtime("web").last_run_at.unwrap();
    assert!(after_restart > after_run);
    sleep(Duration::from_millis(5)).await;
    assert!(supervisor.build_restart(&service).await.unwrap().ok);
    let after_build_restart = supervisor.runtime("web").last_run_at.unwrap();
    assert!(after_build_restart > after_restart);

    // Stopping keeps it, and a new supervisor reads it from the state file.
    supervisor.stop("web").await.unwrap();
    assert_eq!(
        supervisor.runtime("web").last_run_at,
        Some(after_build_restart)
    );
    drop(supervisor);
    let reopened = sandbox.open();
    assert_eq!(
        reopened.runtime("web").last_run_at,
        Some(after_build_restart)
    );
    assert_eq!(reopened.runtime("web").status, ServiceStatus::Stopped);
}
