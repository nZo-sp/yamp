# Spec 006: Live spectrum from the daemon to the TUI

Status: **agreed** (2026-12-01).

Touches `yamp-audio`, `yamp-player`, `yamp-proto`, `yampd`, `yamp-tui`.

## Problem
The TUI's equalizer (spec 004 P4) is a generated animation: it moves the same way whatever
plays. The daemon is the only process that sees the audio, so a real spectrum has to be
computed there and streamed to clients.

## Goals
1. The bars show the frequency content of what is playing, roughly in sync with what is heard.
2. A larger visualizer can be shown on demand in the Now playing view.
3. The user picks the frame rate from the visualizer (default 10 fps). The choice lasts
   only until the TUI closes.
4. No cost when nobody watches: the daemon analyses and sends spectrum data only to
   connections that asked for it, and only while playing.
5. Old daemons and new TUIs (and the reverse) keep working.

## Decisions
| # | Decision | Why |
|---|---|---|
| S1 | **Tap point: the sink, before the volume gain.** `Sink::fill` copies the samples it takes from the ring (pre-gain, downmixed to mono) into a second lock-free ring (rtrb, ~8192 samples); if that ring is full the copy is dropped. Nothing else changes on the real-time path. | Samples reach the sink when they are about to be heard (the 500 ms ring is already behind them), so bars match the audio within the device latency. Pre-gain: user choice, bars don't depend on the volume knob. |
| S2 | **Analysis on demand:** `Engine::spectrum()` returns a cloneable `Spectrum` handle (`Arc<Mutex<Analyzer>>`). `Spectrum::bands()` drains the tap ring into a rolling 2048-sample window, applies a Hann window, runs a real FFT (`realfft`, already in the tree through rubato) and returns **64 bands**, log-spaced 40 Hz–16 kHz, each `u8` = dB mapped from -70..0 dBFS to 0..255. Bands above Nyquist are 0. | One FFT per frame per watching client costs microseconds; no extra thread or timer. A fixed band count keeps the wire format simple; clients resample to their width. |
| S3 | **Opt-in per connection, WebSocket only:** new method `spectrum.subscribe {fps}` (`fps` 0 = off, else 1..=30; other values → `invalid_params`). The WS handler keeps the rate for its connection and runs a timer at that rate *only while the state is Playing*; each tick sends `{"event": "spectrum", "data": {"bands": [64 × u8]}}` to that connection only (never through the broadcast). A new subscribe replaces the rate; disconnect ends it. Over REST the method returns `invalid_request` ("websocket only"). The agent index lists it in the WebSocket section only. | Spectrum frames are useless to agents and other clients; a per-connection rate lets each TUI choose its own. |
| S4 | **Small widget = the existing 2-row equalizer slot**, now driven by real data: the 64 bands are grouped into the slot's columns (max of each group), drawn with `▁▂▃▄▅▆▇█` (16 levels over 2 rows). Playing bars may be empty at silence for full vertical resolution; paused → flat bars, stopped → hidden (as today). | User choice: keep the boombox layout. |
| S5 | **Big visualizer:** `v` in Now playing toggles it. It takes the area under the player box (replacing lyrics and queue) with a full-width, full-height bar spectrum (green → yellow → red by height, like the LED volume). The border shows the rate, `◂ 10 fps ▸`. The full layout only: in the compact layout `v` does nothing. The toggle is lost when the TUI closes. | User choice: in place + big visualizer. |
| S6 | **Frame rate control:** steps 10 / 20 / 30 fps, default 10. `r` in Now playing (while a spectrum is shown) cycles the steps up; clicking `◂`/`▸` on the visualizer border steps down/up. The rate is kept in `App` only (not in config, not on the daemon). Changing it sends a new `spectrum.subscribe`. | User choice: default 10, changeable from the widget, forgotten on close. |
| S7 | **When the TUI subscribes:** while the Now playing view is shown in the full layout (the small widget or the big visualizer is visible), at the chosen rate; otherwise it sends `fps: 0`. It resubscribes after every reconnect. | Goal 4: no frames for views that don't draw them. |
| S8 | **Smoothing in the TUI:** a band rises at once to a new value and falls at most a fixed amount per received frame (fall speed scaled by the rate so 10 and 30 fps look alike). No new frames for 300 ms (pause, stop, lag) → bars fall to zero on the frame tick. Spectrum frames trigger a redraw like any event; no extra timer. | Keeps the daemon output raw and the motion pleasant at 10 fps. |
| S9 | **Fallback:** if `spectrum.subscribe` gets `unknown_method` (older daemon), the TUI remembers it for that connection: the small widget keeps the fake animation (spec 004 P4) and the big visualizer shows "spectrum not supported by this daemon". Old TUIs ignore the unknown method and never get frames. | Goal 5. |

## API summary
- Method: `spectrum.subscribe {fps: u32}` → `{}` (WebSocket only).
- Event (WS, per connection): `spectrum` with `{bands: [u8; 64]}`; band *i* covers
  `40 · 400^(i/64)` to `40 · 400^((i+1)/64)` Hz.
- `Event::Spectrum` exists in `yamp-proto` so clients parse it, but it never goes through
  the broadcast or a `snapshot`.

## Behaviour notes
- Seek, track change and stop flush the ring; the tap ring and the analysis window are
  cleared on the same flush epoch, so old audio doesn't show after a seek.
- With the null output (no device) the sink still consumes samples, so frames still flow.
- Device latency (tens of ms) is not compensated; at 10–30 fps it is not visible.

## Risks
- `Sink::fill` gets a little more work per buffer (a mono downmix + copy); it stays
  allocation- and lock-free.
- A mutex is shared between analysis callers (one per watching connection); the real-time
  thread never touches it.
- 30 fps × a ~250-byte JSON frame is ~7 KB/s per watching client on localhost; negligible.
- Redrawing at 30 fps costs some TUI CPU; ratatui writes only changed cells.

## Out of scope
- Other visual styles (oscilloscope, mirrored bars, peak caps), stereo spectra.
- Configurable band count or frequency range.
- Persisting the rate or the visualizer toggle.
- Spectrum over REST/SSE.
