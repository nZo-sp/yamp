---
status: active
spec: docs/specs/011-tui-panes.md
depends_on: [docs/plans/archive/016-tui-panes.md]
---
# Plan 017: TUI download search and settings

## Scope
Spec 011: S4, S6, and the search popup part of R1.

## Files / modules touched
- `crates/yamp-tui/src/settings.rs` (new): `TuiSettings` (`spectrum_fps`), load/save
  `$XDG_CONFIG_HOME/yamp/tui.toml`.
- `crates/yamp-tui/src/views/settings.rs` (new): the Settings view.
- `crates/yamp-tui/src/views/download.rs`: search pane above the jobs pane.
- `crates/yamp-tui/src/views/search.rs`: removed (remote search logic moves to Download).
- `crates/yamp-tui/src/{app,lib,mouse}.rs`, `views/{mod,help}.rs`, `crates/yamp/src/main.rs`
  if the path is passed in.
- Docs: `docs/modules/tui.md`, `docs/modules/yamp.md` if touched, README.

## Tasks
- [x] 1. [M] `TuiSettings`: TOML file at `$XDG_CONFIG_HOME/yamp/tui.toml`, defaults when missing/invalid (logged), save on change; `App.spectrum_fps` from it (S6) + tests.
- [x] 2. [M] Settings view: nav button + `Alt+5`, settings list, `←`/`→`/`Enter` change the selected value, saved at once (S6) + tests.
- [x] 3. [L] Download search pane: query in its top row (`Enter` searches), `o` next provider, `✓` in-library markers, `Enter`/`a`/`A`/`d`/`i` keys; remove the search popup and global `/` (S4, R1) + tests.
- [x] 4. [S] Help overlay, module docs, README; review of spec 011 as a whole.

## Review notes
