# Intent: media keys and OS playback session

Status: **specced** (2026-12-04). See
`docs/specs/028-media-keys-and-session.md` and
`docs/plans/028-media-keys-and-session.md`.

## Idea

Let yamp respond to the keyboard's media keys and publish the current playback
session to the operating system, so yamp behaves like a native desktop media
player.

## Already agreed (roadmap interview, 2026-12-04)

- Support all desktop OSes supported by yamp, not Windows only.
- Handle standard media-key transport controls for the player.
- Publish the current title and artist.
- Publish playback position and play/pause state.
- Publish artwork when available; artwork is optional because yamp does not
  currently have an artwork source.
- Publish album when available and clear the session when no track is loaded.
- Own the integration in the daemon through a platform adapter.
- Use the OS media-session facilities rather than raw global keyboard hooks.

## Spec direction

- Route media-key commands to the daemon/player rather than requiring the TUI
  to be focused.
- Keep OS session metadata synchronized with queue changes, seeks, pauses,
  resumes, and track transitions.
- Treat missing artwork as a normal state and continue publishing the other
  metadata.
- Keep media-session initialization and runtime failures non-fatal to daemon
  startup and playback.

## Still open

- Which platform APIs and Rust crates provide the required global media-key and
  media-session integration on each OS; the implementation plan validates this.
- How to obtain and cache artwork if a provider or local file eventually supplies
  it.
- Whether seek and other extended transport controls should be added later.
