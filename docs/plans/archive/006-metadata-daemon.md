---
status: done
spec: docs/specs/003-metadata-and-tui.md
depends_on: [docs/plans/archive/002-daemon-api.md, docs/plans/archive/003-provider-ytdlp.md]
---
# Plan 006: download metadata, song edits, queue editing (daemon)

## Scope
Part A of spec 003: M1–M7, M9, M10 (M8 cover art was dropped). Daemon side only; the TUI (part B, T1–T5) is a separate plan
that depends on this one.

Design choices made here (spec left them to the plan):
- **Title parsing (M2) is done in Rust**, not with `--parse-metadata`: yt-dlp prints the raw
  fields as JSON; a pure `resolve_meta(raw) -> TrackMeta` function picks artist/title/album/
  year. Easy to unit-test, independent of the yt-dlp version.
- **Pipeline for a download**: yt-dlp downloads with `--embed-metadata` and prints the final path + raw fields → the provider resolves
  the metadata and renames the file to `Artist - Title [id].ext` (M3) → the daemon's
  download bridge writes the resolved tags with `lofty` (overriding yt-dlp's raw ones),
  then rescans. The provider stays free of library knowledge; tag writing lives in
  `yamp-library` and is shared with M4.
- **Overrides (M4)**: nullable `*_override` columns; the effective value is
  `COALESCE(override, file value)`. A successful file write clears the override of each
  edited field.
- **Identity (M10)**: M4 updates `size`/`mtime`/`hash` in the same library call that writes
  the tags, so the next scan sees the file unchanged. The scanner's extra match uses a
  `[token]` (`[A-Za-z0-9_-]{6,64}`) right before the extension.
- **Auto-enqueue (M6)** is kept by the dispatcher (job id → position), not the manager.

## Files / modules touched
- `crates/yamp-library/src/db.rs` (migration, `Song`, overrides, `apply_edit`), `scan.rs`
  (year/genre, token match), new `meta.rs` (`read_meta`/`write_meta` via lofty).
- `crates/yamp-player/src/queue.rs`, `actor.rs`: remove / move / jump.
- `crates/yamp-proto/src/{method,dto,tests}.rs`: `library.update_song`, `queue.remove`,
  `queue.move`, `player.jump`, `Song.year/genre`, `downloads.add enqueue`, edit result.
- `crates/yampd/src/dispatch.rs`, `http/routes.rs` + tests: new arms and routes, download
  bridge (tag write, auto-enqueue).
- `crates/yamp-provider/src/ytdlp/{download,mod}.rs`, new `ytdlp/meta.rs`, `lib.rs`
  (`Download { path, meta }`), `manager.rs` (dedup of finished jobs), fixtures.
- Docs: `docs/modules/{library,player,proto,api,provider,yampd}.md`, README (Downloads), `AGENTS.md`.

## Tasks
- [x] 1. [M] Library schema (M9, M4 storage): migration adding `year`, `genre` and
  `title/artist/album/year/genre_override`; `Song` gets `year`, `genre`; queries return
  effective values (`COALESCE`), text search covers genre; scanner reads year/genre.
  Tests: migration from the current version, overrides win, rescan keeps overrides.
- [x] 2. [M] Library tag I/O + identity (M4, M10): `meta.rs` `write_meta(path, &MetaEdit)`
  (lofty, keeps other tags); `Library::apply_edit(id, edit, written: Option<FileStat>)`
  (file written → update columns + size/mtime/hash, clear those overrides; else set
  overrides); scanner matches a new file to a missing song by `[token]` when the hash
  doesn't match. Tests on temp m4a/mp3 fixtures: edit then rescan = unchanged; retag +
  rename keeps id/tags/lyrics.
- [x] 3. [M] API `library.update_song` (M4, M9): proto method + `UpdateSong` result
  `{song, file_written, warning}`; `PATCH /library/songs/{id}`; dispatcher writes on a
  blocking thread, falls back to overrides, emits `song_updated`; `Song` DTO `year`/`genre`.
  Tests: dispatcher (writable, read-only file → override), route, proto round trip.
- [x] 4. [M] Queue editing logic (M7): `Queue::remove(i)`, `move_entry(from, to)`,
  `jump(i)` with `Effect`s (removing the current song loads the next one, or stops at the
  end; moving keeps `current` on the same song; out of range → `QueueError::OutOfRange`);
  actor `Command`s. Tests for each edge case.
- [x] 5. [M] API queue editing (M7): `queue.remove {index}`, `queue.move {from, to}`,
  `player.jump {index}`; routes `DELETE /queue/{index}`, `POST /queue/move`,
  `POST /player/jump`; `OutOfRange` → `invalid_params`. Tests: dispatcher, routes, e2e
  event check (`queue_changed`, `track_changed`).
- [x] 6. [M] Metadata resolution (M1, M2): `ytdlp/meta.rs` `RawMeta` (title, uploader,
  channel, artist, track, album, release_year, upload_date) → `TrackMeta`
  (`resolve_meta`): prefer yt-dlp's artist/track/album; else split `Artist - Title`; strip
  the noise list; uploader fallback minus ` - Topic` / `VEVO`; year from release_year or
  upload_date. Table-driven tests built from the ~50 real titles in spec 003's session.
- [x] 7. [M] yt-dlp download changes (M1, M3): add `--embed-metadata`, `--print after_move:` of the
  raw fields as JSON; resolve, rename to sanitized `Artist - Title [id].ext` (no `/`, no
  leading `.`, length cap, keep `[id]`; existing target → keep yt-dlp's name);
  `Provider::download` returns `Download { path, meta }`. Update fake-yt-dlp fixtures and
  tests; run the ignored real-download test.
- [x] 8. [M] Daemon download bridge + dedup (M1, M5): on `Finished`, `write_meta` with the
  resolved meta (warn and continue on failure), then rescan and emit as today;
  `ProviderManager::download` returns an existing `done` job whose file still exists.
  Tests: manager dedup (file present / deleted), dispatcher finished flow with a fake
  provider.
- [x] 9. [S] Auto-enqueue (M6): `downloads.add` optional `enqueue` (`now|next|end`);
  dispatcher remembers it per job and sends `Enqueue` after the song is known; a dedup hit
  on a done job enqueues at once; a failed job drops it. Tests: dispatcher, route example.
- [x] 10. [S] Docs + manual check: module docs, README "Downloads", `AGENTS.md`; run the
  real daemon: download two tracks with `enqueue`, check tags/name, edit a song,
  rescan, remove/move/jump in the queue.

## Review notes
- Task 6: the ~50 titles from the spec session weren't kept, so `meta_tests.rs` uses a
  table of the spec's noise patterns plus common music-video title shapes.
- Manual check (yt-dlp 2026.10.26, temp library): a music video (`Muse - Uprising
  [Official Video]`) became `Muse - Uprising [w8KQmps-Sog].m4a`, artist Muse, title
  Uprising; a YouTube Music upload used yt-dlp's artist/track/album. Both were
  auto-enqueued at `end`/`next` in the right order. An edit was written to the file and
  survived a rescan (`unchanged: 2`). Jump/move/remove of the current entry, dedup +
  enqueue of a done job and the out-of-range error all worked.

Known limits:
- yt-dlp's music fields are used as-is, so a track named `Teardrop (Remastered 2006)`
  keeps the suffix (in its title and file name). Only parsed video titles are cleaned.
- `--embed-metadata` stores YouTube's category as genre (usually `Music`); yamp doesn't
  overwrite genre on download.
- Without `release_year`, the year is the upload year, which can be much later than the
  real release.
- Renaming happens only at download time; `library.update_song` never renames the file.
- A `downloads.add` with `enqueue` racing the job's own finish could miss the enqueue
  (the position is stored right after the job is created, with no await in between, so
  only a near-instant download could hit this).
- `meta_tests.rs` uses a constructed title table, not the spec session's real titles.
