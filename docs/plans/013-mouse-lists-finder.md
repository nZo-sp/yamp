---
status: active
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
- [ ] 2. [M] Main views: queue, Library, Download, Logs record row hits and handle select/activate/scroll (M3) + tests.
- [ ] 3. [M] Popups: search hits, song tags and lyrics; only the top popup reacts (M3, M4) + tests.
- [ ] 4. [S] `nucleo-matcher` dependency + `fuzzy.rs` (song line, match, score, indices) (F2, F4) + tests.
- [ ] 5. [M] Finder popup: song loading (paged, staleness), query, keys, draw with highlights, mouse rows (F1–F3) + tests.
- [ ] 6. [S] Help, module docs, README, AGENTS index.

## Review notes
