//! The yt-dlp provider (D11): runs the external `yt-dlp` binary as a child process.

mod binary;
mod download;
mod ffmpeg;
mod managed;
mod meta;
mod startup;

pub use binary::{BinarySetting, BinarySource, Platform, Resolution, managed_path, resolve};
pub use download::Ffmpeg;
pub use ffmpeg::{
    FFMPEG_BASE_URL, FFMPEG_LICENSE, FFMPEG_SUMS_FILE, FfmpegInstaller, ffmpeg_asset,
};
pub use managed::{
    RELEASE_BASE_URL, SUMS_FILE, UpdateOutcome, Updater, asset_name, current_asset, parse_sums,
};
pub use meta::{RawMeta, resolve_meta};
pub use startup::Setup;
mod progress;
mod search;

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::RwLock;
use std::time::Duration;

use tokio::process::Command;
use tokio::sync::watch;

use crate::{BoxFuture, Error, Progress, Provider, ProviderStatus, RemoteTrack};

pub const NAME: &str = "ytdlp";
const VERSION_TIMEOUT: Duration = Duration::from_secs(10);
const SEARCH_TIMEOUT: Duration = Duration::from_secs(30);
/// Upper bound for `limit` in a search.
pub const MAX_SEARCH: usize = 50;

pub struct YtDlp {
    current: RwLock<Current>,
    /// Where ffmpeg is; with one, non-m4a audio is converted to mp3.
    ffmpeg: RwLock<Ffmpeg>,
    /// Installs and updates the managed yt-dlp; `None` without a build for this platform or
    /// with the `path` setting.
    ytdlp_installer: Option<Updater>,
    /// Installs the managed ffmpeg on request (M8); `None` without a build for this platform.
    ffmpeg_installer: Option<FfmpegInstaller>,
    /// The first JavaScript runtime found (M7); detection only.
    js_runtime: Option<String>,
}

/// Components [`YtDlp`] can install.
pub const FFMPEG: &str = "ffmpeg";
pub const YTDLP: &str = "ytdlp";

/// The executable in use; replaced when a managed copy is installed (see `startup`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Current {
    pub bin: PathBuf,
    /// `None`: no usable executable.
    pub source: Option<BinarySource>,
    /// The `--version` output; `Some` iff the executable works.
    pub version: Option<String>,
    pub message: Option<String>,
}

impl YtDlp {
    /// Looks for `yt-dlp` and `ffmpeg` on `PATH`. Never fails: a missing yt-dlp gives an
    /// unavailable provider, a missing ffmpeg limits downloads to m4a. The daemon uses
    /// [`YtDlp::start`] instead, which also handles the managed copy.
    pub async fn detect() -> Self {
        Self::detect_with("yt-dlp", "ffmpeg").await
    }

    pub async fn detect_with(bin: impl Into<PathBuf>, ffmpeg: impl AsRef<Path>) -> Self {
        let bin = bin.into();
        // Both in parallel: yt-dlp alone takes a few hundred ms to start.
        let (version, ffmpeg) = tokio::join!(version_of(&bin), works(ffmpeg.as_ref(), "-version"));
        let ffmpeg = if ffmpeg {
            Ffmpeg::OnPath
        } else {
            Ffmpeg::Missing
        };
        let current = Current {
            source: version.as_ref().map(|_| BinarySource::Path),
            message: version.is_none().then(|| "yt-dlp not found".to_owned()),
            bin,
            version,
        };
        Self::new(current, ffmpeg, None, None, None)
    }

