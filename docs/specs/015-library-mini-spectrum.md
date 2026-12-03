# Spec 015: Library mini-player spectrum bar

## Goal

The Library section's one-line mini-player shows a compact, audio-reactive bar when
the terminal has room for it. It reuses the daemon's existing spectrum stream; no new
audio or wire format is needed.

## Decisions

| # | Decision | Why |
|---|---|---|
| M1 | Draw the existing 64-band spectrum as a one-row braille bar in the Library mini-player. | Reuses the established spectrum rendering and smoothing. |
| M2 | Subscribe at the configured spectrum FPS while Library is visible and the mini-player has enough width for a useful bar; otherwise subscribe at 0 FPS. | Spectrum data is only requested when it can be displayed. |
| M3 | Keep the current mini-player title, progress/time, transport controls and volume. The spectrum occupies an additional middle slot only when it fits. | The visualizer must not make existing controls unusable. |
| M4 | Use the existing unsupported-daemon fallback behavior: fake animation is shown when the daemon lacks `spectrum.subscribe`; stopped playback hides the bar and paused playback is flat. | Preserve compatibility with old daemons and existing spectrum semantics. |

## Behavior

- The bar is rendered in one terminal row using the existing spectrum grouping.
- It is omitted on narrow Library layouts rather than shrinking the title,
  progress/time, or volume below their useful minimums.
- Reconnects and FPS setting changes use the existing subscription synchronization.

## Out of scope

- New daemon/audio/API waveform data.
- A persistent waveform history or seekable waveform.
- Changes to the Now Playing spectrum widget.
