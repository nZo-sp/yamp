//! Events pushed to WebSocket clients: `{"event": "<name>", "data": {...}}`.

use serde::{Deserialize, Serialize};

use crate::dto::{
    AudioStatus, DownloadJob, EqState, PlaybackState, PlaylistInfo, ProviderInfo, Queue,
    RecorderStatus, Snapshot, Song,
};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "event", content = "data", rename_all = "snake_case")]
pub enum Event {
    /// Full state; sent on connect and to a client that fell behind.
    Snapshot(Box<Snapshot>),
    AudioDevicesChanged(AudioStatus),
    AudioOutputChanged(AudioStatus),
    StatusChanged {
        state: PlaybackState,
    },
    /// The current song changed or was reloaded.
    TrackChanged {
        index: Option<usize>,
        song: Option<Song>,
        duration_ms: Option<u64>,
    },
    /// Every 500 ms while playing, and after a seek.
    Position {
        position_ms: u64,
    },
    QueueChanged(Queue),
    VolumeChanged {
        volume: u8,
    },
    LoopChanged {
        enabled: bool,
    },
    /// Songs were added, moved, deleted or flagged missing (refetch lists).
    LibraryChanged {},
    /// After a playlist save, rename or delete, or a song deletion that touched a
    /// playlist: every playlist, sorted by name.
    PlaylistsChanged(Vec<PlaylistInfo>),
    /// A song's tags or lyrics changed.
    SongUpdated(Song),
    /// A download was queued, started or progressed (at most 4 per second per job).
    DownloadProgress(Box<DownloadJob>),
    /// A download is done and the library was rescanned; `song` is the new library song
    /// (`None` if the scan didn't pick the file up).
    DownloadFinished {
        job: Box<DownloadJob>,
        song: Option<Song>,
    },
    /// A download failed; `job.error` says why.
    DownloadFailed(Box<DownloadJob>),
    /// A provider install started, progressed (at most 4 per second), finished, failed or
    /// was cancelled; carries the provider's new state.
    ProviderChanged(Box<ProviderInfo>),
    /// A song could not be played, or the audio device failed.
    Error {
        message: String,
    },
    /// Only to a connection that sent `spectrum.subscribe`, never broadcast:
    /// [`crate::SPECTRUM_BANDS`] levels (0..=255 over -70..0 dBFS), log-spaced
    /// 40 Hz–16 kHz (band `i` starts at `40 · 400^(i/64)` Hz). `peaks`: sample peaks of
    /// the left and right channels over the same window, on the same scale (absent from
    /// older daemons).
    Spectrum {
        bands: Vec<u8>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        peaks: Option<[u8; 2]>,
    },
    /// After every `eq.*` change, and when the active profile or the headroom changes.
    EqChanged(Box<EqState>),
    /// The recorder started, paused, resumed or stopped (`message` when it stopped by
    /// itself).
    RecorderState(Box<RecorderStatus>),
    /// About 20 times a second while recording or paused. `left`/`right`: peak since the
    /// last tick on the spectrum scale (0..=255 over -70..0 dBFS; mono: equal).
    RecorderLevel {
        left: u8,
        right: u8,
        elapsed_ms: u64,
        bytes: u64,
        dropped_frames: u64,
    },
    /// Recorder preview playhead (~10 Hz), `null` when the preview ends.
    RecorderPreview {
        position_ms: Option<u64>,
    },
    /// While `recorder.save` runs: `done` of `total` segments written.
    RecorderSaveProgress {
        id: String,
        done: u32,
        total: u32,
    },
    /// `recorder.save` ended. `song_ids`: the library songs of the files written. `error`:
    /// why it stopped early (names the segment); the files already written stay and the
    /// session is not marked saved.
    RecorderSaved {
        id: String,
        song_ids: Vec<i64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
}
