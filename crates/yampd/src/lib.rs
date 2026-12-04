//! The yamp player daemon (`yamp --daemon`).

mod config;
mod dispatch;
#[cfg(test)]
mod e2e_tests;
mod http;
mod media;
mod settings;
#[cfg(test)]
mod testutil;

use anyhow::{Context, Result};
use tracing_subscriber::EnvFilter;
use yamp_audio::StreamSpec;
use yamp_library::{Library, LibraryHandle};
use yamp_player::{Command, Event, OutputKind, PlayerConfig, PlayerHandle};
use yamp_provider::ProviderManager;
use yamp_provider::ytdlp::{Setup, YtDlp};

use crate::config::{Config, Paths};
use crate::dispatch::Dispatcher;
use crate::settings::SettingsStore;

/// Runs the daemon in the foreground until SIGINT/SIGTERM (or the Windows console close,
/// logoff, or shutdown events) or `daemon.shutdown`. Logs to stdout (`RUST_LOG`, default
/// `info`). `dev_play`: play the whole library shuffled right after the first scan.
/// `watch_parent` (spec 025): also shut down when stdin reaches EOF, i.e. when the `yamp`
/// that started this daemon as its child ends and the OS closes the pipe.
pub fn run_daemon(dev_play: bool, watch_parent: bool) -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()))
        // No color codes in the journal (systemd) or in redirected logs.
        .with_ansi(std::io::IsTerminal::is_terminal(&std::io::stdout()))
        .init();

    let paths = Paths::from_env()?;
    let config = Config::load_or_init(&paths)?;
    tracing::info!(path = %paths.config_file.display(), ?config, "yamp daemon starting");

    // A single-threaded runtime keeps the idle footprint small; audio decoding and SQLite
    // run on their own OS threads.
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let parent_gone = watch_parent.then(spawn_parent_watch);
    rt.block_on(run(config, paths, dev_play, parent_gone))
}

/// Starts a thread that waits for the parent to go away (see [`wait_for_eof`]); the
/// receiver resolves then (or if the thread dies).
fn spawn_parent_watch() -> tokio::sync::oneshot::Receiver<()> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    std::thread::Builder::new()
        .name("parent-watch".into())
        .spawn(move || {
            wait_for_eof(std::io::stdin().lock());
            let _ = tx.send(());
        })
        .expect("spawn parent-watch thread");
    rx
}

/// Blocks until `input` reaches EOF or fails. Data is read and ignored. The parent holds
/// the write end of our stdin pipe; the OS closes it when the parent exits, however it
/// exits.
fn wait_for_eof(mut input: impl std::io::Read) {
    let mut buf = [0u8; 256];
    loop {
        match input.read(&mut buf) {
            Ok(0) => return,
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => return,
        }
    }
}

/// Resolves when the parent watch fires; never without one.
async fn parent_gone(rx: Option<tokio::sync::oneshot::Receiver<()>>) {
    match rx {
        Some(rx) => {
            let _ = rx.await;
        }
        None => std::future::pending().await,
    }
}

/// The address a client should use to reach the daemon, from the config file (written with
/// defaults if missing). An unspecified bind address (`0.0.0.0`, `::`) maps to loopback.
pub fn client_addr() -> Result<std::net::SocketAddr> {
    let config = Config::load_or_init(&Paths::from_env()?)?;
    Ok(connect_addr(config.bind, config.port))
}

fn connect_addr(bind: std::net::IpAddr, port: u16) -> std::net::SocketAddr {
    use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
    let ip = match bind {
        IpAddr::V4(a) if a.is_unspecified() => IpAddr::V4(Ipv4Addr::LOCALHOST),
        IpAddr::V6(a) if a.is_unspecified() => IpAddr::V6(Ipv6Addr::LOCALHOST),
        other => other,
    };
    std::net::SocketAddr::new(ip, port)
}

/// Path of the log file for a daemon auto-started by `yamp`:
/// `$XDG_STATE_HOME/yamp/daemon.log` (fallback `~/.local/state`) or
/// `%LOCALAPPDATA%\yamp\daemon.log` on Windows.
pub fn daemon_log_path() -> Result<std::path::PathBuf> {
    Ok(Paths::from_env()?.state_dir.join("daemon.log"))
}

