//! `yampd`: the yamp player daemon.

mod config;

use anyhow::{Context, Result, bail};
use tracing_subscriber::EnvFilter;
use yamp_audio::StreamSpec;
use yamp_library::{Library, LibraryHandle};
use yamp_player::{Command, Event, OutputKind, PlayerConfig, PlayerHandle};

use crate::config::{Config, Paths};

/// Command-line options.
#[derive(Debug, Default)]
struct Args {
    /// Dev entry point: play the whole library shuffled right after startup.
    dev_play: bool,
}

impl Args {
    fn parse(args: impl Iterator<Item = String>) -> Result<Self> {
        let mut out = Self::default();
        for arg in args {
            match arg.as_str() {
                "--dev-play" => out.dev_play = true,
                "-h" | "--help" => {
                    println!("usage: yampd [--dev-play]");
                    std::process::exit(0);
                }
                other => bail!("unknown argument {other:?} (try --help)"),
            }
        }
        Ok(out)
    }
}

fn main() -> Result<()> {
    let args = Args::parse(std::env::args().skip(1))?;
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
    rt.block_on(run(config, args))
}

async fn run(config: Config, args: Args) -> Result<()> {
    let lib = Library::open(&config.db_path)
        .with_context(|| format!("opening {}", config.db_path.display()))?;
    let library = LibraryHandle::spawn(lib)?;
    let player = start_player(&config, library.clone())?;
    tokio::spawn(log_events(player.clone()));

    // The library thread runs jobs in order, so player queries made during the scan simply
    // wait for it.
    let root = config.library_path.clone();
    tokio::spawn(async move {
        match library
            .call(move |lib| yamp_library::scan(lib, &root))
            .await
        {
            // The scanner logs its own summary.
            Ok(r) => {
                for (path, err) in &r.errors {
                    tracing::warn!("scan: {path}: {err}");
                }
            }
            Err(e) => tracing::error!("library scan failed: {e}"),
        }
    });

    if args.dev_play {
        let p = player.clone();
        tokio::spawn(async move {
            if let Err(e) = p.send(Command::Play).await {
                tracing::error!("--dev-play: {e}");
            }
        });
    }

    shutdown_signal().await;
    tracing::info!("shutting down");
    let _ = player.send(Command::Stop).await;
    Ok(())
}

/// Starts the player on the default sound device, or on a null output (headless) if there
/// is none.
fn start_player(config: &Config, library: LibraryHandle) -> Result<PlayerHandle> {
    let player_config = |output| PlayerConfig {
        library_root: config.library_path.clone(),
        volume: config.volume,
        output,
    };
    match yamp_player::spawn(player_config(OutputKind::Cpal), library.clone()) {
        Ok(p) => Ok(p),
        Err(e) => {
            tracing::warn!("no audio device ({e}); using a null output");
            let null = OutputKind::Null(StreamSpec::new(48_000, 2));
            Ok(yamp_player::spawn(player_config(null), library)?)
        }
    }
}

async fn log_events(player: PlayerHandle) {
    let mut rx = player.subscribe();
    loop {
        match rx.recv().await {
            Ok(Event::Error(msg)) => tracing::warn!("player: {msg}"),
            Ok(Event::Position { .. }) => {}
            Ok(ev) => tracing::debug!(?ev, "player"),
            Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
            Err(_) => return,
        }
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<Args> {
        Args::parse(args.iter().map(|s| s.to_string()))
    }

    #[test]
    fn args() {
        assert!(!parse(&[]).unwrap().dev_play);
        assert!(parse(&["--dev-play"]).unwrap().dev_play);
        assert!(parse(&["--nope"]).is_err());
    }
}
