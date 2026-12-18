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
    /// Title, then artist (none last), album.
    Title,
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
    /// Removed from the library: trashed, renamed, or already missing.
    pub deleted: Vec<SongId>,
    pub failed: Vec<SongDeleteFailure>,
    /// Subset of `deleted` whose file could not go to the trash and was renamed to
    /// `*.yamp-deleted` instead.
    #[serde(default)]
    pub renamed: Vec<SongDeleteRenamed>,
}

/// A deleted song whose file was renamed because the OS trash was unavailable.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SongDeleteRenamed {
    pub id: SongId,
    /// New path, relative to the library root.
    pub path: String,
    /// Why the trash failed.
    pub reason: String,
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
    /// The playlist the queue was opened from (spec 050, D3). Left out when unlinked;
    /// missing in replies from older daemons → `None`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub playlist: Option<QueueLink>,
}

/// Playlist id (the `playlists.id` row id).
pub type PlaylistId = i64;

/// The queue's link to a playlist.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueueLink {
    pub id: PlaylistId,
    pub name: String,
    /// The queue's songs differ from the saved playlist (D8).
    pub dirty: bool,
}

/// A playlist's summary (`playlists.list`, `playlists_changed`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlaylistInfo {
    pub id: PlaylistId,
    pub name: String,
    /// Entries, duplicates included.
    pub songs: usize,
    /// Sum of the songs' durations (unknown ones count as 0).
    pub duration_ms: u64,
    /// Last rename or save, unix time in ms.
    pub updated_ms: u64,
}

/// `playlists.get`: the summary and the songs in order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Playlist {
    pub info: PlaylistInfo,
    pub songs: Vec<Song>,
}

/// Full state, sent to every WebSocket client on connect.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Snapshot {
    pub status: Status,
    pub queue: Queue,
    #[serde(default)]
    pub audio: AudioStatus,
    /// Missing in snapshots from older daemons → [`EqState::default`].
    #[serde(default)]
    pub eq: EqState,
    /// Missing in snapshots from older daemons → idle.
    #[serde(default)]
    pub recorder: RecorderStatus,
    /// Sorted by name. Missing in snapshots from older daemons → empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub playlists: Vec<PlaylistInfo>,
}

/// Number of EQ bands (31, 63, 125, 250, 500, 1k, 2k, 4k, 8k, 16k Hz).
pub const EQ_BAND_COUNT: usize = 10;
/// Centre frequencies of the EQ bands, in Hz.
pub const EQ_BAND_FREQS: [f32; EQ_BAND_COUNT] = [
    31.0, 63.0, 125.0, 250.0, 500.0, 1000.0, 2000.0, 4000.0, 8000.0, 16000.0,
];

/// Filter shape of an EQ band.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EqBandType {
    #[default]
    Peaking,
    LowShelf,
    HighShelf,
}

/// One EQ band: gain −12..+12 dB in 0.5 dB steps, Q 0.3..8.0 (checked by the daemon).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct EqBand {
    #[serde(rename = "type")]
    pub kind: EqBandType,
    pub gain_db: f32,
    pub q: f32,
}

impl Default for EqBand {
    fn default() -> Self {
        Self {
            kind: EqBandType::Peaking,
            gain_db: 0.0,
            q: 1.41,
        }
    }
}

/// An EQ curve: preamp (−12..+12 dB) plus exactly [`EQ_BAND_COUNT`] bands.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct EqCurve {
    pub preamp_db: f32,
    pub bands: [EqBand; EQ_BAND_COUNT],
}

/// What an EQ profile applies to.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum EqTarget {
    #[default]
    Default,
    Tag {
        tag: String,
    },
    Song {
        id: SongId,
    },
    /// A built-in genre preset (spec 039); read-only, can be `active`.
    Genre {
        genre: String,
    },
}

/// A built-in genre preset (spec 039). `overridden`: a tag profile named `genre` exists
/// and is used instead.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EqPreset {
    pub genre: String,
    pub curve: EqCurve,
    pub overridden: bool,
}

/// A stored EQ profile; `song` is filled for song targets.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EqProfile {
    pub target: EqTarget,
    pub curve: EqCurve,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub song: Option<Song>,
}

/// The equalizer (`eq.*`, `eq_changed`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EqState {
    /// EQ on/off (the loudness contour is independent).
    pub enabled: bool,
    pub loudness: bool,
    /// Built-in genre presets apply (spec 039).
    #[serde(default = "yes")]
    pub genre_presets: bool,
    /// Default, tags by priority, songs by title.
    pub profiles: Vec<EqProfile>,
    /// All built-in genre presets, in matching order.
    #[serde(default)]
    pub presets: Vec<EqPreset>,
    /// The profile for the loaded song (default when nothing is loaded).
    pub active: EqTarget,
    /// An unsaved curve from `eq.preview` is playing.
    pub preview: bool,
    /// Automatic level change applied now on top of the preamp, in dB (spec 045: the
    /// loudness match within the `reserve_db` reserve; > 0 for some cut curves).
    pub headroom_db: f32,
}

impl Default for EqState {
    fn default() -> Self {
        Self {
            enabled: true,
            loudness: false,
            genre_presets: true,
            profiles: vec![EqProfile {
                target: EqTarget::Default,
                curve: EqCurve::default(),
                song: None,
            }],
            presets: Vec::new(),
            active: EqTarget::Default,
            preview: false,
            headroom_db: 0.0,
        }
    }
}

