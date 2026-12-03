---
status: done
spec: docs/specs/015-library-mini-spectrum.md
depends_on: [docs/plans/archive/016-tui-panes.md, docs/plans/archive/010-live-spectrum.md]
---
# Plan 021: Library mini-player spectrum bar

## Scope

Add the existing live spectrum as an optional one-row visualizer in the Library
mini-player and request spectrum frames only when that visualizer is displayed.

## Files / modules touched

- `crates/yamp-tui/src/views/now_playing.rs`: mini-player layout and one-row spectrum.
- `crates/yamp-tui/src/app.rs`: spectrum subscription visibility calculation.
- `crates/yamp-tui/src/views/spectrum.rs`: tests or rendering helper adjustments if needed.
- `docs/modules/tui.md`: update Library mini-player and spectrum data-flow behavior.
- `AGENTS.md`: docs index entries.

## Tasks

- [x] 1. [M] Add an optional one-row spectrum slot to the Library mini-player,
  preserving existing controls and progress behavior; add focused rendering tests.
- [x] 2. [S] Include the Library mini-player's fit condition in spectrum subscription
  synchronization; test view/layout transitions and FPS changes.
- [x] 3. [S] Update module documentation and review the diff against the spec; run the
  relevant test suite.

## Review notes

- The Library mini-player uses the existing smoothed spectrum bands and old-daemon
  animation fallback; no daemon or protocol changes were needed.
- At widths below 70 cells the optional slot is omitted, preserving the existing
  title/progress/volume layout.
- Verified with `cargo fmt --all -- --check` and `cargo test -p yamp-tui` (144 tests).