    fn new(
        current: Current,
        ffmpeg: Ffmpeg,
        ytdlp_installer: Option<Updater>,
        ffmpeg_installer: Option<FfmpegInstaller>,
        js_runtime: Option<String>,
    ) -> Self {
        match &ffmpeg {
            Ffmpeg::OnPath => {
                tracing::info!("ffmpeg found (non-m4a downloads are converted to mp3)")
            }
            Ffmpeg::Managed(dir) => tracing::info!(
                dir = %dir.display(),
                "managed ffmpeg found (non-m4a downloads are converted to mp3)"
            ),
            Ffmpeg::Missing => tracing::warn!("ffmpeg not usable, downloads limited to m4a"),
        }
        Self {
            current: RwLock::new(current),
            ffmpeg: RwLock::new(ffmpeg),
            ytdlp_installer,
            ffmpeg_installer,
            js_runtime,
        }
    }

    /// Whether ffmpeg works (non-m4a tracks can be converted to mp3).
    pub fn has_ffmpeg(&self) -> bool {
        self.ffmpeg().works()
    }

    /// Where ffmpeg is.
    pub fn ffmpeg(&self) -> Ffmpeg {
        self.ffmpeg
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Installs the managed ffmpeg (M8) and switches to it once it runs.
    async fn install_ffmpeg(&self, progress: &watch::Sender<Progress>) -> Result<(), Error> {
        let installer = match (&self.ffmpeg_installer, self.has_ffmpeg()) {
            (Some(i), false) => i,
            (_, true) => return Err(Error::Invalid("ffmpeg is already available".into())),
            (None, _) => {
                return Err(Error::Invalid(
                    "no ffmpeg build for this platform; install it with your package manager"
                        .into(),
                ));
            }
        };
        installer.install(progress).await?;
        if !works(&installer.ffmpeg_path(), "-version").await {
            return Err(Error::Failed(
                "ffmpeg install: the installed ffmpeg does not run".into(),
            ));
        }
        tracing::info!(dir = %installer.dir().display(), "managed ffmpeg installed");
        *self.ffmpeg.write().unwrap_or_else(|e| e.into_inner()) =
            Ffmpeg::Managed(installer.dir().to_path_buf());
        Ok(())
    }

    /// Installs the managed yt-dlp on request (WMD7) and selects it once it runs.
    async fn install_ytdlp(&self, progress: &watch::Sender<Progress>) -> Result<(), Error> {
        let installer = match (&self.ytdlp_installer, self.available()) {
            (_, true) => return Err(Error::Invalid("yt-dlp is already available".into())),
            (Some(i), false) => i,
            (None, false) => {
                return Err(Error::Invalid(
                    "no managed yt-dlp for this platform or setting".into(),
                ));
            }
        };
        installer.ensure_latest_with(progress).await?;
        let dest = installer.dest().to_path_buf();
        let Some(version) = version_of(&dest).await else {
            return Err(Error::Failed(
                "yt-dlp install: the installed yt-dlp does not run".into(),
            ));
        };
        tracing::info!(path = %dest.display(), %version, "managed yt-dlp installed");
        self.update_current(|c| {
            *c = Current {
                bin: dest,
                source: Some(BinarySource::Managed),
                version: Some(version),
                message: None,
            }
        });
        Ok(())
    }

    /// The `yt-dlp --version` output, if the binary works.
    pub fn version(&self) -> Option<String> {
        self.current().version
    }

    /// The executable in use and where it comes from (`None` if none works).
    pub fn executable(&self) -> (PathBuf, Option<BinarySource>) {
        let c = self.current();
        (c.bin, c.source)
    }

    pub(crate) fn current(&self) -> Current {
        self.current
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub(crate) fn update_current(&self, f: impl FnOnce(&mut Current)) {
        f(&mut self.current.write().unwrap_or_else(|e| e.into_inner()));
    }
}

impl Provider for YtDlp {
    fn name(&self) -> &str {
        NAME
    }

    fn available(&self) -> bool {
        self.current().version.is_some()
    }

    fn status(&self) -> ProviderStatus {
        let c = self.current();
        let mut installable = vec![];
        if c.version.is_none() && self.ytdlp_installer.is_some() {
            installable.push(YTDLP.to_owned());
        }
        if !self.has_ffmpeg() && self.ffmpeg_installer.is_some() {
            installable.push(FFMPEG.to_owned());
        }
        ProviderStatus {
            source: c.source.map(|s| s.as_str().to_owned()),
            version: c.version,
            js_runtime: self.js_runtime.clone(),
            ffmpeg: Some(self.has_ffmpeg()),
            message: c.message,
            installable,
        }
    }

    fn install<'a>(
        &'a self,
        component: &'a str,
        progress: &'a watch::Sender<Progress>,
    ) -> BoxFuture<'a, Result<(), Error>> {
        Box::pin(async move {
            match component {
                FFMPEG => self.install_ffmpeg(progress).await,
                YTDLP => self.install_ytdlp(progress).await,
                other => Err(Error::Invalid(format!("ytdlp: can't install {other}"))),
            }
        })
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
                &self.current().bin,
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
        // A download keeps the executable it started with, even if a newer one is selected.
        let bin = self.current().bin;
        let ffmpeg = self.ffmpeg();
        Box::pin(async move { download::download(&bin, &ffmpeg, track, dest_dir, progress).await })
    }
}

