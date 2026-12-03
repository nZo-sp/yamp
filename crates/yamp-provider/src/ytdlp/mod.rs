//! The yt-dlp provider (D11): runs the external `yt-dlp` binary as a child process.

mod binary;
mod download;
mod managed;
mod meta;

pub use binary::{BinarySetting, BinarySource, Platform, Resolution, managed_path, resolve};
pub use managed::{
    RELEASE_BASE_URL, SUMS_FILE, UpdateOutcome, Updater, asset_name, current_asset, parse_sums,
};
pub use meta::{RawMeta, resolve_meta};
mod progress;
mod search;

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use tokio::process::Command;
use tokio::sync::watch;

use crate::{BoxFuture, Error, Progress, Provider, RemoteTrack};

pub const NAME: &str = "ytdlp";
const VERSION_TIMEOUT: Duration = Duration::from_secs(10);
const SEARCH_TIMEOUT: Duration = Duration::from_secs(30);
/// Upper bound for `limit` in a search.
pub const MAX_SEARCH: usize = 50;

pub struct YtDlp {
    bin: PathBuf,
    version: Option<String>,
    /// `ffmpeg` works: non-m4a audio can be converted to mp3.
    ffmpeg: bool,
}

impl YtDlp {
    /// Looks for `yt-dlp` and `ffmpeg` on `PATH`. Never fails: a missing yt-dlp gives an
    /// unavailable provider, a missing ffmpeg limits downloads to m4a.
    pub async fn detect() -> Self {
        Self::detect_with("yt-dlp", "ffmpeg").await
    }

    pub async fn detect_with(bin: impl Into<PathBuf>, ffmpeg: impl AsRef<Path>) -> Self {
        let bin = bin.into();
        let ffmpeg = ffmpeg.as_ref();
        // Both in parallel: yt-dlp alone takes a few hundred ms to start.
        let (version, ffmpeg) = tokio::join!(
            run(&bin, ["--version"], VERSION_TIMEOUT),
            run(ffmpeg, ["-version"], VERSION_TIMEOUT)
        );
        let version = match version {
            Ok(out) => {
                let v = String::from_utf8_lossy(&out).trim().to_owned();
                (!v.is_empty()).then_some(v)
            }
            Err(e) => {
                tracing::warn!(bin = %bin.display(), "yt-dlp not usable, provider disabled: {e}");
                None
            }
        };
        if let Some(v) = &version {
            tracing::info!(bin = %bin.display(), version = %v, "yt-dlp found");
        }
        let ffmpeg = match ffmpeg {
            Ok(_) => {
                tracing::info!("ffmpeg found (non-m4a downloads are converted to mp3)");
                true
            }
            Err(e) => {
                tracing::warn!("ffmpeg not usable, downloads limited to m4a: {e}");
                false
            }
        };
        Self {
            bin,
            version,
            ffmpeg,
        }
    }

    /// Whether ffmpeg was found (non-m4a tracks can be converted to mp3).
    pub fn has_ffmpeg(&self) -> bool {
        self.ffmpeg
    }

    /// The `yt-dlp --version` output, if the binary works.
    pub fn version(&self) -> Option<&str> {
        self.version.as_deref()
    }
}

impl Provider for YtDlp {
    fn name(&self) -> &str {
        NAME
    }

    fn available(&self) -> bool {
        self.version.is_some()
    }

    fn search<'a>(
        &'a self,
        query: &'a str,
        limit: usize,
    ) -> BoxFuture<'a, Result<Vec<RemoteTrack>, Error>> {
        Box::pin(async move {
            let query = query.trim();
            if query.is_empty() {
                return Err(Error::Failed("empty search query".into()));
            }
            let target = format!("ytsearch{}:{query}", limit.clamp(1, MAX_SEARCH));
            let out = run(
                &self.bin,
                [
                    "--ignore-config",
                    "--no-warnings",
                    "-J",
                    "--flat-playlist",
                    "--",
                    &target,
                ],
                SEARCH_TIMEOUT,
            )
            .await?;
            search::parse(&out)
        })
    }

    fn download<'a>(
        &'a self,
        track: &'a RemoteTrack,
        dest_dir: &'a Path,
        progress: &'a watch::Sender<Progress>,
    ) -> BoxFuture<'a, Result<crate::Download, Error>> {
        Box::pin(download::download(
            &self.bin,
            self.ffmpeg,
            track,
            dest_dir,
            progress,
        ))
    }
}

/// Runs `bin args...` and returns its stdout. Non-zero exit → the last stderr line. The
/// child is killed if the future is dropped or times out.
async fn run<I, S>(bin: &Path, args: I, timeout: Duration) -> Result<Vec<u8>, Error>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let child = Command::new(bin)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| Error::Failed(format!("cannot run {}: {e}", bin.display())))?;
    let out = tokio::time::timeout(timeout, child.wait_with_output())
        .await
        .map_err(|_| Error::Failed(format!("yt-dlp timed out after {}s", timeout.as_secs())))?
        .map_err(|e| Error::Failed(format!("yt-dlp: {e}")))?;
    if !out.status.success() {
        return Err(Error::Failed(failure_message(&out.stderr, out.status)));
    }
    Ok(out.stdout)
}

/// The last non-empty stderr line (yt-dlp prints `ERROR: ...` last), or the exit status.
fn failure_message(stderr: &[u8], status: std::process::ExitStatus) -> String {
    let text = String::from_utf8_lossy(stderr);
    match text.lines().rev().map(str::trim).find(|l| !l.is_empty()) {
        Some(line) => format!("yt-dlp: {line}"),
        None => format!("yt-dlp exited with {status}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn missing_binary_is_unavailable() {
        let p = YtDlp::detect_with("/nonexistent/yt-dlp", "/nonexistent/ffmpeg").await;
        assert!(!p.available());
        assert!(!p.has_ffmpeg());
        assert_eq!(p.version(), None);
    }

    #[tokio::test]
    async fn failing_command_reports_last_stderr_line() {
        let err = run(
            Path::new("sh"),
            [
                "-c",
                "echo first >&2; echo 'ERROR: boom' >&2; echo >&2; exit 2",
            ],
            Duration::from_secs(5),
        )
        .await
        .unwrap_err();
        assert_eq!(err, Error::Failed("yt-dlp: ERROR: boom".into()));
    }

    #[tokio::test]
    async fn slow_command_times_out() {
        let err = run(Path::new("sleep"), ["5"], Duration::from_millis(50))
            .await
            .unwrap_err();
        assert!(matches!(err, Error::Failed(m) if m.contains("timed out")));
    }

    /// Manual check against the real binary and network:
    /// `cargo test -p yamp-provider real_search -- --ignored --nocapture`
    #[tokio::test]
    #[ignore = "needs yt-dlp and network"]
    async fn real_search() {
        let p = YtDlp::detect().await;
        assert!(p.available(), "yt-dlp not found");
        let tracks = p.search("bach cello suite 1 prelude", 5).await.unwrap();
        for t in &tracks {
            println!("{t:?}");
        }
        assert!(!tracks.is_empty());
    }

    #[tokio::test]
    async fn empty_query_is_rejected_without_running() {
        let p = YtDlp {
            bin: "/nonexistent".into(),
            version: Some("x".into()),
            ffmpeg: false,
        };
        assert_eq!(
            p.search("  ", 5).await,
            Err(Error::Failed("empty search query".into()))
        );
    }
}
