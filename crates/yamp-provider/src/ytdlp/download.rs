//! `yt-dlp` downloads (D11): m4a if the track has it; otherwise mp3 through ffmpeg if
//! present; otherwise a clear error.
//!
//! yt-dlp also prints the raw metadata fields; they are resolved (`meta.rs`) and the file
//! is renamed to `Artist - Title [id].ext` (M3).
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

use super::meta::{RawMeta, resolve_meta};
use super::progress::{self, Line};
use crate::{Download, Error, Progress, RemoteTrack, TrackMeta};

/// yt-dlp's output file name inside the destination folder (spec 001); kept when the
/// resolved name can't be used.
pub(super) const OUTPUT_TEMPLATE: &str = "%(uploader)s - %(title)s [%(id)s].%(ext)s";
/// Byte cap of the `Artist - Title` part of a renamed file (names are limited to 255).
const MAX_STEM: usize = 180;
const NO_FORMAT: &str = "Requested format is not available";

/// A YouTube video id: what we accept, so a request can't smuggle in arbitrary URLs/options.
fn valid_id(id: &str) -> bool {
    (1..=64).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// Where yt-dlp finds ffmpeg (and ffprobe).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ffmpeg {
    Missing,
    OnPath,
    /// The managed copy in this folder (spec 023, M8): passed as `--ffmpeg-location`.
    Managed(PathBuf),
}

impl Ffmpeg {
    pub fn works(&self) -> bool {
        *self != Self::Missing
    }
}

