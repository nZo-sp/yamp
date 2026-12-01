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
    /// The file is gone from disk; the song can't be played.
    pub missing: bool,
    /// Sorted, normalized tags.
    pub tags: Vec<String>,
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Lyrics {
    pub text: String,
    pub format: LyricsFormat,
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
}

/// Daemon settings (`settings.get`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Settings {
    pub library_path: String,
    /// Download folder, relative to `library_path`.
    pub downloads_subdir: String,
    /// Volume at startup, 0..=100.
    pub volume: u8,
    /// Read-only: changing it needs a config edit and a restart.
    pub bind: String,
    /// Read-only: changing it needs a config edit and a restart.
    pub port: u16,
}