/// Output devices: the openable list, the stored request and what is really open.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioStatus {
    pub devices: Vec<AudioDevice>,
    /// The stored `output_device`: a device id, or a legacy name. `None` = system default.
    pub requested: Option<String>,
    pub active: AudioOutput,
}

/// An output device: cpal `DeviceId` string (`"<host>:<id>"`) and display name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioDevice {
    pub id: String,
    pub name: String,
}

/// The device the engine really has open.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum AudioOutput {
    /// The requested device.
    Device { id: String, name: String },
    /// The system default (nothing requested, or the requested device is unavailable).
    Default {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
    },
    /// Nothing open.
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
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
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
    /// EQ level reserve in dB (`[audio] reserve_db`, 0..=12): everything plays this much
    /// quieter so boosting EQ curves can keep the flat loudness (spec 045).
    #[serde(default = "default_reserve_db")]
    pub reserve_db: f32,
    /// Read-only: changing it needs a config edit and a restart.
    pub bind: String,
    /// Read-only: changing it needs a config edit and a restart.
    pub port: u16,
    /// User replacement for the built-in `/llms.txt` agent workflow instructions.
    #[serde(default)]
    pub agent_instruction: String,
    /// The saved `[[providers]]` entries (spec 044 E11). Changes apply at the next daemon
    /// start.
    #[serde(default)]
    pub providers: Vec<ProviderEntry>,
    /// The `[[providers]]` entries the daemon started with; a running provider not in it is
    /// built into the daemon (embedded).
    #[serde(default)]
    pub providers_started: Vec<ProviderEntry>,
    /// Whether `settings.set` may change `providers`: only when the daemon listens on a
    /// loopback address. Otherwise the change is refused with `forbidden`.
    #[serde(default)]
    pub providers_editable: bool,
    /// The saved entries differ from the started ones: a daemon restart applies them.
    #[serde(default)]
    pub providers_restart: bool,
}

/// A `[[providers]]` config entry: an external provider program (spec 044).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderEntry {
    /// `[a-z0-9_-]+`, unique.
    pub name: String,
    /// An absolute path, or a bare name looked up in `PATH`.
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    /// Run the provider's `update` in the background at daemon start.
    #[serde(default = "yes")]
    pub auto_update: bool,
}

fn default_reserve_db() -> f32 {
    6.0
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

/// A download provider (`providers.list`, `providers.update`, `provider_changed`). The
/// optional fields are omitted when unknown or empty.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ProviderInfo {
    pub name: String,
    /// False if the provider can't work now (see `message`).
    pub available: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// A note from the provider (why it is unavailable, what it uses).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// The running or last failed update; absent after a successful one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub update: Option<ProviderUpdate>,
}

/// A provider self-update started with `providers.update` (or at daemon start).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ProviderUpdate {
    pub running: bool,
    pub progress: DownloadProgress,
    /// Why it failed (`cancelled` when the daemon stopped it); `None` while running.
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
}

fn yes() -> bool {
    true
}

// ---- Recorder (spec 047) ----

/// What a recorder source captures.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RecorderSourceKind {
    /// What the computer plays (monitor / WASAPI loopback).
    Loopback,
    /// A capture device (line-in, mic).
    Input,
}

/// `recorder.sources` item.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecorderSource {
    pub id: String,
    pub name: String,
    pub kind: RecorderSourceKind,
    /// The source `recorder.start` uses without `source` (the saved one if it exists,
    /// else the loopback of the default output).
    #[serde(default)]
    pub default: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RecorderState {
    #[default]
    Idle,
    Recording,
    Paused,
}

/// `recorder.status`, and the `recorder_state` event.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RecorderStatus {
    pub state: RecorderState,
    /// The session being recorded; when idle, the one the last recording stopped into.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_name: Option<String>,
    pub sample_rate: u32,
    pub channels: u16,
    pub elapsed_ms: u64,
    /// The length limit of this recording (4 h, less at high sample rates).
    pub limit_ms: u64,
    /// Audio bytes written.
    pub bytes: u64,
    pub dropped_frames: u64,
    /// Why the last recording stopped by itself (limit, write error).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

/// On-disk state of a session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RecordingState {
    Recording,
    Stopped,
}

/// Shared metadata of a session, or a segment's overrides (its `tags` are added to the
/// shared ones).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SegmentMeta {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub artist: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub album: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub album_artist: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub year: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub genre: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
}

/// A range of a recording saved as one track.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Segment {
    pub start_ms: u64,
    pub end_ms: u64,
    /// `None`: `Track N` on save.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub overrides: SegmentMeta,
}

/// A recording session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecordingSession {
    pub id: String,
    pub name: String,
    pub source: String,
    pub source_name: String,
    /// Unix time in ms.
    pub created_ms: u64,
    /// While recording: the length so far.
    pub duration_ms: u64,
    pub sample_rate: u32,
    pub channels: u16,
    pub state: RecordingState,
    pub saved: bool,
    pub segments: Vec<Segment>,
    pub shared: SegmentMeta,
}

/// One channel of a [`Waveform`]: per bucket, the min and max sample on the u8 scale
/// (`0` = -1, `128` = 0, `255` = +1).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WaveChannel {
    pub min: Vec<u8>,
    pub max: Vec<u8>,
}

/// `recorder.waveform`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Waveform {
    /// The range covered (clamped to the recording).
    pub from_ms: u64,
    pub to_ms: u64,
    pub duration_ms: u64,
    pub channels: Vec<WaveChannel>,
}
