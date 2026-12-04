//! The managed yt-dlp copy (spec 023, M1–M4, M9): the latest stable standalone release,
//! checksum-verified and atomically installed into `<data_dir>/bin`.

use std::path::{Path, PathBuf};
use std::time::Duration;

use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt;
use tokio::sync::watch;
use tokio::task::JoinHandle;

use super::binary::{Platform, managed_path};
use crate::{Error, Progress};

/// Latest stable release assets (GitHub redirects to the newest tag).
pub const RELEASE_BASE_URL: &str = "https://github.com/yt-dlp/yt-dlp/releases/latest/download";
/// The checksum manifest published with every release.
pub const SUMS_FILE: &str = "SHA2-256SUMS";
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
/// Per read, not per request: the binary is tens of MB.
const READ_TIMEOUT: Duration = Duration::from_secs(60);

/// The HTTP client for release downloads (also used by the ffmpeg installer).
pub(super) fn http_client() -> reqwest::Client {
    reqwest::Client::builder()
        .connect_timeout(CONNECT_TIMEOUT)
        .read_timeout(READ_TIMEOUT)
        .user_agent(concat!("yamp/", env!("CARGO_PKG_VERSION")))
        .build()
        .expect("reqwest client")
}

/// The standalone release asset for an OS/arch (`std::env::consts` names; `musl` = the
/// libc), or `None` if yt-dlp ships no standalone binary for it.
pub fn asset_name(os: &str, arch: &str, musl: bool) -> Option<&'static str> {
    Some(match (os, arch, musl) {
        ("linux", "x86_64", false) => "yt-dlp_linux",
        ("linux", "aarch64", false) => "yt-dlp_linux_aarch64",
        ("linux", "x86_64", true) => "yt-dlp_musllinux",
        ("linux", "aarch64", true) => "yt-dlp_musllinux_aarch64",
        ("macos", _, _) => "yt-dlp_macos",
        ("windows", "x86_64", _) => "yt-dlp.exe",
        ("windows", "x86", _) => "yt-dlp_x86.exe",
        ("windows", "aarch64", _) => "yt-dlp_arm64.exe",
        _ => return None,
    })
}

/// The asset for the platform yamp was built for.
pub fn current_asset() -> Option<&'static str> {
    asset_name(
        std::env::consts::OS,
        std::env::consts::ARCH,
        cfg!(target_env = "musl"),
    )
}

/// The SHA-256 of `asset` in a `SHA2-256SUMS` manifest (`<hex>  <name>` lines; a `*`
/// before the name, binary mode, is accepted).
pub fn parse_sums(text: &str, asset: &str) -> Option<[u8; 32]> {
    text.lines().find_map(|line| {
        let (hash, name) = line.trim().split_once(char::is_whitespace)?;
        let name = name.trim_start();
        (name.strip_prefix('*').unwrap_or(name) == asset)
            .then(|| parse_hex(hash))
            .flatten()
    })
}

fn parse_hex(s: &str) -> Option<[u8; 32]> {
    if s.len() != 64 || !s.is_ascii() {
        return None;
    }
    let mut out = [0; 32];
    for (i, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&s[2 * i..2 * i + 2], 16).ok()?;
    }
    Some(out)
}

/// What [`Updater::ensure_latest`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpdateOutcome {
    /// No managed copy existed; the latest release was installed.
    Installed,
    /// The managed copy differed from the latest release and was replaced.
    Updated,
    /// The managed copy already matches the latest release.
    UpToDate,
}

/// Downloads and updates the managed yt-dlp binary.
#[derive(Debug, Clone)]
pub struct Updater {
    client: reqwest::Client,
    base: String,
    asset: String,
    dest: PathBuf,
    platform: Platform,
}

impl Updater {
    /// For this platform: [`RELEASE_BASE_URL`] into [`managed_path`]. `None` when yt-dlp has
    /// no standalone binary for it.
    pub fn new(data_dir: &Path) -> Option<Self> {
        let platform = Platform::current();
        let asset = current_asset()?;
        Some(Self::with_source(
            RELEASE_BASE_URL,
            asset,
            managed_path(data_dir, platform),
            platform,
        ))
    }

    /// Explicit release location (`base` holds `asset` and [`SUMS_FILE`]) and target file.
    pub fn with_source(
        base: impl Into<String>,
        asset: impl Into<String>,
        dest: impl Into<PathBuf>,
        platform: Platform,
    ) -> Self {
        Self {
            client: http_client(),
            base: base.into().trim_end_matches('/').to_owned(),
            asset: asset.into(),
            dest: dest.into(),
            platform,
        }
    }

    /// The managed executable this updater maintains.
    pub fn dest(&self) -> &Path {
        &self.dest
    }

    /// [`Self::ensure_latest_with`] without progress reports (background updates).
    pub async fn ensure_latest(&self) -> Result<UpdateOutcome, Error> {
        self.ensure_latest_with(&watch::channel(Progress::default()).0)
            .await
    }

