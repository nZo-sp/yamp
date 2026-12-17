//! Recording sessions on disk: `<root>/<id>/{audio.wav, peaks.bin, session.json}`.
//!
//! The id is the UTC creation time `YYYYMMDD-HHMMSS` (`-2`, `-3`, … on a clash).
//! `session.json` is written atomically (temp file + rename).

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::{Error, Result, wav};

pub const WAV_FILE: &str = "audio.wav";
pub const PEAKS_FILE: &str = "peaks.bin";
pub const SESSION_FILE: &str = "session.json";

/// The on-disk state of a session. Pause is a runtime state of the recorder; on disk a
/// paused recording is still `Recording`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionState {
    Recording,
    Stopped,
}

/// Metadata fields. As `Session::shared`, the values for every segment; as
/// `Segment::overrides`, per-segment overrides (`tags` are then added to the shared ones).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SegmentMeta {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub artist: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub album: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub album_artist: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub year: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub genre: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
}

/// A range of the recording that will be saved as one track.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Segment {
    pub start_ms: u64,
    pub end_ms: u64,
    /// `None`: `Track N` at export.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub overrides: SegmentMeta,
}

/// `session.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Session {
    pub id: String,
    pub name: String,
    /// Capture source id and display name.
    pub source: String,
    pub source_name: String,
    /// Unix time in ms.
    pub created_ms: u64,
    pub duration_ms: u64,
    pub sample_rate: u32,
    pub channels: u16,
    pub state: SessionState,
    #[serde(default)]
    pub saved: bool,
    #[serde(default)]
    pub segments: Vec<Segment>,
    #[serde(default)]
    pub shared: SegmentMeta,
}

impl Session {
    /// Marks the session stopped at `duration_ms`. A session without segments gets one
    /// covering the whole recording.
    pub fn finish(&mut self, duration_ms: u64) {
        self.state = SessionState::Stopped;
        self.duration_ms = duration_ms;
        if self.segments.is_empty() && duration_ms > 0 {
            self.segments.push(Segment {
                start_ms: 0,
                end_ms: duration_ms,
                ..Segment::default()
            });
        }
    }
}

/// Parameters of a new session.
#[derive(Debug, Clone)]
pub struct NewSession {
    pub source: String,
    pub source_name: String,
    pub sample_rate: u32,
    pub channels: u16,
    pub created_ms: u64,
}

/// The sessions directory.
#[derive(Debug, Clone)]
pub struct SessionStore {
    root: PathBuf,
}

impl SessionStore {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn dir(&self, id: &str) -> PathBuf {
        self.root.join(id)
    }

    pub fn wav_path(&self, id: &str) -> PathBuf {
        self.dir(id).join(WAV_FILE)
    }

    pub fn peaks_path(&self, id: &str) -> PathBuf {
        self.dir(id).join(PEAKS_FILE)
    }

