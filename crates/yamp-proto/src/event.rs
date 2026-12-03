//! Events pushed to WebSocket clients: `{"event": "<name>", "data": {...}}`.

use serde::{Deserialize, Serialize};

use crate::dto::{AudioStatus, DownloadJob, PlaybackState, ProviderInfo, Queue, Snapshot, Song};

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
    /// 40 Hz–16 kHz (band `i` starts at `40 · 400^(i/64)` Hz).
    Spectrum {
        bands: Vec<u8>,
    },
}
