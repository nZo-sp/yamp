//! SQLite storage: schema, migrations, song/tag/lyrics queries.

use std::fmt;
use std::path::Path;

use rusqlite::{Connection, OptionalExtension, Row, params, params_from_iter};

use crate::TagExpr;
use crate::meta::{FileState, MetaEdit};

use crate::{Error, Result};

/// Schema migrations. Entry `i` moves the DB from `user_version = i` to `i + 1`.
/// Never edit an entry once released; append a new one.
pub(crate) const MIGRATIONS: &[&str] = &[
    r#"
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
"#,
    r#"
ALTER TABLE songs ADD COLUMN year INTEGER;
ALTER TABLE songs ADD COLUMN genre TEXT;
ALTER TABLE songs ADD COLUMN title_override TEXT;
ALTER TABLE songs ADD COLUMN artist_override TEXT;
ALTER TABLE songs ADD COLUMN album_override TEXT;
ALTER TABLE songs ADD COLUMN year_override INTEGER;
ALTER TABLE songs ADD COLUMN genre_override TEXT;

-- Effective metadata: an override (set when an edit couldn't be written to the file)
-- wins over the file's value. An empty override ('' or year 0) clears the field.
CREATE VIEW songs_v AS
SELECT id, rel_path, hash, size, mtime,
       COALESCE(NULLIF(title_override, ''), title) AS title,
       NULLIF(COALESCE(artist_override, artist), '') AS artist,
       NULLIF(COALESCE(album_override, album), '') AS album,
       duration_ms, missing, added_at,
       NULLIF(COALESCE(year_override, year), 0) AS year,
       NULLIF(COALESCE(genre_override, genre), '') AS genre
FROM songs;
"#,
    r#"
ALTER TABLE lyrics ADD COLUMN source TEXT NOT NULL DEFAULT 'user'
    CHECK (source IN ('user', 'lrclib'));

-- One row per song whose lyrics were looked up (spec 005, L4).
CREATE TABLE lyrics_checks (
    song_id    INTEGER PRIMARY KEY REFERENCES songs(id) ON DELETE CASCADE,
    checked_at INTEGER NOT NULL,
    result     TEXT NOT NULL CHECK (result IN ('found', 'not_found', 'instrumental'))
);
"#,
    r#"
-- Timed lyrics fetched for a different duration (spec 008, S3).
ALTER TABLE lyrics ADD COLUMN needs_sync INTEGER NOT NULL DEFAULT 0;
"#,
    r#"
-- One row per counted play (spec 010, P3).
CREATE TABLE plays (
    id        INTEGER PRIMARY KEY,
    song_id   INTEGER NOT NULL REFERENCES songs(id) ON DELETE CASCADE,
    played_at INTEGER NOT NULL
);
CREATE INDEX plays_song ON plays(song_id, played_at);

DROP VIEW songs_v;
CREATE VIEW songs_v AS
SELECT id, rel_path, hash, size, mtime,
       COALESCE(NULLIF(title_override, ''), title) AS title,
       NULLIF(COALESCE(artist_override, artist), '') AS artist,
       NULLIF(COALESCE(album_override, album), '') AS album,
       duration_ms, missing, added_at,
       NULLIF(COALESCE(year_override, year), 0) AS year,
       NULLIF(COALESCE(genre_override, genre), '') AS genre,
       (SELECT COUNT(*) FROM plays WHERE plays.song_id = songs.id) AS play_count,
       (SELECT MAX(played_at) FROM plays WHERE plays.song_id = songs.id) AS last_played
FROM songs;
"#,
    r#"
-- Equalizer profiles and switches (spec 038, D5-D9).
CREATE TABLE eq_profiles (
    id       INTEGER PRIMARY KEY,
    kind     TEXT NOT NULL CHECK (kind IN ('default', 'tag', 'song')),
    tag      TEXT UNIQUE,
    song_id  INTEGER UNIQUE REFERENCES songs(id) ON DELETE CASCADE,
    priority INTEGER NOT NULL DEFAULT 0,
    curve    TEXT NOT NULL
);
CREATE TABLE eq_state (
    id       INTEGER PRIMARY KEY CHECK (id = 1),
    enabled  INTEGER NOT NULL,
    loudness INTEGER NOT NULL
);
INSERT INTO eq_profiles (kind, curve) VALUES ('default', '{"preamp_db":0.0,"bands":[
    {"type":"peaking","gain_db":0.0,"q":1.41},{"type":"peaking","gain_db":0.0,"q":1.41},
    {"type":"peaking","gain_db":0.0,"q":1.41},{"type":"peaking","gain_db":0.0,"q":1.41},
    {"type":"peaking","gain_db":0.0,"q":1.41},{"type":"peaking","gain_db":0.0,"q":1.41},
    {"type":"peaking","gain_db":0.0,"q":1.41},{"type":"peaking","gain_db":0.0,"q":1.41},
    {"type":"peaking","gain_db":0.0,"q":1.41},{"type":"peaking","gain_db":0.0,"q":1.41}]}');
INSERT INTO eq_state (id, enabled, loudness) VALUES (1, 1, 0);
"#,
    r#"
-- Built-in genre EQ presets switch (spec 039, G5).
ALTER TABLE eq_state ADD COLUMN genre_presets INTEGER NOT NULL DEFAULT 1;
"#,
    r#"
-- Playlists (spec 050). Times are milliseconds since the Unix epoch.
CREATE TABLE playlists (
    id         INTEGER PRIMARY KEY,
    name       TEXT    NOT NULL COLLATE NOCASE UNIQUE,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);
CREATE TABLE playlist_songs (
    playlist_id INTEGER NOT NULL REFERENCES playlists(id) ON DELETE CASCADE,
    pos         INTEGER NOT NULL,
    song_id     INTEGER NOT NULL REFERENCES songs(id) ON DELETE CASCADE,
    PRIMARY KEY (playlist_id, pos)
) WITHOUT ROWID;
CREATE INDEX playlist_songs_song ON playlist_songs(song_id);
"#,
];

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
    pub year: Option<i32>,
    pub genre: Option<String>,
    /// File no longer on disk. Excluded from playback; metadata kept.
    pub missing: bool,
    /// Seconds since the Unix epoch.
    pub added_at: i64,
    /// Counted plays (spec 010).
    pub play_count: u64,
    /// The last counted play, seconds since the Unix epoch.
    pub last_played: Option<i64>,
}

