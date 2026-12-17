//! [`ExternalProvider`]: a [`Provider`] backed by an executable that follows the contract
//! in [`crate::contract`] (spec 044). Each operation runs the executable once.

#[cfg(windows)]
mod job;
mod process;

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::RwLock;
use std::time::Duration;

use tokio::sync::watch;

use crate::contract::{self, DownloadResult, InfoResult, SearchResult, UpdateResult};
use crate::{
    BoxFuture, Download, Error, Progress, Provider, ProviderStatus, RemoteTrack, TrackMeta,
};
use process::Op;

/// How to run one external provider.
#[derive(Debug, Clone)]
pub struct ExternalConfig {
    pub name: String,
    /// An absolute path, or a bare name looked up in `PATH`.
    pub command: PathBuf,
    /// Passed before the subcommand.
    pub args: Vec<String>,
    /// `YAMP_PROVIDER_DIR`: the provider's private state folder (created on first use).
    pub provider_dir: PathBuf,
    pub info_timeout: Duration,
    pub search_timeout: Duration,
    /// After closing stdin to cancel, wait this long before killing the process.
    pub cancel_grace: Duration,
}

impl ExternalConfig {
    /// A config with the contract's timeouts (`info` 15 s, `search` 60 s, cancel 3 s).
    pub fn new(
        name: impl Into<String>,
        command: impl Into<PathBuf>,
        args: Vec<String>,
        provider_dir: impl Into<PathBuf>,
    ) -> Self {
        Self {
            name: name.into(),
            command: command.into(),
            args,
            provider_dir: provider_dir.into(),
            info_timeout: Duration::from_secs(15),
            search_timeout: Duration::from_secs(60),
            cancel_grace: Duration::from_secs(3),
        }
    }
}

/// What the last `info` said.
#[derive(Debug, Clone, Default)]
struct Info {
    available: bool,
    version: Option<String>,
    message: Option<String>,
}

/// A provider executable (spec 044). Unavailable until [`refresh`](Self::refresh) (or an
/// update) has run `info`.
pub struct ExternalProvider {
    config: ExternalConfig,
    info: RwLock<Info>,
}

impl ExternalProvider {
    pub fn new(config: ExternalConfig) -> Self {
        Self {
            config,
            info: RwLock::new(Info {
                message: Some("not checked yet".into()),
                ..Info::default()
            }),
        }
    }

    pub fn config(&self) -> &ExternalConfig {
        &self.config
    }

    /// Runs `info` and stores the outcome: a failure, timeout or protocol other than
    /// [`contract::PROTOCOL`] makes the provider unavailable, with the reason as message.
    pub async fn refresh(&self) {
        let outcome = self
            .run::<InfoResult>(
                vec!["info".into()],
                Some(self.config.info_timeout),
                None,
                None,
            )
            .await;
        let info = match outcome {
            Ok(r) if r.protocol != contract::PROTOCOL => Info {
                available: false,
                version: r.version,
                message: Some(format!(
                    "speaks protocol {}, yamp needs {}",
                    r.protocol,
                    contract::PROTOCOL
                )),
            },
            Ok(r) => Info {
                available: r.available,
                version: r.version,
                message: r.message.filter(|m| !m.trim().is_empty()),
            },
            Err(e) => Info {
                available: false,
                version: None,
                message: Some(e.to_string()),
            },
        };
        if !info.available {
            tracing::warn!(
                provider = self.config.name,
                "unavailable: {}",
                info.message.as_deref().unwrap_or("no reason given")
            );
        }
        *self.info.write().expect("info lock") = info;
    }

