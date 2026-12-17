# Module: yamp-audio

## Purpose
Audio playback: decode a file, convert it to the device format, run the node pipeline and
feed an output device. Also audio capture for the recorder (`capture`). No queue or library logic (that's `yamp-player`).

## Main files
- `crates/yamp-audio/src/engine.rs`: `Engine` handle + the `yamp-audio` worker thread.
- `crates/yamp-audio/src/decode.rs`: `Decoder` (symphonia): open, `next_chunk`, accurate `seek`.
- `crates/yamp-audio/src/resample.rs`: `Converter`: channel remap (surround→stereo downmix,
  mono/stereo→front L/R) + rubato `Fft` resampler.
- `crates/yamp-audio/src/node.rs`: `StreamSpec`, `AudioNode` trait, `Pipeline`.
- `crates/yamp-audio/src/eq.rs`: the EQ (specs 038, 045): `EqCurve`/`EqBand`/`EqBandType`
  (`BAND_FREQS` 31 Hz..16 kHz, `GAIN_RANGE_DB`, `Q_RANGE`, `validate()`), `EqParams
  {curve: Option<EqCurve>, loudness}`, `loudness_db(volume)`, RBJ biquads, BS.1770
  K-weighting, `EqNode::new(reserve_db)`.
- `crates/yamp-audio/src/output/`: `Output` trait, `Sink` (final volume node; the spec's
  "VolumeOutput"; also feeds the spectrum tap), selected/recovering `CpalOutput`, `NullOutput`.
- `crates/yamp-audio/src/spectrum.rs`: `Analyzer` (rolling 2048-sample mono window, Hann,
  `realfft`, `BANDS` = 64 log bands 40 Hz–16 kHz, `band_edge(i)`), `PeakWindow` (left/right
  sample peaks over the same 2048 frames), `Spectrum` (the shared handle over the tap),
  `Frame` (re-exported as `SpectrumFrame`), `TapFrame`, `FLUSH_MARK`, `level(amp)` (sample
  magnitude → u8 over -70..0 dBFS; also used for the recorder meters).
- `crates/yamp-audio/src/capture.rs`: recorder capture (spec 047): `CaptureSource {id, name,
  kind: Loopback | Input}`, `list_sources()`, `default_source()`, `Capture`,
  `CaptureEvent`, `CaptureFormat`, `SilenceFill`.
- `crates/yamp-audio/src/testutil.rs`: `write_wav` for tests (also for other crates).
- `crates/yamp-audio/examples/play.rs`: `cargo run -p yamp-audio --example play <file> [volume]`.
- `crates/yamp-audio/examples/record.rs`: `... --example record [list | default | <source id>
  [seconds] [out.wav]]`.

## Data flow
```
Decoder → Converter → Pipeline nodes → EqNode → rtrb ring (500 ms) → Sink::fill (output callback)
          (engine thread)                                            (cpal / null thread)
```
`Sink::fill` also pushes each pre-gain frame it takes into the spectrum tap as a
`TapFrame` `[mono mix, left, right]` (left/right = device channels 0 and 1; a mono device
gives channel 0 twice) (rtrb, `TAP_CAPACITY` 8192 frames; frames that don't fit are
dropped). On a flush ack it pushes `FLUSH_MARK` (all NaN) there; the analyzer and the
peak window clear at that point.

The worker thread fills the ring until it is full, then sleeps 125 ms. It blocks on its
command channel when nothing plays. The output device is paused 500 ms after playback stops.

## Public interface
- `Engine::with_cpal(requested_device_id, volume, reserve_db, on_event)`,
  `Engine::with_null(spec, volume, reserve_db, on_event)`,
  `Engine::new(factory, pipeline, volume, reserve_db, on_event)` (`reserve_db`: EQ level
  reserve, spec 045).
- `load(path, autoplay) -> Result<TrackInfo>`: blocks until the first packet is decoded, so
  broken files fail here. `play`, `pause`, `stop` (unloads, position 0), `seek(ms)` (clamped),
  `set_volume(0..=100)` (cubic curve, `volume_to_gain`; also forwarded to the EQ node),
  `position_ms()`.
- `set_eq(EqParams)`: curve (`None` = EQ off) and loudness; crossfaded, heard after the
  ring. `eq_headroom_db()`: the node's automatic level change `gain − pre` (dB, shared
  atomic; set at start, so it is `−R` before any change; can be > 0).
