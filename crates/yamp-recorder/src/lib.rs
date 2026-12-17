//! yamp-recorder (spec 047): recording sessions on disk (24-bit WAV, peaks, session.json)
//! and the recorder service that writes them from a capture.

pub mod export;
pub mod gaps;
pub mod peaks;
pub mod recorder;
pub mod save;
pub mod session;
pub mod wav;
pub mod waveform;

pub use export::TrackMeta;
pub use peaks::{Peak, PeaksWriter};
pub use recorder::{CaptureBackend, CpalBackend, Level, RecState, Recorder, RecorderEvent, Status};
pub use save::SaveJob;
pub use session::{NewSession, Segment, SegmentMeta, Session, SessionState, SessionStore};
pub use wav::WavWriter;
pub use waveform::{ChannelWave, Waveform};

/// Recorder errors.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("i/o error: {0}")]
    Io(#[from] std::io::Error),
    #[error("bad session file: {0}")]
    Json(#[from] serde_json::Error),
    #[error("no such session: {0}")]
    NoSuchSession(String),
    #[error("a recording is already running")]
    AlreadyRecording,
    #[error("not recording")]
    NotRecording,
    #[error("no such source: {0}")]
    NoSuchSource(String),
    #[error("session {0} is being recorded")]
    SessionBusy(String),
    #[error("capture: {0}")]
    Capture(String),
    #[error("export: {0}")]
    Export(String),
    #[error("session {0} has no segments to save")]
    NoSegments(String),
}

pub type Result<T, E = Error> = std::result::Result<T, E>;