/// Order of [`Library::search_songs`]. Every order ends with the default one, so pages
/// are stable.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum SongSort {
    /// Artist (none last), album, title.
    #[default]
    Default,
    /// Last played first; never played songs last.
    Recent,
    /// Most plays first, then last played.
    MostPlayed,
    /// Title, then artist (none last), album.
    Title,
}

/// Filter, order and page for [`Library::search_songs`].
#[derive(Debug, Clone, Copy, Default)]
pub struct SongQuery<'a> {
    /// Substring of title, artist, album or path; blank means any.
    pub text: Option<&'a str>,
    pub tags: Option<&'a TagExpr>,
    /// `Some(false)`: never played only; `Some(true)`: played at least once.
    pub played: Option<bool>,
    pub sort: SongSort,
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
    pub year: Option<i32>,
    pub genre: Option<String>,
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

/// Who wrote the lyrics: the user (API/TUI) or a fetch from LRCLIB.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LyricsSource {
    User,
    Lrclib,
}

impl LyricsSource {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Lrclib => "lrclib",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "user" => Some(Self::User),
            "lrclib" => Some(Self::Lrclib),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lyrics {
    pub text: String,
    pub format: LyricsFormat,
    pub source: LyricsSource,
    /// Timed lyrics whose stamps likely don't match the song (spec 008).
    pub needs_sync: bool,
}

/// The stored answer of a lyrics lookup.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LyricsCheck {
    Found,
    NotFound,
    Instrumental,
}

impl LyricsCheck {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Found => "found",
            Self::NotFound => "not_found",
            Self::Instrumental => "instrumental",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "found" => Some(Self::Found),
            "not_found" => Some(Self::NotFound),
            "instrumental" => Some(Self::Instrumental),
            _ => None,
        }
    }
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

