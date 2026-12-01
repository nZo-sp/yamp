//! SQLite storage: schema, migrations, song/tag/lyrics queries.

use std::fmt;
use std::path::Path;

use rusqlite::{Connection, OptionalExtension, Row, params, params_from_iter};

use crate::TagExpr;

use crate::{Error, Result};

/// Schema migrations. Entry `i` moves the DB from `user_version = i` to `i + 1`.
/// Never edit an entry once released; append a new one.
const MIGRATIONS: &[&str] = &[r#"
CREATE TABLE songs (
    id          INTEGER PRIMARY KEY,
    rel_path    TEXT    NOT NULL UNIQUE,
    hash        INTEGER NOT NULL,
    size        INTEGER NOT NULL,
    mtime       INTEGER NOT NULL,
    title       TEXT    NOT NULL,
    artist      TEXT,
    album       TEXT,
    duration_ms INTEGER,
    missing     INTEGER NOT NULL DEFAULT 0,
    added_at    INTEGER NOT NULL
);
CREATE INDEX songs_hash ON songs(hash);

CREATE TABLE song_tags (
    song_id INTEGER NOT NULL REFERENCES songs(id) ON DELETE CASCADE,
    tag     TEXT    NOT NULL,
    PRIMARY KEY (song_id, tag)
) WITHOUT ROWID;
CREATE INDEX song_tags_tag ON song_tags(tag);

CREATE TABLE lyrics (
    song_id INTEGER PRIMARY KEY REFERENCES songs(id) ON DELETE CASCADE,
    text    TEXT NOT NULL,
    format  TEXT NOT NULL CHECK (format IN ('plain', 'lrc'))
);
"#];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SongId(pub i64);

impl fmt::Display for SongId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

/// A song row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Song {
    pub id: SongId,
    /// Path relative to the library root, `/`-separated. The song's identity.
    pub rel_path: String,
    /// xxh3 of size + first/last 1 MiB (see the scanner).
    pub hash: u64,
    pub size: u64,
    /// Modification time, milliseconds since the Unix epoch.
    pub mtime_ms: i64,
    pub title: String,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub duration_ms: Option<u64>,
    /// File no longer on disk. Excluded from playback; metadata kept.
    pub missing: bool,
    /// Seconds since the Unix epoch.
    pub added_at: i64,
}

/// Filter and page for [`Library::search_songs`].
#[derive(Debug, Clone, Copy)]
pub struct SongQuery<'a> {
    /// Substring of title, artist, album or path; blank means any.
    pub text: Option<&'a str>,
    pub tags: Option<&'a TagExpr>,
    pub limit: u32,
    pub offset: u32,
}

/// Fields needed to insert or refresh a song.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewSong {
    pub rel_path: String,
    pub hash: u64,
    pub size: u64,
    pub mtime_ms: i64,
    pub title: String,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub duration_ms: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LyricsFormat {
    Plain,
    Lrc,
}

impl LyricsFormat {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Plain => "plain",
            Self::Lrc => "lrc",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "plain" => Some(Self::Plain),
            "lrc" => Some(Self::Lrc),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lyrics {
    pub text: String,
    pub format: LyricsFormat,
}

/// Trims and lowercases a tag. Rejects empty tags and tags containing `,` or `|`
/// (they are the AND/OR operators of tag expressions).
pub fn normalize_tag(tag: &str) -> Result<String> {
    let t = tag.trim().to_lowercase();
    if t.is_empty() {
        return Err(Error::InvalidTag(tag.into(), "empty"));
    }
    if t.contains([',', '|']) {
        return Err(Error::InvalidTag(tag.into(), "must not contain ',' or '|'"));
    }
    Ok(t)
}

const SONG_COLS: &str =
    "id, rel_path, hash, size, mtime, title, artist, album, duration_ms, missing, added_at";

fn song_from_row(r: &Row<'_>) -> rusqlite::Result<Song> {
    Ok(Song {
        id: SongId(r.get(0)?),
        rel_path: r.get(1)?,
        hash: r.get::<_, i64>(2)? as u64,
        size: r.get::<_, i64>(3)? as u64,
        mtime_ms: r.get(4)?,
        title: r.get(5)?,
        artist: r.get(6)?,
        album: r.get(7)?,
        duration_ms: r.get::<_, Option<i64>>(8)?.map(|d| d as u64),
        missing: r.get(9)?,
        added_at: r.get(10)?,
    })
}

fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// The library database. Not `Sync`: the daemon owns it on one dedicated thread.
pub struct Library {
    pub(crate) conn: Connection,
}

impl Library {
    /// Opens (creating if needed) the DB file and applies pending migrations.
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(dir) = path.parent() {
            // Let SQLite report the real error if this fails.
            let _ = std::fs::create_dir_all(dir);
        }
        let conn = Connection::open(path)?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        // A second connection (e.g. a background scan) may hold the write lock for a while.
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        Self::init(conn)
    }

