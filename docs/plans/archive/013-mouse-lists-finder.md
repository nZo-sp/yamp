---
status: done
spec: docs/specs/009-mouse-lists-finder.md
depends_on: [docs/plans/archive/008-tui-polish.md]
---
# Plan 013: Mouse on lists, fuzzy finder

## Scope
Spec 009: M1–M5, F1–F4.

## Files / modules touched
- `crates/yamp-tui/src/mouse.rs`: row hits, layers, double-click, wheel actions.
- `crates/yamp-tui/src/app.rs`: mouse routing to views/popups, finder modal, `Ctrl-P`.
- `crates/yamp-tui/src/views/{mod,now_playing,library,download,logs,search,song,help}.rs`: record row hits, select/scroll/activate entry points.
- `crates/yamp-tui/src/views/finder.rs` (new), `crates/yamp-tui/src/fuzzy.rs` (new).
- `crates/yamp-tui/Cargo.toml`, workspace `Cargo.toml`: `nucleo-matcher`.
- Docs: `docs/modules/tui.md`, README, AGENTS index.

## Tasks
- [x] 1. [M] Mouse core: `Hit::Row { list, index }`, popup layers in `Hits`, double-click detection, wheel → `MouseAction::{Select, Activate, Scroll}` (M1, M2, M4, M5) + tests.
- [x] 2. [M] Main views: queue, Library, Download, Logs record row hits and handle select/activate/scroll (M3) + tests.
- [x] 3. [M] Popups: search hits, song tags and lyrics; only the top popup reacts (M3, M4) + tests.
- [x] 4. [S] `nucleo-matcher` dependency + `fuzzy.rs` (song line, match, score, indices) (F2, F4) + tests.
- [x] 5. [M] Finder popup: song loading (paged, staleness), query, keys, draw with highlights, mouse rows (F1–F3) + tests.
- [x] 6. [S] Help, module docs, README, AGENTS index.

## Review notes
All of spec 009 (M1–M5, F1–F4) is in; workspace tests and clippy pass. Known limits:
- The finder's song list is reloaded whole (pages of 1000) on any library change while it
  is open, e.g. after every finished download; the old list stays shown until the first
  new page arrives.
- Matching and highlighting run on the UI thread on every key (spec: no background
  thread); only the visible rows are highlighted per frame.
- A double-click needs two clicks on the same row: if the first click scrolls the list
  (it doesn't today, selection keeps the cursor in view), the second may land on another
  item.
- `Ctrl-J` is `Enter` in terminals that don't report it as a Ctrl key; `↓` always works.
- Keys that the finder doesn't use are swallowed (no seek with `←`/`→` while it is open).
