---
status: draft
spec: docs/specs/024-key-routing.md
depends_on: [docs/plans/archive/024-key-routing-part1.md]
---
# Plan 024 part 2: declarative binding tables

## Scope
Spec 024 K6: each layer's const binding table drives its dispatch, the key bar and the
`?` help; `KEYMAP` is removed. Help and key bar output stay byte-identical (goldens from
part 1).

## Files / modules touched
- `crates/yamp-tui/src/route.rs`: `Binding`, `KeyPat` (incl. typed-text catch-all),
  table lookup.
- `crates/yamp-tui/src/views/help.rs`: render help / key bar from the tables; drop `KEYMAP`.
- `crates/yamp-tui/src/views/*.rs`, `app.rs`: per-layer action enums + tables; handlers
  match on actions instead of `KeyCode`.
- `docs/modules/tui.md`.

## Tasks
- [ ] 1. [M] `Binding`/`KeyPat` types and lookup; a `bindings()` per layer with tables
      that mirror `KEYMAP`; help and key bar render from them; `KEYMAP` removed. Goldens
      unchanged.
- [ ] 2. [L] Root, Main, overlays and modals dispatch through their tables.
- [ ] 3. [L] Panes, filter rows, text inputs and `ListPane` dispatch through their tables
      (per-pane `List(..)` actions, typed-text catch-all).
- [ ] 4. [S] Table consistency test (every entry has help text, no duplicate keys per
      layer); update `docs/modules/tui.md`.

## Review notes
