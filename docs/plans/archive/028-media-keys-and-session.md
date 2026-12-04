---
status: done
spec: docs/specs/028-media-keys-and-session.md
depends_on: []
---
# Plan 028: Media keys and OS playback session

## Scope

Add a daemon-owned OS media-session adapter (Linux and Windows; macOS dropped) that routes standard
transport commands to the player and mirrors playback metadata without changing
the public API or TUI protocol.

## Files / modules touched

- `crates/yamp-media/` (new crate): platform-neutral model, `Backend` trait, fake,
  target-gated MPRIS/SMTC backends. A separate crate so it can be checked for the
  Windows target from Linux (yampd can't: bundled SQLite needs MSVC).
- `crates/yampd/` event bridge, daemon startup/shutdown, tests
- `docs/modules/media.md`, `docs/modules/yampd.md`
- `AGENTS.md` index/current state

## Tasks

- [x] 1. [L] Select and validate the cross-platform backend strategy and add the
  platform-neutral adapter model with a fake backend. Verify with focused daemon
  tests and target compilation.
- [x] 2. [L] Connect player events and OS commands to the daemon/player lifecycle.
  Verify command mapping, ordered state publication, empty transitions, and
  non-fatal backend failures.
- [x] 3. [L] Implement and validate the Linux MPRIS backend. Verify with fake
  session tests and a `playerctl` smoke test when D-Bus is available.
- [x] 4. [L] Implement and validate the Windows SMTC backend and packaging/build
  integration. Verify on the Windows CI target and with a media-flyout smoke
  test.
- [x] 5. [M] Update module documentation, run the full validation matrix, and
  review the implementation against Spec 028.

## Review notes
- Task 1: direct backends (`mpris-server` on Linux, `windows` SMTC via `MediaPlayer` on
  Windows) instead of `souvlaki`, which needs an HWND on Windows; both validated in a
  scratch crate (Linux build, Windows `cargo check`, no `unsafe`).
- Task 2: OS commands go through one forwarder task so they reach the player in order.
  `Toggle` with nothing loaded plays the library (existing player semantics).
- Task 3: MPRIS `Play`/`Pause` map to `Toggle` only when they change the shown state, so
  `Play` while playing doesn't pause. Smoke-tested with `playerctl` (status, metadata,
  position, play/pause/next/previous/stop), graceful shutdown (name released), and a
  missing session bus (warning, daemon serves normally).
- Task 4: verified by `cargo clippy -p yamp-media --all-targets --target
  x86_64-pc-windows-msvc` and the shared `Button`/`is_seek` tests; the CI build needs no
  change. **Pending:** the Windows media-key/flyout smoke test (user will run it later).
- Review: spec M1–M7 covered. `Backend::shutdown` only queues the clear, so the daemon
  may exit before a backend thread applies it; the OS drops the session with the process
  (seen with `playerctl` on Linux). The empty session stays `Stopped`, not removed, so
  media keys keep working. Validation: `cargo fmt --check`, workspace clippy and tests,
  `yamp-media` clippy for `x86_64-pc-windows-msvc`, release build. README and
  `docs/reference.md` describe the feature. **Still pending:** Windows media-key/flyout
  smoke test.
