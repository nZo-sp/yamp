---
status: done
spec: docs/specs/049-themes.md
depends_on: []
---
# Plan 049 part 1: theme core, setting, shared chrome

## Scope
The `theme` module (roles, palettes, style), the `style`/`palette` settings and their
Settings rows, and every piece of chrome shared by all views: panes, nav, key bar,
popups/floating boxes, backdrop, toast, dialogs, `ListPane` rows. After this part both
styles and all palettes work for the chrome; views' own content still uses its old
colours (part 2).

Invariant for every task: with classic + `terminal` the rendered buffers are unchanged
(existing tests keep passing with the same meaning).

## Files / modules touched
- new `crates/yamp-tui/src/theme.rs` (+ `lib.rs` mod)
- `crates/yamp-tui/src/settings.rs` (`TuiSettings.style`, `.palette`)
- `crates/yamp-tui/src/app.rs` / `app/*` (`App::theme`, apply on settings change)
- `crates/yamp-tui/src/views/settings.rs` (`Item::Style`, `Item::Palette`)
- `crates/yamp-tui/src/views/mod.rs` (`block`, `pane_block`, `floating`, `popup`,
  `backdrop`, `draw_nav`, `draw_key_bar`, `draw_toast`, `draw_quit`, `draw_delete`, `hints`)
- every caller of `block()` / `pane_block` / `floating` (~28 sites across views)
- `crates/yamp-tui/src/views/list_pane.rs` (cursor, marks, filter row, zebra)
- tests under `crates/yamp-tui/src/app/` and in the touched files
- docs: `docs/modules/tui.md`

## Tasks
- [x] 1. [M] `theme.rs`: `UiStyle { Classic, Filled }`, `Palette` (one `Style` field per
  spec D4 role; `segment: [Style; 2]`, `deck_*` group), the four built-ins (`terminal`,
  `graphite`, `amber`, `light`) by name (`Palette::named`, `Palette::NAMES`), `Theme {
  style, palette }` with `Theme::default()` = classic + terminal. Classic surface rule
  (D6) as `Theme::surface(role)` returning an empty style in classic. Unit tests: each
  `terminal` role equals today's style (accent = `Cyan`+bold title, cursor = `REVERSED`,
  dim = `DIM`, …); names round-trip.
- [x] 2. [S] `TuiSettings.style` / `.palette` (strings, defaults `classic`/`terminal`,
  out-of-range → default + warning via `checked`); `App.theme` rebuilt by
  `App::load_settings` and on every settings change. Tests in `settings_tests.rs`.
- [x] 3. [S] Settings view rows `Style` and `Palette` in the TUI group (after `Editor`):
  label, help text, `tui.toml style` / `palette` source, picker choices; choosing applies
  and saves (`Action::SettingsChanged`). Tests: pick → `App.theme` changes, file saved.
- [x] 4. [M] Chrome API, classic only: `theme` gains `pane(f, area, title, focused) →
  inner`, `floating`, `backdrop`, `fill`; `views::block`/`pane_block`/`floating`/`popup`
  become thin calls into it and every caller passes the theme. Nav (conn colours →
  `success`/`warning`/`error`, current item → `cursor`), key bar (`accent`/`on_accent`),
  toast (`error`), quit/delete dialogs (`highlight`), `hints` → roles. Pure refactor:
  all existing tests pass unchanged.
- [x] 5. [L] Filled chrome (spec D7): `base` fill of the whole frame; panel with title
  strip, half-cell edges, rounded corners, focused accent frame; title-less panel cap;
  nav bar with chips; key bar row; floating box with accent strip over `backdrop`.
  Tests: for every pane the inner rect is identical in both styles (render each view
  in classic and filled, compare `Hit`/inner areas); focused vs unfocused strip styles;
  no cell left without a background in filled.
- [x] 6. [M] `ListPane` rows: cursor → `cursor` (focused) / `cursor_inactive`, marked →
  `highlight` bold, filter query and fuzzy marks → `highlight`, empty/no-match → `dim`;
  filled: zebra rows (`surface`/`surface_alt`). Existing list tests updated to check
  roles. Classic + terminal unchanged.
- [x] 7. [S] Remove the `#[allow(dead_code)]` on `mod theme` if part 2 is done, else leave it for part 2. Docs: `docs/modules/tui.md` (theme module, settings, chrome API, filled
  rules), `docs/reference.md` (`tui.toml` `style` / `palette`). Review part 1, status
  `done`.

## Review notes
- Task 4 added `Theme::boxed` (plain border, never focused: player box, deck, song
  modal parts, meta form). `views::block` (re-export of `theme::block`) is still used by
  the nav pane and toast (task 5) and the display window (part 2).
- Task 5: filled chrome lives in `Theme::panel` (strip or cap top row, half-cell edges,
  inside cleared to `surface`). `boxed` keeps a dim title strip when it has a title (the
  Now playing box too), a cap only without one. The filled nav puts ` yamp ` and the
  status notes right-aligned in the chip row (chips keep their classic x positions).
  The toast is a capped panel (`Theme::toast`). `Hits::snapshot` (test only) compares
  hit areas between styles.
- Task 6: `highlighted` / `highlighted_parts` take the mark style (callers pass
  `palette.highlight`); `ListPane::draw` / `draw_with` take the theme. Zebra parity
  follows the item index, so rows don't flicker while scrolling.
- Task 7 / review: `mod theme` keeps `#[allow(dead_code)]` (part 2 removes it). Views'
  own content still uses fixed colours (part 2). The CHANGELOG entry waits for part 2.
