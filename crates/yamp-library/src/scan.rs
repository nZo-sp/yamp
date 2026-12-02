//! Library scanner: walks the library folder and reconciles it with the DB (spec D5).
//!
//! - Files whose size and mtime are unchanged are skipped (no hashing, no tag reading).
//! - A new path whose hash matches a missing song (missing before, or vanished in this
//!   scan) is a move: the old row gets the new path and keeps its tags and lyrics.
//! - Otherwise, a new path with the same `[token]` in its file name as a missing song
//!   (e.g. a download's video id) is also a move: covers a file re-tagged and renamed.
//! - Songs whose file is gone are flagged `missing`, never deleted. Songs under a path the
//!   walk could not read (permission error, dangling symlink) are left as they are.

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use lofty::prelude::*;
use xxhash_rust::xxh3::Xxh3;

use crate::{Error, Library, NewSong, Result, Song, SongId};

/// File extensions the scanner picks up (lowercase).
pub const AUDIO_EXTENSIONS: &[&str] = &["mp3", "flac", "ogg", "wav", "m4a", "aac"];

const HASH_CHUNK: u64 = 1024 * 1024;

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct ScanReport {
    pub added: usize,
    /// Known path whose content changed, or that came back after being missing.
    pub updated: usize,
    pub moved: usize,
    /// Songs newly flagged missing in this scan.
    pub missing: usize,
    pub unchanged: usize,
    /// Per-file problems (path, message). They don't abort the scan.
    pub errors: Vec<(String, String)>,
}

impl ScanReport {
    /// Whether the scan changed anything in the DB.
    pub fn changed(&self) -> bool {
        self.added + self.updated + self.moved + self.missing > 0
    }
}

/// Scans `root` and reconciles the DB with it, in one transaction.
pub fn scan(lib: &mut Library, root: &Path) -> Result<ScanReport> {
    let meta = std::fs::metadata(root).map_err(|e| Error::Io(root.into(), e))?;
    if !meta.is_dir() {
        return Err(Error::Io(
            root.into(),
            std::io::Error::new(std::io::ErrorKind::NotADirectory, "not a directory"),
        ));
    }

    let mut report = ScanReport::default();
    let (on_disk, unreadable) = walk(root, &mut report.errors);

    // IMMEDIATE: a deferred transaction that reads first fails at once ("database is
    // locked") when another connection writes before its first write; this one waits
    // for the busy timeout instead.
    let tx =
        rusqlite::Transaction::new_unchecked(&lib.conn, rusqlite::TransactionBehavior::Immediate)?;
    let known: HashMap<String, Song> = lib
        .songs()?
        .into_iter()
        .map(|s| (s.rel_path.clone(), s))
        .collect();

    // 1. Known paths: skip if unchanged, refresh otherwise. Collect new paths.
    let mut new_files = Vec::new();
    for (rel, stat) in &on_disk {
        match known.get(rel) {
            Some(s) if !s.missing && s.size == stat.size && s.mtime_ms == stat.mtime_ms => {
                report.unchanged += 1;
            }
            Some(s) => match read_file(root, rel, stat) {
                Ok(new) => {
                    lib.update_song(s.id, &new)?;
                    report.updated += 1;
                }
                Err(e) => report.errors.push((rel.clone(), e)),
            },
            None => new_files.push((rel, stat)),
        }
    }

    // 2. Vanished paths become missing; they and the already-missing songs are move targets.
    let present: HashSet<&str> = on_disk.iter().map(|(r, _)| r.as_str()).collect();
    let mut move_targets: HashMap<u64, Vec<SongId>> = HashMap::new();
    let mut token_targets: HashMap<&str, Vec<SongId>> = HashMap::new();
    let mut newly_missing: HashSet<SongId> = HashSet::new();
    let mut songs: Vec<&Song> = known.values().collect();
    songs.sort_by_key(|s| s.id); // deterministic: oldest song wins a hash tie
    for s in songs {
        if present.contains(s.rel_path.as_str()) || unreadable.covers(&s.rel_path) {
            continue;
        }
        if !s.missing {
            lib.set_missing(s.id, true)?;
            newly_missing.insert(s.id);
        }
        move_targets.entry(s.hash).or_default().push(s.id);
        if let Some(t) = file_token(&s.rel_path) {
            token_targets.entry(t).or_default().push(s.id);
        }
    }

    // 3. New paths: a move if the hash (or else the file-name token) matches a missing
    // song, otherwise an insert. `on_disk` is sorted, so `new_files` is too: pairing is
    // deterministic.
    let mut taken: HashSet<SongId> = HashSet::new();
    let pop = |ids: Option<&mut Vec<SongId>>, taken: &mut HashSet<SongId>| {
        let ids = ids?;
        while !ids.is_empty() {
            let id = ids.remove(0);
            if taken.insert(id) {
                return Some(id);
            }
        }
        None
    };
    for (rel, stat) in new_files {
        let new = match read_file(root, rel, stat) {
            Ok(n) => n,
            Err(e) => {
                report.errors.push((rel.clone(), e));
                continue;
            }
        };
        let target = pop(move_targets.get_mut(&new.hash), &mut taken).or_else(|| {
            let token = file_token(rel)?;
            pop(token_targets.get_mut(token), &mut taken)
        });
        match target {
            Some(id) => {
                lib.update_song(id, &new)?;
                report.moved += 1;
                newly_missing.remove(&id);
            }
            None => {
                lib.insert_song(&new)?;
                report.added += 1;
            }
        }
    }

    report.missing = newly_missing.len();
    tx.commit()?;
    tracing::info!(
        added = report.added,
        updated = report.updated,
        moved = report.moved,
        missing = report.missing,
        unchanged = report.unchanged,
        errors = report.errors.len(),
        "library scan done"
    );
    Ok(report)
}

