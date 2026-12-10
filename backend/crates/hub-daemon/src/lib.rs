//! HTTP API of devops-hub: REST, server-sent events and the built web UI. Meant to be
//! bound to the loopback address only.

mod contract;
mod error;
mod events;
mod folders;
mod git;
mod host;
mod info;
mod jobs;
mod notifications;
mod records;
mod router;
mod services;
mod setup;
mod shared_env;
mod state;
mod tasks;
mod views;
mod watched;
mod workspaces;
mod worktrees;

use std::future::{Future, IntoFuture};
use std::io;
use std::time::Duration;

use tokio::net::TcpListener;
use tokio::time::sleep;

pub use contract::openapi_json;
pub use state::{App, BUILD_TIMEOUT, INSTALL_TIMEOUT, JOB_TIMEOUT, Options, TaskOptions};

/// How long open connections get to finish after a shutdown was asked for.
const SHUTDOWN_GRACE: Duration = Duration::from_secs(3);

/// Answers requests on `listener` until `shutdown` resolves. Running services are not
/// touched.
pub async fn serve(
    listener: TcpListener,
    app: App,
    shutdown: impl Future<Output = ()> + Send + 'static,
) -> io::Result<()> {
    let stopping = app.stopping();
    let deadline = app.stopping();
    let router = router::build(app.clone(), listener.local_addr()?.port());
    let server = axum::serve(listener, router)
        .with_graceful_shutdown(async move {
            shutdown.await;
            // Event streams never end on their own and would hold the server open.
            app.announce_shutdown();
            stopping.await;
        })
        .into_future();
    tokio::select! {
        result = server => result,
        // A client that stopped reading must not keep the daemon alive.
        () = async { deadline.await; sleep(SHUTDOWN_GRACE).await } => Ok(()),
    }
}