    /// Creates the session directory and its `session.json` (state `Recording`, named
    /// after the creation time).
    pub fn create(&self, new: NewSession) -> Result<Session> {
        std::fs::create_dir_all(&self.root)?;
        let base = time_id(new.created_ms);
        let mut id = base.clone();
        let mut n = 1;
        loop {
            match std::fs::create_dir(self.dir(&id)) {
                Ok(()) => break,
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                    n += 1;
                    id = format!("{base}-{n}");
                }
                Err(e) => return Err(e.into()),
            }
        }
        let session = Session {
            name: format!("Recording {}", display_time(new.created_ms)),
            id,
            source: new.source,
            source_name: new.source_name,
            created_ms: new.created_ms,
            duration_ms: 0,
            sample_rate: new.sample_rate,
            channels: new.channels,
            state: SessionState::Recording,
            saved: false,
            segments: Vec::new(),
            shared: SegmentMeta::default(),
        };
        self.save(&session)?;
        Ok(session)
    }

    pub fn load(&self, id: &str) -> Result<Session> {
        if !valid_id(id) {
            return Err(Error::NoSuchSession(id.to_owned()));
        }
        let text = match std::fs::read_to_string(self.dir(id).join(SESSION_FILE)) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Err(Error::NoSuchSession(id.to_owned()));
            }
            Err(e) => return Err(e.into()),
        };
        let mut s: Session = serde_json::from_str(&text)?;
        // The directory name wins (a copied folder keeps working).
        s.id = id.to_owned();
        Ok(s)
    }

    /// Writes `session.json` atomically.
    pub fn save(&self, session: &Session) -> Result<()> {
        if !valid_id(&session.id) || !self.dir(&session.id).is_dir() {
            return Err(Error::NoSuchSession(session.id.clone()));
        }
        let dir = self.dir(&session.id);
        let tmp = dir.join(format!("{SESSION_FILE}.tmp"));
        std::fs::write(&tmp, serde_json::to_vec_pretty(session)?)?;
        std::fs::rename(&tmp, dir.join(SESSION_FILE))?;
        Ok(())
    }

    /// All readable sessions: unsaved first, then newest first. Unreadable ones are
    /// skipped with a warning.
    pub fn list(&self) -> Result<Vec<Session>> {
        let entries = match std::fs::read_dir(&self.root) {
            Ok(e) => e,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(e.into()),
        };
        let mut out = Vec::new();
        for entry in entries.flatten() {
            let Some(id) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            if !entry.path().join(SESSION_FILE).is_file() {
                continue;
            }
            match self.load(&id) {
                Ok(s) => out.push(s),
                Err(e) => tracing::warn!("recording session {id}: {e}"),
            }
        }
        out.sort_by(|a, b| {
            (a.saved, std::cmp::Reverse(a.created_ms), &a.id).cmp(&(
                b.saved,
                std::cmp::Reverse(b.created_ms),
                &b.id,
            ))
        });
        Ok(out)
    }

    /// Deletes the session directory.
    pub fn delete(&self, id: &str) -> Result<()> {
        if !valid_id(id) || !self.dir(id).join(SESSION_FILE).is_file() {
            return Err(Error::NoSuchSession(id.to_owned()));
        }
        std::fs::remove_dir_all(self.dir(id))?;
        Ok(())
    }

    /// Startup recovery: every session left in `Recording` (the daemon died while
    /// recording) gets its WAV header repaired and is closed as `Stopped`. Returns the
    /// recovered ids.
    pub fn recover(&self) -> Result<Vec<String>> {
        let mut out = Vec::new();
        for mut s in self.list()? {
            if s.state != SessionState::Recording {
                continue;
            }
            let frames = match wav::repair(&self.wav_path(&s.id), s.channels) {
                Ok(f) => f,
                Err(e) => {
                    tracing::warn!("recording session {}: wav repair failed: {e}", s.id);
                    0
                }
            };
            s.finish(frames * 1000 / u64::from(s.sample_rate.max(1)));
            self.save(&s)?;
            tracing::info!(
                "recording session {} recovered ({} ms)",
                s.id,
                s.duration_ms
            );
            out.push(s.id);
        }
        Ok(out)
    }
}

/// Session ids are plain directory names (no separators, no `.`/`..`).
fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id != "."
        && id != ".."
        && !id.contains(['/', '\\', ':'])
        && !id.starts_with('.')
}

/// `YYYYMMDD-HHMMSS` (UTC).
fn time_id(ms: u64) -> String {
    let (y, mo, d, h, mi, s) = civil(ms);
    format!("{y:04}{mo:02}{d:02}-{h:02}{mi:02}{s:02}")
}

/// `YYYY-MM-DD HH:MM` (UTC).
fn display_time(ms: u64) -> String {
    let (y, mo, d, h, mi, _) = civil(ms);
    format!("{y:04}-{mo:02}-{d:02} {h:02}:{mi:02}")
}

