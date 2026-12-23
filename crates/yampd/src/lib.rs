//! The yamp player daemon (`yamp --daemon`).

mod config;
mod dispatch;
#[cfg(test)]
mod e2e_tests;
mod eq;
mod http;
pub use http::routes as api_routes;
mod media;
mod recorder;
mod settings;
mod song_file;
#[cfg(test)]
mod testutil;

use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, Result, bail};
use tracing_subscriber::EnvFilter;
use yamp_audio::StreamSpec;
use yamp_library::{Library, LibraryHandle};
use yamp_player::{Command, Event, OutputKind, PlayerConfig, PlayerHandle};
use yamp_provider::{BoxFuture, ExternalConfig, ExternalProvider, Provider, ProviderManager};

use crate::config::{Config, Paths};
use crate::dispatch::Dispatcher;
use crate::eq::EqRuntime;
use crate::settings::SettingsStore;

/// Providers compiled into a custom build (spec 044, *Embedding*). The public binary
/// passes none.
#[derive(Default)]
pub struct Extras {
    pub providers: Vec<EmbeddedProvider>,
}

/// What an embedded provider's factory gets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderEnv {
    /// `<data_dir>/providers/<name>`, created before the factory runs: the provider's
    /// private state folder (the one an external provider gets as `YAMP_PROVIDER_DIR`).
    pub dir: PathBuf,
}

type Factory = Box<dyn FnOnce(ProviderEnv) -> BoxFuture<'static, Arc<dyn Provider>> + Send>;

/// A provider compiled into the binary. The daemon calls its factory once at startup,
/// registers the provider before the `[[providers]]` config entries and starts its
/// `update` in the background.
pub struct EmbeddedProvider {
    name: String,
    factory: Factory,
}

impl EmbeddedProvider {
    /// `name` follows the config rules (`[a-z0-9_-]+`) and must match the provider's
    /// `Provider::name`. The factory may await setup work (probing tools, ...).
    pub fn new<F, Fut>(name: impl Into<String>, factory: F) -> Self
    where
        F: FnOnce(ProviderEnv) -> Fut + Send + 'static,
        Fut: Future<Output = Arc<dyn Provider>> + Send + 'static,
    {
        Self {
            name: name.into(),
            factory: Box::new(move |env| Box::pin(factory(env))),
        }
    }

    pub fn name(&self) -> &str {
        &self.name
    }
}

/// [`run_daemon_with`] without extras.
pub fn run_daemon(dev_play: bool, watch_parent: bool) -> Result<()> {
    run_daemon_with(dev_play, watch_parent, Extras::default())
}

