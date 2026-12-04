---
status: done
spec: removed; implemented behavior is documented in docs/modules/tui.md
depends_on: []
---
# Plan 024 part 1: DOM-style dispatch (path, phases, layer trait)

## Scope
Spec 024 K1–K5 and K7: derived propagation path, capture/bubble dispatch, `Flow`,
the layer trait on views, path-derived focus/key bar context/mouse gating. Handlers still
match `KeyCode` by hand; the binding tables (K6) are part 2. Behavior unchanged.

## Files / modules touched
- `crates/yamp-tui/src/app.rs`: `path()`, dispatcher, Root/Main/overlay layers, `Action`
  runner; removal of the `on_key` chain, `has_focus`, `filter_row_focused`.
- `crates/yamp-tui/src/route.rs` (new): `LayerId`, `Path`, `Phase`, `Flow`, `KeyLayer`,
  `Ctx`, the walk.
- `crates/yamp-tui/src/views/{mod,song,settings,queue,library,download,logs,list_pane,now_playing}.rs`:
  `KeyLayer` impls; new `Action` variants for Root/Main effects.
- `crates/yamp-tui/src/mouse.rs` / `app.rs` `on_mouse`/`on_list`: read the path.
- `docs/modules/tui.md`.

## Tasks
- [x] 1. [M] Safety net first: golden tests for the help overlay and the key bar in every
      context, and a routing-matrix test (each target layer × representative keys:
      chars, Esc, Tab, ←/→, Alt-1, Ctrl-C, `q`, `?`) asserting today's outcomes.
- [x] 2. [M] `route.rs`: types and the capture/bubble walk, unit-tested on a toy tree
      (Pass/Handled/Block, path fixed during dispatch, target runs once).
- [x] 3. [M] `App::path()` + Root, Main and overlay layers (quit, help, delete); `on_key`
      dispatches through the walk, panes/modals still called via one adapter layer.
      Matrix + existing tests pass.
- [x] 4. [L] Panes and modals as `KeyLayer` impls with their sub-layers (Filter,
      SettingsEdit, Song form/prompt/lyrics-format/reset-confirm); Esc-close moves into
      Modal; blocking replaces `has_focus`. Remove the adapter.
- [x] 5. [M] `hint_context`, mouse ignore/popup layer and `on_list` gating read the path;
      remove `has_focus`, `filter_row_focused` and the leftover `match (modal, pane)`s.
- [x] 6. [S] Update `docs/modules/tui.md` (routing section).

## Review notes
- Task 1: the Output modal's key bar context today is `Prompts` (its `has_focus` is
  true), not `Output` as the spec's layer tree suggests; `key_bar.txt` locks `Prompts`.
- Task 1: while help is shown, Ctrl-C opens the quit prompt and leaves `help` set
  (matrix records it).
- Task 4: sub-layers are wrapper layers (`SongSub`, `SearchField`, `SettingsEdit`) or the
  sub-state itself (`ListPane` for filter rows); the views' own `on_key` stay whole (their
  unit tests use them), and a pane layer passes while its sub-layer is open. Output
  cursor and lyrics scroll moved into `OutputPicker` / `LyricsPane` so they can be layers.
- Task 5: kept today's quirks the path now states explicitly: the mouse is ignored under
  the quit prompt and help but not the delete confirm, and `on_list` is gated while the
  Output popup is the target (so device-row clicks do nothing). The hits popup layer is
  still `modals.len()` (a count, not on the path).
- Review: diff matches spec K1–K5/K7; `has_focus`, `filter_row_focused` and the
  `match (modal, pane)` copies are gone; matrix, help and key bar goldens unchanged.
  `KEYMAP` and the binding-table test are K6 (part 2). Removed a stale doc line on
  `global_key`.
