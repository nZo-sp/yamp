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
  "VolumeOutput"), `CpalOutput`, `NullOutput`.
- `crates/yamp-audio/src/testutil.rs`: `write_wav` for tests (also for other crates).
- `crates/yamp-audio/examples/play.rs`: `cargo run -p yamp-audio --example play <file> [volume]`.

## Data flow
```
Decoder → Converter → Pipeline nodes → rtrb ring (500 ms) → Sink::fill (output callback)
          (engine thread)                                   (cpal / null thread)
```
The worker thread fills the ring until it is full, then sleeps 125 ms. It blocks on its
command channel when nothing plays. The output device is paused 500 ms after playback stops.

## Public interface
- `Engine::with_cpal(volume, on_event)`, `Engine::with_null(spec, volume, on_event)`,
  `Engine::new(factory, pipeline, volume, on_event)`.
- `load(path, autoplay) -> Result<TrackInfo>`: blocks until the first packet is decoded, so
  broken files fail here. `play`, `pause`, `stop` (unloads, position 0), `seek(ms)` (clamped),
  `set_volume(0..=100)` (cubic curve, `volume_to_gain`), `position_ms()`.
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
- `Output` is not `Send` (it holds a `cpal::Stream`); it is created and used only on the
  engine thread, like the `Decoder`.
- Position and `TrackEnded` count samples handed to the device callback; the device/
  PipeWire latency (tens of ms) is not included.
- The resampler delay is trimmed after a reset, and `flush` emits the tail, so the output
  length matches the source duration.
- `CpalOutput` re-opens the default device after fatal stream errors or a failed
  `stream.play()` (at most once per second), preferring the old sample rate. Re-opening
  happens from `maintain()`, which runs only while playing. If the format changes, the
  ring is discarded (no old-format samples reach the new stream), and the engine rebuilds
  the converter and seeks back to the current position. The ring keeps its old capacity.
  Xrun/DeviceChanged are only logged.
- If no device exists at startup, `Engine::with_cpal` fails; `yampd` then falls back to a
  `NullOutput` for the whole run.
- The scanner's extensions must stay decodable: symphonia features are mp3, aac+isomp4,
  flac, vorbis+ogg, wav/pcm.
