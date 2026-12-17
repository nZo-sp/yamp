//! yamp-provider: download providers (D11) and the [`ProviderManager`] that runs their
//! download jobs.
//!
//! The crate knows nothing about the library or the wire format: a finished job reports the
//! file path in [`Event::Finished`] and the daemon adds it to the library.

pub mod contract;
pub mod external;
pub mod lyrics;
mod manager;
mod workdir;

use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;

use tokio::sync::watch;

pub use external::{ExternalConfig, ExternalProvider};
pub use manager::{DownloadJob, Event, JobId, JobState, ProviderInfo, ProviderManager, Update};

/// Provider-specific details for `providers.list`; every field is optional.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProviderStatus {
    pub version: Option<String>,
    /// A human-readable note: a failed update, a missing tool.
    pub message: Option<String>,
}

/// A boxed, `Send` future (keeps [`Provider`] dyn-compatible).
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// A track found by a provider search.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteTrack {
    /// Provider-specific id.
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
    /// A request the provider can't act on (e.g. it cannot update).
    #[error("{0}")]
    Invalid(String),
    #[error("{0}")]
    Failed(String),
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
    /// Updates the provider itself (spec 044), reporting to `progress`. Dropping the
    /// future cancels it.
    fn update<'a>(
        &'a self,
        _progress: &'a watch::Sender<Progress>,
    ) -> BoxFuture<'a, Result<(), Error>> {
        Box::pin(async move { Err(Error::Invalid(format!("{}: cannot update", self.name()))) })
    }
    fn search<'a>(
        &'a self,
        query: &'a str,
        limit: usize,
    ) -> BoxFuture<'a, Result<Vec<RemoteTrack>, Error>>;
    /// Downloads `track` into `work_dir` and returns the file's path (inside `work_dir`)
    /// and resolved metadata. Progress goes to `progress`. `work_dir` is a fresh empty
    /// folder outside the library, so work files (partial downloads, temporaries) can go
    /// there freely: the manager moves the returned file into the downloads folder, then
    /// removes `work_dir` with whatever is left in it.
    fn download<'a>(
        &'a self,
        track: &'a RemoteTrack,
        work_dir: &'a Path,
        progress: &'a watch::Sender<Progress>,
    ) -> BoxFuture<'a, Result<Download, Error>>;
}
