# Module: yamp-recorder

## Purpose
Recording sessions for the recorder (spec 047): the on-disk files (24-bit WAV, peaks,
`session.json`) and the recorder service that writes them from a
`yamp_audio::capture::Capture`. No proto or HTTP types (yampd maps them).

## Main files
- `crates/yamp-recorder/src/wav.rs`: `WavWriter` (`create`, `write(&[f32])`, `frames`,
  `data_bytes`, `update_header`, `finish`), `repair(path, channels)`, `HEADER_LEN` = 44,
  `HEADER_INTERVAL` = 5 s, `MAX_DATA_BYTES` (RIFF u32 limit).
- `crates/yamp-recorder/src/peaks.rs`: `PeaksWriter` (`create`, `write`, `blocks`, `flush`,
  `finish`), `Peak {min, max, rms}`, `block_start(i, rate)`, `blocks_in(len, channels)`.
- `crates/yamp-recorder/src/session.rs`: `Session`, `SessionState`, `Segment`,
  `SegmentMeta`, `NewSession`, `SessionStore` (`create`, `load`, `save`, `list`, `delete`,
  `recover`, path helpers).
- `crates/yamp-recorder/src/recorder.rs`: `Recorder` (`start(source?)`, `pause`, `resume`,
  `stop`, `status`, `sources`, `session`, `save_session`, `delete`, `check_not_busy`,
  `flush_live`), `CaptureBackend` / `RunningCapture` traits (`CpalBackend` = the real one,
  `fake::FakeBackend`, public so yampd tests can use it: sources `fake:out.monitor`
  (default) and `fake:mic`, 1 kHz stereo unless `format` is set, `push(samples)`), `Status`, `Level`, `RecState`, `RecorderEvent`.

- `crates/yamp-recorder/src/waveform.rs`: `Recorder::waveform(id, from_ms, to_ms?, buckets)`
  → `Waveform {from_ms, to_ms, duration_ms, channels: [ChannelWave {min, max}]}`.

- `crates/yamp-recorder/src/gaps.rs`: `Recorder::detect_gaps(id, threshold_db, min_gap_ms)`
  → proposed `Vec<Segment>` (`DEFAULT_THRESHOLD_DB` -50, `DEFAULT_MIN_GAP_MS` 1500).

- `crates/yamp-recorder/src/export.rs`: `Session::track_meta(index)` → `TrackMeta`,
  `track_path(dir, session_name, meta)`, `export(wav, rate, channels, start_ms, end_ms, dest,
  meta)`; `DEFAULT_SUBDIR` = `recordings`.

- `crates/yamp-recorder/src/save.rs`: `Recorder::begin_save(id)` → `SaveJob` (`session`,
  `export(index, dir)` → `(path, TrackMeta)`, `mark_saved`).

## Recorder service
- `idle → recording ⇄ paused → idle`; one recording at a time (`AlreadyRecording`).
  `start` without a source uses the backend default; an unknown source is `NoSuchSource`.
- The capture thread's callback writes WAV + peaks under the `Live` mutex (nothing while
  paused). Pause rewrites the WAV header and flushes the peaks.
- A ticker thread (50 ms) emits `RecorderEvent::Level` (levels by audio time: the
  callback closes a peak block every 50 ms of frames into a queue of at most 6, and each
  tick sends the oldest, so bursty sources such as PulseAudio monitors (~170 ms at once)
  still give one level per tick; with no block ready the last level is held, and a pause
  sends 0 and clears the queue), flushes
  the peaks, and stops the recording at the limit or after a write error with a
  `Status.message`. No level is emitted after the stop's `State` event.
- Each recording has its own ticker; it exits as soon as the active recording is not the one
  it was started for (a stop + start within one tick leaves exactly one ticker).
- Limit: 4 h, or less if the 24-bit WAV would pass `MAX_DATA_BYTES` (high rates). The data
  past the limit is cut exactly at the limit frame.
- `elapsed_ms` is written frames / rate (the audio timeline, not the wall clock).
- When idle, `Status.session_id` is the session the last recording stopped into.
- Lock order: `state` then `Live`; the callback only takes `Live`, so `stop` can drop the
  capture (joining its thread) while holding `state`. Only the capture callback (and
  `Active`) may hold a strong `Arc<Live>`: `stop` unwraps it once the capture is dropped.
- `save_session` / `delete` on the session being recorded fail with `SessionBusy`.

## Data
`<root>/<id>/` with `audio.wav`, `peaks.bin`, `session.json`.
- id: UTC creation time `YYYYMMDD-HHMMSS`, `-2`, `-3`, … on a clash. Default name
  `Recording YYYY-MM-DD HH:MM` (UTC).
- `audio.wav`: 44-byte PCM header, 24-bit little endian, the capture's rate and 1–2
  channels. Sizes are rewritten every 5 s and on `finish`.
- `peaks.bin`: one record per 10 ms block: `channels × [min i16, max i16, rms u16]` LE.
  Block `i` covers frames `[i*rate/100, (i+1)*rate/100)`, exact at any rate. Min/max are
  the real extremes (not anchored at 0).
