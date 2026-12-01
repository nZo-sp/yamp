//! yamp-audio: decoder → resampler → node pipeline → ring buffer → output.
//!
//! [`Engine`] owns a dedicated thread that decodes, converts and pushes samples into a
//! lock-free ring buffer; an [`Output`] (cpal or null) drains it in real time.

mod decode;
mod engine;
mod node;
pub mod output;
mod resample;
pub mod spectrum;
#[doc(hidden)]
pub mod testutil;

pub use decode::Decoder;
pub use engine::{Engine, EngineEvent, TrackInfo, volume_to_gain};
pub use node::{AudioNode, Pipeline, StreamSpec};
pub use output::{Output, OutputFactory};
pub use resample::Converter;
pub use spectrum::{BANDS, Spectrum};

/// Audio errors.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("cannot open {path}: {source}", path = .0.display(), source = .1)]
    Open(std::path::PathBuf, std::io::Error),
    #[error("decode error: {0}")]
    Decode(String),
    #[error("unsupported stream: {0}")]
    Unsupported(String),
    #[error("audio output error: {0}")]
    Output(String),
    #[error("audio engine thread is gone")]
    EngineGone,
}

pub type Result<T, E = Error> = std::result::Result<T, E>;