#[derive(Debug, Clone, Copy)]
struct Stat {
    size: u64,
    mtime_ms: i64,
}

/// Paths the walk failed on. Songs at or under them may still exist, so they must not be
/// flagged missing.
#[derive(Default)]
struct Unreadable {
    /// Relative paths (`""` = the whole library).
    prefixes: Vec<String>,
}

impl Unreadable {
    fn covers(&self, rel: &str) -> bool {
        self.prefixes.iter().any(|p| {
            p.is_empty()
                || rel == p
                || (rel.starts_with(p.as_str()) && rel.as_bytes().get(p.len()) == Some(&b'/'))
        })
    }
}

/// Lists audio files under `root` as `/`-separated relative paths, sorted, plus the paths
/// the walk could not read.
fn walk(root: &Path, errors: &mut Vec<(String, String)>) -> (Vec<(String, Stat)>, Unreadable) {
    let mut out = Vec::new();
    let mut unreadable = Unreadable::default();
    for entry in walkdir::WalkDir::new(root).follow_links(true) {
        let entry = match entry {
            Ok(e) => e,
            Err(e) => {
                let p = e
                    .path()
                    .map(|p| p.display().to_string())
                    .unwrap_or_else(|| root.display().to_string());
                // No usable relative path: protect the whole library.
                let rel = e.path().and_then(|p| rel_path(root, p)).unwrap_or_default();
                unreadable.prefixes.push(rel);
                errors.push((p, e.to_string()));
                continue;
            }
        };
        if !entry.file_type().is_file()
            || !is_audio(entry.path())
            || is_ytdlp_work_file(&entry.file_name().to_string_lossy())
        {
            continue;
        }
        let Some(rel) = rel_path(root, entry.path()) else {
            errors.push((entry.path().display().to_string(), "non UTF-8 path".into()));
            continue;
        };
        match entry.metadata() {
            Ok(m) => {
                let mtime_ms = m
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                    .map_or(0, |d| d.as_millis() as i64);
                out.push((
                    rel,
                    Stat {
                        size: m.len(),
                        mtime_ms,
                    },
                ));
            }
            Err(e) => errors.push((rel, e.to_string())),
        }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    (out, unreadable)
}

/// The `[token]` right before the extension (`Artist - Title [dQw4w9WgXcQ].m4a`), if it
/// looks like an id: 6..=64 chars of `[A-Za-z0-9_-]`.
pub(crate) fn file_token(rel: &str) -> Option<&str> {
    let name = rel.rsplit('/').next()?;
    let stem = &name[..name.rfind('.')?];
    let inner = stem.strip_suffix(']')?;
    let token = &inner[inner.rfind('[')? + 1..];
    let ok = (6..=64).contains(&token.len())
        && token
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
    ok.then_some(token)
}

/// A yt-dlp work file of a download in progress: `NAME [id].temp.EXT` (post-processing)
/// or `NAME [id].fNNN.EXT` (one format before a merge). yt-dlp renames or deletes it when
/// done, so a scan that ran meanwhile would keep a `missing` row for it.
fn is_ytdlp_work_file(name: &str) -> bool {
    let Some((base, suffix)) = name
        .rsplit_once('.')
        .and_then(|(stem, _)| stem.rsplit_once('.'))
    else {
        return false;
    };
    let work = suffix == "temp"
        || suffix
            .strip_prefix('f')
            .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
    work && file_token(&format!("{base}.x")).is_some()
}

fn is_audio(p: &Path) -> bool {
    p.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| AUDIO_EXTENSIONS.iter().any(|x| e.eq_ignore_ascii_case(x)))
}