    /// Fetches the checksum manifest; installs or replaces the managed copy unless it
    /// already matches, reporting the download in bytes. A failure leaves the existing copy
    /// untouched (M3); dropping the future (cancel) removes the partial file (WMD7).
    pub async fn ensure_latest_with(
        &self,
        progress: &watch::Sender<Progress>,
    ) -> Result<UpdateOutcome, Error> {
        let sums = self.get(SUMS_FILE).await?.text().await.map_err(net_err)?;
        let expected = parse_sums(&sums, &self.asset).ok_or_else(|| {
            Error::Failed(format!("yt-dlp update: {} not in {SUMS_FILE}", self.asset))
        })?;
        let existed = match sha256_file(&self.dest).await {
            Ok(h) if h == expected => return Ok(UpdateOutcome::UpToDate),
            Ok(_) => true,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
            Err(e) => return Err(io_err(&self.dest, e)),
        };
        let dir = self.dest.parent().unwrap_or(Path::new("."));
        tokio::fs::create_dir_all(dir)
            .await
            .map_err(|e| io_err(dir, e))?;
        // Removed on failure or cancel; a no-op once renamed into place.
        let tmp = TempFile(dir.join(format!(".{}.{}.part", self.asset, std::process::id())));
        self.download_verified(&tmp.0, &expected, progress).await?;
        replace(&tmp.0, &self.dest, self.platform).await?;
        Ok(if existed {
            UpdateOutcome::Updated
        } else {
            UpdateOutcome::Installed
        })
    }

    /// Runs [`Self::ensure_latest`] on a background task and logs the result (M4).
    pub fn spawn(self) -> JoinHandle<Result<UpdateOutcome, Error>> {
        tokio::spawn(async move {
            let result = self.ensure_latest().await;
            match &result {
                Ok(outcome) => {
                    tracing::info!(path = %self.dest.display(), ?outcome, "managed yt-dlp checked");
                }
                Err(e) => tracing::warn!(path = %self.dest.display(), "managed yt-dlp: {e}"),
            }
            result
        })
    }

    async fn get(&self, file: &str) -> Result<reqwest::Response, Error> {
        let url = format!("{}/{file}", self.base);
        let resp = self.client.get(&url).send().await.map_err(net_err)?;
        let status = resp.status();
        if !status.is_success() {
            return Err(Error::Failed(format!(
                "yt-dlp update: {file}: HTTP {status}"
            )));
        }
        Ok(resp)
    }

    /// Streams the asset into `tmp`, hashing and reporting progress as it goes; a checksum
    /// mismatch is an error.
    async fn download_verified(
        &self,
        tmp: &Path,
        expected: &[u8; 32],
        progress: &watch::Sender<Progress>,
    ) -> Result<(), Error> {
        let mut resp = self.get(&self.asset).await?;
        let total = resp.content_length().filter(|&n| n > 0);
        let mut file = tokio::fs::File::create(tmp)
            .await
            .map_err(|e| io_err(tmp, e))?;
        let mut hasher = Sha256::new();
        let mut done = 0u64;
        while let Some(chunk) = resp.chunk().await.map_err(net_err)? {
            hasher.update(&chunk);
            file.write_all(&chunk).await.map_err(|e| io_err(tmp, e))?;
            done += chunk.len() as u64;
            progress.send_replace(byte_progress(done, total));
        }
        file.sync_all().await.map_err(|e| io_err(tmp, e))?;
        drop(file);
        if hasher.finalize().as_slice() != expected {
            return Err(Error::Failed(format!(
                "yt-dlp update: checksum mismatch for {}",
                self.asset
            )));
        }
        make_executable(tmp).await
    }
}

/// Progress of a byte download with an optional known size.
pub(super) fn byte_progress(done: u64, total: Option<u64>) -> Progress {
    Progress {
        percent: total.map(|t| (done as f32 * 100.0 / t as f32).min(100.0)),
        downloaded_bytes: Some(done),
        total_bytes: total,
        ..Progress::default()
    }
}

/// Removes the file when dropped.
pub(super) struct TempFile(pub PathBuf);

impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// Moves `tmp` over `dest`. On Windows a running `.exe` can't be overwritten but can be
/// renamed, so the old copy is moved to `<dest>.old` first (and restored on failure).
async fn replace(tmp: &Path, dest: &Path, platform: Platform) -> Result<(), Error> {
    if platform == Platform::Windows && tokio::fs::try_exists(dest).await.unwrap_or(false) {
        let old = old_path(dest);
        let _ = tokio::fs::remove_file(&old).await;
        tokio::fs::rename(dest, &old)
            .await
            .map_err(|e| io_err(dest, e))?;
        if let Err(e) = tokio::fs::rename(tmp, dest).await {
            let _ = tokio::fs::rename(&old, dest).await;
            return Err(io_err(dest, e));
        }
        // Fails while the old copy is still running; the next update removes it.
        let _ = tokio::fs::remove_file(&old).await;
        return Ok(());
    }
    tokio::fs::rename(tmp, dest)
        .await
        .map_err(|e| io_err(dest, e))
}

fn old_path(dest: &Path) -> PathBuf {
    let mut name = dest.file_name().unwrap_or_default().to_os_string();
    name.push(".old");
    dest.with_file_name(name)
}

#[cfg(unix)]
async fn make_executable(path: &Path) -> Result<(), Error> {
    use std::os::unix::fs::PermissionsExt;
    tokio::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))
        .await
        .map_err(|e| io_err(path, e))
}

#[cfg(not(unix))]
async fn make_executable(_path: &Path) -> Result<(), Error> {
    Ok(())
}

async fn sha256_file(path: &Path) -> std::io::Result<[u8; 32]> {
    let path = path.to_owned();
    tokio::task::spawn_blocking(move || {
        let mut file = std::fs::File::open(path)?;
        let mut hasher = Sha256::new();
        std::io::copy(&mut file, &mut hasher)?;
        Ok(hasher.finalize().into())
    })
    .await
    .map_err(std::io::Error::other)?
}

fn net_err(e: reqwest::Error) -> Error {
    Error::Failed(format!("yt-dlp update: {}", e.without_url()))
}

fn io_err(path: &Path, e: std::io::Error) -> Error {
    Error::Failed(format!("yt-dlp update: {}: {e}", path.display()))
}

#[cfg(test)]
#[path = "managed_tests.rs"]
mod tests;
