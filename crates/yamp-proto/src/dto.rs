//! Data shapes returned by methods and carried by events.

use serde::{Deserialize, Serialize};

/// Library song id (the `songs.id` row id).
pub type SongId = i64;

/// A library song as clients see it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Song {
    pub id: SongId,
    /// Path relative to the library root, `/`-separated.
    pub path: String,
    pub title: String,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub duration_ms: Option<u64>,
    #[serde(default)]
    pub year: Option<i32>,
    #[serde(default)]
    pub genre: Option<String>,
    /// The file is gone from disk; the song can't be played.
    pub missing: bool,
    /// Sorted, normalized tags.
    pub tags: Vec<String>,
    /// Counted plays (spec 010). Missing in replies from older daemons → `0`.
    #[serde(default)]
    pub play_count: u64,
    /// Last counted play, unix seconds; `None` if never played.
    #[serde(default)]
    pub last_played: Option<i64>,
}

/// Order of `library.songs` (spec 010, P4). Every order ends with the default one, so
/// pages are stable.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SongSort {
    /// Artist (none last), album, title.
    #[default]
    Default,
    /// Last played first; never played songs last.
    Recent,
    /// Most plays first, then last played.
    MostPlayed,
}

/// Result of `library.update_song`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SongEdit {
    pub song: Song,
    /// The change was written into the file's tags. If `false`, it is kept in the library
    /// only (it still survives rescans) and `warning` says why the file wasn't written.
    pub file_written: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
}

/// Result of a best-effort bulk song deletion.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SongDeleteResult {
    pub deleted: Vec<SongId>,
    pub failed: Vec<SongDeleteFailure>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SongDeleteFailure {
    pub id: SongId,
    pub error: String,
}

/// A song with its lyrics (`library.song`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SongDetail {
    #[serde(flatten)]
    pub song: Song,
    pub lyrics: Option<Lyrics>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LyricsFormat {
    Plain,
    Lrc,
}

/// Who wrote the lyrics: the user, or a fetch from LRCLIB (spec 005).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LyricsSource {
    #[default]
    User,
    Lrclib,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Lyrics {
    pub text: String,
    pub format: LyricsFormat,
    /// Missing in replies from older daemons → `user`.
    #[serde(default)]
    pub source: LyricsSource,
    /// Timed lyrics fetched for a different duration: the stamps likely need shifting
    /// (spec 008). Missing in replies from older daemons → `false`.
    #[serde(default)]
    pub needs_sync: bool,
}

/// What `library.fetch_lyrics` did.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FetchResult {
    /// Lyrics were found and stored (`detail.lyrics` has them).
    Found,
    NotFound,
    Instrumental,
    /// The song has lyrics the user wrote; nothing was fetched or changed.
    Kept,
}

/// Result of `library.fetch_lyrics`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LyricsFetch {
    pub result: FetchResult,
    pub detail: SongDetail,
}

/// One page of `library.songs`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SongPage {
    pub songs: Vec<Song>,
    /// Matches before `limit`/`offset`.
    pub total: u64,
}

/// A tag and how many songs carry it (`library.tags`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TagCount {
    pub tag: String,
    pub count: u64,
}

/// Result of `library.rescan`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScanReport {
    pub added: u64,
    pub updated: u64,
    pub moved: u64,
    pub missing: u64,
    pub unchanged: u64,
    pub errors: Vec<ScanError>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScanError {
    pub path: String,
    pub message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PlaybackState {
    Playing,
    Paused,
    Stopped,
}

/// Where `queue.add` puts the songs.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EnqueuePosition {
    /// Right after the current song.
    Next,
    /// At the end of the queue.
    #[default]
    End,
    /// Right after the current song, and jump to it.
    Now,
}

/// Player status (`status`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Status {
    pub state: PlaybackState,
    /// Index of the current song in the queue.
    pub current: Option<usize>,
    pub song: Option<Song>,
    pub position_ms: u64,
    pub duration_ms: Option<u64>,
    /// 0..=100.
    pub volume: u8,
    #[serde(rename = "loop")]
    pub loop_on: bool,
}

/// The play queue (`queue.get`, `queue_changed`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Queue {
    pub current: Option<usize>,
    pub songs: Vec<Song>,
}