fn rel_path(root: &Path, p: &Path) -> Option<String> {
    let rel = p.strip_prefix(root).ok()?;
    let parts: Option<Vec<&str>> = rel.components().map(|c| c.as_os_str().to_str()).collect();
    Some(parts?.join("/"))
}

/// Hashes the file and reads its tags.
fn read_file(root: &Path, rel: &str, stat: &Stat) -> std::result::Result<NewSong, String> {
    let path: PathBuf = root.join(rel);
    let hash = content_hash(&path).map_err(|e| e.to_string())?;

    let stem = Path::new(rel)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or(rel)
        .to_string();
    let mut song = NewSong {
        rel_path: rel.to_string(),
        hash,
        size: stat.size,
        mtime_ms: stat.mtime_ms,
        title: stem,
        artist: None,
        album: None,
        duration_ms: None,
        year: None,
        genre: None,
    };
    // Unreadable tags are not fatal: the file is indexed with its file name as title.
    match lofty::read_from_path(&path) {
        Ok(tf) => {
            let d = tf.properties().duration().as_millis() as u64;
            song.duration_ms = (d > 0).then_some(d);
            if let Some(tag) = tf.primary_tag().or_else(|| tf.first_tag()) {
                let clean = |v: Option<std::borrow::Cow<'_, str>>| {
                    v.map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
                };
                if let Some(t) = clean(tag.title()) {
                    song.title = t;
                }
                song.artist = clean(tag.artist());
                song.album = clean(tag.album());
                song.genre = clean(tag.genre());
                song.year = tag.date().map(|d| i32::from(d.year)).filter(|&y| y > 0);
            }
        }
        Err(e) => tracing::debug!(path = %path.display(), error = %e, "no readable tags"),
    }
    Ok(song)
}

