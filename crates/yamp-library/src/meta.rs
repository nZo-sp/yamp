//! Writing song metadata into audio files (lofty), shared by song edits and downloads.

use std::path::Path;
use std::time::UNIX_EPOCH;

use lofty::config::WriteOptions;
use lofty::prelude::*;
use lofty::tag::Tag;
use lofty::tag::items::Timestamp;

use crate::scan::content_hash;
use crate::{Error, Result};

/// A metadata change. `None` = leave the field as is. For text fields `Some("")` clears the
/// field (except the title, which can't be empty); for the year `Some(0)` clears it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MetaEdit {
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub year: Option<i32>,
    pub genre: Option<String>,
}

impl MetaEdit {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// Trims text fields; rejects an empty title and a year outside 0..=9999.
    pub fn normalized(mut self) -> Result<Self> {
        for v in [
            &mut self.title,
            &mut self.artist,
            &mut self.album,
            &mut self.genre,
        ]
        .into_iter()
        .flatten()
        {
            *v = v.trim().to_string();
        }
        if self.title.as_deref() == Some("") {
            return Err(Error::InvalidEdit("title can't be empty"));
        }
        if self.year.is_some_and(|y| !(0..=9999).contains(&y)) {
            return Err(Error::InvalidEdit("year must be 0..=9999 (0 clears it)"));
        }
        Ok(self)
    }
}

/// Size, mtime and content hash of a file, as the scanner records them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileState {
    pub size: u64,
    pub mtime_ms: i64,
    pub hash: u64,
}

impl FileState {
    pub fn of(path: &Path) -> std::io::Result<Self> {
        let m = std::fs::metadata(path)?;
        let mtime_ms = m
            .modified()?
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);
        Ok(Self {
            size: m.len(),
            mtime_ms,
            hash: content_hash(path)?,
        })
    }
}