/// Full state, sent to every WebSocket client on connect.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Snapshot {
    pub status: Status,
    pub queue: Queue,
    #[serde(default)]
    pub audio: AudioStatus,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioStatus {
    pub devices: Vec<String>,
    pub requested: Option<String>,
    pub active: AudioOutput,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum AudioOutput {
    Device { name: String },
    Default,
    Null,
}

impl Default for AudioStatus {
    fn default() -> Self {
        Self {
            devices: Vec::new(),
            requested: None,
            active: AudioOutput::Null,
        }
    }
}

/// Daemon settings (`settings.get`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Settings {
    pub library_path: String,
    /// Download folder, relative to `library_path`.
    pub downloads_subdir: String,
    /// Volume at startup, 0..=100.
    pub volume: u8,
    /// Look up lyrics (lrclib.net) the first time a song without lyrics plays.
    #[serde(default = "yes")]
    pub lyrics_auto_fetch: bool,
    /// Preferred output device; null means the system default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_device: Option<String>,
    /// Read-only: changing it needs a config edit and a restart.
    pub bind: String,
    /// Read-only: changing it needs a config edit and a restart.
    pub port: u16,
    /// User replacement for the built-in `/llms.txt` agent workflow instructions.
    #[serde(default)]
    pub agent_instruction: String,
}

/// `daemon.info`: identifies a running daemon.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DaemonInfo {
    /// Always [`DAEMON_NAME`].
    pub name: String,
    pub version: String,
    pub pid: u32,
}

/// `DaemonInfo::name` of a yamp daemon.
pub const DAEMON_NAME: &str = "yamp";

/// A download provider (`providers.list`, `providers.install*`, `provider_changed`). The
/// optional fields are provider-specific and omitted when unknown or empty.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ProviderInfo {
    pub name: String,
    /// False if the provider can't work (e.g. `yt-dlp` is not installed).
    pub available: bool,
    /// Where the executable in use comes from (yt-dlp: `managed` or `path`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// The JavaScript runtime found (yt-dlp: `deno`, `node` or `bun`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub js_runtime: Option<String>,
    /// Whether ffmpeg works (absent: the provider doesn't use it).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ffmpeg: Option<bool>,
    /// A note for the user: a failed update, a download in progress, a missing binary.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// Components `providers.install` accepts now (yt-dlp: `ytdlp` when no yt-dlp is usable
    /// and `ffmpeg` when it is missing, each only if a build exists for the platform).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub installable: Vec<String>,
    /// The running or last failed install; absent after a successful one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub install: Option<ProviderInstall>,
}

/// A dependency install started with `providers.install`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ProviderInstall {
    pub component: String,
    pub running: bool,
    /// Bytes of the archive download.
    pub progress: DownloadProgress,
    /// Why it failed (`cancelled` after `providers.install_cancel`); `None` while running.
    pub error: Option<String>,
}

/// A provider search result (`providers.search`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteTrack {
    /// Provider-specific id; pass it to `downloads.add`.
    pub id: String,
    pub title: String,
    pub uploader: Option<String>,
    pub duration_ms: Option<u64>,
    pub url: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DownloadState {
    Queued,
    Running,
    Done,
    Failed,
}

/// Download progress; providers report what they can.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct DownloadProgress {
    /// 0.0..=100.0
    pub percent: Option<f32>,
    pub downloaded_bytes: Option<u64>,
    pub total_bytes: Option<u64>,
    pub speed_bps: Option<u64>,
    pub eta_secs: Option<u64>,
}

/// A download job (`downloads.list`, `downloads.add`, download events).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DownloadJob {
    pub id: u64,
    pub provider: String,
    pub track: RemoteTrack,
    pub state: DownloadState,
    pub progress: DownloadProgress,
    /// When `done`: the file, relative to the library root (`/`-separated), or absolute if
    /// it is outside the library.
    pub path: Option<String>,
    /// When `failed`.
    pub error: Option<String>,
    /// When `failed` for lack of a component the provider can install (e.g. `ffmpeg`);
    /// absent otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub needs: Option<String>,
}

fn yes() -> bool {
    true
}