/// The yt-dlp arguments for one download.
pub(super) fn args(id: &str, dest_dir: &Path, ffmpeg: &Ffmpeg) -> Vec<OsString> {
    let mut a: Vec<OsString> = [
        // A user config could change the format or output (`-x --audio-format opus`).
        "--ignore-config",
        "--no-playlist",
        "--no-warnings",
        "--newline",
        #[cfg(windows)]
        "--encoding",
        #[cfg(windows)]
        "utf-8",
        "--progress",
        "--progress-template",
        progress::TEMPLATE,
        "--embed-metadata",
        "--print",
        progress::FILE_TEMPLATE,
        "--print",
        progress::META_TEMPLATE,
        "-o",
        OUTPUT_TEMPLATE,
    ]
    .into_iter()
    .map(Into::into)
    .collect();
    a.push("-P".into());
    a.push(dest_dir.into());
    if let Ffmpeg::Managed(dir) = ffmpeg {
        a.push("--ffmpeg-location".into());
        a.push(dir.into());
    }
    if ffmpeg.works() {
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
    ffmpeg: &Ffmpeg,
    track: &RemoteTrack,
    dest_dir: &Path,
    progress_tx: &watch::Sender<Progress>,
) -> Result<Download, Error> {
    if !valid_id(&track.id) {
        return Err(Error::Failed(format!("invalid video id: {:?}", track.id)));
    }
    let mut command = Command::new(bin);
    command
        .args(args(&track.id, dest_dir, ffmpeg))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(unix)]
    command.process_group(0);
    let mut child = command
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| Error::Failed(format!("cannot run {}: {e}", bin.display())))?;
    // Declared after `child`, so it is dropped first.
    let mut guard = Cleanup {
        pid: child.id(),
        dir: dest_dir.to_owned(),
        id: track.id.clone(),
    };
    let stdout = child.stdout.take().expect("piped stdout");
    let mut stderr = child.stderr.take().expect("piped stderr");

    let read_stdout = async {
        let (mut file, mut meta) = (None, None);
        let mut lines = BufReader::new(stdout).split(b'\n');
        while let Ok(Some(line)) = lines.next_segment().await {
            match progress::parse_line(&line) {
                Line::Progress(p) => {
                    progress_tx.send_replace(p);
                }
                Line::File(f) => file = Some(f),
                Line::Meta(m) => meta = Some(m),
                Line::Other => {}
            }
        }
        (file, meta)
    };
    let read_stderr = async {
        let mut buf = Vec::new();
        let _ = stderr.read_to_end(&mut buf).await;
        buf
    };
    let ((file, meta), err) = tokio::join!(read_stdout, read_stderr);
    let status = child
        .wait()
        .await
        .map_err(|e| Error::Failed(format!("yt-dlp: {e}")))?;
    guard.pid = None; // exited: nothing left to kill

    if !status.success() {
        let text = String::from_utf8_lossy(&err);
        if !ffmpeg.works() && text.contains(NO_FORMAT) {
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
            let meta = parse_meta(meta.as_deref(), track);
            let path = match &meta {
                Some(m) => rename(f, m, &track.id),
                None => f,
            };
            Ok(Download { path, meta })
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

/// Resolves the printed metadata; `None` (with a warning) if yt-dlp printed none or garbage.
fn parse_meta(json: Option<&[u8]>, track: &RemoteTrack) -> Option<TrackMeta> {
    let Some(json) = json else {
        tracing::warn!(id = %track.id, "yt-dlp printed no metadata");
        return None;
    };
    match serde_json::from_slice::<serde_json::Value>(json) {
        Ok(v) if v.is_object() => Some(resolve_meta(&RawMeta::from_json(&v), &track.title)),
        _ => {
            let text = String::from_utf8_lossy(json);
            tracing::warn!(id = %track.id, "unreadable yt-dlp metadata: {text}");
            None
        }
    }
}

/// `Artist - Title [id].ext` (or `Title [id].ext`) for `meta`, safe as a file name: no
/// separators, Windows-invalid characters, NUL or control characters, no leading `.`, no
/// trailing spaces/dots, no reserved Windows device name, and at most [`MAX_STEM`] bytes
/// before the ` [id]`.
pub(super) fn file_name(meta: &TrackMeta, id: &str, ext: &str) -> String {
    let stem = match &meta.artist {
        Some(a) => format!("{a} - {}", meta.title),
        None => meta.title.clone(),
    };
    let stem: String = stem
        .chars()
        .map(|c| {
            if c == '/'
                || (cfg!(windows) && matches!(c, '\\' | '<' | '>' | ':' | '"' | '|' | '?' | '*'))
            {
                '_'
            } else {
                c
            }
        })
        .filter(|c| !c.is_control())
        .collect();
    let stem = stem.trim().trim_start_matches('.').trim_start();
    let stem = if cfg!(windows) {
        stem.trim_end_matches([' ', '.'])
    } else {
        stem
    };
    let mut stem = stem.to_owned();
    if cfg!(windows) && is_reserved_device_name(&stem) {
        stem.insert(0, '_');
    }
    if stem.len() > MAX_STEM {
        let mut end = MAX_STEM;
        while !stem.is_char_boundary(end) {
            end -= 1;
        }
        stem.truncate(end);
        stem.truncate(stem.trim_end().len());
    }
    let name = if stem.is_empty() {
        format!("[{id}]")
    } else {
        format!("{stem} [{id}]")
    };
    if ext.is_empty() {
        name
    } else {
        format!("{name}.{ext}")
    }
}

fn is_reserved_device_name(stem: &str) -> bool {
    matches!(
        stem.to_ascii_uppercase().as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    )
}

/// Renames yt-dlp's file to [`file_name`]; keeps yt-dlp's name if the target exists or the
/// rename fails.
fn rename(path: PathBuf, meta: &TrackMeta, id: &str) -> PathBuf {
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
    let target = path.with_file_name(file_name(meta, id, ext));
    if target == path {
        return path;
    }
    if target.exists() {
        tracing::warn!(target = %target.display(), "rename target exists, keeping yt-dlp's name");
        return path;
    }
    match std::fs::rename(&path, &target) {
        Ok(()) => target,
        Err(e) => {
            tracing::warn!(file = %path.display(), "cannot rename download: {e}");
            path
        }
    }
}

/// Kills a still-running yt-dlp process tree and removes this track's partial files.
struct Cleanup {
    pid: Option<u32>,
    /// Empty = nothing to clean up.
    dir: PathBuf,
    id: String,
}

impl Drop for Cleanup {
    fn drop(&mut self) {
        #[cfg(unix)]
        if let Some(pid) = self.pid {
            // No safe killpg in std; `kill -- -PGID` signals the whole group.
            let _ = std::process::Command::new("kill")
                .args(["-s", "KILL", "--", &format!("-{pid}")])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
        #[cfg(windows)]
        if let Some(pid) = self.pid {
            // Tokio has no process-group API on Windows; taskkill /T includes ffmpeg.
            let _ = std::process::Command::new("taskkill")
                .args(["/PID", &pid.to_string(), "/T", "/F"])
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

// The fixtures use POSIX shell scripts as fake yt-dlp processes.
#[cfg(all(test, unix))]
#[path = "download_tests.rs"]
mod tests;
