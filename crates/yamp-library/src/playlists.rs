//! Playlists (spec 050): named, ordered song lists.
//!
//! A playlist may hold the same song more than once. Songs deleted from the library leave
//! every playlist (cascade); positions may then have gaps, so reads go by `pos` order.

use std::fmt;

use rusqlite::{OptionalExtension, Row, params};

use crate::{Error, Library, Result, SongId};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PlaylistId(pub i64);

impl fmt::Display for PlaylistId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

/// A playlist's summary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlaylistInfo {
    pub id: PlaylistId,
    pub name: String,
    /// Entries, duplicates included.
    pub songs: usize,
    /// Sum of the entries' durations; unknown durations count as 0.
    pub duration_ms: u64,
    /// Last change of the name or the songs, milliseconds since the Unix epoch.
    pub updated_ms: i64,
}

const INFO_SQL: &str = "SELECT p.id, p.name, p.updated_at,
            (SELECT COUNT(*) FROM playlist_songs ps WHERE ps.playlist_id = p.id),
            (SELECT COALESCE(SUM(s.duration_ms), 0) FROM playlist_songs ps
             JOIN songs s ON s.id = ps.song_id WHERE ps.playlist_id = p.id)
     FROM playlists p";

fn info_from_row(r: &Row<'_>) -> rusqlite::Result<PlaylistInfo> {
    Ok(PlaylistInfo {
        id: PlaylistId(r.get(0)?),
        name: r.get(1)?,
        updated_ms: r.get(2)?,
        songs: r.get::<_, i64>(3)? as usize,
        duration_ms: r.get::<_, i64>(4)? as u64,
    })
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Trims a playlist name; rejects an empty one.
fn normalize_name(name: &str) -> Result<String> {
    let n = name.trim();
    if n.is_empty() {
        return Err(Error::InvalidPlaylist("the name must not be empty"));
    }
    Ok(n.to_owned())
}

impl Library {
    /// Every playlist, sorted by name (case-insensitive).
    pub fn playlists(&self) -> Result<Vec<PlaylistInfo>> {
        let mut st = self
            .conn
            .prepare(&format!("{INFO_SQL} ORDER BY p.name, p.id"))?;
        let rows = st.query_map([], info_from_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn playlist_info(&self, id: PlaylistId) -> Result<PlaylistInfo> {
        self.conn
            .query_row(
                &format!("{INFO_SQL} WHERE p.id = ?1"),
                [id.0],
                info_from_row,
            )
            .optional()?
            .ok_or(Error::PlaylistNotFound(id))
    }

    /// A playlist's info and its song ids in order.
    pub fn playlist(&self, id: PlaylistId) -> Result<(PlaylistInfo, Vec<SongId>)> {
        let info = self.playlist_info(id)?;
        let mut st = self
            .conn
            .prepare("SELECT song_id FROM playlist_songs WHERE playlist_id = ?1 ORDER BY pos")?;
        let ids = st
            .query_map([id.0], |r| Ok(SongId(r.get(0)?)))?
            .collect::<rusqlite::Result<_>>()?;
        Ok((info, ids))
    }

    /// Creates a playlist. The name is trimmed; an empty one is `InvalidPlaylist`, a
    /// taken one (case-insensitive) `NameTaken`. Unknown songs are `SongNotFound`.
    pub fn create_playlist(&mut self, name: &str, ids: &[SongId]) -> Result<PlaylistInfo> {
        let name = normalize_name(name)?;
        self.ensure_name_free(&name, None)?;
        let tx = self.conn.transaction()?;
        let now = now_ms();
        tx.execute(
            "INSERT INTO playlists (name, created_at, updated_at) VALUES (?1, ?2, ?2)",
            params![name, now],
        )?;
        let id = PlaylistId(tx.last_insert_rowid());
        write_songs(&tx, id, ids)?;
        tx.commit()?;
        self.playlist_info(id)
    }

    /// Replaces a playlist's songs.
    pub fn set_playlist_songs(&mut self, id: PlaylistId, ids: &[SongId]) -> Result<PlaylistInfo> {
        self.playlist_info(id)?;
        let tx = self.conn.transaction()?;
        tx.execute("DELETE FROM playlist_songs WHERE playlist_id = ?1", [id.0])?;
        write_songs(&tx, id, ids)?;
        tx.execute(
            "UPDATE playlists SET updated_at = ?2 WHERE id = ?1",
            params![id.0, now_ms()],
        )?;
        tx.commit()?;
        self.playlist_info(id)
    }

    /// Renames a playlist (same rules as [`Library::create_playlist`]). Changing only the
    /// case of its own name is allowed.
    pub fn rename_playlist(&mut self, id: PlaylistId, name: &str) -> Result<PlaylistInfo> {
        let name = normalize_name(name)?;
        self.playlist_info(id)?;
        self.ensure_name_free(&name, Some(id))?;
        self.conn.execute(
            "UPDATE playlists SET name = ?2, updated_at = ?3 WHERE id = ?1",
            params![id.0, name, now_ms()],
        )?;
        self.playlist_info(id)
    }

    pub fn delete_playlist(&mut self, id: PlaylistId) -> Result<()> {
        let n = self
            .conn
            .execute("DELETE FROM playlists WHERE id = ?1", [id.0])?;
        if n == 0 {
            return Err(Error::PlaylistNotFound(id));
        }
        Ok(())
    }

    fn ensure_name_free(&self, name: &str, except: Option<PlaylistId>) -> Result<()> {
        let taken: bool = self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM playlists WHERE name = ?1 AND id IS NOT ?2)",
            params![name, except.map(|i| i.0)],
            |r| r.get(0),
        )?;
        if taken {
            return Err(Error::NameTaken(name.to_owned()));
        }
        Ok(())
    }
}

fn write_songs(tx: &rusqlite::Transaction<'_>, id: PlaylistId, ids: &[SongId]) -> Result<()> {
    let mut exists = tx.prepare("SELECT EXISTS(SELECT 1 FROM songs WHERE id = ?1)")?;
    let mut insert =
        tx.prepare("INSERT INTO playlist_songs (playlist_id, pos, song_id) VALUES (?1, ?2, ?3)")?;
    for (pos, song) in ids.iter().enumerate() {
        if !exists.query_row([song.0], |r| r.get::<_, bool>(0))? {
            return Err(Error::SongNotFound(*song));
        }
        insert.execute(params![id.0, pos as i64, song.0])?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::MIGRATIONS;
    use crate::db::tests::new_song;
    use rusqlite::Connection;

    fn lib_with_songs(n: usize) -> (Library, Vec<SongId>) {
        let lib = Library::open_in_memory().unwrap();
        let ids = (0..n)
            .map(|i| lib.insert_song(&new_song(&format!("{i}.mp3"))).unwrap())
            .collect();
        (lib, ids)
    }

    #[test]
    fn round_trip_with_duplicates_and_info() {
        let (mut lib, s) = lib_with_songs(3);
        let info = lib
            .create_playlist("  Road trip ", &[s[2], s[0], s[2]])
            .unwrap();
        assert_eq!(info.name, "Road trip");
        assert_eq!(info.songs, 3);
        assert_eq!(info.duration_ms, 3 * 180_000);
        assert!(info.updated_ms > 0);
        let (got, ids) = lib.playlist(info.id).unwrap();
        assert_eq!(got, info);
        assert_eq!(ids, vec![s[2], s[0], s[2]]);

        let info = lib.set_playlist_songs(info.id, &[s[1]]).unwrap();
        assert_eq!((info.songs, info.duration_ms), (1, 180_000));
        assert_eq!(lib.playlist(info.id).unwrap().1, vec![s[1]]);

        let empty = lib.create_playlist("empty", &[]).unwrap();
        assert_eq!((empty.songs, empty.duration_ms), (0, 0));
    }

    #[test]
    fn list_sorted_by_name_case_insensitive() {
        let (mut lib, _) = lib_with_songs(0);
        for n in ["beta", "Alpha", "gamma"] {
            lib.create_playlist(n, &[]).unwrap();
        }
        let names: Vec<_> = lib
            .playlists()
            .unwrap()
            .into_iter()
            .map(|p| p.name)
            .collect();
        assert_eq!(names, ["Alpha", "beta", "gamma"]);
    }

    #[test]
    fn names_are_trimmed_unique_and_non_empty() {
        let (mut lib, _) = lib_with_songs(0);
        let a = lib.create_playlist("Rock", &[]).unwrap();
        let b = lib.create_playlist("Jazz", &[]).unwrap();
        assert!(matches!(
            lib.create_playlist(" rOCK ", &[]),
            Err(Error::NameTaken(n)) if n == "rOCK"
        ));
        assert!(matches!(
            lib.create_playlist("  ", &[]),
            Err(Error::InvalidPlaylist(_))
        ));
        assert!(matches!(
            lib.rename_playlist(b.id, "ROCK"),
            Err(Error::NameTaken(_))
        ));
        assert!(matches!(
            lib.rename_playlist(b.id, ""),
            Err(Error::InvalidPlaylist(_))
        ));
        assert_eq!(lib.rename_playlist(a.id, "ROCK").unwrap().name, "ROCK");
        assert_eq!(lib.rename_playlist(b.id, " Blues ").unwrap().name, "Blues");
    }

    #[test]
    fn unknown_ids() {
        let (mut lib, s) = lib_with_songs(1);
        let x = PlaylistId(42);
        assert!(matches!(lib.playlist(x), Err(Error::PlaylistNotFound(_))));
        assert!(matches!(
            lib.set_playlist_songs(x, &[]),
            Err(Error::PlaylistNotFound(_))
        ));
        assert!(matches!(
            lib.rename_playlist(x, "n"),
            Err(Error::PlaylistNotFound(_))
        ));
        assert!(matches!(
            lib.delete_playlist(x),
            Err(Error::PlaylistNotFound(_))
        ));
        assert!(matches!(
            lib.create_playlist("p", &[s[0], SongId(99)]),
            Err(Error::SongNotFound(SongId(99)))
        ));
        // The failed create left nothing behind.
        assert!(lib.playlists().unwrap().is_empty());
        let p = lib.create_playlist("p", &[s[0]]).unwrap();
        assert!(matches!(
            lib.set_playlist_songs(p.id, &[SongId(99)]),
            Err(Error::SongNotFound(_))
        ));
        assert_eq!(lib.playlist(p.id).unwrap().1, vec![s[0]]);
    }

    #[test]
    fn delete_playlist_and_song_cascades() {
        let (mut lib, s) = lib_with_songs(3);
        let p = lib.create_playlist("p", &[s[0], s[1], s[2], s[1]]).unwrap();
        let q = lib.create_playlist("q", &[s[1]]).unwrap();
        lib.delete_songs(&[s[1]]).unwrap();
        assert_eq!(lib.playlist(p.id).unwrap().1, vec![s[0], s[2]]);
        assert_eq!(lib.playlist_info(p.id).unwrap().songs, 2);
        assert!(lib.playlist(q.id).unwrap().1.is_empty());
        // A song with a gap before it can still be followed by new entries.
        lib.set_playlist_songs(p.id, &[s[2], s[0]]).unwrap();
        assert_eq!(lib.playlist(p.id).unwrap().1, vec![s[2], s[0]]);

        lib.delete_playlist(p.id).unwrap();
        let left: i64 = lib
            .conn
            .query_row(
                "SELECT COUNT(*) FROM playlist_songs WHERE playlist_id = ?1",
                [p.id.0],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(left, 0);
        assert_eq!(lib.playlists().unwrap().len(), 1);
    }

    #[test]
    fn missing_songs_stay() {
        let (mut lib, s) = lib_with_songs(2);
        let p = lib.create_playlist("p", &[s[0], s[1]]).unwrap();
        lib.set_missing(s[0], true).unwrap();
        assert_eq!(lib.playlist(p.id).unwrap().1, vec![s[0], s[1]]);
    }

    #[test]
    fn migrates_from_the_previous_version() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("lib.db");
        let prev = MIGRATIONS.len() - 1;
        {
            let conn = Connection::open(&path).unwrap();
            for sql in &MIGRATIONS[..prev] {
                conn.execute_batch(sql).unwrap();
            }
            conn.pragma_update(None, "user_version", prev as i64)
                .unwrap();
        }
        let mut lib = Library::open(&path).unwrap();
        assert!(lib.playlists().unwrap().is_empty());
        lib.create_playlist("p", &[]).unwrap();
    }
}