- `spectrum() -> Spectrum` (cloneable, `Arc<Mutex<..>>` over the tap consumer, one
  `Analyzer` and one `PeakWindow`). `Spectrum::frame(&mut seen) -> Option<Frame>` drains
  the tap, runs the FFT and returns `Frame {bands: [u8; 64], peaks: [u8; 2]}` (levels
  -70..0 dBFS → 0..=255, bands above Nyquist 0; `peaks` = left/right sample peak over
  the last 2048 frames, same scale), or `None` when
  no samples arrived since the caller's `seen` (paused, stopped). The analysis runs only
  when called; the window follows the output rate (`Shared.rate`).
- `EngineEvent` (passed to the `on_event` callback, which runs on the engine thread):
  `TrackEnded` when the last sample has been handed to the output callback (the engine is
  then idle, position 0),
  `Error(msg)` for decode or device errors. A decode error mid-track is followed by `TrackEnded`.
  `OutputChanged(ActiveOutput)` when the open device changes (switch, fallback, recovery).
  `EqHeadroomChanged` when the auto headroom changes (curve, loudness, volume, format).
- `set_device(Option<String>)`: blocks until the output re-opened. `active_output()` →
  `ActiveOutput::{None, Default(DeviceInfo), Device(DeviceInfo)}` (`Default` = the host
  default is open because nothing is requested or the requested device is unavailable).
- `Output` trait: `spec`, `start`, `play`, `pause`, `maintain`, `set_requested`, `active`
  (the last three default to no-ops / `None`).

- `capture::list_sources()`: loopback first, then inputs, sorted by name. Ids are cpal
  `DeviceId` strings. Linux: PulseAudio host sources (`*.monitor` = loopback), else ALSA
  inputs. Windows: output devices = loopback, input devices = inputs.
  `default_source()`: the default output's loopback, else the default input.
- `Capture::start(source_id, on_event)` opens the source (f32, else the native format) on
  its own `yamp-capture` thread and returns once the stream runs (or the open error).
  `on_event` gets `CaptureEvent::Data(&[f32])` (interleaved, `format()`: native rate, at
  most 2 channels: extra channels are dropped, mono stays mono) every ~10 ms, and
  `Error(msg)` for stream errors (xruns/device changes are only logged).
  `dropped_frames()` counts ring overruns. Dropping the `Capture` stops it.

## Invariants / gotchas
- Capture silence fill (spec 047 D5): only when no data arrived for 400 ms (`STALL`, above
  the ~170 ms PulseAudio monitor period) it appends silence up to the wall-clock frame
  count. While data flows it never fills, so device/wall clock drift adds no glitches.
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
- Playback always uses `playback_host()`: ALSA on Linux (cpal's `pulseaudio` feature,
  enabled for recording, would otherwise make PulseAudio the default host), the default
  host elsewhere.
- Devices are identified by their cpal `DeviceId` string (`"<host>:<id>"`, e.g.
  `alsa:pipewire`). A requested value that is not an id of the current host is a legacy
  device name: every device with that name is a candidate. `CpalOutput` tries the
  requested device(s), then the host default; a candidate whose config can't be read
  (busy, gone) is skipped, so a busy requested device falls back to the default.
