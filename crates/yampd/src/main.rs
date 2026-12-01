//! `yampd`: the yamp player daemon.

mod config;

use anyhow::Result;
use tracing_subscriber::EnvFilter;

use crate::config::{Config, Paths};

fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()))
        .init();

    let paths = Paths::from_env()?;
    let config = Config::load_or_init(&paths)?;
    tracing::info!(path = %paths.config_file.display(), ?config, "yampd starting");

    // A single-threaded runtime keeps the idle footprint small; audio decoding and SQLite
    // run on their own OS threads.
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    rt.block_on(run(config))
}

async fn run(_config: Config) -> Result<()> {
    shutdown_signal().await;
    tracing::info!("shutting down");
    Ok(())
}

/// Resolves on SIGINT or SIGTERM.
async fn shutdown_signal() {
    use tokio::signal::unix::{SignalKind, signal};
    let mut term = signal(SignalKind::terminate()).expect("install SIGTERM handler");
    tokio::select! {
        _ = tokio::signal::ctrl_c() => {}
        _ = term.recv() => {}
    }
}
