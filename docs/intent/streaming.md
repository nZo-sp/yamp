# Intent: remote web player with audio streaming

Status: **parked** (2026-12-04). Not specced yet; start with the interview, then
spec + plan.

## Idea
Let the service stream audio to a client connected from somewhere else. The main case is
`yampd` running headless on a NAS, with a phone browser as both the remote control and
the speaker.

Inspired by the `--web` phone UI of github.com/AntonZubritski/yamp. That UI is only a
remote control; ours must also play the audio.

## Already agreed (2026-12-04)
- A phone-friendly web UI, served by the daemon and opened in the phone browser on the
  LAN, that can be added to the home screen.
- The audio is streamed to the client and plays there. The NAS has no speakers.
- It builds on the existing HTTP API + WebSocket events, so there is no second protocol.

## Starting point in the code
- `yampd` already runs with a `NullOutput` when there is no audio device
  (`docs/modules/audio.md`).
- The API guard only accepts `Host` = localhost (`docs/modules/api.md`, D8). A LAN client
  needs a new guard rule and some form of authentication.

## Still open
- **Where playback runs:**
  (a) the daemon keeps the queue and the engine and streams its own pipeline output, as a
  live encode (Opus/MP3) that the browser plays. EQ and other effects apply, but there is
  more latency and the client can't buffer ahead; or
  (b) the daemon serves the song files (HTTP range) and the client plays them with
  `<audio>`, so the queue/position are mirrored from the client. That's simpler and
  gapless-friendly, but daemon-side effects don't apply.
- Is the output per client (each phone has its own queue/position) or one shared player
  that several listeners follow?
- Can the local device output and the stream play at the same time? Who owns pause/seek?
- Auth: a token or password in the config, a pairing code shown in the TUI? HTTPS (needed
  for an installable PWA and for the Media Session API outside localhost)?
- `bind` for the LAN (today read-only, config + restart), and the Host/Origin rules.
- Lock-screen controls and background playback on phones (Media Session API; iOS limits
  on background audio in a PWA).
- Should the desktop TUI also be able to connect to a remote daemon and play the stream
  locally?
- Web UI scope: now playing + queue + library search first? Lyrics, tags, downloads later?
- Frontend tech: plain static files embedded in the binary, or a framework build step.
- NAS hardware: the Linux binary may need `aarch64` (see `linux-release.md`).
