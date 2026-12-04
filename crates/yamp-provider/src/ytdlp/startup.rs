//! Daemon startup (spec 023 M7–M8, spec 026 WMD3–WMD5): picks the yt-dlp executable from
//! the setting, detects the JavaScript runtime and ffmpeg, and keeps a selected managed
//! copy up to date in the background. A missing yt-dlp is never downloaded here: the user
//! installs it with `providers.install` (WMD4).

use std::path::{Path, PathBuf};
use std::sync::{Arc, Weak};

use tokio::task::JoinHandle;

use super::binary::{BinarySetting, BinarySource, Platform, managed_path, resolve};
use super::ffmpeg::FfmpegInstaller;
use super::managed::{UpdateOutcome, Updater};
use super::{Current, Ffmpeg, YtDlp, version_of, works};

/// JavaScript runtimes yt-dlp can use, in its order of preference (M7).
pub const JS_RUNTIMES: [&str; 3] = ["deno", "node", "bun"];

/// What [`YtDlp::start`] looks at. [`Setup::new`] gives the real locations; tests swap in
/// fake executables and a fake release server.
#[derive(Debug, Clone)]
pub struct Setup {
    pub setting: BinarySetting,
    /// The yt-dlp command looked up on `PATH`.
    pub path_bin: PathBuf,
    /// The managed copy (`<data_dir>/bin/yt-dlp[.exe]`).
    pub managed_bin: PathBuf,
    pub ffmpeg: PathBuf,
    /// `(name, command)`, most preferred first.
    pub js_runtimes: Vec<(String, PathBuf)>,
    /// Installs (on request) and updates `managed_bin`; `None` if yt-dlp ships no binary for
    /// this platform.
    pub updater: Option<Updater>,
    /// The opt-in managed ffmpeg; its copy is used when `ffmpeg` doesn't run. `None`
    /// without a build for this platform.
    pub ffmpeg_installer: Option<FfmpegInstaller>,
}

impl Setup {
    pub fn new(setting: BinarySetting, data_dir: &Path) -> Self {
        let platform = Platform::current();
        Self {
            setting,
            path_bin: PathBuf::from("yt-dlp"),
            managed_bin: managed_path(data_dir, platform),
            ffmpeg: PathBuf::from("ffmpeg"),
            js_runtimes: JS_RUNTIMES
                .iter()
                .map(|n| ((*n).to_owned(), PathBuf::from(n)))
                .collect(),
            updater: Updater::new(data_dir),
            ffmpeg_installer: FfmpegInstaller::new(data_dir),
        }
    }
}

