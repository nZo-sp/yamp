//! Saving a session (spec 047 D11): a [`SaveJob`] holds the session busy while its
//! segments are exported, and marks it saved at the end. The caller (yampd) runs the
//! export loop, adds the files to the library and reports progress.

use std::path::{Path, PathBuf};

use crate::export::{TrackMeta, export, track_path};
use crate::session::{Session, SessionState};
use crate::{Error, Recorder, Result};

/// A save in progress. Until it is dropped, the session is busy (`SessionBusy` for
/// update, delete, gap detection and another save).
pub struct SaveJob {
    rec: Recorder,
    session: Session,
}

impl Recorder {
    /// Starts saving the stopped session `id`. `SessionBusy` while it is being recorded
    /// or saved; `NoSegments` if it has none.
    pub fn begin_save(&self, id: &str) -> Result<SaveJob> {
        self.check_not_busy(id)?;
        let session = self.session(id)?;
        if session.state != SessionState::Stopped {
            return Err(Error::SessionBusy(id.to_owned()));
        }
        if session.segments.is_empty() {
            return Err(Error::NoSegments(id.to_owned()));
        }
        // Checked and inserted under one lock so two saves can't both start.
        if !self.saving().insert(session.id.clone()) {
            return Err(Error::SessionBusy(id.to_owned()));
        }
        Ok(SaveJob {
            rec: self.clone(),
            session,
        })
    }
}

impl SaveJob {
    /// The session as it was when the save started.
    pub fn session(&self) -> &Session {
        &self.session
    }

    /// Exports segment `index` to a new file under `dir` (see [`track_path`]; folders are
    /// created) and returns its path and metadata.
    pub fn export(&self, index: usize, dir: &Path) -> Result<(PathBuf, TrackMeta)> {
        let s = &self.session;
        let meta = s
            .track_meta(index)
            .ok_or_else(|| Error::Export(format!("no segment {}", index + 1)))?;
        let seg = &s.segments[index];
        let path = track_path(dir, &s.name, &meta);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        export(
            &self.rec.store().wav_path(&s.id),
            s.sample_rate,
            s.channels,
            seg.start_ms,
            seg.end_ms,
            &path,
            &meta,
        )?;
        Ok((path, meta))
    }

    /// Sets the session's `saved` flag.
    pub fn mark_saved(&self) -> Result<()> {
        let mut s = self.rec.store().load(&self.session.id)?;
        s.saved = true;
        self.rec.store().save(&s)
    }
}

impl Drop for SaveJob {
    fn drop(&mut self) {
        self.rec.saving().remove(&self.session.id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SessionStore;
    use crate::recorder::fake::FakeBackend;

    #[test]
    fn a_save_holds_the_session_busy() {
        let dir = tempfile::tempdir().unwrap();
        let cap = FakeBackend::default();
        let rec = Recorder::new(
            SessionStore::new(dir.path()),
            Box::new(cap.clone()),
            std::sync::Arc::new(|_| {}),
        );
        let id = rec.start(None).unwrap().session_id.unwrap();
        assert!(matches!(rec.begin_save(&id), Err(Error::SessionBusy(_))));
        cap.push(&[0.5; 2 * 100]);
        rec.stop().unwrap();

        let job = rec.begin_save(&id).unwrap();
        assert_eq!(job.session().segments.len(), 1);
        assert!(matches!(rec.begin_save(&id), Err(Error::SessionBusy(_))));
        assert!(matches!(rec.delete(&id), Err(Error::SessionBusy(_))));
        let (path, _) = job.export(0, &dir.path().join("lib")).unwrap();
        assert!(path.exists() && path.ends_with("01 Track 1.flac"));
        job.mark_saved().unwrap();
        drop(job);
        assert!(rec.session(&id).unwrap().saved);

        let mut s = rec.session(&id).unwrap();
        s.segments.clear();
        rec.save_session(&s).unwrap();
        assert!(matches!(rec.begin_save(&id), Err(Error::NoSegments(_))));
        rec.delete(&id).unwrap();
    }
}
