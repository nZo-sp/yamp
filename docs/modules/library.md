# Module: yamp-library

## Purpose
The song library: SQLite storage of songs, tags and lyrics, the folder scanner and tag
expressions.

## Main files
- `crates/yamp-library/src/lib.rs`: `Error`, `Result`, re-exports.
- `crates/yamp-library/src/db.rs`: schema + migrations, `Library` with song/tag/lyrics queries.
- `crates/yamp-library/src/scan.rs`: `scan(&mut Library, root) -> ScanReport`, content hash.
- `crates/yamp-library/src/tags.rs`: `TagExpr` parser and the matching queries.
- `crates/yamp-library/src/meta.rs`: `MetaEdit`, `FileState`, `write_meta` (tag writing via lofty).
- `crates/yamp-library/src/playlists.rs`: playlists (spec 050): types and queries.
- `crates/yamp-library/src/eq.rs`: EQ profiles and switches (spec 038): types and queries.
- `crates/yamp-library/src/eq_presets.rs`: built-in genre EQ presets (spec 039): table,
  genre normalization and matching.
- `crates/yamp-library/src/handle.rs`: `LibraryHandle`, async access to the library thread.

## Schema
- `songs(id, rel_path UNIQUE, hash, size, mtime, title, artist, album, duration_ms, missing,
  added_at, year, genre, title_override, artist_override, album_override, year_override,
  genre_override)`
  - `rel_path` is relative to the library root, `/`-separated; it is the song identity.
  - `hash` is a u64 xxh3 stored as i64 bits; `mtime` is ms since epoch; `added_at` is seconds.
  - `title`..`genre` come from the file tags (the scanner overwrites them). `*_override`
    holds an edit that couldn't be written to the file; the scanner never touches it.
- View `songs_v`: the same rows with **effective** metadata = override if set, else the
  file value; an empty override (`''`, year `0`) clears the field (title falls back to the
  file value). Every read of songs goes through it; writes go to `songs`.
- `song_tags(song_id, tag)`, PK on both, index on `tag`, cascade on song delete.
- `lyrics(song_id PK, text, format IN ('plain','lrc'), source IN ('user','lrclib'))`, cascade
  on song delete. Rows from before migration 3 are `user`. `needs_sync` (0/1, migration 4,
  spec 008): timed lyrics fetched for another duration.
- `plays(id PK, song_id, played_at)` (seconds; spec 010): one row per counted play, index
  `(song_id, played_at)`, cascade on song delete. Moves and missing songs keep them.
  `songs_v` adds `play_count` (row count) and `last_played` (max `played_at`, NULL if never).
- `lyrics_checks(song_id PK, checked_at, result IN ('found','not_found','instrumental'))`:
  the song's lyrics were looked up (spec 005); cascade on song delete. Deleting the lyrics
  keeps the check. Moves keep both (same song id).

- `eq_profiles(id, kind IN ('default','tag','song'), tag UNIQUE, song_id UNIQUE → songs
  ON DELETE CASCADE, priority, curve)` (migration 6): `curve` is the serde JSON of
  `EqCurve` (same shape as the wire DTO). One `default` row, flat at first. `priority`
  orders tag profiles (0 = first). A tag profile stays when no song has the tag.
- `playlists(id, name COLLATE NOCASE UNIQUE, created_at, updated_at)` (migration 8; times
  in **ms**) and `playlist_songs(playlist_id, pos, song_id)`, PK `(playlist_id, pos)`,
  cascade on both FKs, index on `song_id`. Positions are `0..n` when written; a song
  cascade leaves gaps, so reads go by `pos` order.
- `eq_state(id = 1, enabled, loudness, genre_presets)`: the global switches, `1, 0, 1` at
  first (`genre_presets`: migration 7).

## Public interface
- `Library::open(path)` (creates parent dir, WAL mode, 5 s busy timeout, so several
  connections, e.g. a background scan, can share the file) / `Library::open_in_memory()`.
- Songs: `insert_song(&NewSong)`, `update_song(id, &NewSong)` (also clears `missing`),
  `delete_songs(&[SongId])` (cascades tags, lyrics, checks and plays), `set_missing(id, bool)`,
  `song(id)`, `song_by_path(rel)`, `songs()`.
