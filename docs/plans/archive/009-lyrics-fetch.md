---
status: done
spec: docs/specs/005-lyrics-fetch.md
depends_on: [docs/plans/archive/006-metadata-daemon.md, docs/plans/archive/008-tui-polish.md]
---
# Plan 009: Lyrics fetching and rolling synced lyrics

## Scope
All of spec 005 (L1–L11).

## Files / modules touched
- `Cargo.toml` (workspace dep `reqwest`), `crates/yamp-provider/Cargo.toml`.
- `crates/yamp-provider/src/lyrics/{mod.rs,lrclib.rs}` + fixtures: `Lrclib` client, best-hit
  choice, `LyricsResult`.
- `crates/yamp-library/src/db.rs`: migration (`lyrics.source`, `lyrics_checks`),
  `LyricsSource`, `lyrics_check` / `set_lyrics_check`, `set_lyrics` with a source.
- `crates/yamp-proto/src/{dto.rs,method.rs}`: `Lyrics.source`, `LyricsFetch`,
  `library.fetch_lyrics`, settings field.
- `crates/yampd/src/{config.rs,settings.rs,dispatch.rs,lyrics.rs,http/*}`: config/setting,
  fetch service (auto on track change, manual method), route, agent index.
- `crates/yamp-tui/src/{lrc.rs,state.rs,app.rs,views/now_playing.rs,views/song.rs,views/help.rs}`.
- Docs: `docs/modules/{provider,library,proto,yampd,api,tui}.md`, `README.md`, `AGENTS.md`.

## Tasks
- [x] 1. [M] `yamp-provider` LRCLIB client: `reqwest` dep, `Lrclib::new(base_url)`,
  `lookup(&LyricsQuery) -> Result<LyricsResult>` (get → 404 → search, best-hit rules,
  instrumental, error classes: network/5xx/429 = `Failed`). Unit tests for best-hit choice
  (inline JSON); tests against a local axum stub server for get/404→search/5xx; an
  `#[ignore]` real lookup.
- [x] 2. [S] `yamp-library`: migration (`source` column default `user`, `lyrics_checks`),
  `LyricsSource`, `set_lyrics(id, text, format, source)`, `lyrics_check(id)`,
  `set_lyrics_check(id, result)`. Tests: migration of an old DB, cascade, move keeps both.
- [x] 3. [L] (was tasks 3 [S] + 4 [M]: the proto method needs its route and dispatcher
  arm to pass the HTTP tests.) `yamp-proto`: `Lyrics.source` (default `user`),
  `LyricsFetch`/`FetchResult`, `Method::FetchLyrics`, `lyrics_auto_fetch` in
  `Settings`/`SettingsSet`. `yampd`: `[lyrics] auto_fetch` config + settings get/set;
  `lyrics.rs` with the overwrite rules (L7) and outcome handling (L6);
  `library.fetch_lyrics` + `POST /library/songs/{id}/lyrics/fetch` + agent index. Tests with
  a stub LRCLIB server (`testutil::LrclibStub`): found synced/plain, kept user lyrics,
  replace fetched plain, not found, instrumental, 5xx/429 → `provider_failed`, no check stored.
- [x] 4. [M] `yampd` auto-fetch: the player bridge hands `track_changed` song ids to the
  service; skip when setting off, lyrics present or check present; single worker, no
  duplicate ids in flight; `song_updated` on found. Tests: triggers once, second play no
  request, error → retried on next play, setting off → no request.
- [x] 5. [S] TUI `lrc.rs` parser (L10) + `line_at(position_ms)`. Table tests (formats,
  multi-stamp, offset, tags, unsorted input).
- [x] 6. [L] TUI: current-song lyrics in `Store` (refresh on `track_changed` and on
  `song_updated` for the current id); Now playing split / stacked layout with the rolling,
  centred, highlighted panel (L9); song modal `F` fetch + status message + source label;
  keymap/help. Render tests for split, stacked, compact (no lyrics), no-lrc (queue only).
- [x] 7. [S] Docs: module docs, README (method, setting, privacy note), AGENTS index;
  manual check with a real daemon and terminal.

## Review notes
- Task 4: the scanner now uses an `IMMEDIATE` transaction; with auto-fetch writing
  during a post-download rescan, the deferred one failed with "database is locked".
- Task 7 manual check (temp config, port 7399, two real m4a files): manual fetch → plain
  from lrclib; playing the other song → auto-fetch stored timed lyrics (`info` log); the TUI
  in a 100×35 pty showed the Lyrics panel beside `Queue (1)` with the real lines.
- Review against spec 005: L1–L11 all implemented. Deviation from L3: reqwest 0.13 names
  its features `rustls` + `query`; no `json` feature (bodies parsed with `serde_json`).
  No OpenSSL in the dependency tree.
- Known limits:
  - A fetch that finds lyrics after the user wrote some returns `kept` but still stores
    the `found` check (harmless: the user's lyrics already block auto-fetch).
  - A manual fetch and an auto-fetch of the same song can run at once; both store the
    same kind of answer.
  - The TUI requests `library.song` on every track change to learn the lyrics (one small
    request); long lyric lines are cut, not wrapped, in the panel.
  - Lyrics fetched for a wrong version stay until edited or replaced by a manual `F`.