    pub fn open_in_memory() -> Result<Self> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(mut conn: Connection) -> Result<Self> {
        conn.pragma_update(None, "foreign_keys", true)?;
        let version: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
        if version > MIGRATIONS.len() as i64 {
            return Err(Error::SchemaTooNew(version, MIGRATIONS.len()));
        }
        for (i, sql) in MIGRATIONS.iter().enumerate().skip(version as usize) {
            let tx = conn.transaction()?;
            tx.execute_batch(sql)?;
            tx.pragma_update(None, "user_version", i as i64 + 1)?;
            tx.commit()?;
        }
        Ok(Self { conn })
    }

    // ---- songs ----

    pub fn insert_song(&self, s: &NewSong) -> Result<SongId> {
        self.conn.execute(
            "INSERT INTO songs (rel_path, hash, size, mtime, title, artist, album, duration_ms,
                                missing, added_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 0, ?9)",
            params![
                s.rel_path,
                s.hash as i64,
                s.size as i64,
                s.mtime_ms,
                s.title,
                s.artist,
                s.album,
                s.duration_ms.map(|d| d as i64),
                now_secs()
            ],
        )?;
        Ok(SongId(self.conn.last_insert_rowid()))
    }

    pub fn song(&self, id: SongId) -> Result<Song> {
        self.conn
            .query_row(
                &format!("SELECT {SONG_COLS} FROM songs WHERE id = ?1"),
                [id.0],
                song_from_row,
            )
            .optional()?
            .ok_or(Error::SongNotFound(id))
    }

    pub fn song_by_path(&self, rel_path: &str) -> Result<Option<Song>> {
        Ok(self
            .conn
            .query_row(
                &format!("SELECT {SONG_COLS} FROM songs WHERE rel_path = ?1"),
                [rel_path],
                song_from_row,
            )
            .optional()?)
    }

    /// All songs, missing ones included, ordered by id.
    pub fn songs(&self) -> Result<Vec<Song>> {
        let mut st = self
            .conn
            .prepare(&format!("SELECT {SONG_COLS} FROM songs ORDER BY id"))?;
        let rows = st.query_map([], song_from_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// One page of songs (missing ones included) whose title, artist, album or path
    /// contains `query.text` (case-insensitive for ASCII) and that match `query.tags`.
    /// Ordered by artist, album, title. Returns the page and the total match count.
    pub fn search_songs(&self, query: &SongQuery<'_>) -> Result<(Vec<Song>, u64)> {
        let mut filter = String::from(" WHERE 1 = 1");
        let mut args: Vec<&str> = Vec::new();
        let pattern;
        if let Some(text) = query.text.map(str::trim).filter(|t| !t.is_empty()) {
            let escaped = text
                .replace('\\', "\\\\")
                .replace('%', "\\%")
                .replace('_', "\\_");
            pattern = format!("%{escaped}%");
            filter.push_str(
                " AND (title LIKE ? ESCAPE '\\' OR artist LIKE ? ESCAPE '\\'
                       OR album LIKE ? ESCAPE '\\' OR rel_path LIKE ? ESCAPE '\\')",
            );
            args.extend([pattern.as_str(); 4]);
        }
        if let Some(expr) = query.tags {
            expr.push_sql(&mut filter, &mut args);
        }
        let total: i64 = self.conn.query_row(
            &format!("SELECT COUNT(*) FROM songs{filter}"),
            params_from_iter(&args),
            |r| r.get(0),
        )?;
        let sql = format!(
            "SELECT {SONG_COLS} FROM songs{filter}
             ORDER BY artist IS NULL, artist COLLATE NOCASE, album COLLATE NOCASE,
                      title COLLATE NOCASE, id
             LIMIT {} OFFSET {}",
            query.limit, query.offset
        );
        let mut st = self.conn.prepare(&sql)?;
        let rows = st.query_map(params_from_iter(&args), song_from_row)?;
        Ok((rows.collect::<rusqlite::Result<_>>()?, total as u64))
    }

    /// Overwrites the file fields of a song (path, hash, metadata) and clears `missing`.
    /// Tags and lyrics are kept.
    pub fn update_song(&self, id: SongId, s: &NewSong) -> Result<()> {
        let n = self.conn.execute(
            "UPDATE songs SET rel_path = ?2, hash = ?3, size = ?4, mtime = ?5, title = ?6,
                              artist = ?7, album = ?8, duration_ms = ?9, missing = 0
             WHERE id = ?1",
            params![
                id.0,
                s.rel_path,
                s.hash as i64,
                s.size as i64,
                s.mtime_ms,
                s.title,
                s.artist,
                s.album,
                s.duration_ms.map(|d| d as i64)
            ],
        )?;
        if n == 0 {
            return Err(Error::SongNotFound(id));
        }
        Ok(())
    }

    pub fn set_missing(&self, id: SongId, missing: bool) -> Result<()> {
        let n = self.conn.execute(
            "UPDATE songs SET missing = ?2 WHERE id = ?1",
            params![id.0, missing],
        )?;
        if n == 0 {
            return Err(Error::SongNotFound(id));
        }
        Ok(())
    }

    fn ensure_song(&self, id: SongId) -> Result<()> {
        let found: bool = self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM songs WHERE id = ?1)",
            [id.0],
            |r| r.get(0),
        )?;
        if found {
            Ok(())
        } else {
            Err(Error::SongNotFound(id))
        }
    }

    // ---- tags ----

    /// Tags of a song, sorted.
    pub fn tags(&self, id: SongId) -> Result<Vec<String>> {
        self.ensure_song(id)?;
        let mut st = self
            .conn
            .prepare_cached("SELECT tag FROM song_tags WHERE song_id = ?1 ORDER BY tag")?;
        let rows = st.query_map([id.0], |r| r.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Replaces all tags of a song. Duplicates (after normalization) collapse.
    pub fn set_tags(&mut self, id: SongId, tags: &[impl AsRef<str>]) -> Result<Vec<String>> {
        let mut norm = tags
            .iter()
            .map(|t| normalize_tag(t.as_ref()))
            .collect::<Result<Vec<_>>>()?;
        norm.sort();
        norm.dedup();
        self.ensure_song(id)?;
        let tx = self.conn.transaction()?;
        tx.execute("DELETE FROM song_tags WHERE song_id = ?1", [id.0])?;
        {
            let mut ins = tx.prepare("INSERT INTO song_tags (song_id, tag) VALUES (?1, ?2)")?;
            for t in &norm {
                ins.execute(params![id.0, t])?;
            }
        }
        tx.commit()?;
        Ok(norm)
    }

    /// Adds one tag (no-op if present). Returns the normalized tag.
    pub fn add_tag(&self, id: SongId, tag: &str) -> Result<String> {
        let t = normalize_tag(tag)?;
        self.ensure_song(id)?;
        self.conn.execute(
            "INSERT OR IGNORE INTO song_tags (song_id, tag) VALUES (?1, ?2)",
            params![id.0, t],
        )?;
        Ok(t)
    }

    /// Removes one tag. Returns whether it was present.
    pub fn remove_tag(&self, id: SongId, tag: &str) -> Result<bool> {
        let t = normalize_tag(tag)?;
        self.ensure_song(id)?;
        let n = self.conn.execute(
            "DELETE FROM song_tags WHERE song_id = ?1 AND tag = ?2",
            params![id.0, t],
        )?;
        Ok(n > 0)
    }

    /// Every tag in use with its song count, sorted by tag.
    pub fn all_tags(&self) -> Result<Vec<(String, u64)>> {
        let mut st = self
            .conn
            .prepare("SELECT tag, COUNT(*) FROM song_tags GROUP BY tag ORDER BY tag")?;
        let rows = st.query_map([], |r| Ok((r.get(0)?, r.get::<_, i64>(1)? as u64)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    // ---- lyrics ----

    pub fn lyrics(&self, id: SongId) -> Result<Option<Lyrics>> {
        self.ensure_song(id)?;
        let row: Option<(String, String)> = self
            .conn
            .query_row(
                "SELECT text, format FROM lyrics WHERE song_id = ?1",
                [id.0],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        Ok(row.map(|(text, f)| Lyrics {
            text,
            // The CHECK constraint guarantees a known value.
            format: LyricsFormat::parse(&f).unwrap_or(LyricsFormat::Plain),
        }))
    }

    /// Sets the lyrics of a song. Empty (whitespace-only) text deletes them.
    pub fn set_lyrics(&self, id: SongId, text: &str, format: LyricsFormat) -> Result<()> {
        self.ensure_song(id)?;
        if text.trim().is_empty() {
            self.conn
                .execute("DELETE FROM lyrics WHERE song_id = ?1", [id.0])?;
        } else {
            self.conn.execute(
                "INSERT INTO lyrics (song_id, text, format) VALUES (?1, ?2, ?3)
                 ON CONFLICT(song_id) DO UPDATE SET text = excluded.text, format = excluded.format",
                params![id.0, text, format.as_str()],
            )?;
        }
        Ok(())
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn new_song(path: &str) -> NewSong {
        NewSong {
            rel_path: path.into(),
            hash: u64::MAX - 1, // exercises the i64 round trip
            size: 1234,
            mtime_ms: 1_700_000_000_000,
            title: path.into(),
            artist: Some("Artist".into()),
            album: None,
            duration_ms: Some(180_000),
        }
    }

    #[test]
    fn search_filters_orders_and_pages() {
        let mut lib = Library::open_in_memory().unwrap();
        let mut add = |path: &str, title: &str, artist: Option<&str>, tags: &[&str]| {
            let mut s = new_song(path);
            s.title = title.into();
            s.artist = artist.map(Into::into);
            let id = lib.insert_song(&s).unwrap();
            lib.set_tags(id, tags).unwrap();
            id
        };
        let a = add("x/1.mp3", "Zeta", Some("beta"), &["rock"]);
        let b = add("x/2.mp3", "Alpha", Some("Alpha"), &["rock", "live"]);
        let c = add("y/100%.mp3", "Gamma", None, &["jazz"]);
        let d = add("y/4.mp3", "Delta_x", Some("alpha"), &[]);
        lib.set_missing(d, true).unwrap();

        let q = |text: Option<&str>, tags: Option<&str>, limit, offset| {
            let expr = tags.map(|t| TagExpr::parse(t).unwrap());
            let (songs, total) = lib
                .search_songs(&SongQuery {
                    text,
                    tags: expr.as_ref(),
                    limit,
                    offset,
                })
                .unwrap();
            (songs.into_iter().map(|s| s.id).collect::<Vec<_>>(), total)
        };
        // Artist (case-insensitive), then title; no artist last; missing included.
        assert_eq!(q(None, None, 10, 0), (vec![b, d, a, c], 4));
        assert_eq!(q(None, None, 2, 1), (vec![d, a], 4));
        assert_eq!(q(Some("ALPHA"), None, 10, 0), (vec![b, d], 2));
        assert_eq!(q(Some(" x/ "), None, 10, 0), (vec![b, a], 2));
        // LIKE wildcards in the text are literal.
        assert_eq!(q(Some("%"), None, 10, 0), (vec![c], 1));
        assert_eq!(q(Some("a_x"), None, 10, 0), (vec![d], 1));
        assert_eq!(q(Some(""), Some("rock"), 10, 0), (vec![b, a], 2));
        assert_eq!(q(Some("zeta"), Some("rock|jazz"), 10, 0), (vec![a], 1));
        assert_eq!(q(None, Some("rock,live"), 10, 0), (vec![b], 1));
    }

    #[test]
    fn migrations_are_idempotent() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sub/lib.db");
        {
            let lib = Library::open(&path).unwrap();
            lib.insert_song(&new_song("a.mp3")).unwrap();
        }
        let lib = Library::open(&path).unwrap();
        let v: i64 = lib
            .conn
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .unwrap();
        assert_eq!(v as usize, MIGRATIONS.len());
        assert_eq!(lib.songs().unwrap().len(), 1);
    }

    #[test]
    fn song_roundtrip() {
        let lib = Library::open_in_memory().unwrap();
        let id = lib.insert_song(&new_song("x/a.mp3")).unwrap();
        let s = lib.song(id).unwrap();
        assert_eq!(s.rel_path, "x/a.mp3");
        assert_eq!(s.hash, u64::MAX - 1);
        assert_eq!(s.duration_ms, Some(180_000));
        assert!(!s.missing);
        assert_eq!(lib.song_by_path("x/a.mp3").unwrap().unwrap().id, id);
        assert!(lib.song_by_path("nope").unwrap().is_none());
        assert!(matches!(lib.song(SongId(99)), Err(Error::SongNotFound(_))));
        assert!(
            lib.insert_song(&new_song("x/a.mp3")).is_err(),
            "rel_path is unique"
        );
    }

    #[test]
    fn normalize() {
        assert_eq!(normalize_tag("  Rock ").unwrap(), "rock");
        assert_eq!(normalize_tag("Hip Hop").unwrap(), "hip hop");
        assert!(normalize_tag("  ").is_err());
        assert!(normalize_tag("a,b").is_err());
        assert!(normalize_tag("a|b").is_err());
    }

    #[test]
    fn tags_crud() {
        let mut lib = Library::open_in_memory().unwrap();
        let a = lib.insert_song(&new_song("a.mp3")).unwrap();
        let b = lib.insert_song(&new_song("b.mp3")).unwrap();

        assert_eq!(
            lib.set_tags(a, &["Rock", "chill ", "rock"]).unwrap(),
            vec!["chill", "rock"]
        );
        assert_eq!(lib.tags(a).unwrap(), vec!["chill", "rock"]);
        assert_eq!(lib.add_tag(a, " LIVE").unwrap(), "live");
        lib.add_tag(a, "live").unwrap(); // idempotent
        lib.add_tag(b, "rock").unwrap();
        assert_eq!(
            lib.all_tags().unwrap(),
            vec![("chill".into(), 1), ("live".into(), 1), ("rock".into(), 2)]
        );
        assert!(lib.remove_tag(a, "CHILL").unwrap());
        assert!(!lib.remove_tag(a, "chill").unwrap());
        assert_eq!(lib.tags(a).unwrap(), vec!["live", "rock"]);

        // invalid tag leaves existing tags untouched
        assert!(lib.set_tags(a, &["ok", "bad,tag"]).is_err());
        assert_eq!(lib.tags(a).unwrap(), vec!["live", "rock"]);
        lib.set_tags(a, &[] as &[&str]).unwrap();
        assert!(lib.tags(a).unwrap().is_empty());

        assert!(matches!(
            lib.add_tag(SongId(42), "x"),
            Err(Error::SongNotFound(_))
        ));
        assert!(matches!(lib.tags(SongId(42)), Err(Error::SongNotFound(_))));
    }

    #[test]
    fn lyrics_crud() {
        let lib = Library::open_in_memory().unwrap();
        let a = lib.insert_song(&new_song("a.mp3")).unwrap();
        assert_eq!(lib.lyrics(a).unwrap(), None);
        lib.set_lyrics(a, "la la", LyricsFormat::Plain).unwrap();
        lib.set_lyrics(a, "[00:01.00]la", LyricsFormat::Lrc)
            .unwrap();
        assert_eq!(
            lib.lyrics(a).unwrap(),
            Some(Lyrics {
                text: "[00:01.00]la".into(),
                format: LyricsFormat::Lrc
            })
        );
        lib.set_lyrics(a, "  ", LyricsFormat::Plain).unwrap();
        assert_eq!(lib.lyrics(a).unwrap(), None);
        assert!(lib.set_lyrics(SongId(7), "x", LyricsFormat::Plain).is_err());
    }

    #[test]
    fn deleting_song_cascades() {
        let lib = Library::open_in_memory().unwrap();
        let a = lib.insert_song(&new_song("a.mp3")).unwrap();
        lib.add_tag(a, "x").unwrap();
        lib.set_lyrics(a, "t", LyricsFormat::Plain).unwrap();
        lib.conn
            .execute("DELETE FROM songs WHERE id = ?1", [a.0])
            .unwrap();
        assert!(lib.all_tags().unwrap().is_empty());
        let n: i64 = lib
            .conn
            .query_row("SELECT COUNT(*) FROM lyrics", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 0);
    }
}
