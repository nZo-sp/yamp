//! Events pushed to WebSocket clients: `{"event": "<name>", "data": {...}}`.

use serde::{Deserialize, Serialize};

use crate::dto::{PlaybackState, Queue, Snapshot, Song};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "event", content = "data", rename_all = "snake_case")]
pub enum Event {
    /// Full state; sent on connect and to a client that fell behind.
    Snapshot(Box<Snapshot>),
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
    /// Songs were added, moved or flagged missing (refetch lists).
    LibraryChanged {},
    /// A song's tags or lyrics changed.
    SongUpdated(Song),
    /// A song could not be played, or the audio device failed.
    Error {
        message: String,
    },
}