/// `bin --version`, trimmed, if it runs and prints something (warns otherwise).
async fn version_of(bin: &Path) -> Option<String> {
    match run(bin, ["--version"], VERSION_TIMEOUT).await {
        Ok(out) => {
            let v = String::from_utf8_lossy(&out).trim().to_owned();
            if v.is_empty() {
                tracing::warn!(bin = %bin.display(), "yt-dlp printed no version");
                return None;
            }
            tracing::info!(bin = %bin.display(), version = %v, "yt-dlp found");
            Some(v)
        }
        Err(e) => {
            tracing::warn!(bin = %bin.display(), "yt-dlp not usable: {e}");
            None
        }
    }
}

/// Whether `bin arg` runs and exits successfully.
async fn works(bin: &Path, arg: &str) -> bool {
    run(bin, [arg], VERSION_TIMEOUT).await.is_ok()
}

/// Runs `bin args...` and returns its stdout. Non-zero exit → the last stderr line. The
/// child is killed if the future is dropped or times out.
async fn run<I, S>(bin: &Path, args: I, timeout: Duration) -> Result<Vec<u8>, Error>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let child = command(bin)
        .args(args)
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

/// The only way provider code builds a child process (WMD1): direct exec (no shell), stdin
/// null, stdout/stderr piped and, on Windows, no console window. Synchronous callers (a
/// `Drop`) use this; async ones use [`command`].
pub(crate) fn std_command(bin: impl AsRef<OsStr>) -> std::process::Command {
    let mut c = std::process::Command::new(bin);
    c.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        /// `CREATE_NO_WINDOW`: a console child of the detached daemon must not open a window.
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        c.creation_flags(CREATE_NO_WINDOW);
    }
    c
}

/// [`std_command`] as a Tokio command that is killed when dropped.
pub(crate) fn command(bin: impl AsRef<OsStr>) -> Command {
    let mut c = Command::from(std_command(bin));
    c.kill_on_drop(true);
    c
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

    #[test]
    fn command_pipes_output_and_nulls_stdin() {
        // `cat` would block on an inherited stdin; with null it exits at once.
        let out = std_command("sh")
            .args(["-c", "cat; echo out; echo err >&2"])
            .output()
            .unwrap();
        assert!(out.status.success());
        assert_eq!(out.stdout, b"out\n");
        assert_eq!(out.stderr, b"err\n");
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
        let p = YtDlp::new(
            Current {
                bin: "/nonexistent".into(),
                source: Some(BinarySource::Path),
                version: Some("x".into()),
                message: None,
            },
            Ffmpeg::Missing,
            None,
            None,
            None,
        );
        assert_eq!(
            p.search("  ", 5).await,
            Err(Error::Failed("empty search query".into()))
        );
    }
}
