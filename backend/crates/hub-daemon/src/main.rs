mod config;

use std::net::Ipv4Addr;

use anyhow::Context;
use hub_daemon::{App, BUILD_TIMEOUT, INSTALL_TIMEOUT, JOB_TIMEOUT, Options, TaskOptions, serve};
use tokio::net::TcpListener;
use tokio::signal::unix::{SignalKind, signal};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let Some(config) = config::parse(
        std::env::args_os().skip(1),
        |name| std::env::var_os(name),
        hub_core::default_data_dir(),
    )?
    else {
        println!("{}", config::USAGE);
        return Ok(());
    };
    tracing_subscriber::fmt().init();

    // The port is taken first: a second daemon must fail before it touches the state of
    // the one that is running.
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, config.port))
        .await
        .with_context(|| format!("cannot listen on 127.0.0.1:{}", config.port))?;
    let address = listener.local_addr()?;
    let app = App::open(Options {
        data_dir: config.data_dir.clone(),
        home: dirs::home_dir().context("no home folder")?,
        ui_dir: config.ui_dir,
        supervisor: hub_supervisor::Config::default(),
        git_timeouts: hub_git::Timeouts::default(),
        tasks: TaskOptions::default(),
        job_timeout: JOB_TIMEOUT,
        build_timeout: BUILD_TIMEOUT,
        pnpm: "pnpm".into(),
        install_timeout: INSTALL_TIMEOUT,
    })?;

    let mut interrupt = signal(SignalKind::interrupt())?;
    let mut terminate = signal(SignalKind::terminate())?;
    tracing::info!(
        "listening on http://{address}, data in {}",
        config.data_dir.display()
    );
    serve(listener, app, async move {
        tokio::select! {
            _ = interrupt.recv() => {}
            _ = terminate.recv() => {}
        }
        tracing::info!("stopping; running services keep running");
    })
    .await?;
    Ok(())
}