- `session.json`: `{id, name, source, source_name, created_ms, duration_ms, sample_rate,
  channels, state: recording|stopped, saved, segments: [{start_ms, end_ms, title?,
  overrides}], shared}`. `SegmentMeta {artist?, album?, album_artist?, year?, genre?,
  tags}`: `shared` holds the values for every segment; a segment's `overrides` replace
  them, and its `tags` are added to the shared tags. Written atomically (tmp + rename).

## Waveform
- u8 scale: `0` = -1, `128` = silence, `255` = +1. Buckets 1..=4096 (clamped).
- The range is clamped to the session duration (live: the frames written so far; the live
  peaks are flushed first). A bucket spans whole 10 ms blocks; zoomed past one block per
  bucket, a bucket repeats the block under it. Blocks missing from `peaks.bin` (crash,
  unflushed tail) give flat `128` buckets.
- Reads only the needed byte range of `peaks.bin` (a 4 h overview reads ~17 MB).

## Gap detection
- A 10 ms block is silent when every channel's RMS is below the threshold. A silent run of
  at least `min_gap_ms` (rounded up to whole blocks, ≥ 1) splits: the segment ends and the
  next starts at the run's middle. Leading/trailing silence (any length) is trimmed; all
  silent → no segments. Blocks missing from `peaks.bin` count as sound.
- `SessionBusy` while the session is being recorded.

## Export
- `track_meta`: shared values replaced by the segment's overrides, tags = shared + the
  segment's (no duplicates), title `Track N`, track = position (1-based), total = count.
- `track_path`: `<dir>/<album artist|artist|Unknown Artist>/<album|session name>/<NN> <title>.flac`;
  NN is at least 2 digits (wider for ≥ 100 tracks). Names are made safe for Linux and
  Windows (separators and `<>:"|?*` → `_`, no control chars, no leading `.`, no trailing
  space/dot, reserved device names prefixed with `_`, ≤ 120 bytes). An existing file gets
  ` (2)`, ` (3)`, ….
- Boundaries (ms → frames, clamped to the WAV) snap to the nearest frame within 5 ms where
  the channel sum crosses zero; the snap is dropped if it would empty the segment. Then a
  linear 5 ms fade in/out (≤ half the length). The WAV frame count comes from the file size.
- FLAC via `flacenc` (no default features): 24-bit, 4096-frame blocks, encoded block by
  block while reading; the STREAMINFO (md5, totals) is rewritten in place at the end.
  Written to `.<name>.part.flac` in the target folder, tagged (Vorbis comments: title,
  artist, album, album artist, date, genre, track no/total) with lofty, then renamed; the
  temp file is removed on error. yamp tags are not file tags (set in the library on save).

## Save
- `begin_save` refuses a session being recorded or saved (`SessionBusy`) or without
  segments (`NoSegments`). While the `SaveJob` lives, its id is in the recorder's `saving`
  set, so `check_not_busy` (update, delete, gap detection, another save) fails; `Drop`
  clears it. The job works on the session as loaded at the start.
- yampd (`recorder.rs`, `run_save`, a spawned task): exports the segments in order on the
  blocking pool into `<library_path>/<recorder.subdir>`, emitting
  `recorder_save_progress {id, done, total}` (from `0`), stops at the first error
  (`segment N "title": …`), rescans, sets each new song's yamp tags (`song_by_path`), emits
  `library_changed`, marks the session saved only if nothing failed, drops the job, then
  emits `recorder_saved {id, song_ids, error?}`. Written files stay on error. Saving again
  writes new files (` (2)`).

## Preview
- yampd `recorder_preview`: refused while recording or paused (`already_recording`); the
  session must be stopped; `from_ms < duration`, `to_ms > from_ms` (a `to_ms` at or past
  the end = play to the end). Sends `player::Command::Preview {wav path, from_ms, to_ms}`
  (see `player.md`); player `Preview` events become `recorder_preview {position_ms}`.
- `recorder.preview_stop` = `Command::PreviewStop`. `recorder.start` ends a running
  preview first (it would be recorded by a loopback); `recorder.delete` ends a preview of
  that session's WAV (`PlayerState.preview`).

## Invariants / gotchas
- Pause is a recorder runtime state; on disk a paused recording is `recording`.
- `Session::finish(duration_ms)` sets `stopped` and adds one whole-recording segment if
  there are none.
- `recover()` (startup): sessions still `recording` get `wav::repair` (size from the file
  length, partial frame dropped) and are finished at the repaired duration.
  `peaks.bin` may be shorter than the WAV after a crash.
- Ids from the API are checked (`valid_id`: no separators, no leading `.`); bad or
  missing ids are `Error::NoSuchSession`. The directory name wins over the id in the JSON.
- `list()`: unsaved first, then newest first; unreadable sessions are skipped (warning).
- `PeaksWriter::write` and `WavWriter` expect whole frames (the capture delivers them).