    async fn run<R: serde::de::DeserializeOwned>(
        &self,
        sub: Vec<OsString>,
        timeout: Option<Duration>,
        progress: Option<&watch::Sender<Progress>>,
        work_dir: Option<PathBuf>,
    ) -> Result<R, Error> {
        let mut args: Vec<OsString> = self.config.args.iter().map(Into::into).collect();
        args.extend(sub);
        process::run(Op {
            name: &self.config.name,
            command: self.config.command.as_os_str(),
            args,
            provider_dir: &self.config.provider_dir,
            timeout,
            grace: self.config.cancel_grace,
            progress,
            work_dir,
        })
        .await
    }

    /// Runs `download` with `work_dir` (the manager's fresh folder for this job) as
    /// `--work-dir`. The returned path is the provider's, joined to `work_dir`: the manager
    /// checks it and moves the file. On failure or cancel the folder is removed once the
    /// process is gone.
    async fn do_download(
        &self,
        track: &RemoteTrack,
        work_dir: &Path,
        progress: &watch::Sender<Progress>,
    ) -> Result<Download, Error> {
        let sub = vec![
            "download".into(),
            "--work-dir".into(),
            work_dir.into(),
            "--".into(),
            track.id.clone().into(),
        ];
        let result: DownloadResult = self
            .run(sub, None, Some(progress), Some(work_dir.to_owned()))
            .await?;
        Ok(Download {
            path: work_dir.join(&result.path),
            meta: result.meta.and_then(|m| track_meta(m, &track.title)),
        })
    }
}

impl Provider for ExternalProvider {
    fn name(&self) -> &str {
        &self.config.name
    }

    fn available(&self) -> bool {
        self.info.read().expect("info lock").available
    }

    fn status(&self) -> ProviderStatus {
        let info = self.info.read().expect("info lock").clone();
        ProviderStatus {
            version: info.version,
            message: info.message,
        }
    }

    fn update<'a>(
        &'a self,
        progress: &'a watch::Sender<Progress>,
    ) -> BoxFuture<'a, Result<(), Error>> {
        Box::pin(async move {
            let result = self
                .run::<UpdateResult>(vec!["update".into()], None, Some(progress), None)
                .await;
            // Even a failed update may have changed things.
            self.refresh().await;
            let r = result?;
            tracing::info!(
                provider = self.config.name,
                updated = r.updated,
                version = r.version.as_deref().unwrap_or("?"),
                "update finished"
            );
            Ok(())
        })
    }

    fn search<'a>(
        &'a self,
        query: &'a str,
        limit: usize,
    ) -> BoxFuture<'a, Result<Vec<RemoteTrack>, Error>> {
        Box::pin(async move {
            let sub = vec![
                "search".into(),
                "--limit".into(),
                limit.to_string().into(),
                "--".into(),
                query.into(),
            ];
            let result: SearchResult = self
                .run(sub, Some(self.config.search_timeout), None, None)
                .await?;
            Ok(result
                .tracks
                .into_iter()
                .filter(|t| !t.id.is_empty())
                .map(|t| RemoteTrack {
                    title: if t.title.trim().is_empty() {
                        t.id.clone()
                    } else {
                        t.title
                    },
                    id: t.id,
                    uploader: t.artist.filter(|a| !a.trim().is_empty()),
                    duration_ms: t.duration_ms,
                    url: t.url,
                })
                .collect())
        })
    }

    fn download<'a>(
        &'a self,
        track: &'a RemoteTrack,
        work_dir: &'a Path,
        progress: &'a watch::Sender<Progress>,
    ) -> BoxFuture<'a, Result<Download, Error>> {
        Box::pin(self.do_download(track, work_dir, progress))
    }
}

/// The contract's tags as [`TrackMeta`]: trimmed, empty fields dropped; an empty title
/// falls back to `fallback_title`.
fn track_meta(m: contract::Meta, fallback_title: &str) -> Option<TrackMeta> {
    let clean = |s: Option<String>| s.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    let title = clean(Some(m.title)).or_else(|| clean(Some(fallback_title.to_string())))?;
    Some(TrackMeta {
        title,
        artist: clean(m.artist),
        album: clean(m.album),
        year: m.year,
    })
}