/// Unix ms → UTC (year, month, day, hour, minute, second). Howard Hinnant's
/// days-to-civil algorithm.
fn civil(ms: u64) -> (i64, u32, u32, u32, u32, u32) {
    let secs = (ms / 1000) as i64;
    let days = secs.div_euclid(86_400);
    let tod = secs.rem_euclid(86_400) as u32;
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = yoe + era * 400 + i64::from(m <= 2);
    (y, m, d, tod / 3600, tod / 60 % 60, tod % 60)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::WavWriter;

    // 2026-12-17 12:15:30 UTC.
    const T: u64 = 1_797_509_730_000;

    fn new(created_ms: u64) -> NewSession {
        NewSession {
            source: "pulseaudio:x.monitor".into(),
            source_name: "Monitor of X".into(),
            sample_rate: 48_000,
            channels: 2,
            created_ms,
        }
    }

    #[test]
    fn civil_time() {
        assert_eq!(time_id(0), "19700101-000000");
        assert_eq!(time_id(T), "20261217-121530");
        assert_eq!(display_time(T), "2026-12-17 12:15");
        // Leap day.
        assert_eq!(time_id(1_709_164_800_000), "20240229-000000");
    }

    #[test]
    fn create_load_save_list_delete() {
        let dir = tempfile::tempdir().unwrap();
        let store = SessionStore::new(dir.path().join("recordings"));
        assert!(store.list().unwrap().is_empty());
        let a = store.create(new(T)).unwrap();
        assert_eq!(a.id, "20261217-121530");
        assert_eq!(a.name, "Recording 2026-12-17 12:15");
        let b = store.create(new(T)).unwrap();
        assert_eq!(b.id, "20261217-121530-2");
        let mut c = store.create(new(T + 60_000)).unwrap();
        c.saved = true;
        c.shared.artist = Some("DJ".into());
        c.finish(5000);
        store.save(&c).unwrap();
        assert_eq!(store.load(&c.id).unwrap(), c);
        assert_eq!(c.segments.len(), 1);
        assert_eq!(c.segments[0].end_ms, 5000);

        let ids: Vec<_> = store.list().unwrap().into_iter().map(|s| s.id).collect();
        assert_eq!(ids, [a.id.clone(), b.id.clone(), c.id.clone()]);

        store.delete(&b.id).unwrap();
        assert!(!store.dir(&b.id).exists());
        assert!(matches!(store.delete(&b.id), Err(Error::NoSuchSession(_))));
        assert!(matches!(store.load("../etc"), Err(Error::NoSuchSession(_))));
        assert!(matches!(store.delete(".."), Err(Error::NoSuchSession(_))));
    }

    #[test]
    fn list_skips_broken_sessions() {
        let dir = tempfile::tempdir().unwrap();
        let store = SessionStore::new(dir.path());
        store.create(new(T)).unwrap();
        std::fs::create_dir(dir.path().join("junk")).unwrap();
        std::fs::write(dir.path().join("junk").join(SESSION_FILE), "{").unwrap();
        std::fs::create_dir(dir.path().join("empty")).unwrap();
        assert_eq!(store.list().unwrap().len(), 1);
    }

    #[test]
    fn recover_closes_recording_sessions() {
        let dir = tempfile::tempdir().unwrap();
        let store = SessionStore::new(dir.path());
        let s = store.create(new(T)).unwrap();
        let mut w = WavWriter::create(&store.wav_path(&s.id), 48_000, 2).unwrap();
        w.write(&vec![0.1; 48_000 * 2 * 3 / 2]).unwrap(); // 1.5 s, header not updated
        drop(w); // BufWriter flushes the data on drop; the header still says 0
        let mut done = store.create(new(T + 1000)).unwrap();
        done.finish(1000);
        store.save(&done).unwrap();

        assert_eq!(store.recover().unwrap(), std::slice::from_ref(&s.id));
        let r = store.load(&s.id).unwrap();
        assert_eq!(r.state, SessionState::Stopped);
        assert_eq!(r.duration_ms, 1500);
        assert_eq!(r.segments.len(), 1);
        assert_eq!(store.load(&done.id).unwrap(), done);
        assert!(store.recover().unwrap().is_empty());
    }
}
