# Module: yamp-library

## Purpose
The song library: SQLite storage of songs, tags and lyrics. Later tasks add the scanner and
tag expressions here.

## Main files
- `crates/yamp-library/src/lib.rs`: `Error`, `Result`, re-exports.
- `crates/yamp-library/src/db.rs`: schema + migrations, `Library` with song/tag/lyrics queries.

## Schema
- `songs(id, rel_path UNIQUE, hash, size, mtime, title, artist, album, duration_ms, missing, added_at)`
  - `rel_path` is relative to the library root, `/`-separated; it is the song identity.
  - `hash` is a u64 xxh3 stored as i64 bits; `mtime` is ms since epoch; `added_at` is seconds.
- `song_tags(song_id, tag)`, PK on both, index on `tag`, cascade on song delete.
- `lyrics(song_id PK, text, format IN ('plain','lrc'))`, cascade on song delete.

## Public interface
- `Library::open(path)` (creates parent dir, WAL mode) / `Library::open_in_memory()`.
- Songs: `insert_song(&NewSong)`, `song(id)`, `song_by_path(rel)`, `songs()`.
- Tags: `tags(id)` (sorted), `set_tags(id, &[..])` (replace, atomic), `add_tag`, `remove_tag`,
  `all_tags()` → `(tag, count)`.
- Lyrics: `lyrics(id)`, `set_lyrics(id, text, format)`; blank text deletes.
- `normalize_tag(&str)`: trim + lowercase; rejects empty, `,` and `|`.

## Invariants / gotchas
- Migrations: `MIGRATIONS[i]` takes `user_version` from `i` to `i+1`. Never edit a released
  entry; append a new one.
- `foreign_keys` is enabled per connection (needed for the cascades).
- Every tag/lyrics call on an unknown song returns `Error::SongNotFound`.
- `Library` is not `Sync`; the daemon owns it on one dedicated thread (D10).