- Tags: `tags(id)` (sorted), `set_tags(id, &[..])` (replace, atomic), `add_tag`, `remove_tag`,
  `all_tags()` → `(tag, count)`.
- Edits: `apply_edit(id, &MetaEdit, written: Option<FileState>) -> Song`. With `Some`
  (the edit was written into the file by `write_meta`), updates the file columns plus
  size/mtime/hash, so the next scan sees the file unchanged, and clears the edited fields'
  overrides. With `None` (file not writable), stores the edit as overrides.
  `MetaEdit` fields: `None` = keep, `Some("")` / year `Some(0)` = clear; `normalized()`
  trims and rejects an empty title or a year outside 0..=9999 (`Error::InvalidEdit`).
- `write_meta(path, &MetaEdit) -> FileState`: sets/removes fields in the file's primary tag
  (created if absent; other fields and tags kept). Failure → `Error::Meta`.
- Lyrics: `lyrics(id)`, `set_lyrics(id, text, format, source)` (writes `needs_sync = 0`),
  `set_lyrics_flagged(…, needs_sync)`; blank text deletes. `mark_lyrics_synced(id) -> bool`
  (was set) clears the flag, keeps text/source; `Error::NoLyrics` when there are none.
  `lyrics_check(id) -> Option<LyricsCheck>`, `set_lyrics_check(id, check)` (replaces, stamps now).
- Types: `Song` (effective metadata incl. `year`, `genre`; `play_count`, `last_played`), `SongSort`, `NewSong`, `SongId`, `Lyrics` (`text`, `format`, `source`, `needs_sync`), `LyricsFormat`, `LyricsSource`, `LyricsCheck` (each `as_str`/`parse`), `SongQuery`,
  `ScanReport` (`changed()`), `TagExpr` (`parse`/`FromStr`, `clauses()`, `Display`).
- `normalize_tag(&str)`: trim + lowercase; rejects empty, `,` and `|`.
- Playback queries: `matching_ids(&TagExpr)`, `all_playable_ids()`; both skip missing songs
  and return ids ordered by id (callers shuffle).
- Browsing: `search_songs(&SongQuery { text, tags, played, sort, limit, offset }) -> (page,
  total)` (`SongQuery: Default`); `text` is a case-insensitive (ASCII) substring of
  title/artist/album/genre/path (LIKE wildcards escaped), missing songs included. `played`:
  `Some(false)` never played, `Some(true)` played. `SongSort::Default` = artist (none
  last), album, title, id; `Recent` = last played desc (never played last); `MostPlayed` =
  count desc, last played desc; `Title` = title (case-insensitive); all then the default
  order (stable pages).
- Plays: `record_play(id) -> Song` (now; `record_play_at(id, secs)` for tests),
  `reset_plays(id) -> bool` (had any); `SongNotFound` for an unknown id.

- EQ (`eq.rs`): `eq_profiles()` (default, tags by priority, songs by title),
  `eq_save(target, curve) -> EqTarget` (create or replace; tag normalized, a new tag goes
  last; unknown song → `SongNotFound`), `eq_delete(target) -> bool` (default →
  `Error::InvalidEq`), `eq_reorder(tags)` (must list every tag profile exactly once, else
  `InvalidEq`), `eq_state()`, `eq_set_state(enabled?, loudness?, genre_presets?)`,
  `eq_has_tag_profile(tag)`, `eq_resolve(song) -> EqProfile`: song profile, else the
  song's first tag profile by priority, else (switch on) its genre preset, else the
  default (unknown song → default). The genre step uses the tag profile named like the
  preset instead of the preset when one exists, even if the song lacks that tag. Genre
  targets are read-only: `eq_save`/`eq_delete` → `InvalidEq`. Types: `EqCurve`, `EqBand`,
  `EqBandType`, `EqTarget {Default, Tag(String), Song(SongId), Genre(String)}`,
  `EqProfile`, `EqState`. Curve ranges are not checked here (the daemon does); a stored
  curve that fails to parse reads as flat.