async fn run(
    config: Config,
    paths: Paths,
    dev_play: bool,
    parent: Option<tokio::sync::oneshot::Receiver<()>>,
) -> Result<()> {
    let lib = Library::open(&config.db_path)
        .with_context(|| format!("opening {}", config.db_path.display()))?;
    let library = LibraryHandle::spawn(lib)?;
    let settings = SettingsStore::new(config.clone(), paths.config_file.clone(), paths.home);
    let player = start_player(&settings.config(), library.clone())?;
    tokio::spawn(log_events(player.clone()));
    // Picks the PATH or managed yt-dlp; a managed install/update continues in the background.
    let (ytdlp, _update) =
        YtDlp::start(Setup::new(config.providers.ytdlp.binary, &paths.data_dir)).await;
    let providers = ProviderManager::new(vec![ytdlp], config.downloads_dir());
    let lyrics = yamp_provider::lyrics::Lrclib::default();
    // Media keys and OS playback metadata (spec 028); optional.
    let media = media::start(player.clone(), library.clone());
    let daemon = Dispatcher::new(player.clone(), library, settings, providers, lyrics);

    // Bind before the scan so a busy port fails fast.
    let addr = std::net::SocketAddr::new(config.bind, config.port);
    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .with_context(|| format!("binding {addr}"))?;
    tracing::info!("listening on http://{addr}");
    let (stop_server, server_stopped) = tokio::sync::oneshot::channel::<()>();
    let server = tokio::spawn(http::serve(listener, daemon.clone(), async {
        let _ = server_stopped.await;
    }));

    // The scan runs on its own connection and thread (see `Dispatcher::rescan`).
    let d = daemon.clone();
    tokio::spawn(async move {
        match d.rescan().await {
            // The scanner logs its own summary.
            Ok(r) => {
                for e in &r.errors {
                    tracing::warn!("scan: {}: {}", e.path, e.message);
                }
            }
            Err(e) => tracing::error!("library scan failed: {e}"),
        }
        // After the scan, so the first run sees the library.
        if dev_play && let Err(e) = d.player().send(Command::Play).await {
            tracing::error!("--dev-play: {e}");
        }
    });

    tokio::select! {
        _ = shutdown_signal() => {}
        _ = daemon.shutdown_requested() => tracing::info!("shutdown requested over the API"),
        _ = parent_gone(parent) => tracing::info!("parent process gone"),
    }
    tracing::info!("shutting down");
    let _ = stop_server.send(());
    // Clear the OS session before the final stop, so it doesn't show a stale track.
    if let Some(media) = media {
        media.shutdown().await;
    }
    // Kills running yt-dlp processes and removes their partial files.
    daemon.providers().shutdown();
    // Bounded: shutdown must not hang on a busy actor. Dropping the engine stops audio anyway.
    let stop = player.send(Command::Stop);
    if tokio::time::timeout(std::time::Duration::from_secs(2), stop)
        .await
        .is_err()
    {
        tracing::warn!("player did not stop in time");
    }
    // Open connections (WebSockets) may keep the server busy; don't wait for long.
    match tokio::time::timeout(std::time::Duration::from_secs(1), server).await {
        Ok(Ok(Err(e))) => tracing::warn!("http server: {e}"),
        Ok(_) => {}
        Err(_) => tracing::debug!("http server still had open connections"),
    }
    if let Err(e) = daemon.settings().flush() {
        tracing::warn!("saving settings: {e:#}");
    }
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
    match yamp_player::spawn(
        player_config(OutputKind::Cpal(config.output_device.clone())),
        library.clone(),
    ) {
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

/// Resolves on Unix SIGINT/SIGTERM, or Windows console interruption/close/logoff/shutdown.
/// SIGHUP is ignored on Unix: a child daemon stops through its stdin pipe (spec 025), so
/// the pipe is its only link to the terminal's lifetime.
async fn shutdown_signal() {
    #[cfg(windows)]
    {
        let mut ctrl_break =
            tokio::signal::windows::ctrl_break().expect("install CTRL_BREAK handler");
        let mut ctrl_close =
            tokio::signal::windows::ctrl_close().expect("install CTRL_CLOSE handler");
        let mut ctrl_logoff =
            tokio::signal::windows::ctrl_logoff().expect("install CTRL_LOGOFF handler");
        let mut ctrl_shutdown =
            tokio::signal::windows::ctrl_shutdown().expect("install CTRL_SHUTDOWN handler");
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = ctrl_break.recv() => {}
            _ = ctrl_close.recv() => {}
            _ = ctrl_logoff.recv() => {}
            _ = ctrl_shutdown.recv() => {}
        }
        return;
    }
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let mut term = signal(SignalKind::terminate()).expect("install SIGTERM handler");
        // Registering a handler replaces the default action (exit); the signals are never read.
        let _hup = signal(SignalKind::hangup()).expect("install SIGHUP handler");
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = term.recv() => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn connect_addr_maps_unspecified_to_loopback() {
        let a = |s: &str| s.parse().unwrap();
        assert_eq!(connect_addr(a("0.0.0.0"), 1).to_string(), "127.0.0.1:1");
        assert_eq!(connect_addr(a("::"), 1).to_string(), "[::1]:1");
        assert_eq!(connect_addr(a("10.0.0.2"), 1).to_string(), "10.0.0.2:1");
    }

    /// Yields its chunks, then ends with `end` (None = EOF).
    struct Script {
        chunks: Vec<&'static [u8]>,
        end: Option<std::io::ErrorKind>,
        reads: usize,
    }

    impl std::io::Read for Script {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            self.reads += 1;
            if !self.chunks.is_empty() {
                let c = self.chunks.remove(0);
                buf[..c.len()].copy_from_slice(c);
                return Ok(c.len());
            }
            match self.end {
                None => Ok(0),
                Some(kind) => Err(kind.into()),
            }
        }
    }

    #[test]
    fn eof_watch_ignores_data_and_ends_on_eof_or_error() {
        let mut s = Script {
            chunks: vec![b"x", b"yz"],
            end: None,
            reads: 0,
        };
        wait_for_eof(&mut s);
        assert_eq!(s.reads, 3);
        let mut s = Script {
            chunks: vec![b"x"],
            end: Some(std::io::ErrorKind::BrokenPipe),
            reads: 0,
        };
        wait_for_eof(&mut s);
        assert_eq!(s.reads, 2);
    }
}
