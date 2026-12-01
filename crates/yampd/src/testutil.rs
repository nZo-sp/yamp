//! Test fixtures: a daemon (dispatcher, player on a null output, library) over a temp
//! folder of generated WAVs.

use std::path::{Path, PathBuf};
use std::sync::Arc;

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
    let player = yamp_player::spawn(
        PlayerConfig {
            library_root: music,
            volume: config.volume,
            output: OutputKind::Null(StreamSpec::new(48_000, 2)),
        },
        library.clone(),
    )
    .unwrap();
    let settings = SettingsStore::new(
        config,
        dir.path().join("config.toml"),
        dir.path().to_path_buf(),
    );
    let providers = ProviderManager::new(vec![Arc::new(FakeProvider)], PathBuf::new());
    let d = Dispatcher::new(player, library, settings, providers);
    d.rescan().await.unwrap();
    TestDaemon { dir, d }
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
/// download writes `<id>.wav` into the destination folder (id `fail` fails). Ids starting
/// with `tagged` come with [`fake_meta`]; `tagged-ro` also makes the file read-only.
pub struct FakeProvider;

impl Provider for FakeProvider {
    fn name(&self) -> &str {
        "fake"
    }
    fn available(&self) -> bool {
        true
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
        dest_dir: &'a Path,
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
            wav(dest_dir, &name);
            let path = dest_dir.join(name);
            if track.id == "tagged-ro" {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o444)).unwrap();
            }
            let meta = track.id.starts_with("tagged").then(fake_meta);
            Ok(yamp_provider::Download { path, meta })
        })
    }
}
