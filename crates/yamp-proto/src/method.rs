//! Every daemon operation (D2). REST routes and WebSocket requests both turn into a
//! [`Method`]; names mirror the REST routes.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::dto::{
    EnqueuePosition, EqCurve, EqTarget, LyricsFormat, PlaylistId, ProviderEntry, Segment,
    SegmentMeta, SongId, SongSort,
};
use crate::error::{ApiError, ErrorCode};

/// A method call. On the wire: `{"method": "<name>", "params": {...}}`. Methods without
/// params are empty struct variants, so `params` is always an object (or left out).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "method", content = "params", deny_unknown_fields)]
pub enum Method {
    /// `GET /status`
    #[serde(rename = "status")]
    Status {},
    /// `POST /player/play`. With `tags`, the queue is replaced by the shuffled matches.
    #[serde(rename = "player.play")]
    Play {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tags: Option<String>,
    },
    /// `POST /player/play-songs`: replace the queue with these IDs in order and play.
    #[serde(rename = "player.play_songs")]
    PlaySongs { songs: Vec<SongId> },
    #[serde(rename = "player.pause")]
    Pause {},
    #[serde(rename = "player.toggle")]
    Toggle {},
    #[serde(rename = "player.stop")]
    Stop {},
    #[serde(rename = "player.next")]
    Next {},
    #[serde(rename = "player.prev")]
    Prev {},
    #[serde(rename = "player.seek")]
    Seek { position_ms: u64 },
    /// 0..=100.
    #[serde(rename = "player.volume")]
    Volume { volume: u8 },
    /// No `enabled` toggles.
    #[serde(rename = "player.loop")]
    Loop {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        enabled: Option<bool>,
    },
    /// `POST /player/jump`: play the queue entry at `index`.
    #[serde(rename = "player.jump")]
    Jump { index: usize },
    /// `GET /queue`
    #[serde(rename = "queue.get")]
    QueueGet {},
    /// `POST /queue`: exactly one of `songs` / `tags`.
    #[serde(rename = "queue.add")]
    QueueAdd {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        songs: Option<Vec<SongId>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tags: Option<String>,
        #[serde(default)]
        position: EnqueuePosition,
    },
    /// `DELETE /queue`
    #[serde(rename = "queue.clear")]
    QueueClear {},
    /// `DELETE /queue/{index}` or `POST /queue/remove {indices}`: exactly one of
    /// `index` / `indices`. The entries go in one step; removing the current entry plays
    /// the first remaining one after it (or stops at the end).
    #[serde(rename = "queue.remove")]
    QueueRemove {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        index: Option<usize>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        indices: Option<Vec<usize>>,
    },
    /// `POST /queue/move`: move the entry at `from` to `to`; the current song stays
    /// current.
    #[serde(rename = "queue.move")]
    QueueMove { from: usize, to: usize },
    /// `POST /queue/shuffle`: shuffle the queue while keeping the current song at its index.
    #[serde(rename = "queue.shuffle")]
    QueueShuffle {},
    /// `GET /playlists`: every playlist, sorted by name.
    #[serde(rename = "playlists.list")]
    PlaylistsList {},
    /// `GET /playlists/{id}`: the playlist with its songs.
    #[serde(rename = "playlists.get")]
    PlaylistsGet { id: PlaylistId },
    /// `POST /playlists/{id}/open`: replaces the queue with the playlist, links the queue
    /// to it and plays the first playable song. Returns the queue.
    #[serde(rename = "playlists.open")]
    PlaylistsOpen { id: PlaylistId },
    /// `POST /playlists/{id}/append`: adds the playlist's songs to the end of the queue;
    /// the link is unchanged. Returns the queue.
    #[serde(rename = "playlists.append")]
    PlaylistsAppend { id: PlaylistId },
    /// `POST /playlists/save`: without `name`, overwrites the linked playlist with the
    /// queue (`invalid_params` when unlinked); with `name`, saves the queue as a new
    /// playlist and links the queue to it. An empty queue is `invalid_params`.
    #[serde(rename = "playlists.save")]
    PlaylistsSave {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
    },
    /// `POST /playlists/{id}/rename`.
    #[serde(rename = "playlists.rename")]
    PlaylistsRename { id: PlaylistId, name: String },
    /// `DELETE /playlists/{id}`: unlinks the queue if it was linked to it.
    #[serde(rename = "playlists.delete")]
    PlaylistsDelete { id: PlaylistId },
    /// `GET /library/songs`: `q` searches title/artist/album/path, `tags` is a tag
    /// expression, `played` keeps played (`true`) or never played (`false`) songs.
    #[serde(rename = "library.songs")]
    Songs {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        q: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tags: Option<String>,
        #[serde(default, skip_serializing_if = "is_default")]
        sort: SongSort,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        played: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        limit: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        offset: Option<u32>,
    },
    /// `GET /library/songs/{id}`
    #[serde(rename = "library.song")]
    Song { id: SongId },
    /// `PUT /library/songs/{id}/tags`
    #[serde(rename = "library.set_tags")]
    SetTags { id: SongId, tags: Vec<String> },
    /// `POST /library/songs/{id}/tags/{tag}`
    #[serde(rename = "library.add_tag")]
    AddTag { id: SongId, tag: String },
    /// `DELETE /library/songs/{id}/tags/{tag}`
    #[serde(rename = "library.remove_tag")]
    RemoveTag { id: SongId, tag: String },
    /// `PUT /library/songs/{id}/lyrics`. Blank text deletes the lyrics.
    #[serde(rename = "library.set_lyrics")]
    SetLyrics {
        id: SongId,
        text: String,
        #[serde(default = "plain")]
        format: LyricsFormat,
    },
    /// `POST /library/songs/{id}/lyrics/fetch`: looks the lyrics up now (LRCLIB), ignoring
    /// an earlier check and `lyrics_auto_fetch`. Lyrics the user wrote are kept.
    #[serde(rename = "library.fetch_lyrics")]
    FetchLyrics { id: SongId },
    /// `POST /library/songs/{id}/lyrics/synced`: clears the lyrics' needs-sync flag,
    /// keeping text and source. `not_found` when the song has no lyrics.
    #[serde(rename = "library.mark_lyrics_synced")]
    MarkLyricsSynced { id: SongId },
    /// `PATCH /library/songs/{id}`: only the given fields change; `""` (year `0`) clears
    /// a field, the title can't be cleared. Written into the file when possible, else
    /// kept as a library-only override (see [`crate::dto::SongEdit`]).
    #[serde(rename = "library.update_song")]
    UpdateSong {
        id: SongId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        artist: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        album: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        year: Option<i32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        genre: Option<String>,
    },
    /// `DELETE /library/songs/{id}`: moves the file to the OS trash (else renames it to
    /// `*.yamp-deleted`) and removes the library row.
    #[serde(rename = "library.delete_song")]
    DeleteSong { id: SongId },
    /// `POST /library/songs/delete`: best-effort removal of all listed songs.
    #[serde(rename = "library.delete_songs")]
    DeleteSongs { ids: Vec<SongId> },
    /// `POST /library/songs/{id}/plays/reset`: deletes the song's play history.
    #[serde(rename = "library.reset_plays")]
    ResetPlays { id: SongId },
    /// `GET /library/tags`
    #[serde(rename = "library.tags")]
    Tags {},
    /// `POST /library/rescan`
    #[serde(rename = "library.rescan")]
    Rescan {},
    /// `GET /settings`
    #[serde(rename = "settings.get")]
    SettingsGet {},
    /// `PUT /settings`: only the given fields change.
    #[serde(rename = "settings.set")]
    SettingsSet {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        library_path: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        downloads_subdir: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        volume: Option<u8>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        lyrics_auto_fetch: Option<bool>,
        /// Absent = unchanged; `null` = system default; a string = that device.
        #[serde(
            default,
            deserialize_with = "nullable",
            skip_serializing_if = "Option::is_none"
        )]
        output_device: Option<Option<String>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        agent_instruction: Option<String>,
        /// EQ level reserve in dB, 0..=12; applied at once.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reserve_db: Option<f32>,
        /// Replaces every saved `[[providers]]` entry; applies at the next daemon start.
        /// `forbidden` unless `Settings::providers_editable`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        providers: Option<Vec<ProviderEntry>>,
    },
    #[serde(rename = "audio.devices")]
    AudioDevices {},
    #[serde(rename = "audio.set_device")]
    AudioSetDevice {
        /// A device id from `audio.devices`; `None` = system default.
        #[serde(default)]
        id: Option<String>,
    },
    /// `GET /providers`
    #[serde(rename = "providers.list")]
    Providers {},
    /// `GET /providers/{name}/search`
    #[serde(rename = "providers.search")]
    ProviderSearch {
        name: String,
        q: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        limit: Option<u32>,
    },
    /// `POST /providers/{name}/update`: start the provider's self-update in the
    /// background. Returns the `ProviderInfo`; progress comes as `provider_changed` events.
    /// A running update is returned as is; updates can't be cancelled.
    #[serde(rename = "providers.update")]
    ProviderUpdate { name: String },
    /// `GET /downloads`: every job, oldest first.
    #[serde(rename = "downloads.list")]
    Downloads {},
    /// `POST /downloads`: queue a download (returns the existing job if this track is
    /// already queued or running, or done and its file still exists). With `enqueue`, the
    /// song is added to the queue at that position once it is in the library (at once for
    /// a done job).
    #[serde(rename = "downloads.add")]
    DownloadAdd {
        provider: String,
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        enqueue: Option<EnqueuePosition>,
    },
    /// `GET /daemon`: name, version and pid of the daemon (used to detect it).
    #[serde(rename = "daemon.info")]
    DaemonInfo {},
    /// `POST /daemon/shutdown`: replies `{}`, then the daemon shuts down gracefully.
    #[serde(rename = "daemon.shutdown")]
    DaemonShutdown {},
    /// WebSocket only: send this connection `spectrum` events at `fps` frames per second
    /// while playing (`0` = off, max [`SPECTRUM_MAX_FPS`]). Replies `{}`.
    #[serde(rename = "spectrum.subscribe")]
    SpectrumSubscribe { fps: u32 },
    /// `GET /eq`: the equalizer state.
    #[serde(rename = "eq.get")]
    EqGet {},
    /// `POST /eq/save`: create or replace a profile; ends a preview.
    #[serde(rename = "eq.save")]
    EqSave { target: EqTarget, curve: EqCurve },
    /// `POST /eq/delete`: delete a profile (not the default).
    #[serde(rename = "eq.delete")]
    EqDelete { target: EqTarget },
    /// `POST /eq/reorder`: the tag profile priority order; lists every tag profile once.
    #[serde(rename = "eq.reorder")]
    EqReorder { tags: Vec<String> },
    /// `PUT /eq`: only the given switches change.
    #[serde(rename = "eq.set")]
    EqSet {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        enabled: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        loudness: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        genre_presets: Option<bool>,
    },
    /// WebSocket only: play an unsaved curve until a save, `null`, a track change or this
    /// connection's close.
    #[serde(rename = "eq.preview")]
    EqPreview { curve: Option<EqCurve> },
    /// `GET /recorder/sources`: recordable sources, loopback first.
    #[serde(rename = "recorder.sources")]
    RecorderSources {},
    /// `GET /recorder`: the recorder status.
    #[serde(rename = "recorder.status")]
    RecorderStatus {},
    /// `POST /recorder/start`: record `source` (default: the saved or default source)
    /// into a new session. Returns the status.
    #[serde(rename = "recorder.start")]
    RecorderStart {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        source: Option<String>,
    },
    /// `POST /recorder/pause`. Returns the status.
    #[serde(rename = "recorder.pause")]
    RecorderPause {},
    /// `POST /recorder/resume`. Returns the status.
    #[serde(rename = "recorder.resume")]
    RecorderResume {},
    /// `POST /recorder/stop`: returns the stopped session.
    #[serde(rename = "recorder.stop")]
    RecorderStop {},
    /// `GET /recorder/sessions`: unsaved first, then newest first.
    #[serde(rename = "recorder.sessions")]
    RecorderSessions {},
    /// `GET /recorder/sessions/{id}`.
    #[serde(rename = "recorder.session")]
    RecorderSession { id: String },
    /// `PUT /recorder/sessions/{id}`: only the given fields change. Returns the session.
    #[serde(rename = "recorder.update")]
    RecorderUpdate {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        segments: Option<Vec<Segment>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        shared: Option<SegmentMeta>,
    },
    /// `GET /recorder/sessions/{id}/waveform`: min/max per bucket and channel between
    /// `from_ms` and `to_ms` (default: the end), `buckets` 1..=4096.
    #[serde(rename = "recorder.waveform")]
    RecorderWaveform {
        id: String,
        #[serde(default, skip_serializing_if = "is_default")]
        from_ms: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        to_ms: Option<u64>,
        buckets: u32,
    },
    /// `GET /recorder/sessions/{id}/gaps`: proposed segments, split in the middle of every
    /// run below `threshold_db` (default -50) lasting at least `min_gap_ms` (default 1500),
    /// leading/trailing silence trimmed.
    #[serde(rename = "recorder.detect_gaps")]
    RecorderDetectGaps {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        threshold_db: Option<f32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        min_gap_ms: Option<u64>,
    },
    /// `POST /recorder/sessions/{id}/preview`: plays `[from_ms, to_ms)` (default: to the
    /// end) of the recording through the player; the queue track is paused and reloaded
    /// at its position afterwards. Refused while recording (`already_recording`).
    #[serde(rename = "recorder.preview")]
    RecorderPreview {
        id: String,
        #[serde(default, skip_serializing_if = "is_default")]
        from_ms: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        to_ms: Option<u64>,
    },
    /// `POST /recorder/preview/stop`: ends the preview (no-op without one).
    #[serde(rename = "recorder.preview_stop")]
    RecorderPreviewStop {},
    /// `POST /recorder/sessions/{id}/save`: exports every segment to the library in the
    /// background (`recorder_save_progress`, then `recorder_saved`).
    #[serde(rename = "recorder.save")]
    RecorderSave { id: String },
    /// `DELETE /recorder/sessions/{id}`: deletes the session and its files.
    #[serde(rename = "recorder.delete")]
    RecorderDelete { id: String },
}

