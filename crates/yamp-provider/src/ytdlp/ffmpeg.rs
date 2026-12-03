//! The opt-in managed ffmpeg (spec 023, M8, M10, M11): the latest GPL build from
//! `yt-dlp/FFmpeg-Builds`, checksum-verified; `ffmpeg`, `ffprobe` (yt-dlp needs both to
//! extract audio) and the licence are unpacked into `<data_dir>/bin`.

use std::fs::File;
use std::io::{BufReader, Read};
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt;
use tokio::sync::watch;

use super::binary::Platform;
use super::managed::{http_client, parse_sums};
use crate::{Error, Progress};

/// The rolling `latest` release of yt-dlp's ffmpeg builds.
pub const FFMPEG_BASE_URL: &str =
    "https://github.com/yt-dlp/FFmpeg-Builds/releases/download/latest";
/// Its checksum manifest (`<hex>  <name>` lines).
pub const FFMPEG_SUMS_FILE: &str = "checksums.sha256";
/// The licence file name in `<data_dir>/bin`.
pub const FFMPEG_LICENSE: &str = "ffmpeg-LICENSE.txt";

/// The archive for an OS/arch (`std::env::consts` names), or `None` without a build
/// (macOS, other architectures). The Linux builds are static, so the libc doesn't matter.
pub fn ffmpeg_asset(os: &str, arch: &str) -> Option<&'static str> {
    Some(match (os, arch) {
        ("linux", "x86_64") => "ffmpeg-master-latest-linux64-gpl.tar.xz",
        ("linux", "aarch64") => "ffmpeg-master-latest-linuxarm64-gpl.tar.xz",
        ("windows", "x86_64") => "ffmpeg-master-latest-win64-gpl.zip",
        ("windows", "x86") => "ffmpeg-master-latest-win32-gpl.zip",
        ("windows", "aarch64") => "ffmpeg-master-latest-winarm64-gpl.zip",
        _ => return None,
    })
}

/// Downloads and unpacks the managed ffmpeg.
#[derive(Debug, Clone)]
pub struct FfmpegInstaller {
    client: reqwest::Client,
    base: String,
    asset: String,
    dir: PathBuf,
    platform: Platform,
}

impl FfmpegInstaller {
    /// For this platform, into `<data_dir>/bin`; `None` without a build for it.
    pub fn new(data_dir: &Path) -> Option<Self> {
        let asset = ffmpeg_asset(std::env::consts::OS, std::env::consts::ARCH)?;
        Some(Self::with_source(
            FFMPEG_BASE_URL,
            asset,
            data_dir.join("bin"),
            Platform::current(),
        ))
    }

    /// Explicit release location (`base` holds `asset` and [`FFMPEG_SUMS_FILE`]) and
    /// target folder. `asset` must end in `.zip` or `.tar.xz`.
    pub fn with_source(
        base: impl Into<String>,
        asset: impl Into<String>,
        dir: impl Into<PathBuf>,
        platform: Platform,
    ) -> Self {
        Self {
            client: http_client(),
            base: base.into().trim_end_matches('/').to_owned(),
            asset: asset.into(),
            dir: dir.into(),
            platform,
        }
    }

    /// The folder holding the managed `ffmpeg` and `ffprobe` (yt-dlp's `--ffmpeg-location`).
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// The managed `ffmpeg` executable.
    pub fn ffmpeg_path(&self) -> PathBuf {
        self.dir.join(exe(self.platform, "ffmpeg"))
    }

    /// Downloads the archive (progress in bytes), verifies it and unpacks it. Replaces an
    /// existing copy only once everything is unpacked; `ffmpeg` is moved in last, so its
    /// presence means a complete install. Dropping the future during the download removes
    /// the partial archive; once unpacking has started it runs to the end on its thread.
    pub async fn install(&self, progress: &watch::Sender<Progress>) -> Result<(), Error> {
        let sums = self.get(FFMPEG_SUMS_FILE).await?;
        let sums = sums.text().await.map_err(net_err)?;
        let expected = parse_sums(&sums, &self.asset).ok_or_else(|| {
            Error::Failed(format!(
                "ffmpeg install: {} not in {FFMPEG_SUMS_FILE}",
                self.asset
            ))
        })?;
        tokio::fs::create_dir_all(&self.dir)
            .await
            .map_err(|e| io_err(&self.dir, e))?;
        let archive = TempFile(self.dir.join(format!(
            ".{}.{}.part",
            self.asset,
            std::process::id()
        )));
        self.download(&archive.0, &expected, progress).await?;
        let (dir, platform, tar_xz) = (
            self.dir.clone(),
            self.platform,
            self.asset.ends_with(".tar.xz"),
        );
        // Owns `archive`, so it is removed when unpacking ends, even if we were dropped.
        tokio::task::spawn_blocking(move || unpack(&archive.0, tar_xz, &dir, platform))
            .await
            .map_err(|e| Error::Failed(format!("ffmpeg install: {e}")))?
    }

    async fn get(&self, file: &str) -> Result<reqwest::Response, Error> {
        let url = format!("{}/{file}", self.base);
        let resp = self.client.get(&url).send().await.map_err(net_err)?;
        let status = resp.status();
        if !status.is_success() {
            return Err(Error::Failed(format!(
                "ffmpeg install: {file}: HTTP {status}"
            )));
        }
        Ok(resp)
    }

