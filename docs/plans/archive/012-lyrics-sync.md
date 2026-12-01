---
status: done
spec: docs/specs/008-lyrics-sync.md
depends_on: [docs/plans/archive/009-lyrics-fetch.md]
---
# Plan 012: Lyrics sync (fallback hits, gap tags, needs-sync)

## Scope
Spec 008: S1–S8.

## Files / modules touched
- `crates/yamp-provider/src/lyrics/{mod.rs,lrclib.rs,lrclib_tests.rs}`: `needs_sync`, fallback in `best_hit`.
- `crates/yamp-library/src/db.rs` (+ `handle.rs`/`lib.rs` exports): migration, `set_lyrics` flag, `mark_lyrics_synced`.
- `crates/yamp-proto/src/{dto.rs,method.rs,tests.rs}`: `Lyrics.needs_sync`, `library.mark_lyrics_synced`.
- `crates/yampd/src/{lyrics.rs,dispatch.rs,dispatch_tests.rs,http/*}`: store the flag, new method + route, agent index.
- `crates/yamp-tui/src/{lrc.rs,state.rs,app.rs,views/now_playing.rs,views/song.rs,views/help.rs}`.
- Docs: `docs/modules/{provider,library,proto,api,tui}.md`, README.

## Tasks
- [x] 1. [S] Provider: `Found { needs_sync }`, fallback order in `best_hit` (S1, S2) + tests.
- [x] 2. [M] Library + proto + daemon: migration, `needs_sync` stored on fetch, `set_lyrics` clears it, `mark_lyrics_synced` method/route/index, `Lyrics` DTO field (S3, S4) + tests.
- [x] 3. [S] TUI `lrc.rs`: gap tags (S5) + tests.
- [x] 4. [M] TUI: needs-sync panel (no highlight, border note), song modal header, `S` key, fetch message, help (S6–S8) + render tests.
- [x] 5. [S] Module docs, README, AGENTS index.

## Review notes
- S4: no `lyrics_missing` error code exists; `library.mark_lyrics_synced` on a song without lyrics returns `not_found` (library `Error::NoLyrics`).
- Review: diff checked against S1–S8; all covered. Workspace tests and clippy clean.
- Verified by unit, dispatch, HTTP and render tests; not checked by eye in a real terminal
  and not against the real lrclib.net.
- Known limits: the fallback picks the closest synced hit with no upper bound on the
  duration gap (a very different version can win); gap tags are yamp-only LRC; songs checked
  `not_found` before this change are only retried with `F`.
