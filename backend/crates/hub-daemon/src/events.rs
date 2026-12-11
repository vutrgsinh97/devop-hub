//! The server-sent event stream: service state, jobs, notifications, and the log of one
//! service.

use std::collections::BTreeMap;
use std::convert::Infallible;
use std::future::{Future, pending};
use std::pin::{Pin, pin};
use std::task::{Context, Poll};

use axum::extract::State;
use axum::response::IntoResponse;
use axum::response::sse::{Event as SseEvent, KeepAlive, Sse};
use futures_core::Stream;
use hub_supervisor::Event;
use serde::{Deserialize, Serialize};
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::{broadcast, mpsc};

use crate::App;
use crate::error::{ApiQuery, ApiResult, blocking};
use crate::jobs::Job;
use crate::notifications::Notification;
use crate::services::{DEFAULT_TAIL, MAX_TAIL, RuntimeView, runtime_view, runtimes};
use crate::state::{ActionFailure, find_service};

/// Messages waiting for a slow client. Beyond it the sender waits, the supervisor events
/// pile up and are replaced by a snapshot.
const OUTBOX_CAPACITY: usize = 64;
/// Most log lines sent in one message.
const LOG_BATCH: usize = 500;

#[derive(Deserialize)]
pub(crate) struct Watch {
    /// The service whose log is followed.
    logs: Option<String>,
    tail: Option<usize>,
}

// The schema does not read `rename_all_fields`, hence the renames on the fields.
#[derive(Debug, PartialEq, Serialize, utoipa::ToSchema)]
#[serde(untagged, rename_all_fields = "camelCase")]
#[schema(as = EventMessage)]
pub(crate) enum Message {
    Snapshot {
        runtimes: BTreeMap<String, RuntimeView>,
    },
    Status {
        #[schema(rename = "serviceId")]
        service_id: String,
        runtime: RuntimeView,
    },
    Metrics {
        #[schema(rename = "serviceId")]
        service_id: String,
        runtime: RuntimeView,
    },
    LogTail {
        #[schema(rename = "serviceId")]
        service_id: String,
        lines: Vec<String>,
    },
    Log {
        #[schema(rename = "serviceId")]
        service_id: String,
        lines: Vec<String>,
    },
    ActionError(ActionFailure),
    Notification(Notification),
    /// A job as it is after a change of it.
    Job(Box<Job>),
}

impl Message {
    fn name(&self) -> &'static str {
        match self {
            Self::Snapshot { .. } => "snapshot",
            Self::Status { .. } => "status",
            Self::Metrics { .. } => "metrics",
            Self::LogTail { .. } => "logTail",
            Self::Log { .. } => "log",
            Self::ActionError(_) => "actionError",
            Self::Notification(_) => "notification",
            Self::Job(_) => "job",
        }
    }
}

/// The log being followed: its first lines have been sent, the rest arrive here.
struct Followed {
    service_id: String,
    lines: mpsc::Receiver<String>,
}

pub(crate) async fn stream(
    State(app): State<App>,
    ApiQuery(watch): ApiQuery<Watch>,
) -> ApiResult<impl IntoResponse + use<>> {
    // Subscribe before anything is read, so that no change falls in between.
    let events = app.supervisor.subscribe();
    let failures = app.failures.subscribe();
    let notifications = app.notifications.subscribe();
    let jobs = app.jobs.subscribe();
    let mut first = Vec::new();
    let mut followed = None;
    if let Some(service_id) = watch.logs.filter(|id| !id.is_empty()) {
        find_service(&app.registry(), &service_id)?;
        let count = watch.tail.unwrap_or(DEFAULT_TAIL).min(MAX_TAIL);
        let supervisor = app.supervisor.clone();
        let id = service_id.clone();
        let (lines, rest) = blocking(move || Ok(supervisor.follow_log(&id, count)?)).await?;
        first.push(Message::LogTail {
            service_id: service_id.clone(),
            lines,
        });
        followed = Some(Followed {
            service_id,
            lines: rest,
        });
    }
    first.insert(0, snapshot(&app));

    let (sender, receiver) = mpsc::channel(OUTBOX_CAPACITY);
    let stopping = app.stopping();
    let feeds = Feeds {
        events,
        failures,
        notifications,
        jobs,
        followed,
    };
    tokio::spawn(forward(app, sender, first, feeds, stopping));
    Ok(Sse::new(Outbox(receiver)).keep_alive(KeepAlive::default()))
}

/// What is passed on to one client.
struct Feeds {
    events: broadcast::Receiver<Event>,
    failures: broadcast::Receiver<ActionFailure>,
    notifications: broadcast::Receiver<Notification>,
    jobs: broadcast::Receiver<Job>,
    followed: Option<Followed>,
}

/// The response side of the stream; it ends when the forwarding task does.
struct Outbox(mpsc::Receiver<SseEvent>);

impl Stream for Outbox {
    type Item = Result<SseEvent, Infallible>;

    fn poll_next(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        self.0.poll_recv(context).map(|event| event.map(Ok))
    }
}