- `maintain()` checks once per second while healthy (no enumeration in between) and moves
  to the best candidate; it never probes the device it already holds (ALSA reports it
  busy). While on the fallback, a requested device that failed is retried every 5 s.
  After a failure (stream error, failed `play`) it re-opens at most once per second.
  `set_requested` (`Engine::set_device`) switches at once. The old stream is dropped
  before the new one is built; each stream has its own failure flag. A requested device
  that can't be opened is logged at `debug` only.
- `active` for the host default uses `host.default_output_device()`'s name ("Default
  Audio Device" on ALSA), which differs from the listed `alsa:default` entry's name.
- Live switching is verified on Linux; the Windows run (where the mute-after-switch bug
  was first seen) is still pending.
- A re-open prefers the old sample rate. If the format changes, the ring is discarded
  (no old-format samples reach the new stream), and the engine rebuilds the converter and
  seeks back to the current position; play/pause state is kept. The ring keeps its old
  capacity. Xrun/DeviceChanged are only logged.
- `cpal_devices(keep)` lists `DeviceInfo {id, name}` for devices whose output config can
  be read now, de-duplicated by name, sorted by name; ids in `keep` are always listed.
  Probing ALSA devices prints `ALSA lib ...` lines to stderr.
- If no device exists at startup, `Engine::with_cpal` fails; `yampd` then falls back to a
  `NullOutput` for the whole run.
- EQ node: the engine owns one `EqNode` after the `Pipeline` (not one of its nodes), so
  it is always present. Order inside: curve bands, loudness shelves (100 Hz / 10 kHz,
  Q 0.7, boost from `loudness_db(volume)`: bass `min(A/3, 10)`, treble `min(A/6, 5)` dB,
  `A` = volume attenuation), then one output gain. Bands at 0 dB and bands above
  0.45 × rate are skipped. Output gain (spec 045, dB) = `min(pre − L, R − P) − R`:
  `R` = level reserve (`Engine::new(.., reserve_db, ..)`, from `[audio] reserve_db`),
  `P` = peak of bands + shelves on 256 log points 20 Hz..Nyquist, `L` = loudness change of
  the curve bands only (K-weighted power average over the same grid, equal weight per
  point = pink spectrum). So any curve with preamp 0 plays as loud as flat (`−R`), and
  `gain + P ≤ 0` (no clipping at 100 % volume; the guard ignores the volume because the
  EQ runs before the ring). EQ off / flat → `−R`. Computed only on a change. Any change
  designs a new filter set and crossfades old → new over 20 ms (a change during a fade is
  applied when it ends). `reset()` on load and seek clears filter state; a format change
  re-`configure`s it. The spectrum tap (in `Sink`) is therefore post-EQ.
- EQ loudness match, design choices: the gain is fixed per design (curve, loudness,
  format change), never an AGC that follows the music, so no pumping and the level changes
  exactly at the song switch. The preamp stays out of the match (it is a deliberate level
  trim), and the loudness shelves stay out of `L` (they are meant to make low volume
  fuller) but count in `P`. With `R = 0` the gain equals the old `min(pre, −P)` only while
  `pre ≥ L − P`; a lower preamp is still loudness-matched. `P` is not clamped at 0, so a
  cut curve at `R = 0` reports a headroom of ~1e-7, not exactly 0 (tests use a tolerance).
  With the default `R = 6` everything plays 6 dB quieter than without the reserve; weak
  outputs can set `reserve_db = 0`. `EqNode::set_reserve` / `Engine::set_reserve` (`Cmd::SetReserve`) change it live, crossfaded
  (`settings.set reserve_db` → player `Command::SetReserve`).
- EQ loudness limits: `L` uses a generic pink spectrum, so songs far from it (bass boost on
  a track with no bass) match less well; per-song R128 values could replace it.
  Inter-sample peaks above 0 dBFS can still clip. The `mix`
  branch has its own pipeline and must keep the EQ node's gain when merged.
- The scanner's extensions must stay decodable: symphonia features are mp3, aac+isomp4,
  flac, vorbis+ogg, wav/pcm.