/// Writes `edit` into the file's primary tag (created if missing; other fields and other
/// tags are kept) and returns the file's new state.
pub fn write_meta(path: &Path, edit: &MetaEdit) -> Result<FileState> {
    let err = |e: &dyn std::fmt::Display| Error::Meta(path.into(), e.to_string());
    let mut tf = lofty::read_from_path(path).map_err(|e| err(&e))?;
    if tf.primary_tag_mut().is_none() {
        tf.insert_tag(Tag::new(tf.primary_tag_type()));
    }
    let tag = tf.primary_tag_mut().expect("inserted above");

    if let Some(t) = &edit.title {
        tag.set_title(t.clone());
    }
    match edit.artist.as_deref() {
        None => {}
        Some("") => tag.remove_artist(),
        Some(s) => tag.set_artist(s.into()),
    }
    match edit.album.as_deref() {
        None => {}
        Some("") => tag.remove_album(),
        Some(s) => tag.set_album(s.into()),
    }
    match edit.genre.as_deref() {
        None => {}
        Some("") => tag.remove_genre(),
        Some(s) => tag.set_genre(s.into()),
    }
    match edit.year {
        None => {}
        Some(0) => tag.remove_date(),
        Some(y) => tag.set_date(Timestamp {
            year: y as u16,
            ..Default::default()
        }),
    }
    tag.save_to_path(path, WriteOptions::default())
        .map_err(|e| err(&e))?;
    FileState::of(path).map_err(|e| Error::Io(path.into(), e))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scan::tests::wav;
    use crate::{Library, LyricsFormat, LyricsSource, scan};
    use std::fs;

    fn edit() -> MetaEdit {
        MetaEdit {
            title: Some(" New Title ".into()),
            artist: Some("Band".into()),
            album: Some("Record".into()),
            year: Some(1999),
            genre: Some("Rock".into()),
        }
        .normalized()
        .unwrap()
    }

    #[test]
    fn normalized_validates() {
        assert_eq!(edit().title.as_deref(), Some("New Title"));
        let bad = |e: MetaEdit| e.normalized().is_err();
        assert!(bad(MetaEdit {
            title: Some("  ".into()),
            ..Default::default()
        }));
        assert!(bad(MetaEdit {
            year: Some(-1),
            ..Default::default()
        }));
        assert!(MetaEdit::default().is_empty());
    }

    #[test]
    fn written_edit_survives_rescan_and_clears() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let path = root.join("a.wav");
        wav(&path, 1, 800);
        let mut lib = Library::open_in_memory().unwrap();
        scan(&mut lib, root).unwrap();
        let id = lib.song_by_path("a.wav").unwrap().unwrap().id;

        let state = write_meta(&path, &edit()).unwrap();
        let s = lib.apply_edit(id, &edit(), Some(state)).unwrap();
        assert_eq!(
            (s.title.as_str(), s.artist.as_deref(), s.album.as_deref()),
            ("New Title", Some("Band"), Some("Record"))
        );
        assert_eq!((s.year, s.genre.as_deref()), (Some(1999), Some("Rock")));
        assert_eq!(s.hash, state.hash);

        // The DB already matches the file: nothing to do for the scanner.
        let r = scan(&mut lib, root).unwrap();
        assert_eq!((r.unchanged, r.updated), (1, 0));

        // Clearing fields removes them from the file too; a forced re-read agrees.
        let clear = MetaEdit {
            album: Some(String::new()),
            year: Some(0),
            ..Default::default()
        };
        let state = write_meta(&path, &clear).unwrap();
        let s = lib.apply_edit(id, &clear, Some(state)).unwrap();
        assert_eq!((s.album, s.year), (None, None));
        lib.conn
            .execute("UPDATE songs SET size = 0 WHERE id = ?1", [id.0])
            .unwrap();
        assert_eq!(scan(&mut lib, root).unwrap().updated, 1);
        let s = lib.song(id).unwrap();
        assert_eq!(
            (s.title.as_str(), s.artist.as_deref(), s.album, s.year),
            ("New Title", Some("Band"), None, None)
        );
    }

    #[test]
    fn unwritable_edit_becomes_override_until_a_write() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let path = root.join("a.wav");
        wav(&path, 1, 800);
        let mut lib = Library::open_in_memory().unwrap();
        scan(&mut lib, root).unwrap();
        let id = lib.song_by_path("a.wav").unwrap().unwrap().id;

        // Not an audio file lofty can parse: the write fails.
        let bogus = root.join("bogus.mp3");
        fs::write(&bogus, b"not audio").unwrap();
        assert!(matches!(write_meta(&bogus, &edit()), Err(Error::Meta(..))));

        let s = lib.apply_edit(id, &edit(), None).unwrap();
        assert_eq!((s.title.as_str(), s.year), ("New Title", Some(1999)));
        // A rescan of a changed file keeps the override.
        wav(&path, 2, 900);
        scan(&mut lib, root).unwrap();
        assert_eq!(lib.song(id).unwrap().title, "New Title");

        // A later successful write of the title clears only its override.
        let t = MetaEdit {
            title: Some("Written".into()),
            ..Default::default()
        };
        let state = write_meta(&path, &t).unwrap();
        let s = lib.apply_edit(id, &t, Some(state)).unwrap();
        assert_eq!((s.title.as_str(), s.year), ("Written", Some(1999)));
    }

    #[test]
    fn retag_and_rename_keeps_identity() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let old = root.join("uploader - video [abcdEF_12-x].wav");
        wav(&old, 1, 800);
        wav(&root.join("other [zzzzzzzz].wav"), 2, 800);
        let mut lib = Library::open_in_memory().unwrap();
        scan(&mut lib, root).unwrap();
        let id = lib
            .song_by_path("uploader - video [abcdEF_12-x].wav")
            .unwrap()
            .unwrap()
            .id;
        lib.add_tag(id, "rock").unwrap();
        lib.set_lyrics(id, "words", LyricsFormat::Plain, LyricsSource::User)
            .unwrap();

        // Changed content (new tags) and a new name: the hash no longer matches.
        write_meta(&old, &edit()).unwrap();
        let new = "Band - New Title [abcdEF_12-x].wav";
        fs::rename(&old, root.join(new)).unwrap();
        let r = scan(&mut lib, root).unwrap();
        assert_eq!((r.moved, r.added, r.missing), (1, 0, 0));
        let s = lib.song(id).unwrap();
        assert_eq!((s.rel_path.as_str(), s.title.as_str()), (new, "New Title"));
        assert_eq!(lib.tags(id).unwrap(), vec!["rock"]);
        assert!(lib.lyrics(id).unwrap().is_some());
    }

    /// Manual check on a real file: `YAMP_META_SAMPLE=/path/x.m4a cargo test -p
    /// yamp-library real_write -- --ignored --nocapture` (the file is copied first).
    #[test]
    #[ignore]
    fn real_write() {
        let src = std::path::PathBuf::from(std::env::var("YAMP_META_SAMPLE").unwrap());
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(src.file_name().unwrap());
        fs::copy(&src, &path).unwrap();
        write_meta(&path, &edit()).unwrap();
        let tf = lofty::read_from_path(&path).unwrap();
        let tag = tf.primary_tag().unwrap();
        println!(
            "{:?} {:?} {:?} {:?} {:?}",
            tag.title(),
            tag.artist(),
            tag.album(),
            tag.date(),
            tag.genre()
        );
        assert_eq!(tag.title().as_deref(), Some("New Title"));
        assert_eq!(tag.date().map(|d| d.year), Some(1999));
        assert!(tf.properties().duration().as_secs() > 0);
    }
}