/// Feeds one client until it goes away or the daemon shuts down.
async fn forward(
    app: App,
    outbox: mpsc::Sender<SseEvent>,
    first: Vec<Message>,
    feeds: Feeds,
    stopping: impl Future<Output = ()>,
) {
    let Feeds {
        mut events,
        mut failures,
        mut notifications,
        mut jobs,
        mut followed,
    } = feeds;
    for message in first {
        if !send(&outbox, &message).await {
            return;
        }
    }
    let mut stopping = pin!(stopping);
    loop {
        let delivered = tokio::select! {
            () = &mut stopping => return,
            () = outbox.closed() => return,
            event = events.recv() => match event {
                Err(RecvError::Closed) => return,
                event => send(&outbox, &from_supervisor(&app, event)).await,
            },
            failure = failures.recv() => match failure {
                Ok(failure) => send(&outbox, &Message::ActionError(failure)).await,
                Err(RecvError::Lagged(_)) => true,
                Err(RecvError::Closed) => return,
            },
            added = notifications.recv() => match added {
                Ok(added) => send(&outbox, &Message::Notification(added)).await,
                // The client reads the saved list again when it reconnects.
                Err(RecvError::Lagged(_)) => true,
                Err(RecvError::Closed) => return,
            },
            job = jobs.recv() => match job {
                Ok(job) => send_job(&app, &outbox, job).await,
                // Who holds what may have changed; the client lists the jobs itself.
                Err(RecvError::Lagged(_)) => send(&outbox, &snapshot(&app)).await,
                Err(RecvError::Closed) => return,
            },
            line = next_line(&mut followed) => match (line, &mut followed) {
                (Some(line), Some(log)) => send(&outbox, &batch(log, line)).await,
                _ => {
                    followed = None;
                    true
                }
            },
        };
        if !delivered {
            return;
        }
    }
}

/// The job, then the state of its services, whose holder may have changed with it.
async fn send_job(app: &App, outbox: &mpsc::Sender<SseEvent>, job: Job) -> bool {
    // Also those it no longer holds, which has to be told as well.
    let services: Vec<String> = job.asked_services().cloned().collect();
    if !send(outbox, &Message::Job(Box::new(job))).await {
        return false;
    }
    for service_id in services {
        let runtime = runtime_view(app, &service_id, app.supervisor.runtime(&service_id));
        let status = Message::Status {
            service_id,
            runtime,
        };
        if !send(outbox, &status).await {
            return false;
        }
    }
    true
}

/// False once the client is gone.
async fn send(outbox: &mpsc::Sender<SseEvent>, message: &Message) -> bool {
    match SseEvent::default().event(message.name()).json_data(message) {
        Ok(event) => outbox.send(event).await.is_ok(),
        Err(error) => {
            tracing::warn!("cannot encode a {} event: {error}", message.name());
            true
        }
    }
}

fn snapshot(app: &App) -> Message {
    Message::Snapshot {
        runtimes: runtimes(app),
    }
}

/// A client that fell behind has missed changes, so it gets the whole state again.
fn from_supervisor(app: &App, event: Result<Event, RecvError>) -> Message {
    match event {
        Ok(Event::Status {
            service_id,
            runtime,
        }) => Message::Status {
            runtime: runtime_view(app, &service_id, runtime),
            service_id,
        },
        Ok(Event::Metrics {
            service_id,
            runtime,
        }) => Message::Metrics {
            runtime: runtime_view(app, &service_id, runtime),
            service_id,
        },
        Err(_) => snapshot(app),
    }
}

/// Waits forever when no log is followed.
async fn next_line(followed: &mut Option<Followed>) -> Option<String> {
    match followed {
        Some(log) => log.lines.recv().await,
        None => pending().await,
    }
}

fn batch(log: &mut Followed, first: String) -> Message {
    let mut lines = vec![first];
    while lines.len() < LOG_BATCH {
        let Ok(line) = log.lines.try_recv() else {
            break;
        };
        lines.push(line);
    }
    Message::Log {
        service_id: log.service_id.clone(),
        lines,
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::Duration;

    use hub_core::{SecretError, SecretStore};
    use hub_supervisor::Config;
    use hub_tasks::Glab;

    use super::*;
    use crate::{Options, TaskOptions};

    struct NoSecrets;

    impl SecretStore for NoSecrets {
        fn get(&self, _: &str) -> Result<Option<String>, SecretError> {
            Ok(None)
        }

        fn set(&self, _: &str, _: &str) -> Result<(), SecretError> {
            Ok(())
        }

        fn delete(&self, _: &str) -> Result<(), SecretError> {
            Ok(())
        }
    }

    #[tokio::test]
    async fn a_client_that_fell_behind_gets_a_snapshot() {
        let dir = tempfile::tempdir().unwrap();
        let app = App::open(Options {
            data_dir: dir.path().join("data"),
            home: dir.path().to_owned(),
            ui_dir: dir.path().join("ui"),
            supervisor: Config::default(),
            git_timeouts: hub_git::Timeouts::default(),
            job_timeout: crate::JOB_TIMEOUT,
            build_timeout: crate::BUILD_TIMEOUT,
            pnpm: "/nonexistent/pnpm".into(),
            install_timeout: crate::INSTALL_TIMEOUT,
            // The fakes of `tests/api.rs`: no Keychain and no real glab.
            tasks: TaskOptions {
                glab: Glab::new("/nonexistent/glab", Duration::from_secs(1)),
                secrets: Arc::new(NoSecrets),
                redmine_timeout: Duration::from_secs(1),
            },
        })
        .unwrap();

        let message = from_supervisor(&app, Err(RecvError::Lagged(3)));

        assert_eq!(message.name(), "snapshot");
        assert_eq!(message, snapshot(&app));
    }
}