/// Runs the daemon in the foreground until SIGINT/SIGTERM (or the Windows console close,
/// logoff, or shutdown events) or `daemon.shutdown`. Logs to stdout (`RUST_LOG`, default
/// `info`). `dev_play`: play the whole library shuffled right after the first scan.
/// `watch_parent` (spec 025): also shut down when stdin reaches EOF, i.e. when the `yamp`
/// that started this daemon as its child ends and the OS closes the pipe.
pub fn run_daemon_with(dev_play: bool, watch_parent: bool, extras: Extras) -> Result<()> {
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
    rt.block_on(run(config, paths, dev_play, parent_gone, extras))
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

/// Registers the embedded providers (folder created, factory awaited) and one
/// [`ExternalProvider`] per `[[providers]]` entry; a name taken twice fails. Then, in the
/// background, each embedded provider runs `update`, and each external provider runs
/// `info` and (with `auto_update`) `update`. Must be called inside a tokio runtime.
async fn start_providers(
    config: &Config,
    data_dir: &Path,
    embedded: Vec<EmbeddedProvider>,
) -> Result<ProviderManager> {
    let dir_of = |name: &str| data_dir.join("providers").join(name);
    let mut all: Vec<Arc<dyn Provider>> = Vec::new();
    let mut startup_updates = Vec::new();
    for e in embedded {
        if !config::valid_provider_name(&e.name) {
            bail!(
                "embedded provider: invalid name {:?} (use lowercase letters, digits, '_' and '-')",
                e.name
            );
        }
        if all.iter().any(|p| p.name() == e.name) {
            bail!("embedded provider {:?} is registered twice", e.name);
        }
        let dir = dir_of(&e.name);
        std::fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
        let p = (e.factory)(ProviderEnv { dir }).await;
        if p.name() != e.name {
            bail!("embedded provider {:?} calls itself {:?}", e.name, p.name());
        }
        startup_updates.push(e.name);
        all.push(p);
    }
    let mut external = Vec::new();
    for entry in &config.providers {
        if all.iter().any(|p| p.name() == entry.name) {
            bail!(
                "providers: the name {:?} is already taken by a provider built into this build",
                entry.name
            );
        }
        let p = Arc::new(ExternalProvider::new(ExternalConfig::new(
            entry.name.clone(),
            entry.command.clone(),
            entry.args.clone(),
            dir_of(&entry.name),
        )));
        all.push(p.clone());
        external.push((p, entry.auto_update));
    }
    let manager = ProviderManager::new(all, config.downloads_dir(), data_dir.join("work"));
    for name in startup_updates {
        if let Err(e) = manager.update(&name) {
            tracing::warn!(provider = name, "startup update: {e}");
        }
    }
    for (p, auto_update) in external {
        let m = manager.clone();
        tokio::spawn(async move {
            let name = p.name().to_owned();
            p.refresh().await;
            m.notify_changed(&name);
            if auto_update && let Err(e) = m.update(&name) {
                tracing::warn!(provider = name, "startup update: {e}");
            }
        });
    }
    Ok(manager)
}

/// Path of the log file for a daemon auto-started by `yamp`:
/// `$XDG_STATE_HOME/yamp/daemon.log` (fallback `~/.local/state`),
/// `~/Library/Application Support/yamp/daemon.log` on macOS or
/// `%LOCALAPPDATA%\yamp\daemon.log` on Windows.
pub fn daemon_log_path() -> Result<std::path::PathBuf> {
    Ok(Paths::from_env()?.state_dir.join("daemon.log"))
}

async fn run(
    config: Config,
    paths: Paths,
    dev_play: bool,
    parent: Option<tokio::sync::oneshot::Receiver<()>>,
    extras: Extras,
) -> Result<()> {
    let lib = Library::open(&config.db_path)
        .with_context(|| format!("opening {}", config.db_path.display()))?;
    let library = LibraryHandle::spawn(lib)?;
    let embedded = extras.providers.iter().map(|e| e.name.clone()).collect();
    let settings = SettingsStore::new(config.clone(), paths.config_file.clone(), paths.home)
        .with_embedded(embedded);
    let eq = EqRuntime::new();
    let player = start_player(&settings.config(), library.clone(), &eq)?;
    tokio::spawn(log_events(player.clone()));
    let providers = start_providers(&config, &paths.data_dir, extras.providers).await?;
    let lyrics = yamp_provider::lyrics::Lrclib::default();
    // Media keys and OS playback metadata (spec 028); optional.
    let media = media::start(player.clone(), library.clone());
    // Recordings (spec 047): close sessions a crash left open, before the recorder starts.
    let recordings = paths.data_dir.join("recordings");
    if let Err(e) = yamp_recorder::SessionStore::new(&recordings).recover() {
        tracing::warn!("recovering recordings: {e}");
    }
    let daemon = Dispatcher::new(
        player.clone(),
        library,
        settings,
        providers,
        lyrics,
        eq,
        recordings,
        Box::new(yamp_recorder::CpalBackend),
    );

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
    // Cancels running downloads and updates (provider processes are stopped).
    daemon.providers().shutdown();
    // Closes a running recording cleanly (final WAV header, session stopped).
    let rec = daemon.recorder().clone();
    if rec.active_session().is_some() {
        match tokio::task::spawn_blocking(move || rec.stop()).await {
            Ok(Ok(s)) => tracing::info!("recording {} stopped at shutdown", s.id),
            Ok(Err(e)) => tracing::warn!("stopping the recording: {e}"),
            Err(e) => tracing::warn!("stopping the recording: {e}"),
        }
    }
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
fn start_player(
    config: &Config,
    library: LibraryHandle,
    eq: &Arc<EqRuntime>,
) -> Result<PlayerHandle> {
    let player_config = |output| PlayerConfig {
        library_root: config.library_path.clone(),
        volume: config.volume,
        reserve_db: config.audio.reserve_db,
        output,
        eq: Some(eq.resolver(library.clone())),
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

    fn entry(name: &str, command: &str, auto_update: bool) -> config::ProviderEntry {
        config::ProviderEntry {
            name: name.into(),
            command: command.into(),
            args: vec![],
            auto_update,
        }
    }

    #[tokio::test]
    async fn config_entries_become_external_providers() {
        let dir = tempfile::tempdir().unwrap();
        let config = Config {
            providers: vec![
                entry("ext", "/nonexistent/provider", true),
                entry("quiet", "/nonexistent/provider", false),
            ],
            ..Config::default()
        };
        let m = start_providers(&config, dir.path(), vec![]).await.unwrap();
        let mut rx = m.subscribe();
        let names: Vec<_> = m.providers().into_iter().map(|p| p.name).collect();
        assert_eq!(names, ["ext", "quiet"]);
        // Each external provider reports its first `info` (no update attached); `ext`
        // then runs its update, which fails since the command doesn't exist.
        let mut checked = std::collections::HashSet::new();
        let mut ext_update_failed = false;
        while checked.len() < 2 || !ext_update_failed {
            let ev = tokio::time::timeout(std::time::Duration::from_secs(10), rx.recv())
                .await
                .expect("provider events")
                .unwrap();
            let yamp_provider::Event::ProviderChanged(p) = ev else {
                continue;
            };
            assert!(!p.available, "{p:?}");
            match &p.update {
                None => {
                    checked.insert(p.name);
                }
                Some(u) => {
                    assert_eq!(p.name, "ext", "auto_update = false: no update");
                    ext_update_failed |= u.error.is_some();
                }
            }
        }
        assert!(m.providers()[1].update.is_none());
    }

    /// An embedded test provider that counts `update` calls.
    struct Embedded {
        name: &'static str,
        updates: Arc<std::sync::atomic::AtomicUsize>,
    }

    impl Provider for Embedded {
        fn name(&self) -> &str {
            self.name
        }
        fn available(&self) -> bool {
            true
        }
        fn update<'a>(
            &'a self,
            _progress: &'a tokio::sync::watch::Sender<yamp_provider::Progress>,
        ) -> BoxFuture<'a, Result<(), yamp_provider::Error>> {
            self.updates
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Box::pin(async { Ok(()) })
        }
        fn search<'a>(
            &'a self,
            _query: &'a str,
            _limit: usize,
        ) -> BoxFuture<'a, Result<Vec<yamp_provider::RemoteTrack>, yamp_provider::Error>> {
            Box::pin(async { Ok(vec![]) })
        }
        fn download<'a>(
            &'a self,
            _track: &'a yamp_provider::RemoteTrack,
            _work_dir: &'a Path,
            _progress: &'a tokio::sync::watch::Sender<yamp_provider::Progress>,
        ) -> BoxFuture<'a, Result<yamp_provider::Download, yamp_provider::Error>> {
            Box::pin(async { Err(yamp_provider::Error::Failed("no".into())) })
        }
    }

    /// An embedded provider named `name` (its `Provider::name` is `calls_itself`).
    fn embedded(
        name: &str,
        calls_itself: &'static str,
        updates: &Arc<std::sync::atomic::AtomicUsize>,
    ) -> EmbeddedProvider {
        let updates = updates.clone();
        let registered = name.to_owned();
        EmbeddedProvider::new(name, move |env: ProviderEnv| async move {
            assert!(
                env.dir.is_dir(),
                "the folder exists before the factory runs"
            );
            assert!(env.dir.ends_with(Path::new("providers").join(registered)));
            Arc::new(Embedded {
                name: calls_itself,
                updates,
            }) as Arc<dyn Provider>
        })
    }

    #[tokio::test]
    async fn embedded_providers_come_first_and_update_at_startup() {
        let dir = tempfile::tempdir().unwrap();
        let updates = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let config = Config {
            providers: vec![entry("ext", "/nonexistent/provider", false)],
            ..Config::default()
        };
        let m = start_providers(&config, dir.path(), vec![embedded("emb", "emb", &updates)])
            .await
            .unwrap();
        let names: Vec<_> = m.providers().into_iter().map(|p| p.name).collect();
        assert_eq!(names, ["emb", "ext"]);
        assert!(dir.path().join("providers/emb").is_dir());
        // The startup update is already running: it is reported as such.
        assert!(m.providers()[0].update.as_ref().unwrap().running);
        for _ in 0..100 {
            if m.providers()[0].update.is_none() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        assert_eq!(m.providers()[0].update, None);
        assert_eq!(updates.load(std::sync::atomic::Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn embedded_names_are_checked() {
        let dir = tempfile::tempdir().unwrap();
        let updates = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let start = |config: Config, embedded: Vec<EmbeddedProvider>| {
            let dir = dir.path().to_path_buf();
            async move {
                match start_providers(&config, &dir, embedded).await {
                    Ok(_) => panic!("accepted"),
                    Err(e) => e.to_string(),
                }
            }
        };
        let clash = Config {
            providers: vec![entry("emb", "x", false)],
            ..Config::default()
        };
        let err = start(clash, vec![embedded("emb", "emb", &updates)]).await;
        assert!(err.contains("already taken"), "{err}");
        let twice = vec![
            embedded("emb", "emb", &updates),
            embedded("emb", "emb", &updates),
        ];
        let err = start(Config::default(), twice).await;
        assert!(err.contains("registered twice"), "{err}");
        let err = start(Config::default(), vec![embedded("Bad", "Bad", &updates)]).await;
        assert!(err.contains("invalid name"), "{err}");
        let err = start(Config::default(), vec![embedded("emb", "other", &updates)]).await;
        assert!(err.contains("calls itself"), "{err}");
        assert_eq!(updates.load(std::sync::atomic::Ordering::SeqCst), 0);
    }
}
