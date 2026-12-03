---
status: done
spec: docs/specs/020-audio-device.md
depends_on: []
---
# Plan 026: audio device recovery and output picker

## Scope

Implement the agreed audio-device recovery, persistence, API/events, and TUI picker
from spec 020.

## Files / modules touched

- `crates/yamp-audio`: cpal enumeration, selected-device output, polling, switching,
  and recovery.
- `crates/yamp-player`: dynamic output configuration and audio status/events.
- `crates/yampd`: config/settings integration, API dispatch, snapshot and broadcast.
- `crates/yamp-proto`: audio DTOs, methods, events, and compatibility tests.
- `crates/yamp-tui`: Settings row, output popup, event/toast handling.
- `docs/modules/audio.md`, `docs/modules/player.md`, `docs/modules/proto.md`,
  `docs/modules/tui.md`, `docs/modules/yampd.md`, and `AGENTS.md` index.

## Tasks

- [x] 1. [L] Add cpal device identity, enumeration, requested-device selection,
  default-device fallback, polling, and switch/resume mechanics in `yamp-audio`.
- [x] 2. [M] Thread audio configuration/status through `yamp-player` and daemon,
  including null-output fallback when no cpal device can be opened,
  settings, including persistence and active-output events.
- [x] 3. [M] Add proto methods, DTOs, events, snapshot/settings fields, and REST/WS
  dispatch with round-trip and validation tests.
- [x] 4. [M] Add the TUI Settings rows and Now playing output popup, including
  device-list refresh, selection, and toasts.
- [x] 5. [S] Run focused and full tests, update module docs and the docs index, and
  review the implementation against spec 020.

## Review notes

- `cargo test -p yamp-tui` and `cargo test --workspace` pass.
- The TUI mirrors audio status from snapshots/events, refreshes `audio.devices` on connect
  and when opening the picker, exposes Settings rows, and provides keyboard/mouse selection
  with output transition toasts.
- The docs index already listed the existing module docs; `docs/modules/tui.md` was updated
  for the new audio state and picker behavior.
- The pre-existing uncommitted `docs/intent/bugs.md` change was left untouched.
