//! Test fixtures: a daemon (dispatcher, player on a null output, library) over a temp
//! folder of generated WAVs.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use yamp_audio::StreamSpec;
use yamp_audio::testutil::write_wav;
use yamp_library::{Library, LibraryHandle};
use yamp_player::{OutputKind, PlayerConfig};
use yamp_provider::{BoxFuture, Progress, Provider, ProviderManager, RemoteTrack};

use crate::config::Config;
use crate::dispatch::Dispatcher;
use crate::settings::SettingsStore;

pub struct TestDaemon {
    /// Holds `music/`, `lib.db` and `config.toml`.
    pub dir: tempfile::TempDir,
    pub d: Dispatcher,
    /// The LRCLIB stand-in the dispatcher talks to.
    pub lrclib: LrclibStub,
    /// The recorder's capture: `push` feeds samples.
    pub capture: yamp_recorder::recorder::fake::FakeBackend,
}

/// A local LRCLIB stand-in. Every `/api/get` and `/api/search` answers with `reply`
/// (`/api/search` wraps a record in a list; a 404 reply gives `[]`), and counts the request.
#[derive(Clone)]
pub struct LrclibStub {
    /// Status, record, and "search only" (`/api/get` answers 404).
    state: Arc<Mutex<(u16, serde_json::Value, bool)>>,
    hits: Arc<std::sync::atomic::AtomicUsize>,
    pub url: String,
}

impl LrclibStub {
    pub async fn start() -> Self {
        use axum::extract::State;
        use axum::http::StatusCode;
        type St = (
            Arc<Mutex<(u16, serde_json::Value, bool)>>,
            Arc<std::sync::atomic::AtomicUsize>,
        );
        async fn get(State((s, n)): State<St>) -> (StatusCode, axum::Json<serde_json::Value>) {
            n.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let (code, body, search_only) = s.lock().unwrap().clone();
            if search_only {
                return (StatusCode::NOT_FOUND, axum::Json(serde_json::json!({})));
            }
            (StatusCode::from_u16(code).unwrap(), axum::Json(body))
        }
        async fn search(State((s, n)): State<St>) -> (StatusCode, axum::Json<serde_json::Value>) {
            n.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let (code, body, _) = s.lock().unwrap().clone();
            match code {
                200 => (StatusCode::OK, axum::Json(serde_json::json!([body]))),
                404 => (StatusCode::OK, axum::Json(serde_json::json!([]))),
                c => (StatusCode::from_u16(c).unwrap(), axum::Json(body)),
            }
        }
        let state: Arc<Mutex<(u16, serde_json::Value, bool)>> =
            Arc::new(Mutex::new((404, serde_json::json!({}), false)));
        let hits = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let app = axum::Router::new()
            .route("/api/get", axum::routing::get(get))
            .route("/api/search", axum::routing::get(search))
            .with_state((state.clone(), hits.clone()));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/api", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        Self { state, hits, url }
    }

    /// Sets the answer: an HTTP status and the record (for 200).
    pub fn reply(&self, status: u16, body: serde_json::Value) {
        *self.state.lock().unwrap() = (status, body, false);
    }

    /// `/api/get` misses (404); `/api/search` returns `[record]`.
    pub fn reply_search_only(&self, record: serde_json::Value) {
        *self.state.lock().unwrap() = (200, record, true);
    }

    /// Requests seen so far (`get` + `search`).
    pub fn hits(&self) -> usize {
        self.hits.load(std::sync::atomic::Ordering::SeqCst)
    }
}

/// Writes a 30 s WAV at `dir/name` (creating parent dirs).
pub fn wav(dir: &Path, name: &str) {
    let path = dir.join(name);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    // Long enough that no song ends during a test. The length varies with the name so
    // files hash differently (equal hashes look like moves to the scanner).
    let salt: u32 = name.bytes().map(u32::from).sum();
    write_wav(&path, 8_000, 1, 8_000 * 30 + salt);
}

