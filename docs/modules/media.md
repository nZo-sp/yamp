# Module: yamp-media (OS media session)

## Purpose
Spec 028: media keys and OS playback metadata. A platform-neutral model plus one backend
per OS. No dependency on the player, library or wire protocol; the daemon bridges player
events to snapshots and OS commands to player commands. Kept as its own crate, free of
C dependencies, so `cargo check -p yamp-media --target x86_64-pc-windows-msvc` works from
Linux (the full workspace can't: bundled SQLite needs MSVC).

## Main files
- `crates/yamp-media/src/lib.rs`: `Command` (`Toggle`, `Next`, `Previous`, `Stop`),
  `CommandHandler` (`Box<dyn Fn(Command) + Send + Sync>`, may run on a backend thread,
  must not block), `Error` (`Unavailable`, `Backend`), trait `Backend` (`publish(&Snapshot)`,
  `shutdown()`), `connect(handler)` → the OS backend.
- `crates/yamp-media/src/model.rs`: `Track {id, title, artist, album, duration_ms}`,
  `PlaybackState` (`Stopped` default, `Playing`, `Paused`), `Snapshot {track, state,
  position_ms}`. `Snapshot::normalized()`: no track → empty (stopped, 0); stopped →
  position 0; position clamped to a known duration; blank artist/album → `None`.
  `differs_besides_position` lets callers coalesce position-only updates.
- `crates/yamp-media/src/fake.rs`: `fake::connect(handler)` → `(FakeBackend, FakeControl)`;
  the control records normalized published snapshots, sends commands (`press`), reports
  `is_shut_down`, and can make `publish` fail.

- `crates/yamp-media/src/mpris.rs`: Linux backend (tests in `mpris_tests.rs`).

## Linux: MPRIS
`mpris_server::Player` is `!Send`, so it lives on a `yamp-mpris` thread with a
current-thread tokio runtime + `LocalSet`. `connect` waits up to 3 s for the bus-name
registration (no session bus, taken name, timeout → `Unavailable`). `publish`/`shutdown`
only queue messages; the thread drains the queue to the latest snapshot (shutdown wins).
- Applying a snapshot: `Metadata` only when the track changed (`mpris:trackid`
  `/org/yamp/track/<id>`, `xesam:title`, `xesam:artist`, `xesam:album` and `mpris:length`
  when known; no track → only the `NoTrack` id); `PlaybackStatus` when changed; `Position`
  always (no signal, clients poll); `Seeked` when the position is > 1.5 s from the one
  extrapolated from the last snapshot (same track, not stopped). A failed update is logged
  and the next publish re-applies everything.
- Capabilities: `CanPlay`/`CanPause`/`CanGoNext`/`CanGoPrevious`/`CanControl` true,
  `CanSeek` false, no track list, identity `yamp`.
- Methods: `PlayPause` → `Toggle`; `Play` → `Toggle` unless shown as playing; `Pause` →
  `Toggle` only when shown as playing; `Next`, `Previous`, `Stop`. Others are ignored.
- On shutdown (or backend drop) the thread publishes the empty snapshot and exits; the
  bus name goes away with its connection.
- `session_bus_round_trip` test registers `org.mpris.MediaPlayer2.yamp.test_<pid>_<n>` on
  the real session bus; it skips without `DBUS_SESSION_BUS_ADDRESS`.

## Backends
| OS | Facility | Crate |
|---|---|---|
| Linux | MPRIS (`org.mpris.MediaPlayer2.yamp` on the session bus) | `mpris-server` (zbus, pure Rust; zbus runs its own executor thread) |
| Windows | System Media Transport Controls | `windows` (`Media_Playback::MediaPlayer` with its command manager disabled, then its `SystemMediaTransportControls`: no HWND, no `unsafe`) |
| other | none: `connect` returns `Unavailable` | |

`souvlaki` was rejected: on Windows it needs an HWND and a message pump, which a console
daemon doesn't have and which would need `unsafe` (denied workspace-wide).
Platform dependencies are target-gated (`[target.'cfg(...)'.dependencies]`). macOS is not
supported.

## Invariants / gotchas
- `Backend` methods run on the daemon's runtime and must not block.
- The daemon side (bridge, command forwarding) is in `yampd.md`, *Media session*.
- Backends publish whole snapshots and normalize them again; an empty snapshot clears the
  shown track.
- `shutdown` clears/unregisters; later calls are no-ops.