- Genre presets (`eq_presets.rs`, re-exported as `EqPreset {id, ..}` (`curve()`: 10
  peaking bands, Q 1.41, preamp 0), `EQ_PRESETS` (matching order: metal, hip-hop, rnb,
  dance, rock, jazz, classical, acoustic, pop), `eq_preset(id)`, `eq_preset_for(genre,
  tags)`): text is lowercased, `&`/`and` → `n`, other non-alphanumerics → spaces;
  keywords match whole words or word sequences. The genre field is split on `; / , |`,
  parts tried in order against all presets in order; no match → the tags in order. Not
  stored in the DB: curve changes reach every install.

- Playlists (`playlists.rs`): `playlists()` (by name, case-insensitive),
  `playlist_info(id)`, `playlist(id) -> (PlaylistInfo, Vec<SongId>)` (in order),
  `create_playlist(name, ids)`, `set_playlist_songs(id, ids)`, `rename_playlist(id, name)`
  (all three return the new info and bump `updated_at`), `delete_playlist(id)`. Names are
  trimmed; empty → `Error::InvalidPlaylist`, taken by another playlist (case-insensitive)
  → `Error::NameTaken`; a rename may change only the case of its own name. Unknown
  playlist → `PlaylistNotFound`, unknown song → `SongNotFound` (nothing written).
  Duplicate songs are allowed; missing songs stay. `PlaylistInfo {id, name, songs
  (entries), duration_ms (sum, unknown = 0), updated_ms}`.

## Tag expressions
`TagExpr::parse("rock|metal,live")` → CNF `[[metal, rock], [live]]`: `,` = AND, `|` = OR,
OR binds tighter (D6). Terms are normalized like stored tags; any empty term (`"rock,"`,
`"|x"`, `""`) is `Error::InvalidTag`. Duplicate terms/clauses collapse. `Display` prints
the canonical form. SQL: one `EXISTS (... tag IN (...))` per clause.

## Scanner
`scan(lib, root)` walks `root` (follows symlinks) for `AUDIO_EXTENSIONS`
(`mp3 flac ogg wav m4a aac`, case-insensitive) and reconciles in one `IMMEDIATE`
transaction (a deferred one fails at once if another connection writes during the scan):
1. Known path, not missing, same size + mtime → unchanged (no hashing, no tag read).
   Otherwise → re-read and `update_song` (counted `updated`; also restores a missing song).
2. Known songs whose path is gone → flagged `missing`; they and older missing songs are move
   targets, keyed by hash. Songs at or under a path the walk failed on (permission error,
   dangling symlink; no path → whole library) are left untouched, not flagged.
3. New path whose hash matches a move target (oldest id first) → `moved` (row keeps id, tags,
   lyrics). Else, if its file name ends in a `[token]` (6..=64 of `[A-Za-z0-9_-]`, e.g. a
   video id) shared with a move target → also `moved` (covers re-tag + rename). Otherwise
   → `added`.

Hash: xxh3 over `size` (LE u64) + first MiB + last MiB (non-overlapping). Metadata (title, artist, album, genre, year from the tag date) comes from
`lofty`; unreadable tags are not an error (title falls back to the file stem). Per-file
errors go into `ScanReport.errors` and don't abort the scan. A missing/non-dir root returns
`Error::Io` and leaves the DB untouched.

## Invariants / gotchas
- Migrations: `MIGRATIONS[i]` takes `user_version` from `i` to `i+1`. Never edit a released
  entry; append a new one. A DB with a higher `user_version` than the build knows fails
  to open with `Error::SchemaTooNew`.
- `foreign_keys` is enabled per connection (needed for the cascades).
- `update_song`, `set_missing` and every tag/lyrics call on an unknown song returns `Error::SongNotFound`.
- `Library` is not `Sync`; the daemon owns it on one dedicated thread (D10) through
  `LibraryHandle::spawn(lib)`. `handle.call(|lib| ...).await` runs closures there one at a
  time, in order (a long scan delays later calls). `Error::Closed` if the thread is gone.
  A panicking job is caught: only its own call gets `Error::Closed`, the thread keeps going
  (needs `panic = "unwind"`, the default).
- Inner whitespace in tags is kept as is (`"hip  hop"` ≠ `"hip hop"`).
