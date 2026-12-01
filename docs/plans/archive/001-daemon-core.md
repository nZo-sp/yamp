---
status: done
spec: docs/specs/001-yamp-v1.md
depends_on: []
---
# Plan 001: Daemon core (workspace, library, audio, player)

## Scope
The cargo workspace and the non-network half of `yampd`: config, the SQLite library and
scanner, tag expressions, the audio engine with its node pipeline, the queue logic and the
player actor. At the end, `yampd` starts, scans the library and can play the library
shuffled through a dev entry point. No HTTP yet (that's plan 002).

## Files / modules touched
- `Cargo.toml` (workspace, shared deps, release profile), `rustfmt.toml`, `.gitignore`
- `crates/yamp-library/`: `db.rs` (schema, migrations), `scan.rs`, `tags.rs` (expressions), `handle.rs` (`LibraryHandle`, library thread), `lib.rs`
- `crates/yamp-audio/`: `decode.rs`, `resample.rs`, `node.rs` (AudioNode, Pipeline), `output/{cpal,null}.rs`, `engine.rs`
- `crates/yamp-player/`: `queue.rs` (pure logic), `actor.rs`, `lib.rs`
- `crates/yampd/`: `main.rs`, `config.rs`
- `docs/modules/{library,audio,player,yampd}.md`

## Tasks
- [x] 1. [S] Workspace skeleton: root `Cargo.toml` with members `yamp-proto`, `yamp-library`, `yamp-audio`, `yamp-player`, `yamp-provider`, `yampd`, `yamp-tui` (empty lib/bin stubs), shared `[workspace.dependencies]`, release profile from the spec, `.gitignore`. Verify: `cargo build` and `cargo clippy` are clean.
- [x] 2. [M] `yampd` config: TOML at XDG paths (`library_path`, `bind`, `port`=7373, `db_path`, `volume`, `providers.ytdlp.subdir`), defaults written on first run, `tracing` logging, graceful shutdown on SIGINT/SIGTERM. Verify: unit tests for defaults/parse plus a manual run.
- [x] 3. [M] `yamp-library` DB: `rusqlite` bundled, migrations (`songs(id, rel_path UNIQUE, hash, size, mtime, title, artist, album, duration_ms, missing, added_at)`, `song_tags(song_id, tag)`, `lyrics(song_id PK, text, format)`), CRUD for tags/lyrics with normalization (trim, lowercase, reject `,` and `|`). Verify: unit tests on an in-memory DB.
- [x] 4. [M] Scanner: recursive walk filtered by extension, `lofty` metadata, xxh3 hash (size + first/last 1 MiB), skip unchanged mtime/size, reconcile new/moved/missing (D5). Verify: tests on temp dirs covering add, rename (keeps tags), delete (flagged missing) and re-add.
- [x] 5. [S] Tag expression parser (`,` = AND, `|` = OR, D6) and the matching SQL query, plus the `all_playable_ids()` query. Verify: parser and query unit tests.
- [x] 6. [L] `yamp-audio`: symphonia decoder thread → rubato resampler → `Pipeline` of `AudioNode`s → `rtrb` ring buffer → `Output` trait (`CpalOutput` with an atomic gain as the final volume node and re-open on error; `NullOutput` that consumes in real time). Engine API: load/play/pause/stop/seek/volume, plus track-end and position reporting. Dev example `cargo run --example play <file>`. Verify: example plays mp3/flac/m4a; NullOutput test checks that track-end fires.
- [x] 7. [L] `yamp-player` queue (pure, no I/O): every command in the spec's queue table, including empty-queue `play`, `play <tags>` replacing the queue, enqueue next/end/now, next/prev at the boundaries with loop on and off, prev restarting after 3 s, clear. Shuffle uses an injectable RNG. Verify: exhaustive unit tests, one per table row and edge case.
- [x] 8. [L] Player actor: owns the Queue + Engine + library handle, has an mpsc `Command` input and a broadcast `Event` output, sends position ticks every 500 ms only while playing, advances on track end, skips songs that fail to decode (emits `error`), pauses the cpal stream when idle. `yampd` wires the config, library, scan on start and the actor. Verify: actor tests with NullOutput and a temp library of short generated WAVs; manual check of idle CPU.

## Review notes
Diff reviewed against spec 001 and this plan. Every queue-table row, D3–D6, D9, D10 and
the idle targets are covered; tests, clippy and fmt are clean. Fixes made in the review:
- Library: songs under a folder the walk can't read (permission error, dangling symlink)
  are no longer flagged missing. A panicking job no longer kills the library thread.
  `set_missing` errors on unknown ids. A DB with a newer schema is refused.
- yampd: the startup scan uses its own connection (WAL, 5 s busy timeout), so a long first
  scan no longer freezes the player. The shutdown `Stop` has a 2 s timeout. `--dev-play`
  waits for the scan. Relative XDG variables are ignored.
- Player: `duration_ms` is cleared whenever there is no current song (clear/next while
  stopped, give-up). `Stop` and a `prev` restart emit `Position`.
- Audio: a failed `stream.play()` triggers a device re-open. Old-format samples are
  discarded when the device comes back with another format. Surround is downmixed to
  stereo; mono/stereo go to front L/R only on surround devices. The callback scratch
  buffer is preallocated.

Known limits, left as they are (documented in the module docs):
- No audio device at startup → `NullOutput` for the whole run; the device is never
  picked up later. Worth a follow-up if the daemon runs as a user service started
  before PipeWire.
- The stale-`TrackEnded` drain is heuristic (no load generation on engine events); a
  `prev` restart doesn't drain.
- After a re-open with a different rate the ring keeps its old capacity. While the device
  is dead with a flush pending, the engine polls every 5 ms.
- Pause/resume has no gain ramp (possible click).
- `--dev-play` is a dev entry point; plan 002 should drop or replace it.
