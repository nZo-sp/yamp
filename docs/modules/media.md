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
