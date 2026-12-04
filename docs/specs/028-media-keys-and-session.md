---
status: active
---
# Spec 028: Media keys and OS playback session

## Goal

Make yamp behave like a native desktop media player when the daemon is running:
standard media keys control playback even when the TUI is not focused, and the
operating system shows the current track and playback state.

## Decisions

| # | Decision | Why |
|---|---|---|
| M1 | Own the integration in the daemon, behind one platform-adapter interface. | The daemon owns playback and can continue serving controls without a TUI; an adapter keeps OS-specific code out of the player and protocol crates. |
| M2 | Use the platform media-session facilities: MPRIS on Linux, System Media Transport Controls on Windows, and Now Playing / remote commands on macOS. | These facilities deliver media commands and publish playback metadata without raw keyboard interception or input-device permissions. |
| M3 | Support play/pause, next, previous, and stop. | These are the standard transport commands needed for the first version. |
| M4 | Derive commands from the player event stream and send them through `PlayerHandle`. | The OS must control the same queue and state as the TUI and API. |
| M5 | Publish title, artist, album when present, duration, position, and playing/paused/stopped state. Clear the session when no track is loaded. | The session should reflect the current player without inventing metadata; album is available in the library model. |
| M6 | Do not intercept volume keys and do not add an artwork source or cache. | Volume remains OS-owned, and yamp has no reliable artwork source today. |
| M7 | Media-session initialization or runtime errors are non-fatal. | A headless daemon, unsupported desktop session, missing D-Bus, or platform API failure must not prevent playback or the HTTP/TUI services from starting. |

## Behavior

### Startup and lifecycle

The daemon creates one media-session adapter during startup and keeps it alive
until graceful shutdown. The adapter registers at most one yamp session for the
daemon process. If registration is unavailable, the daemon logs a warning and
continues without OS integration.

The adapter receives player events in order. It may coalesce high-frequency
position updates, but must not publish stale metadata or playback state after a
newer event. On shutdown it unregisters/clears the OS session before the daemon
exits.

### Commands

OS commands map as follows:

- play/pause or toggle → `PlayerHandle::send(Command::Toggle)`;
- next → `Command::Next`;
- previous → `Command::Prev`;
- stop → `Command::Stop`.

Commands are dispatched asynchronously. A command received with no current track
is a no-op according to the player’s existing command semantics. OS command
errors are logged and do not terminate the adapter.

The first version does not expose seek, volume, shuffle, repeat, queue editing,
or application quit actions through the OS session.

### Published state

- On `TrackChanged`, publish the track title, artist, optional album, and
  duration.
- On `StatusChanged`, publish playing, paused, or stopped state.
- On `Position`, publish the current position. Seek and restart events already
  emit an immediate position event.
- On queue/player changes that leave no current song, clear the track metadata
  and publish the stopped/empty state.
- Missing album values are omitted. Artwork is omitted.

The adapter may publish a complete snapshot after any relevant change rather
than maintaining separate per-field updates. Position values are clamped to the
known duration and are treated as zero for a stopped player, matching daemon
status behavior.

## Interfaces and boundaries

The platform adapter has a platform-neutral input model containing:

- an optional track identity and title/artist/album;
- optional duration;
- position;
- playback state;
- callbacks for the four supported commands.

The adapter must not depend on TUI types or the wire protocol. It sends player
commands through the daemon's existing `PlayerHandle`; the TUI and HTTP API
remain unchanged.

The implementation may use a maintained cross-platform Rust media-session
crate if it covers all supported targets and required commands. Otherwise,
platform backends implement the same adapter interface directly. Platform
dependencies must be target-gated so a build for one OS does not require the
others' native libraries.

## Testing and acceptance

- Unit tests cover event-to-session snapshots, empty/stopped transitions,
  position updates, command mapping, and command failures.
- A fake adapter records published snapshots and commands without an OS
  session.
- Linux smoke testing covers MPRIS clients such as `playerctl` when a session
  D-Bus is available.
- Windows smoke testing covers media keys and the system media flyout.
- macOS smoke testing covers Control Center/Now Playing and media keys.
- Builds for every supported desktop target compile with only that target's
  backend enabled.
- Failure to initialize the OS integration leaves daemon startup and normal
  playback functional.

## Out of scope

- Volume keys or OS volume synchronization.
- Artwork acquisition, caching, or a new artwork provider.
- Seek/fast-forward/rewind, shuffle, repeat, queue browsing, or quit actions.
- Changes to the HTTP/WebSocket protocol or TUI key routing.
- A separate helper process or OS service.
- Controlling other applications' media sessions.

## Risks

- macOS and Windows may require application identity or event-loop/platform
  setup that a console daemon does not currently have; the adapter must fail
  gracefully and document any packaging requirements.
- Linux session D-Bus availability differs between desktop, SSH, service, and
  container launches.
- OS backends can have different update and position semantics, so the adapter
  must normalize state and avoid letting backend errors affect playback.
