---
status: done
spec: removed; implemented behavior is documented in docs/modules/tui.md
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
- [x] 1. [M] `Binding`/`KeyPat` types and lookup; a `bindings()` per layer with tables
      that mirror `KEYMAP`; help and key bar render from them; `KEYMAP` removed. Goldens
      unchanged.
- [x] 2. [L] Root, Main, overlays and modals dispatch through their tables.
- [x] 3a. [L] `ListPane` (list actions, filter row) and its owners dispatch through their
      tables: queue, library, logs, download jobs, search results, search field
      (per-pane `List(..)` actions, typed-text catch-all).
- [x] 3b. [M] Text inputs and the remaining panes dispatch through their tables: `Prompt`,
      `MetaForm`, the song form / tag prompt sub-layers, Settings and its edit, the
      lyrics pane.
- [x] 4. [S] Table consistency test (every entry has help text, no duplicate keys per
      layer); update `docs/modules/tui.md`.

## Review notes
- Task 1: `KeyPat` = code (or typed text) + needed/denied modifiers + phase; `lookup`
  ranks needs-a-modifier > key > text, then table order. Tables copy each handler's
  modifier rules (`plain` = no Ctrl/Alt for list keys, Settings and lyrics; `any` for
  owner keys and globals; prompt text denies Ctrl only, filter text Ctrl and Alt).
- Task 1: a help section can join tables of different layers: `Global` = Main + Root
  (`q` moved to Root bubble with `C-c` capture, same outcome), `Now playing` = lyrics
  pane + Main's `o`, `Download` = the Search pane's `f`/`c` + Jobs (as today: `f`/`c`
  only work with the Search pane focused). The filter rows' `← → Home End` row has no
  patterns: those keys go on to the globals (seek), as today.
- Task 1: overlays and the song lyrics-format / reset-confirm sub-layers have no help
  rows today; task 2 decides their tables without changing the help output.
- Task 2: Root's `q` now runs in Root bubble (Main no longer has it); Main's `o` passes
  outside Now playing, `Tab`/`S-Tab` pass while a modal is open, `A-6…9` pass (no such
  section). New `KeyPat::any_key()` (`PatCode::Any`, ranked last) for the help overlay.
  Overlay tables: `QUIT_KEYS` (`⏎` = the default answer), `HELP_OVERLAY_KEYS`,
  `DELETE_KEYS`; song sub-layers `RESET_KEYS` (other keys cancel) and
  `LYRICS_FORMAT_KEYS` (other keys keep it open). None has a help section, so help is
  unchanged. The song form and tag prompt sub-layers stay on their `KeyCode` handlers
  until task 3 (text inputs).
- Task 3a: `ListPane::on_key` is gone (a test-only copy uses `tests::LIST_KEYS`).
  `filter_key` looks up `FILTER_KEYS` / `SEARCH_FIELD_KEYS`; `list(ListAction)` runs a
  list action. Each owner's `on_key` = `filter_action` on the filter row, else a lookup
  in its table and a match on its action (`List(..)` forwarded). `RemoteSearch::submit`
  split out of the search field's `⏎`.
- Task 3b: `Prompt::on_text(TextKey, key)` runs a text key; `Prompt::on_key` looks up
  `PROMPT_KEYS`, `MetaForm` looks up `FIELD_KEYS` then `FORM_TEXT_KEYS`. New
  `PATH_CONFIRM_KEYS` (Settings library path `[y/N]`, no help section). Settings and the
  lyrics pane look up their existing tables. No raw `KeyCode` match is left in dispatch.
- Task 4: a "duplicate" = two patterns of one layer (all tables it looks up) with the
  same code, phase and rank whose modifiers can both match; none found.
- Review: spec 024 acceptance met. `KEYMAP`, `has_focus`, `filter_row_focused` and the
  `match (modal, pane)` copies are gone; the only `key.code` reads outside `route.rs` are the
  typed-text inserts. Goldens (help, key bar, routing matrix, paths) unchanged. `cargo test
  --workspace`, `clippy -D warnings` and `fmt --check` pass.
