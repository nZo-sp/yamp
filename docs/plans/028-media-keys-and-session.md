---
status: active
spec: docs/specs/028-media-keys-and-session.md
depends_on: []
---
# Plan 028: Media keys and OS playback session

## Scope

Add a daemon-owned, cross-platform OS media-session adapter that routes standard
transport commands to the player and mirrors playback metadata without changing
the public API or TUI protocol.

## Files / modules touched

- `crates/yampd/` media-session adapter, daemon startup, event bridge, tests
- workspace and `crates/yampd/Cargo.toml` for target-gated dependencies
- `docs/modules/yampd.md`
- `docs/AGENTS.md` index/current state

## Tasks

- [ ] 1. [L] Select and validate the cross-platform backend strategy and add the
  platform-neutral adapter model with a fake backend. Verify with focused daemon
  tests and target compilation.
- [ ] 2. [L] Connect player events and OS commands to the daemon/player lifecycle.
  Verify command mapping, ordered state publication, empty transitions, and
  non-fatal backend failures.
- [ ] 3. [L] Implement and validate the Linux MPRIS backend. Verify with fake
  session tests and a `playerctl` smoke test when D-Bus is available.
- [ ] 4. [L] Implement and validate the Windows SMTC backend and packaging/build
  integration. Verify on the Windows CI target and with a media-flyout smoke
  test.
- [ ] 5. [L] Implement and validate the macOS Now Playing backend and
  packaging/build integration. Verify on the macOS target and with a
  Control Center smoke test.
- [ ] 6. [M] Update module documentation, run the full validation matrix, and
  review the implementation against Spec 028.

## Review notes
