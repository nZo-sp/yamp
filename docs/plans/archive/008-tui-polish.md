---
status: done
spec: docs/specs/004-tui-polish.md
depends_on: [docs/plans/archive/007-tui-workflow.md]
---
# Plan 008: TUI polish

## Scope
All of spec 004 (P1–P9), `yamp-tui` only.

## Files / modules touched
- `crates/yamp-tui/src/app.rs`: frame tick branch in `run`, button flash state, mouse
  event handling, mouse capture around the lyrics editor.
- `crates/yamp-tui/src/lib.rs`: enable/disable mouse capture, panic hook.
- `crates/yamp-tui/src/state.rs`: position estimate (last event position + `Instant`).
- `crates/yamp-tui/src/views/now_playing.rs`: player box layout, buttons, LED volume,
  equalizer, pulse, marquee, progress bar; hit areas kept in `Cell`s.
- `crates/yamp-tui/src/views/mod.rs`: `popup` shadow, rounded blocks helper, header `♪`,
  tab hit areas.
- `crates/yamp-tui/src/views/help.rs`: mention mouse in the help.
- `docs/modules/tui.md`, `README.md`.

## Tasks
- [x] 1. [M] Frame tick + smooth progress: `Store` keeps the instant of the last position
  event and gives `position_now(now)` (playing: + elapsed, clamped; else as is); `App::run`
  gets a ~100 ms tick branch, enabled only while Playing/Paused or a flash is pending;
  thicker `━` gauge with a `●` knob. Tests for the estimate and the tick condition.
- [x] 2. [S] Rounded borders on all blocks (one helper) + popup shadow (dim the cells
  right/below the popup, clipped to the frame). Buffer test for the shadow cells.
- [x] 3. [M] Animation: fake equalizer widget, any height (deterministic from the frame clock; flat when
  paused, hidden when stopped), pulsing `▶` / blinking `⏸`, `♪` on the Now playing tab,
  marquee title. Tests for each state.
- [x] 4. [L] Boombox layout (P1b): display window (icon, title, artist, progress), 2-row
  equalizer + LED volume panel on the right, tape-deck key row (rounded, raised/pressed
  drawing, key letter in the bottom border; ▶/⏸/↻ held by state; ~150 ms flash on key
  use); compact one-line keys under ~24 rows. Render tests for raised/pressed, held state,
  compact fallback.
- [x] 5. [M] Mouse: capture on in `lib.rs` (off on exit, around the editor, in a panic
  hook); hit areas recorded during draw; click on button / volume segment / `−` `+` /
  progress bar / header tab, wheel over the volume bar. Tests for hit mapping → command.
- [x] 6. [S] Docs: `tui.md` (tick, mouse, gotchas), help (Mouse section) + README mention
  mouse.
- [x] 7. [S] Manual check in a real terminal (by the user: no pty driver here): full and
  compact layout, key flash, clicks on keys / volume / progress / tabs, wheel on VOL,
  mouse off after quit, after `e` (editor) and back on after it.

## Review notes
All of spec 004 (P1–P9) is implemented; checked by render/unit tests and by the user in a
real terminal. Known limits:
- The equalizer fills the right panel (24 columns) in the full layout, not ~16 (P4 says
  "~16"); 12 columns in the compact layout.
- Compact layout: no volume bar, so no volume clicks or wheel there; transport buttons and
  the progress bar are clickable.
- Mouse is ignored while the help, a modal or the quit prompt is shown (lists and modals
  are out of scope).
- Header tab click areas assume `Tabs`' default padding/divider.
- No test drives the real terminal setup (mouse capture on/off, panic hook); verified
  manually.