/// Highest rate accepted by `spectrum.subscribe`.
pub const SPECTRUM_MAX_FPS: u32 = 30;
/// Bands in a `spectrum` event.
pub const SPECTRUM_BANDS: usize = 64;

impl Method {
    /// Methods served only over the WebSocket (no REST route).
    pub fn ws_only(name: &str) -> bool {
        matches!(name, "spectrum.subscribe" | "eq.preview")
    }
}

fn is_default<T: Default + PartialEq>(v: &T) -> bool {
    *v == T::default()
}

/// A present field, `null` included, is `Some`; with `default`, an absent one stays `None`
/// (plain `Option<Option<T>>` would read `null` as absent).
fn nullable<'de, D, T>(d: D) -> Result<Option<Option<T>>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(d).map(Some)
}

fn plain() -> LyricsFormat {
    LyricsFormat::Plain
}

/// Every method name, in declaration order.
pub const METHOD_NAMES: &[&str] = &[
    "status",
    "player.play",
    "player.play_songs",
    "player.pause",
    "player.toggle",
    "player.stop",
    "player.next",
    "player.prev",
    "player.seek",
    "player.volume",
    "player.loop",
    "player.jump",
    "queue.get",
    "queue.add",
    "queue.clear",
    "queue.remove",
    "queue.move",
    "queue.shuffle",
    "playlists.list",
    "playlists.get",
    "playlists.open",
    "playlists.append",
    "playlists.save",
    "playlists.rename",
    "playlists.delete",
    "library.songs",
    "library.song",
    "library.set_tags",
    "library.add_tag",
    "library.remove_tag",
    "library.set_lyrics",
    "library.fetch_lyrics",
    "library.mark_lyrics_synced",
    "library.update_song",
    "library.delete_song",
    "library.delete_songs",
    "library.reset_plays",
    "library.tags",
    "library.rescan",
    "settings.get",
    "settings.set",
    "audio.devices",
    "audio.set_device",
    "providers.list",
    "providers.search",
    "providers.update",
    "downloads.list",
    "downloads.add",
    "daemon.info",
    "daemon.shutdown",
    "spectrum.subscribe",
    "eq.get",
    "eq.save",
    "eq.delete",
    "eq.reorder",
    "eq.set",
    "eq.preview",
    "recorder.sources",
    "recorder.status",
    "recorder.start",
    "recorder.pause",
    "recorder.resume",
    "recorder.stop",
    "recorder.sessions",
    "recorder.session",
    "recorder.update",
    "recorder.waveform",
    "recorder.detect_gaps",
    "recorder.preview",
    "recorder.preview_stop",
    "recorder.save",
    "recorder.delete",
];

impl Method {
    /// Builds a method from its name and params; missing or `null` params mean `{}`.
    pub fn from_parts(name: &str, params: Value) -> Result<Self, ApiError> {
        if !METHOD_NAMES.contains(&name) {
            return Err(ApiError::new(
                ErrorCode::UnknownMethod,
                format!("unknown method {name:?}"),
            ));
        }
        let params = match params {
            Value::Null => Value::Object(Default::default()),
            p => p,
        };
        let call = serde_json::json!({ "method": name, "params": params });
        serde_json::from_value(call).map_err(|e| ApiError::invalid_params(format!("{name}: {e}")))
    }

    /// The wire name, e.g. `"player.play"`.
    pub fn name(&self) -> &'static str {
        let v = serde_json::to_value(self).expect("methods always serialize");
        let name = v["method"].as_str().unwrap_or_default();
        METHOD_NAMES
            .iter()
            .find(|n| **n == name)
            .expect("METHOD_NAMES lists every method")
    }

    /// The params object (always an object).
    pub fn params(&self) -> Value {
        let mut v = serde_json::to_value(self).expect("methods always serialize");
        v["params"].take()
    }
}
