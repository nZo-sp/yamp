//! `yt-dlp` downloads (D11): m4a if the track has it; otherwise mp3 through ffmpeg if
//! present; otherwise a clear error.
//!
//! yt-dlp runs in its own process group. If the download future is dropped before yt-dlp
//! exits (cancel, shutdown), the whole group is killed (ffmpeg included) and partial files
//! are removed.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Stdio;

use tokio::io::{AsyncBufReadExt, AsyncReadExt, BufReader};
use tokio::process::Command;
use tokio::sync::watch;

use super::progress::{self, Line};
use crate::{Error, Progress, RemoteTrack};

/// Output file name inside the destination folder (spec 001).
pub(super) const OUTPUT_TEMPLATE: &str = "%(uploader)s - %(title)s [%(id)s].%(ext)s";
const NO_FORMAT: &str = "Requested format is not available";

/// A YouTube video id: what we accept, so a request can't smuggle in arbitrary URLs/options.
fn valid_id(id: &str) -> bool {
    (1..=64).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// The yt-dlp arguments for one download.
pub(super) fn args(id: &str, dest_dir: &Path, ffmpeg: bool) -> Vec<OsString> {
    let mut a: Vec<OsString> = [
        // A user config could change the format or output (`-x --audio-format opus`).
        "--ignore-config",
        "--no-playlist",
        "--no-warnings",
        "--newline",
        "--progress",
        "--progress-template",
        progress::TEMPLATE,
        "--print",
        progress::FILE_TEMPLATE,
        "-o",
        OUTPUT_TEMPLATE,
    ]
    .into_iter()
    .map(Into::into)
    .collect();
    a.push("-P".into());
    a.push(dest_dir.into());
    if ffmpeg {
        // m4a is kept as is; anything else is converted to mp3.
        a.extend(
            [
                "-f",
                "bestaudio[ext=m4a]/bestaudio",
                "-x",
                "--audio-format",
                "m4a>m4a/mp3",
            ]
            .map(Into::into),
        );
    } else {
        a.extend(["-f", "bestaudio[ext=m4a]"].map(Into::into));
    }
    a.push("--".into());
    a.push(format!("https://www.youtube.com/watch?v={id}").into());
    a
}

pub(super) async fn download(
    bin: &Path,
    ffmpeg: bool,
    track: &RemoteTrack,
    dest_dir: &Path,
    progress_tx: &watch::Sender<Progress>,
) -> Result<PathBuf, Error> {
    if !valid_id(&track.id) {
        return Err(Error::Failed(format!("invalid video id: {:?}", track.id)));
    }
    let mut child = Command::new(bin)
        .args(args(&track.id, dest_dir, ffmpeg))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0)
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| Error::Failed(format!("cannot run {}: {e}", bin.display())))?;
    // Declared after `child`, so it is dropped first.
    let mut guard = Cleanup {
        pgid: child.id(),
        dir: dest_dir.to_owned(),
        id: track.id.clone(),
    };
    let stdout = child.stdout.take().expect("piped stdout");
    let mut stderr = child.stderr.take().expect("piped stderr");

    let read_stdout = async {
        let mut file = None;
        let mut lines = BufReader::new(stdout).split(b'\n');
        while let Ok(Some(line)) = lines.next_segment().await {
            match progress::parse_line(&line) {
                Line::Progress(p) => {
                    progress_tx.send_replace(p);
                }
                Line::File(f) => file = Some(f),
                Line::Other => {}
            }
        }
        file
    };
    let read_stderr = async {
        let mut buf = Vec::new();
        let _ = stderr.read_to_end(&mut buf).await;
        buf
    };
    let (file, err) = tokio::join!(read_stdout, read_stderr);
    let status = child
        .wait()
        .await
        .map_err(|e| Error::Failed(format!("yt-dlp: {e}")))?;
    guard.pgid = None; // exited: nothing left to kill

    if !status.success() {
        let text = String::from_utf8_lossy(&err);
        if !ffmpeg && text.contains(NO_FORMAT) {
            return Err(Error::Failed(
                "no m4a audio for this track, and ffmpeg (needed to convert to mp3) is not \
                 installed"
                    .into(),
            ));
        }
        return Err(Error::Failed(super::failure_message(&err, status)));
    }
    match file {
        Some(f) if f.is_file() => {
            guard.dir = PathBuf::new(); // success: keep everything
            Ok(f)
        }
        Some(f) => Err(Error::Failed(format!(
            "yt-dlp reported {} but it does not exist",
            f.display()
        ))),
        None => Err(Error::Failed(
            "yt-dlp did not report a downloaded file".into(),
        )),
    }
}

/// Kills a still-running yt-dlp group and removes this track's partial files.
struct Cleanup {
    pgid: Option<u32>,
    /// Empty = nothing to clean up.
    dir: PathBuf,
    id: String,
}

impl Drop for Cleanup {
    fn drop(&mut self) {
        if let Some(pgid) = self.pgid {
            // No safe killpg in std; `kill -- -PGID` signals the whole group.
            let _ = std::process::Command::new("kill")
                .args(["-s", "KILL", "--", &format!("-{pgid}")])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
        if !self.dir.as_os_str().is_empty() {
            remove_partials(&self.dir, &self.id);
        }
    }
}

/// Removes yt-dlp's temporary files (`.part`, `.part-FragN`, `.ytdl`) of video `id`.
fn remove_partials(dir: &Path, id: &str) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let tag = format!("[{id}]");
    for e in entries.flatten() {
        let name = e.file_name();
        let name = name.to_string_lossy();
        let partial =
            name.ends_with(".part") || name.ends_with(".ytdl") || name.contains(".part-Frag");
        if partial && name.contains(&tag) {
            match std::fs::remove_file(e.path()) {
                Ok(()) => tracing::debug!(file = %name, "removed partial download"),
                Err(err) => tracing::warn!(file = %name, "cannot remove partial download: {err}"),
            }
        }
    }
}

#[cfg(test)]
#[path = "download_tests.rs"]
mod tests;