/// A daemon whose library (already scanned) holds `songs` (paths under `music/`).
pub async fn daemon(songs: &[&str]) -> TestDaemon {
    let dir = tempfile::tempdir().unwrap();
    let music = dir.path().join("music");
    std::fs::create_dir(&music).unwrap();
    for s in songs {
        wav(&music, s);
    }
    let config = Config {
        library_path: music.clone(),
        db_path: dir.path().join("lib.db"),
        ..Config::default()
    };
    let library = LibraryHandle::spawn(Library::open(&config.db_path).unwrap()).unwrap();
    let eq = crate::eq::EqRuntime::new();
    let player = yamp_player::spawn(
        PlayerConfig {
            library_root: music,
            volume: config.volume,
            reserve_db: config.audio.reserve_db,
            output: OutputKind::Null(StreamSpec::new(48_000, 2)),
            eq: Some(eq.resolver(library.clone())),
        },
        library.clone(),
    )
    .unwrap();
    let settings = SettingsStore::new(
        config,
        dir.path().join("config.toml"),
        dir.path().to_path_buf(),
    );
    let providers = ProviderManager::new(
        vec![Arc::new(FakeProvider)],
        PathBuf::new(),
        dir.path().join("work"),
    );
    let lrclib = LrclibStub::start().await;
    let lyrics = yamp_provider::lyrics::Lrclib::new(lrclib.url.clone());
    let capture = yamp_recorder::recorder::fake::FakeBackend::default();
    let d = Dispatcher::new(
        player,
        library,
        settings,
        providers,
        lyrics,
        eq,
        dir.path().join("recordings"),
        Box::new(capture.clone()),
    );
    d.set_trash(fake_trash);
    d.rescan().await.unwrap();
    TestDaemon {
        dir,
        d,
        lrclib,
        capture,
    }
}

/// Stand-in for the OS trash: removes the file, so tests never touch the user's trash.
pub fn fake_trash(path: &Path) -> Result<(), String> {
    std::fs::remove_file(path).map_err(|e| e.to_string())
}

/// The metadata `fake` resolves for `tagged*` ids.
pub fn fake_meta() -> yamp_provider::TrackMeta {
    yamp_provider::TrackMeta {
        title: "Fresh Title".into(),
        artist: Some("Fresh Artist".into()),
        album: Some("Fresh Album".into()),
        year: Some(2001),
    }
}

/// Provider `fake`: search returns `limit` tracks `<query>0..` (query `fail` fails);
/// download writes `<id>.wav` into its work folder (id `fail` fails). Ids starting
/// with `tagged` come with [`fake_meta`]; `tagged-ro` also makes the file read-only.
/// Version `1.0`, message `note`; `update` reports 100 % and succeeds.
pub struct FakeProvider;

impl Provider for FakeProvider {
    fn name(&self) -> &str {
        "fake"
    }
    fn available(&self) -> bool {
        true
    }
    fn status(&self) -> yamp_provider::ProviderStatus {
        yamp_provider::ProviderStatus {
            version: Some("1.0".into()),
            message: Some("note".into()),
        }
    }
    fn update<'a>(
        &'a self,
        progress: &'a tokio::sync::watch::Sender<Progress>,
    ) -> BoxFuture<'a, Result<(), yamp_provider::Error>> {
        Box::pin(async move {
            progress.send_replace(Progress {
                percent: Some(100.0),
                ..Default::default()
            });
            Ok(())
        })
    }
    fn search<'a>(
        &'a self,
        query: &'a str,
        limit: usize,
    ) -> BoxFuture<'a, Result<Vec<RemoteTrack>, yamp_provider::Error>> {
        Box::pin(async move {
            if query == "fail" {
                return Err(yamp_provider::Error::Failed("fake search failure".into()));
            }
            Ok((0..limit)
                .map(|i| RemoteTrack::from_id(format!("{query}{i}")))
                .collect())
        })
    }
    fn download<'a>(
        &'a self,
        track: &'a RemoteTrack,
        work_dir: &'a Path,
        progress: &'a tokio::sync::watch::Sender<Progress>,
    ) -> BoxFuture<'a, Result<yamp_provider::Download, yamp_provider::Error>> {
        Box::pin(async move {
            if track.id == "fail" {
                return Err(yamp_provider::Error::Failed("fake failure".into()));
            }
            progress.send_replace(Progress {
                percent: Some(100.0),
                ..Default::default()
            });
            let name = format!("{}.wav", track.id);
            wav(work_dir, &name);
            let path = work_dir.join(name);
            if track.id == "tagged-ro" {
                #[cfg(unix)]
                use std::os::unix::fs::PermissionsExt;
                #[cfg(unix)]
                std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o444)).unwrap();
            }
            let meta = track.id.starts_with("tagged").then(fake_meta);
            Ok(yamp_provider::Download { path, meta })
        })
    }
}
