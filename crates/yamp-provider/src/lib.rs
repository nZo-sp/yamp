//! yamp-provider: download providers (D11) and the [`ProviderManager`] that runs their
//! download jobs.
//!
//! The crate knows nothing about the library or the wire format: a finished job reports the
//! file path in [`Event::Finished`] and the daemon adds it to the library.

pub mod lyrics;
mod manager;
pub mod ytdlp;

use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;

use tokio::sync::watch;

pub use manager::{DownloadJob, Event, Install, JobId, JobState, ProviderInfo, ProviderManager};

/// Provider-specific details for `providers.list`; every field is optional.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProviderStatus {
    /// Where the executable comes from (yt-dlp: `managed` or `path`).
    pub source: Option<String>,
    pub version: Option<String>,
    /// The JavaScript runtime found for the provider (yt-dlp: `deno`, `node`, `bun`).
    pub js_runtime: Option<String>,
    /// Whether ffmpeg works (`None`: the provider doesn't use it).
    pub ffmpeg: Option<bool>,
    /// A human-readable note: a failed update, a download in progress, a missing binary.
    pub message: Option<String>,
    /// Components [`Provider::install`] can install now (yt-dlp: `ffmpeg` when missing).
    pub installable: Vec<String>,
}

/// A boxed, `Send` future (keeps [`Provider`] dyn-compatible).
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// A track found by a provider search.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteTrack {
    /// Provider-specific id (for yt-dlp: the video id).
    pub id: String,
    pub title: String,
    pub uploader: Option<String>,
    pub duration_ms: Option<u64>,
    pub url: Option<String>,
}

impl RemoteTrack {
    /// A track known only by its id (download requested without a prior search).
    pub fn from_id(id: impl Into<String>) -> Self {
        let id = id.into();
        Self {
            title: id.clone(),
            id,
            uploader: None,
            duration_ms: None,
            url: None,
        }
    }
}

/// Metadata a provider resolved for a downloaded track (the daemon writes it into the
/// file's tags). Text fields are trimmed and never empty.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TrackMeta {
    pub title: String,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub year: Option<i32>,
}

/// A finished download.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Download {
    pub path: PathBuf,
    /// Metadata the provider resolved, if any (the daemon writes it into the file's tags).
    pub meta: Option<TrackMeta>,
}

/// Download progress; every field is optional because providers report what they can.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Progress {
    /// 0.0..=100.0
    pub percent: Option<f32>,
    pub downloaded_bytes: Option<u64>,
    pub total_bytes: Option<u64>,
    pub speed_bps: Option<u64>,
    pub eta_secs: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    #[error("unknown provider: {0}")]
    UnknownProvider(String),
    #[error("provider {0} is not available")]
    Unavailable(String),
    /// A request the provider can't act on (e.g. nothing to install).
    #[error("{0}")]
    Invalid(String),
    #[error("{0}")]
    Failed(String),
    /// Failed because `component` is missing; installing it (one of the provider's
    /// installable components) may fix it (spec 026 WMD8).
    #[error("{message}")]
    Needs { component: String, message: String },
}

/// A source of downloadable tracks.
///
/// `download` futures must clean up (kill child processes) when dropped: the manager drops
/// them on [`ProviderManager::shutdown`].
pub trait Provider: Send + Sync + 'static {
    fn name(&self) -> &str;
    /// Whether the provider can work at all (e.g. its binary was found).
    fn available(&self) -> bool;
    /// Details for status displays; may change while the daemon runs.
    fn status(&self) -> ProviderStatus {
        ProviderStatus::default()
    }
    /// Installs `component` (one of `status().installable`), reporting to `progress`. Only
    /// on an explicit user request (spec 023, M8). Dropping the future cancels it.
    fn install<'a>(
        &'a self,
        component: &'a str,
        _progress: &'a watch::Sender<Progress>,
    ) -> BoxFuture<'a, Result<(), Error>> {
        Box::pin(async move {
            Err(Error::Invalid(format!(
                "{}: nothing to install ({component})",
                self.name()
            )))
        })
    }
    fn search<'a>(
        &'a self,
        query: &'a str,
        limit: usize,
    ) -> BoxFuture<'a, Result<Vec<RemoteTrack>, Error>>;
    /// Downloads `track` into `dest_dir` (created by the manager) and returns the file path
    /// and resolved metadata. Progress goes to `progress`.
    fn download<'a>(
        &'a self,
        track: &'a RemoteTrack,
        dest_dir: &'a Path,
        progress: &'a watch::Sender<Progress>,
    ) -> BoxFuture<'a, Result<Download, Error>>;
}