    /// Streams the archive into `tmp`, hashing and reporting progress as it goes.
    async fn download(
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
            progress.send_replace(Progress {
                percent: total.map(|t| (done as f32 * 100.0 / t as f32).min(100.0)),
                downloaded_bytes: Some(done),
                total_bytes: total,
                ..Progress::default()
            });
        }
        file.sync_all().await.map_err(|e| io_err(tmp, e))?;
        if hasher.finalize().as_slice() != expected {
            return Err(Error::Failed(format!(
                "ffmpeg install: checksum mismatch for {}",
                self.asset
            )));
        }
        Ok(())
    }
}

/// `stem` or `stem.exe`.
fn exe(platform: Platform, stem: &str) -> String {
    match platform {
        Platform::Unix => stem.to_owned(),
        Platform::Windows => format!("{stem}.exe"),
    }
}

/// Removes the file when dropped.
struct TempFile(PathBuf);

impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// What to take from the archive: `(file name, an executable in a bin/ folder (required),
/// target name)`.
fn wanted(platform: Platform) -> [(String, bool, String); 3] {
    let ffmpeg = exe(platform, "ffmpeg");
    let ffprobe = exe(platform, "ffprobe");
    [
        (ffprobe.clone(), true, ffprobe),
        ("LICENSE.txt".to_owned(), false, FFMPEG_LICENSE.to_owned()),
        // Last: moved into place last.
        (ffmpeg.clone(), true, ffmpeg),
    ]
}

/// Extracts the wanted files next to their targets as `.part` files, then renames them
/// into place. Any failure removes the parts and leaves existing files alone.
fn unpack(archive: &Path, tar_xz: bool, dir: &Path, platform: Platform) -> Result<(), Error> {
    let wanted = wanted(platform);
    let parts: Vec<TempFile> = wanted
        .iter()
        .map(|(_, _, target)| TempFile(dir.join(format!(".{target}.{}.part", std::process::id()))))
        .collect();
    let mut found = [false; 3];
    let mut take = |path: &Path, reader: &mut dyn Read| -> Result<(), Error> {
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        let in_bin = path
            .parent()
            .and_then(Path::file_name)
            .is_some_and(|p| p == "bin");
        let Some(i) = wanted
            .iter()
            .position(|(n, bin, _)| n == name && (in_bin || !bin))
        else {
            return Ok(());
        };
        if found[i] {
            return Ok(()); // first match wins (e.g. a nested LICENSE.txt)
        }
        let mut out = File::create(&parts[i].0).map_err(|e| io_err(&parts[i].0, e))?;
        std::io::copy(reader, &mut out).map_err(|e| io_err(&parts[i].0, e))?;
        out.sync_all().map_err(|e| io_err(&parts[i].0, e))?;
        found[i] = true;
        Ok(())
    };
    let file = File::open(archive).map_err(|e| io_err(archive, e))?;
    let bad =
        |e: &dyn std::fmt::Display| Error::Failed(format!("ffmpeg install: bad archive: {e}"));
    if tar_xz {
        let xz = lzma_rust2::XzReader::new(BufReader::new(file), true);
        let mut tar = tar::Archive::new(xz);
        for entry in tar.entries().map_err(|e| bad(&e))? {
            let mut entry = entry.map_err(|e| bad(&e))?;
            if !entry.header().entry_type().is_file() {
                continue;
            }
            let path = entry.path().map_err(|e| bad(&e))?.into_owned();
            take(&path, &mut entry)?;
        }
    } else {
        let mut zip = zip::ZipArchive::new(BufReader::new(file)).map_err(|e| bad(&e))?;
        for i in 0..zip.len() {
            let mut entry = zip.by_index(i).map_err(|e| bad(&e))?;
            if !entry.is_file() {
                continue;
            }
            let Some(path) = entry.enclosed_name() else {
                continue;
            };
            take(&path, &mut entry)?;
        }
    }
    for (i, (name, required, _)) in wanted.iter().enumerate() {
        if *required && !found[i] {
            return Err(bad(&format!("no bin/{name}")));
        }
    }
    for (i, (_, executable, target)) in wanted.iter().enumerate() {
        if !found[i] {
            continue;
        }
        let target = dir.join(target);
        if *executable {
            make_executable(&parts[i].0)?;
        }
        std::fs::rename(&parts[i].0, &target).map_err(|e| io_err(&target, e))?;
    }
    Ok(())
}

#[cfg(unix)]
fn make_executable(path: &Path) -> Result<(), Error> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))
        .map_err(|e| io_err(path, e))
}

#[cfg(not(unix))]
fn make_executable(_path: &Path) -> Result<(), Error> {
    Ok(())
}

fn net_err(e: reqwest::Error) -> Error {
    Error::Failed(format!("ffmpeg install: {}", e.without_url()))
}

fn io_err(path: &Path, e: std::io::Error) -> Error {
    Error::Failed(format!("ffmpeg install: {}: {e}", path.display()))
}

#[cfg(test)]
#[path = "ffmpeg_tests.rs"]
pub(super) mod tests;