/// Columns of the `songs_v` view (effective metadata, see the migration).
const SONG_COLS: &str = "id, rel_path, hash, size, mtime, title, artist, album, duration_ms, \
                         missing, added_at, year, genre, play_count, last_played";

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
        year: r.get(11)?,
        genre: r.get(12)?,
        play_count: r.get::<_, i64>(13)? as u64,
        last_played: r.get(14)?,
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
                                missing, added_at, year, genre)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 0, ?9, ?10, ?11)",
            params![
                s.rel_path,
                s.hash as i64,
                s.size as i64,
                s.mtime_ms,
                s.title,
                s.artist,
                s.album,
                s.duration_ms.map(|d| d as i64),
                now_secs(),
                s.year,
                s.genre
            ],
        )?;
        Ok(SongId(self.conn.last_insert_rowid()))
    }

    pub fn song(&self, id: SongId) -> Result<Song> {
        self.conn
            .query_row(
                &format!("SELECT {SONG_COLS} FROM songs_v WHERE id = ?1"),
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
                &format!("SELECT {SONG_COLS} FROM songs_v WHERE rel_path = ?1"),
                [rel_path],
                song_from_row,
            )
            .optional()?)
    }

    /// All songs, missing ones included, ordered by id.
    pub fn songs(&self) -> Result<Vec<Song>> {
        let mut st = self
            .conn
            .prepare(&format!("SELECT {SONG_COLS} FROM songs_v ORDER BY id"))?;
        let rows = st.query_map([], song_from_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// One page of songs (missing ones included) whose title, artist, album, genre or path
    /// contains `query.text` (case-insensitive for ASCII) and that match `query.tags` and
    /// `query.played`, in `query.sort` order. Returns the page and the total match count.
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
                       OR album LIKE ? ESCAPE '\\' OR genre LIKE ? ESCAPE '\\'
                       OR rel_path LIKE ? ESCAPE '\\')",
            );
            args.extend([pattern.as_str(); 5]);
        }
        if let Some(expr) = query.tags {
            expr.push_sql(&mut filter, &mut args);
        }
        match query.played {
            Some(true) => filter.push_str(" AND play_count > 0"),
            Some(false) => filter.push_str(" AND play_count = 0"),
            None => {}
        }
        let by_plays = match query.sort {
            SongSort::Default => "",
            SongSort::Recent => "last_played IS NULL, last_played DESC, ",
            SongSort::MostPlayed => "play_count DESC, last_played DESC, ",
            SongSort::Title => "title COLLATE NOCASE, ",
        };
        // The view is aliased `songs` because tag filters refer to `songs.id`.
        let total: i64 = self.conn.query_row(
            &format!("SELECT COUNT(*) FROM songs_v AS songs{filter}"),
            params_from_iter(&args),
            |r| r.get(0),
        )?;
        let sql = format!(
            "SELECT {SONG_COLS} FROM songs_v AS songs{filter}
             ORDER BY {by_plays}artist IS NULL, artist COLLATE NOCASE,
                      album COLLATE NOCASE, title COLLATE NOCASE, id
             LIMIT {} OFFSET {}",
            query.limit, query.offset
        );
        let mut st = self.conn.prepare(&sql)?;
        let rows = st.query_map(params_from_iter(&args), song_from_row)?;
        Ok((rows.collect::<rusqlite::Result<_>>()?, total as u64))
    }

    /// Overwrites the file fields of a song (path, hash, metadata) and clears `missing`.
    /// Tags, lyrics and metadata overrides are kept.
    pub fn update_song(&self, id: SongId, s: &NewSong) -> Result<()> {
        let n = self.conn.execute(
            "UPDATE songs SET rel_path = ?2, hash = ?3, size = ?4, mtime = ?5, title = ?6,
                              artist = ?7, album = ?8, duration_ms = ?9, year = ?10,
                              genre = ?11, missing = 0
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
                s.duration_ms.map(|d| d as i64),
                s.year,
                s.genre
            ],
        )?;
        if n == 0 {
            return Err(Error::SongNotFound(id));
        }
        Ok(())
    }

    /// Deletes the given songs and all rows that cascade from them.
    pub fn delete_songs(&mut self, ids: &[SongId]) -> Result<()> {
        let mut ids = ids.iter().map(|id| id.0).collect::<Vec<_>>();
        ids.sort_unstable();
        ids.dedup();
        let tx = self.conn.transaction()?;
        for id in ids {
            let deleted = tx.execute("DELETE FROM songs WHERE id = ?1", [id])?;
            if deleted == 0 {
                return Err(Error::SongNotFound(SongId(id)));
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Applies a metadata edit. `written` = the file's new state if the edit was written
    /// into the file ([`crate::write_meta`]): the file columns and size/mtime/hash are
    /// updated (so the next scan sees the file unchanged) and the edited fields' overrides
    /// are cleared. `None` = the file couldn't be written: the edit is stored as overrides.
    /// `edit` must be [`MetaEdit::normalized`]. Returns the song with effective metadata.
    pub fn apply_edit(
        &self,
        id: SongId,
        edit: &MetaEdit,
        written: Option<FileState>,
    ) -> Result<Song> {
        use rusqlite::types::Value;
        self.ensure_song(id)?;
        let text = |v: &str, clear_empty: bool| {
            if clear_empty && v.is_empty() {
                Value::Null
            } else {
                Value::Text(v.to_string())
            }
        };
        let fields: [(&str, Option<(Value, Value)>); 5] = [
            (
                "title",
                edit.title
                    .as_deref()
                    .map(|v| (text(v, false), text(v, false))),
            ),
            (
                "artist",
                edit.artist
                    .as_deref()
                    .map(|v| (text(v, true), text(v, false))),
            ),
            (
                "album",
                edit.album
                    .as_deref()
                    .map(|v| (text(v, true), text(v, false))),
            ),
            (
                "year",
                edit.year.map(|y| {
                    let file = if y == 0 {
                        Value::Null
                    } else {
                        Value::Integer(y.into())
                    };
                    (file, Value::Integer(y.into()))
                }),
            ),
            (
                "genre",
                edit.genre
                    .as_deref()
                    .map(|v| (text(v, true), text(v, false))),
            ),
        ];
        let mut sets = Vec::new();
        let mut args: Vec<Value> = Vec::new();
        if let Some(fs) = written {
            sets.push("size = ?, mtime = ?, hash = ?".to_string());
            args.extend([
                Value::Integer(fs.size as i64),
                Value::Integer(fs.mtime_ms),
                Value::Integer(fs.hash as i64),
            ]);
        }
        for (col, v) in fields {
            let Some((file_value, override_value)) = v else {
                continue;
            };
            if written.is_some() {
                sets.push(format!("{col} = ?, {col}_override = NULL"));
                args.push(file_value);
            } else {
                sets.push(format!("{col}_override = ?"));
                args.push(override_value);
            }
        }
        if !sets.is_empty() {
            args.push(Value::Integer(id.0));
            self.conn.execute(
                &format!("UPDATE songs SET {} WHERE id = ?", sets.join(", ")),
                params_from_iter(args),
            )?;
        }
        self.song(id)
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
        let row: Option<(String, String, String, bool)> = self
            .conn
            .query_row(
                "SELECT text, format, source, needs_sync FROM lyrics WHERE song_id = ?1",
                [id.0],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()?;
        Ok(row.map(|(text, f, src, needs_sync)| Lyrics {
            text,
            // The CHECK constraints guarantee known values.
            format: LyricsFormat::parse(&f).unwrap_or(LyricsFormat::Plain),
            source: LyricsSource::parse(&src).unwrap_or(LyricsSource::User),
            needs_sync,
        }))
    }

    /// Sets the lyrics of a song (not flagged as needing sync). Empty (whitespace-only)
    /// text deletes them.
    pub fn set_lyrics(
        &self,
        id: SongId,
        text: &str,
        format: LyricsFormat,
        source: LyricsSource,
    ) -> Result<()> {
        self.set_lyrics_flagged(id, text, format, source, false)
    }

    /// [`Self::set_lyrics`] with the needs-sync flag.
    pub fn set_lyrics_flagged(
        &self,
        id: SongId,
        text: &str,
        format: LyricsFormat,
        source: LyricsSource,
        needs_sync: bool,
    ) -> Result<()> {
        self.ensure_song(id)?;
        if text.trim().is_empty() {
            self.conn
                .execute("DELETE FROM lyrics WHERE song_id = ?1", [id.0])?;
        } else {
            self.conn.execute(
                "INSERT INTO lyrics (song_id, text, format, source, needs_sync)
                 VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(song_id) DO UPDATE SET text = excluded.text,
                     format = excluded.format, source = excluded.source,
                     needs_sync = excluded.needs_sync",
                params![id.0, text, format.as_str(), source.as_str(), needs_sync],
            )?;
        }
        Ok(())
    }

    // ---- plays ----

    /// Records a counted play now and returns the song with its new counts.
    pub fn record_play(&self, id: SongId) -> Result<Song> {
        self.record_play_at(id, now_secs())
    }

    /// Records a counted play at `played_at` (seconds since the Unix epoch).
    pub fn record_play_at(&self, id: SongId, played_at: i64) -> Result<Song> {
        self.ensure_song(id)?;
        self.conn.execute(
            "INSERT INTO plays (song_id, played_at) VALUES (?1, ?2)",
            params![id.0, played_at],
        )?;
        self.song(id)
    }

    /// Deletes a song's plays. `Ok(true)` if it had any.
    pub fn reset_plays(&self, id: SongId) -> Result<bool> {
        self.ensure_song(id)?;
        Ok(self
            .conn
            .execute("DELETE FROM plays WHERE song_id = ?1", [id.0])?
            > 0)
    }

    /// Clears the needs-sync flag, keeping text and source. `Ok(true)` if it was set;
    /// `Error::NoLyrics` when the song has none.
    pub fn mark_lyrics_synced(&self, id: SongId) -> Result<bool> {
        self.ensure_song(id)?;
        let was: Option<bool> = self
            .conn
            .query_row(
                "SELECT needs_sync FROM lyrics WHERE song_id = ?1",
                [id.0],
                |r| r.get(0),
            )
            .optional()?;
        match was {
            None => Err(Error::NoLyrics(id)),
            Some(false) => Ok(false),
            Some(true) => {
                self.conn.execute(
                    "UPDATE lyrics SET needs_sync = 0 WHERE song_id = ?1",
                    [id.0],
                )?;
                Ok(true)
            }
        }
    }

    /// The stored lookup answer, if the song's lyrics were ever looked up.
    pub fn lyrics_check(&self, id: SongId) -> Result<Option<LyricsCheck>> {
        self.ensure_song(id)?;
        let r: Option<String> = self
            .conn
            .query_row(
                "SELECT result FROM lyrics_checks WHERE song_id = ?1",
                [id.0],
                |r| r.get(0),
            )
            .optional()?;
        Ok(r.and_then(|r| LyricsCheck::parse(&r)))
    }

    /// Records a lookup answer (replaces an older one), stamped with the current time.
    pub fn set_lyrics_check(&self, id: SongId, check: LyricsCheck) -> Result<()> {
        self.ensure_song(id)?;
        self.conn.execute(
            "INSERT INTO lyrics_checks (song_id, checked_at, result) VALUES (?1, ?2, ?3)
             ON CONFLICT(song_id) DO UPDATE SET checked_at = excluded.checked_at,
                 result = excluded.result",
            params![id.0, now_secs(), check.as_str()],
        )?;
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
            year: Some(1997),
            genre: None,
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
                    ..SongQuery::default()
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
    fn plays_count_sort_filter_and_reset() {
        let lib = Library::open_in_memory().unwrap();
        let add = |path: &str, artist: &str, title: &str| {
            let mut s = new_song(path);
            s.artist = Some(artist.into());
            s.title = title.into();
            lib.insert_song(&s).unwrap()
        };
        let a = add("a.mp3", "a", "Z");
        let b = add("b.mp3", "b", "x");
        let c = add("c.mp3", "c", "y");
        let d = add("d.mp3", "d", "W");
        assert_eq!(lib.song(a).unwrap().play_count, 0);
        assert_eq!(lib.song(a).unwrap().last_played, None);
        lib.record_play_at(b, 100).unwrap();
        lib.record_play_at(b, 300).unwrap();
        lib.record_play_at(c, 200).unwrap();
        lib.record_play_at(d, 50).unwrap();
        let s = lib.record_play_at(d, 150).unwrap();
        assert_eq!((s.play_count, s.last_played), (2, Some(150)));
        assert!(matches!(
            lib.record_play_at(SongId(99), 1),
            Err(Error::SongNotFound(_))
        ));

        let q = |sort, played| {
            let (songs, total) = lib
                .search_songs(&SongQuery {
                    sort,
                    played,
                    limit: 10,
                    ..SongQuery::default()
                })
                .unwrap();
            assert_eq!(total as usize, songs.len());
            songs.into_iter().map(|s| s.id).collect::<Vec<_>>()
        };
        assert_eq!(q(SongSort::Default, None), [a, b, c, d]);
        assert_eq!(q(SongSort::Recent, None), [b, c, d, a]);
        // Ties on the count go by last played.
        assert_eq!(q(SongSort::MostPlayed, None), [b, d, c, a]);
        assert_eq!(q(SongSort::Title, None), [d, b, c, a], "case-insensitive");
        assert_eq!(q(SongSort::Default, Some(false)), [a]);
        assert_eq!(q(SongSort::Recent, Some(true)), [b, c, d]);

        assert!(lib.reset_plays(b).unwrap());
        assert!(!lib.reset_plays(b).unwrap());
        assert_eq!(lib.song(b).unwrap().play_count, 0);
        assert_eq!(q(SongSort::Default, Some(false)), [a, b]);
        // Plays go with the song.
        lib.conn
            .execute("DELETE FROM songs WHERE id = ?1", [d.0])
            .unwrap();
        let n: i64 = lib
            .conn
            .query_row("SELECT COUNT(*) FROM plays", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 1);
    }

    #[test]
    fn delete_songs_cascades_and_rejects_unknown_ids() {
        let mut lib = Library::open_in_memory().unwrap();
        let a = lib.insert_song(&new_song("a.mp3")).unwrap();
        let b = lib.insert_song(&new_song("b.mp3")).unwrap();
        lib.set_tags(a, &["rock"]).unwrap();
        lib.set_lyrics(a, "lyrics", LyricsFormat::Plain, LyricsSource::User)
            .unwrap();
        lib.record_play_at(a, 10).unwrap();
        lib.delete_songs(&[a, a]).unwrap();
        assert!(matches!(lib.song(a), Err(Error::SongNotFound(_))));
        assert_eq!(lib.tags(b).unwrap(), Vec::<String>::new());
        assert!(matches!(
            lib.delete_songs(&[b, SongId(99)]),
            Err(Error::SongNotFound(SongId(99)))
        ));
        assert!(lib.song(b).is_ok());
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
    fn migrates_a_version_1_db() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("lib.db");
        {
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch(MIGRATIONS[0]).unwrap();
            conn.pragma_update(None, "user_version", 1).unwrap();
            conn.execute(
                "INSERT INTO songs (rel_path, hash, size, mtime, title, artist, album,
                                    duration_ms, added_at)
                 VALUES ('a.mp3', 1, 2, 3, 'T', 'A', NULL, 1000, 4)",
                [],
            )
            .unwrap();
        }
        let lib = Library::open(&path).unwrap();
        let s = lib.song_by_path("a.mp3").unwrap().unwrap();
        assert_eq!((s.title.as_str(), s.artist.as_deref()), ("T", Some("A")));
        assert_eq!((s.year, s.genre), (None, None));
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
        lib.set_lyrics(a, "la la", LyricsFormat::Plain, LyricsSource::Lrclib)
            .unwrap();
        assert_eq!(lib.lyrics(a).unwrap().unwrap().source, LyricsSource::Lrclib);
        lib.set_lyrics(a, "[00:01.00]la", LyricsFormat::Lrc, LyricsSource::User)
            .unwrap();
        assert_eq!(
            lib.lyrics(a).unwrap(),
            Some(Lyrics {
                text: "[00:01.00]la".into(),
                format: LyricsFormat::Lrc,
                source: LyricsSource::User,
                needs_sync: false,
            })
        );
        lib.set_lyrics(a, "  ", LyricsFormat::Plain, LyricsSource::User)
            .unwrap();
        assert_eq!(lib.lyrics(a).unwrap(), None);
        assert!(
            lib.set_lyrics(SongId(7), "x", LyricsFormat::Plain, LyricsSource::User)
                .is_err()
        );
    }

    #[test]
    fn lyrics_needs_sync() {
        let lib = Library::open_in_memory().unwrap();
        let a = lib.insert_song(&new_song("a.mp3")).unwrap();
        assert!(matches!(lib.mark_lyrics_synced(a), Err(Error::NoLyrics(_))));
        lib.set_lyrics_flagged(a, "[00:01]x", LyricsFormat::Lrc, LyricsSource::Lrclib, true)
            .unwrap();
        assert!(lib.lyrics(a).unwrap().unwrap().needs_sync);
        assert!(lib.mark_lyrics_synced(a).unwrap());
        let l = lib.lyrics(a).unwrap().unwrap();
        assert_eq!(
            (l.needs_sync, l.source, l.text.as_str()),
            (false, LyricsSource::Lrclib, "[00:01]x")
        );
        assert!(!lib.mark_lyrics_synced(a).unwrap());
        // plain set_lyrics clears the flag
        lib.set_lyrics_flagged(a, "[00:01]x", LyricsFormat::Lrc, LyricsSource::Lrclib, true)
            .unwrap();
        lib.set_lyrics(a, "[00:03]x", LyricsFormat::Lrc, LyricsSource::User)
            .unwrap();
        assert!(!lib.lyrics(a).unwrap().unwrap().needs_sync);
        assert!(matches!(
            lib.mark_lyrics_synced(SongId(9)),
            Err(Error::SongNotFound(_))
        ));
    }

    #[test]
    fn lyrics_checks() {
        let lib = Library::open_in_memory().unwrap();
        let a = lib.insert_song(&new_song("a.mp3")).unwrap();
        assert_eq!(lib.lyrics_check(a).unwrap(), None);
        lib.set_lyrics_check(a, LyricsCheck::NotFound).unwrap();
        assert_eq!(lib.lyrics_check(a).unwrap(), Some(LyricsCheck::NotFound));
        lib.set_lyrics_check(a, LyricsCheck::Instrumental).unwrap();
        assert_eq!(
            lib.lyrics_check(a).unwrap(),
            Some(LyricsCheck::Instrumental)
        );
        // deleting the lyrics keeps the check
        lib.set_lyrics(a, "", LyricsFormat::Plain, LyricsSource::User)
            .unwrap();
        assert_eq!(
            lib.lyrics_check(a).unwrap(),
            Some(LyricsCheck::Instrumental)
        );
        assert!(matches!(
            lib.set_lyrics_check(SongId(9), LyricsCheck::Found),
            Err(Error::SongNotFound(_))
        ));
        assert!(matches!(
            lib.lyrics_check(SongId(9)),
            Err(Error::SongNotFound(_))
        ));
    }

    #[test]
    fn migrates_a_version_2_db_with_lyrics() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("lib.db");
        {
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch(MIGRATIONS[0]).unwrap();
            conn.execute_batch(MIGRATIONS[1]).unwrap();
            conn.pragma_update(None, "user_version", 2).unwrap();
            conn.execute(
                "INSERT INTO songs (rel_path, hash, size, mtime, title, duration_ms, added_at)
                 VALUES ('a.mp3', 1, 2, 3, 'T', 1000, 4)",
                [],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO lyrics (song_id, text, format) VALUES (1, 'old', 'plain')",
                [],
            )
            .unwrap();
        }
        let lib = Library::open(&path).unwrap();
        let id = lib.song_by_path("a.mp3").unwrap().unwrap().id;
        let l = lib.lyrics(id).unwrap().unwrap();
        assert_eq!((l.text.as_str(), l.source), ("old", LyricsSource::User));
        assert!(!l.needs_sync);
        assert_eq!(lib.lyrics_check(id).unwrap(), None);
    }

    #[test]
    fn deleting_song_cascades() {
        let lib = Library::open_in_memory().unwrap();
        let a = lib.insert_song(&new_song("a.mp3")).unwrap();
        lib.add_tag(a, "x").unwrap();
        lib.set_lyrics(a, "t", LyricsFormat::Plain, LyricsSource::User)
            .unwrap();
        lib.set_lyrics_check(a, LyricsCheck::Found).unwrap();
        lib.conn
            .execute("DELETE FROM songs WHERE id = ?1", [a.0])
            .unwrap();
        assert!(lib.all_tags().unwrap().is_empty());
        let n: i64 = lib
            .conn
            .query_row(
                "SELECT (SELECT COUNT(*) FROM lyrics) + (SELECT COUNT(*) FROM lyrics_checks)",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(n, 0);
    }
}
