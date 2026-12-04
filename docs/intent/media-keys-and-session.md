# Intent: media keys and OS playback session

Status: **parked** (2026-12-04). Not specced yet; start with the interview, then
spec + plan.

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

## Spec direction

- Route media-key commands to the daemon/player rather than requiring the TUI
  to be focused.
- Keep OS session metadata synchronized with queue changes, seeks, pauses,
  resumes, and track transitions.
- Treat missing artwork as a normal state and continue publishing the other
  metadata.

## Still open

- Which platform APIs and Rust crates provide the required global media-key and
  media-session integration on each OS.
- The exact transport command set (play/pause, next, previous, stop, and any
  other keys) and behavior when no track is loaded.
- Whether the integration belongs in the daemon, the TUI, or a separate
  platform adapter.
- How to obtain and cache artwork if a provider or local file eventually supplies
  it.
- Whether volume keys remain OS-owned and therefore out of scope.
