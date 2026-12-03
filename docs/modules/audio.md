# Module: yamp-audio

## Purpose
Audio playback: decode a file, convert it to the device format, run the node pipeline and
feed an output device. No queue or library logic (that's `yamp-player`).

## Main files
- `crates/yamp-audio/src/engine.rs`: `Engine` handle + the `yamp-audio` worker thread.
- `crates/yamp-audio/src/decode.rs`: `Decoder` (symphonia): open, `next_chunk`, accurate `seek`.
- `crates/yamp-audio/src/resample.rs`: `Converter`: channel remap (surround→stereo downmix,
  mono/stereo→front L/R) + rubato `Fft` resampler.
- `crates/yamp-audio/src/node.rs`: `StreamSpec`, `AudioNode` trait, `Pipeline`.
- `crates/yamp-audio/src/output/`: `Output` trait, `Sink` (final volume node; the spec's
  "VolumeOutput"; also feeds the spectrum tap), selected/recovering `CpalOutput`, `NullOutput`.
- `crates/yamp-audio/src/spectrum.rs`: `Analyzer` (rolling 2048-sample mono window, Hann,
  `realfft`, `BANDS` = 64 log bands 40 Hz–16 kHz, `band_edge(i)`), `Spectrum` (the shared
  handle over the tap), `FLUSH_MARK`.
- `crates/yamp-audio/src/testutil.rs`: `write_wav` for tests (also for other crates).
- `crates/yamp-audio/examples/play.rs`: `cargo run -p yamp-audio --example play <file> [volume]`.

## Data flow
```
Decoder → Converter → Pipeline nodes → rtrb ring (500 ms) → Sink::fill (output callback)
          (engine thread)                                   (cpal / null thread)
```
`Sink::fill` also downmixes the pre-gain samples it takes to mono and pushes them into the
spectrum tap (rtrb, `TAP_CAPACITY` 8192; samples that don't fit are dropped). On a flush
ack it pushes `FLUSH_MARK` (NaN) there; the analyzer clears its window at that point.

The worker thread fills the ring until it is full, then sleeps 125 ms. It blocks on its
command channel when nothing plays. The output device is paused 500 ms after playback stops.

## Public interface
- `Engine::with_cpal(requested_device, volume, on_event)`,
  `Engine::with_null(spec, volume, on_event)`,
  `Engine::new(factory, pipeline, volume, on_event)`.
- `load(path, autoplay) -> Result<TrackInfo>`: blocks until the first packet is decoded, so
  broken files fail here. `play`, `pause`, `stop` (unloads, position 0), `seek(ms)` (clamped),
  `set_volume(0..=100)` (cubic curve, `volume_to_gain`), `position_ms()`.
- `spectrum() -> Spectrum` (cloneable, `Arc<Mutex<..>>` over the tap consumer and one
  `Analyzer`). `Spectrum::bands(&mut seen) -> Option<[u8; 64]>` drains the tap, runs the
  FFT and returns levels (-70..0 dBFS → 0..=255, bands above Nyquist 0), or `None` when
  no samples arrived since the caller's `seen` (paused, stopped). The analysis runs only
  when called; the window follows the output rate (`Shared.rate`).
- `EngineEvent` (passed to the `on_event` callback, which runs on the engine thread):
  `TrackEnded` when the last sample has been handed to the output callback (the engine is
  then idle, position 0),
  `Error(msg)` for decode or device errors. A decode error mid-track is followed by `TrackEnded`.

## Invariants / gotchas
- Flushes (load, seek, stop, track end) go through an epoch: the engine bumps
  `flush_epoch` and pushes nothing until the sink drains the ring and acknowledges it.
  `position_ms` returns the new base while a flush is pending.
- Position = base (seek target) + frames consumed by the sink since the last flush. It
  freezes while paused, because the sink outputs silence and consumes nothing.
- The real-time path only pushes to the tap (lock- and allocation-free); the mutex and
  the FFT are on the callers' side. All callers share one window, each with its own `seen`.
- `Output` is not `Send` (it holds a `cpal::Stream`); it is created and used only on the
  engine thread, like the `Decoder`.
- Position and `TrackEnded` count samples handed to the device callback; the device/
  PipeWire latency (tens of ms) is not included.
- The resampler delay is trimmed after a reset, and `flush` emits the tail, so the output
  length matches the source duration.
- `CpalOutput` opens a requested device by name, or the system default when no device is
  requested. It polls the device list from `maintain()` (including while idle), and re-opens
  after a device disappears, a fatal stream error, or a failed `stream.play()` (at most once
  per second), preferring the old sample rate. A missing requested device falls back to the
  system default and remains eligible for automatic return. If the format changes, the ring
  is discarded (no old-format samples reach the new stream), and the engine rebuilds the
  converter and seeks back to the current position. The ring keeps its old capacity.
  Xrun/DeviceChanged are only logged.
- If no device exists at startup, `Engine::with_cpal` fails; `yampd` then falls back to a
  `NullOutput` for the whole run.
- The scanner's extensions must stay decodable: symphonia features are mp3, aac+isomp4,
  flac, vorbis+ogg, wav/pcm.