impl YtDlp {
    /// Probes the PATH and managed executables, ffmpeg and the JS runtimes in parallel and
    /// selects an executable (WMD3). When the managed copy is selected, an update runs in
    /// the background (WMD5); its handle is returned so tests can wait for it. Never fails
    /// and never installs: with no usable executable the provider is unavailable, its
    /// status says why and lists `ytdlp` as installable when a managed build exists (WMD4).
    pub async fn start(setup: Setup) -> (Arc<Self>, Option<JoinHandle<()>>) {
        let Setup {
            setting,
            path_bin,
            managed_bin,
            ffmpeg,
            js_runtimes,
            updater,
            ffmpeg_installer,
        } = setup;
        let probe_managed = setting != BinarySetting::Path
            && tokio::fs::try_exists(&managed_bin).await.unwrap_or(false);
        let (path_version, managed_version, path_ffmpeg, js_runtime) = tokio::join!(
            version_of(&path_bin),
            async {
                match probe_managed {
                    true => version_of(&managed_bin).await,
                    false => None,
                }
            },
            works(&ffmpeg, "-version"),
            detect_js(&js_runtimes),
        );
        // M8: a working PATH ffmpeg always wins over the managed copy.
        let ffmpeg = match &ffmpeg_installer {
            _ if path_ffmpeg => Ffmpeg::OnPath,
            Some(i) if works(&i.ffmpeg_path(), "-version").await => {
                Ffmpeg::Managed(i.dir().to_path_buf())
            }
            _ => Ffmpeg::Missing,
        };
        match &js_runtime {
            Some(js) => tracing::info!("JavaScript runtime for yt-dlp: {js}"),
            None => tracing::warn!(
                "no JavaScript runtime ({}) found; some YouTube downloads may fail",
                JS_RUNTIMES.join(", ")
            ),
        }

        let resolution = resolve(setting);
        let version = |s| match s {
            BinarySource::Managed => managed_version.clone(),
            BinarySource::Path => path_version.clone(),
        };
        // `path` never uses the managed copy, so there is nothing to install or update.
        let updater = updater.filter(|_| setting != BinarySetting::Path);
        let current = match resolution.select(|s| version(s).is_some()) {
            Some(source) => Current {
                bin: match source {
                    BinarySource::Managed => managed_bin.clone(),
                    BinarySource::Path => path_bin.clone(),
                },
                source: Some(source),
                version: version(source),
                message: None,
            },
            None => Current {
                bin: path_bin.clone(),
                source: None,
                version: None,
                message: Some(
                    match (setting, &updater) {
                        (BinarySetting::Path, _) => "yt-dlp not found on PATH",
                        (_, Some(_)) => "yt-dlp not installed",
                        (_, None) => "yt-dlp not installed (no managed build for this platform)",
                    }
                    .to_owned(),
                ),
            },
        };
        if current.source == Some(BinarySource::Path)
            && resolution.order[0] == BinarySource::Managed
        {
            tracing::warn!("managed yt-dlp not usable; using the one on PATH");
        }
        let selected_managed = current.source == Some(BinarySource::Managed);
        let background = updater.clone().filter(|_| selected_managed);
        let this = Arc::new(Self::new(
            current,
            ffmpeg,
            updater,
            ffmpeg_installer,
            js_runtime,
        ));
        let handle = background.map(|u| tokio::spawn(update(Arc::downgrade(&this), u)));
        (this, handle)
    }
}

/// The first runtime in `candidates` whose `--version` works. Sequential: a missing
/// command fails at once, and the first hit ends the search.
async fn detect_js(candidates: &[(String, PathBuf)]) -> Option<String> {
    for (name, cmd) in candidates {
        if works(cmd, "--version").await {
            return Some(name.clone());
        }
    }
    None
}

/// Updates the selected managed copy and switches to the new version once it runs. A
/// failure keeps the current executable (WMD5).
async fn update(this: Weak<YtDlp>, updater: Updater) {
    let result = updater.ensure_latest().await;
    let dest = updater.dest().to_path_buf();
    let error = match result {
        Ok(outcome) => {
            tracing::info!(path = %dest.display(), ?outcome, "managed yt-dlp checked");
            let Some(this) = this.upgrade() else { return };
            let current = this.current();
            if outcome == UpdateOutcome::UpToDate && current.source == Some(BinarySource::Managed) {
                return;
            }
            match version_of(&dest).await {
                Some(v) => {
                    this.update_current(|c| {
                        *c = Current {
                            bin: dest,
                            source: Some(BinarySource::Managed),
                            version: Some(v),
                            message: None,
                        }
                    });
                    return;
                }
                None => "the managed yt-dlp does not run".to_owned(),
            }
        }
        Err(e) => e.to_string(),
    };
    tracing::warn!(path = %dest.display(), "managed yt-dlp: {error}");
    let Some(this) = this.upgrade() else { return };
    this.update_current(|c| {
        c.message = Some(match c.source {
            Some(BinarySource::Path) => format!("{error} (using yt-dlp from PATH)"),
            Some(BinarySource::Managed) => format!("{error} (keeping the installed copy)"),
            None => error,
        })
    });
}

// Fake executables are shell scripts.
#[cfg(all(test, unix))]
#[path = "startup_tests.rs"]
mod tests;