/// xxh3 over the file size plus its first and last MiB (D5).
pub(crate) fn content_hash(path: &Path) -> std::io::Result<u64> {
    let mut f = File::open(path)?;
    let size = f.metadata()?.len();
    let mut h = Xxh3::new();
    h.update(&size.to_le_bytes());
    let mut buf = vec![0u8; HASH_CHUNK as usize];

    let head = size.min(HASH_CHUNK) as usize;
    f.read_exact(&mut buf[..head])?;
    h.update(&buf[..head]);

    if size > HASH_CHUNK {
        let start = (size - HASH_CHUNK).max(HASH_CHUNK);
        let tail = (size - start) as usize;
        f.seek(SeekFrom::Start(start))?;
        f.read_exact(&mut buf[..tail])?;
        h.update(&buf[..tail]);
    }
    Ok(h.digest())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::{LyricsCheck, LyricsFormat, LyricsSource};
    use std::fs;

    /// Writes a tiny valid 16-bit mono WAV; `seed` makes the content unique.
    pub(crate) fn wav(path: &Path, seed: u8, frames: u32) {
        let rate = 8000u32;
        let data_len = frames * 2;
        let mut b = Vec::new();
        b.extend_from_slice(b"RIFF");
        b.extend_from_slice(&(36 + data_len).to_le_bytes());
        b.extend_from_slice(b"WAVEfmt ");
        b.extend_from_slice(&16u32.to_le_bytes());
        b.extend_from_slice(&1u16.to_le_bytes()); // PCM
        b.extend_from_slice(&1u16.to_le_bytes()); // mono
        b.extend_from_slice(&rate.to_le_bytes());
        b.extend_from_slice(&(rate * 2).to_le_bytes());
        b.extend_from_slice(&2u16.to_le_bytes());
        b.extend_from_slice(&16u16.to_le_bytes());
        b.extend_from_slice(b"data");
        b.extend_from_slice(&data_len.to_le_bytes());
        for i in 0..frames {
            b.extend_from_slice(&((i as i16).wrapping_mul(seed as i16 + 1)).to_le_bytes());
        }
        if let Some(d) = path.parent() {
            fs::create_dir_all(d).unwrap();
        }
        fs::write(path, b).unwrap();
    }

    fn setup() -> (tempfile::TempDir, Library) {
        (
            tempfile::tempdir().unwrap(),
            Library::open_in_memory().unwrap(),
        )
    }

    #[test]
    fn adds_supported_files_only() {
        let (dir, mut lib) = setup();
        let root = dir.path();
        wav(&root.join("a.wav"), 1, 8000);
        wav(&root.join("sub/B.WAV"), 2, 800);
        fs::write(root.join("notes.txt"), "x").unwrap();
        fs::write(root.join("song.opus"), "x").unwrap();

        let r = scan(&mut lib, root).unwrap();
        assert_eq!((r.added, r.unchanged, r.missing), (2, 0, 0));
        assert!(r.errors.is_empty(), "{:?}", r.errors);

        let a = lib.song_by_path("a.wav").unwrap().unwrap();
        assert_eq!(a.title, "a");
        assert_eq!(a.duration_ms, Some(1000));
        assert!(lib.song_by_path("sub/B.WAV").unwrap().is_some());

        let r = scan(&mut lib, root).unwrap();
        assert_eq!((r.added, r.unchanged), (0, 2));
        assert!(!r.changed());
    }

    /// Writes title/artist/year/genre into a file with lofty (RIFF INFO for WAV).
    fn write_tags(path: &Path, title: &str, year: u16, genre: &str) {
        use lofty::config::WriteOptions;
        use lofty::tag::{Tag, TagType};
        let mut tag = Tag::new(TagType::RiffInfo);
        tag.set_title(title.into());
        tag.set_artist("Artist".into());
        tag.set_genre(genre.into());
        tag.set_date(lofty::tag::items::Timestamp {
            year,
            ..Default::default()
        });
        tag.save_to_path(path, WriteOptions::default()).unwrap();
    }

    #[test]
    fn reads_year_and_genre_and_keeps_overrides() {
        let (dir, mut lib) = setup();
        let root = dir.path();
        let path = root.join("a.wav");
        wav(&path, 1, 800);
        write_tags(&path, "Song", 1997, "Alt Rock");
        scan(&mut lib, root).unwrap();
        let s = lib.song_by_path("a.wav").unwrap().unwrap();
        assert_eq!(
            (s.title.as_str(), s.year, s.genre.as_deref()),
            ("Song", Some(1997), Some("Alt Rock"))
        );

        // Overrides win; '' / 0 clear a field.
        lib.conn
            .execute(
                "UPDATE songs SET title_override = 'Fixed', artist_override = '',
                                  year_override = 0, genre_override = 'Rock' WHERE id = ?1",
                [s.id.0],
            )
            .unwrap();
        let check = |lib: &Library| {
            let s = lib.song(s.id).unwrap();
            assert_eq!(
                (s.title.as_str(), s.artist, s.year, s.genre.as_deref()),
                ("Fixed", None, None, Some("Rock"))
            );
        };
        check(&lib);

        // A changed file is re-read but the overrides stay.
        write_tags(&path, "Other", 2001, "Pop");
        let r = scan(&mut lib, root).unwrap();
        assert_eq!(r.updated, 1);
        check(&lib);
        let (page, total) = lib
            .search_songs(&crate::SongQuery {
                text: Some("rock"),
                tags: None,
                limit: 10,
                offset: 0,
                ..crate::SongQuery::default()
            })
            .unwrap();
        assert_eq!(
            (page.len(), total),
            (1, 1),
            "search sees the effective genre"
        );
    }

    #[test]
    fn file_tokens() {
        assert_eq!(file_token("d/A - B [dQw4w9WgXcQ].m4a"), Some("dQw4w9WgXcQ"));
        assert_eq!(file_token("x [ab-_12].mp3"), Some("ab-_12"));
        assert_eq!(file_token("x [short].mp3"), None);
        assert_eq!(file_token("x [has space1].mp3"), None);
        assert_eq!(file_token("x [abcdefg] tail.mp3"), None);
        assert_eq!(file_token("[abcdefg]"), None, "no extension");
    }

    #[test]
    fn ytdlp_work_files() {
        assert!(is_ytdlp_work_file("A - B [dQw4w9WgXcQ].temp.m4a"));
        assert!(is_ytdlp_work_file("A - B [dQw4w9WgXcQ].f140.m4a"));
        assert!(!is_ytdlp_work_file("A - B [dQw4w9WgXcQ].m4a"));
        assert!(!is_ytdlp_work_file("A - B.temp.m4a"), "no [id]");
        assert!(!is_ytdlp_work_file("A - B [dQw4w9WgXcQ].f.m4a"));
        assert!(!is_ytdlp_work_file("A - B [dQw4w9WgXcQ].final.m4a"));
        assert!(!is_ytdlp_work_file("temp.m4a"));
    }

    #[test]
    fn skips_ytdlp_work_files() {
        let (dir, mut lib) = setup();
        wav(&dir.path().join("A - B [dQw4w9WgXcQ].temp.wav"), 1, 100);
        wav(&dir.path().join("A - B [dQw4w9WgXcQ].wav"), 2, 100);
        let r = scan(&mut lib, dir.path()).unwrap();
        assert_eq!(r.added, 1);
        let songs = lib.songs().unwrap();
        assert_eq!(songs.len(), 1);
        assert_eq!(songs[0].rel_path, "A - B [dQw4w9WgXcQ].wav");
    }

    #[test]
    fn rename_keeps_metadata() {
        let (dir, mut lib) = setup();
        let root = dir.path();
        wav(&root.join("old.wav"), 1, 800);
        wav(&root.join("other.wav"), 2, 800);
        scan(&mut lib, root).unwrap();
        let id = lib.song_by_path("old.wav").unwrap().unwrap().id;
        lib.add_tag(id, "rock").unwrap();
        lib.set_lyrics(id, "words", LyricsFormat::Plain, LyricsSource::User)
            .unwrap();
        lib.set_lyrics_check(id, LyricsCheck::Found).unwrap();

        fs::create_dir(root.join("moved")).unwrap();
        fs::rename(root.join("old.wav"), root.join("moved/new.wav")).unwrap();
        let r = scan(&mut lib, root).unwrap();
        assert_eq!((r.added, r.moved, r.missing, r.unchanged), (0, 1, 0, 1));

        let s = lib.song(id).unwrap();
        assert_eq!(s.rel_path, "moved/new.wav");
        assert!(!s.missing);
        assert_eq!(lib.tags(id).unwrap(), vec!["rock"]);
        assert!(lib.lyrics(id).unwrap().is_some());
        assert_eq!(lib.lyrics_check(id).unwrap(), Some(LyricsCheck::Found));
        assert_eq!(lib.songs().unwrap().len(), 2);
    }

    #[test]
    fn delete_flags_missing_then_readd_restores() {
        let (dir, mut lib) = setup();
        let root = dir.path();
        wav(&root.join("a.wav"), 1, 800);
        scan(&mut lib, root).unwrap();
        let id = lib.song_by_path("a.wav").unwrap().unwrap().id;
        lib.add_tag(id, "chill").unwrap();

        let bytes = fs::read(root.join("a.wav")).unwrap();
        fs::remove_file(root.join("a.wav")).unwrap();
        let r = scan(&mut lib, root).unwrap();
        assert_eq!(r.missing, 1);
        assert!(lib.song(id).unwrap().missing);
        assert_eq!(lib.tags(id).unwrap(), vec!["chill"]);

        // Missing stays missing (not counted again).
        assert_eq!(scan(&mut lib, root).unwrap().missing, 0);

        // Re-added at the same path: restored in place.
        fs::write(root.join("a.wav"), &bytes).unwrap();
        let r = scan(&mut lib, root).unwrap();
        assert_eq!((r.updated, r.added), (1, 0));
        assert!(!lib.song(id).unwrap().missing);

        // Deleted again, then re-added elsewhere: a move of the missing song.
        fs::remove_file(root.join("a.wav")).unwrap();
        scan(&mut lib, root).unwrap();
        fs::write(root.join("b.wav"), &bytes).unwrap();
        let r = scan(&mut lib, root).unwrap();
        assert_eq!((r.moved, r.added, r.missing), (1, 0, 0));
        let s = lib.song(id).unwrap();
        assert_eq!(s.rel_path, "b.wav");
        assert!(!s.missing);
        assert_eq!(lib.tags(id).unwrap(), vec!["chill"]);
    }

    #[cfg(unix)]
    #[test]
    fn unreadable_folder_does_not_flag_missing() {
        let (dir, mut lib) = setup();
        let root = dir.path();
        let ext = tempfile::tempdir().unwrap();
        wav(&ext.path().join("x.wav"), 1, 800);
        wav(&root.join("a.wav"), 2, 800);
        std::os::unix::fs::symlink(ext.path(), root.join("drive")).unwrap();
        assert_eq!(scan(&mut lib, root).unwrap().added, 2);

        // The symlinked folder disappears (e.g. an unmounted drive): its songs stay.
        drop(ext);
        fs::remove_file(root.join("a.wav")).unwrap();
        let r = scan(&mut lib, root).unwrap();
        assert_eq!(r.missing, 1, "only a.wav is gone");
        assert!(!r.errors.is_empty());
        assert!(!lib.song_by_path("drive/x.wav").unwrap().unwrap().missing);
    }

    #[test]
    fn unreadable_covers_paths_under_prefix() {
        let u = Unreadable {
            prefixes: vec!["sub".into()],
        };
        assert!(u.covers("sub"));
        assert!(u.covers("sub/a.mp3"));
        assert!(!u.covers("subway/a.mp3"));
        assert!(!u.covers("a.mp3"));
        let all = Unreadable {
            prefixes: vec![String::new()],
        };
        assert!(all.covers("a.mp3"));
    }

    #[test]
    fn copy_is_a_new_song() {
        let (dir, mut lib) = setup();
        let root = dir.path();
        wav(&root.join("a.wav"), 1, 800);
        scan(&mut lib, root).unwrap();
        fs::copy(root.join("a.wav"), root.join("copy.wav")).unwrap();
        let r = scan(&mut lib, root).unwrap();
        assert_eq!((r.added, r.moved), (1, 0));
    }

    #[test]
    fn changed_content_is_updated() {
        let (dir, mut lib) = setup();
        let root = dir.path();
        wav(&root.join("a.wav"), 1, 800);
        scan(&mut lib, root).unwrap();
        let before = lib.song_by_path("a.wav").unwrap().unwrap();
        wav(&root.join("a.wav"), 9, 1600); // different size
        let r = scan(&mut lib, root).unwrap();
        assert_eq!(r.updated, 1);
        let after = lib.song(before.id).unwrap();
        assert_ne!(after.hash, before.hash);
        assert_eq!(after.duration_ms, Some(200));
    }

    #[test]
    fn missing_root_is_an_error_and_changes_nothing() {
        let (dir, mut lib) = setup();
        wav(&dir.path().join("a.wav"), 1, 800);
        scan(&mut lib, dir.path()).unwrap();
        assert!(scan(&mut lib, &dir.path().join("nope")).is_err());
        assert!(!lib.songs().unwrap()[0].missing);
    }

    #[test]
    fn hash_covers_head_tail_and_size() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("f");
        let big = vec![7u8; 3 * HASH_CHUNK as usize];
        fs::write(&p, &big).unwrap();
        let h1 = content_hash(&p).unwrap();

        let mut mid = big.clone();
        mid[HASH_CHUNK as usize + 10] = 1; // middle byte: not hashed by design
        fs::write(&p, &mid).unwrap();
        assert_eq!(content_hash(&p).unwrap(), h1);

        let mut tail = big.clone();
        *tail.last_mut().unwrap() = 1;
        fs::write(&p, &tail).unwrap();
        assert_ne!(content_hash(&p).unwrap(), h1);

        fs::write(&p, &big[..big.len() - 1]).unwrap();
        assert_ne!(content_hash(&p).unwrap(), h1);

        fs::write(&p, b"").unwrap();
        content_hash(&p).unwrap();
    }
}
