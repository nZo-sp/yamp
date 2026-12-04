# Module: yampd (daemon library)

## Purpose
The daemon, run by `yamp --daemon` (see `yamp.md`): loads the config, sets up logging,
hosts the services and the dispatcher that every API call goes through.

## Main files
- `crates/yampd/src/lib.rs`: `run_daemon(dev_play, watch_parent)` (tracing setup: `RUST_LOG`, default
  `info`, ANSI only on a TTY; current-thread tokio runtime; `run()`; graceful shutdown on
  SIGINT/SIGTERM/Windows console events/`daemon.shutdown`; SIGHUP ignored on Unix),
  `client_addr()` (config `bind:port`,
  unspecified bind → loopback) and `daemon_log_path()` (`Paths::state_dir/daemon.log`).
- `crates/yampd/src/config.rs`: `Paths` (XDG resolution: config, data, state dirs) and `Config` (TOML;
  `providers.ytdlp.{subdir, binary}`, `binary` = `auto` | `managed` | `path`, `agent_instruction`).
- `crates/yampd/src/settings.rs`: `SettingsStore` (live config, `settings.set`, saving).
- `crates/yampd/src/http/`: HTTP server (see `api.md`).
- `crates/yampd/src/dispatch.rs`: `Dispatcher` (D2) and player/library → proto conversions;
  tests in `dispatch_tests.rs`.
- `crates/yampd/src/media.rs`: OS media session bridge (spec 028, see *Media session*);
  tests in `media_tests.rs`.
- `crates/yampd/src/lyrics.rs`: lyrics lookups (child module of `dispatch`, see *Lyrics*).

## Startup
1. Open the DB at `db_path`, move it to the library thread (`LibraryHandle`).
2. Build the LRCLIB client (`Lrclib::default()`); start yt-dlp (`YtDlp::start(Setup::new(binary,
   Paths::data_dir))`: picks the PATH/managed executable, detects ffmpeg and a JS runtime,
   updates the managed copy in the background) and build the `ProviderManager` with the
   downloads folder (`Config::downloads_dir()` = `library_path/providers.ytdlp.subdir`).
3. Start the player on cpal; if no device opens, warn and use a null output (48 kHz stereo).
4. Start the media session (`media::start`; unavailable → warning, daemon goes on).
   Build the `Dispatcher`, bind `bind:port` (fails fast if busy) and spawn the HTTP server
   (see `api.md`), then run `Dispatcher::rescan` in the background.
5. `--dev-play`: once the scan is done, send `Play` (whole library shuffled). Player events are logged at `debug`,
   errors at `warn` (`RUST_LOG=debug` to follow playback).
6. On SIGINT/SIGTERM, Windows console events, `daemon.shutdown`, or (with `watch_parent`,
   spec 025) EOF/error on stdin: a `parent-watch` thread reads stdin and discards data;
   the parent `yamp` holds the pipe's write end, so the OS closes it however the parent
   ends (logged `parent process gone`). Then: stop accepting HTTP, clear/unregister the
   media session (≤ 1 s), cancel downloads (`ProviderManager::shutdown`), send `Stop` (2 s timeout), wait ≤ 1 s for open
   connections, save a changed volume (`flush`), exit.

## Dispatcher
`Dispatcher` (cloneable, `Arc` inside) holds the `PlayerHandle`, `LibraryHandle`,
`SettingsStore`, `ProviderManager` and one broadcast (capacity 256) of `Push = Event(proto::Event) | Resync`
carrying every client event. It emits `song_updated` / `library_changed` itself; a **bridge**
task (spawned by `new`, so it needs a runtime) turns player events into proto events,
resolving song ids to `Song` DTOs on the library thread, in order. A player `Played { song }`
is recorded with `Library::record_play` and sent as `song_updated` with the new counts (a
library error is only logged). If the bridge lags on the
player channel it sends `Resync` (clients then resnapshot). It ends when the player actor
does; it holds no `PlayerHandle`, so it doesn't keep the actor alive.
A second **download bridge** task (weak reference, ends with the dispatcher) forwards
manager events: `Updated` → `download_progress`, `Failed` → `download_failed`. On
`Finished` it spawns a task that first writes the job's `meta` into the file's tags
(`write_meta` on a blocking thread, genre untouched; a failure is only logged), then
runs `rescan()` (emits `library_changed`), looks the file up with
`song_by_path`, then emits `download_finished {job, song}`. A lag on the manager channel is
only logged (`downloads.list` has the truth). `new` and every `settings.set` point the
manager at `Config::downloads_dir()`.
`dispatch(Method) -> Result<Value, ApiError>`:
- `player.*` (incl. `player.jump`) return the new `Status`; `queue.{get,add,clear,remove,move}`
  return the `Queue`. Out-of-range queue indexes (`QueueError::OutOfRange`) → `invalid_params`;
  tag/lyrics edits return the song (`set_lyrics` the `SongDetail`) and emit `song_updated`.
- `library.update_song`: `MetaEdit::normalized()` (empty title / bad year / no field →
  `invalid_params`), then `write_meta` on a blocking thread (a missing song counts as a
  failed write), then `apply_edit` with the file state or, on failure, as overrides
  (logged at `warn`). Returns `SongEdit`; emits `song_updated`.
- `providers.list` → `[ProviderInfo]` (with the provider's `ProviderStatus`: source,
  version, js_runtime, ffmpeg, message, installable, and the current install);
  `providers.install {name, component}` / `providers.install_cancel {name}` →
  `ProviderInfo`; manager `ProviderChanged` → `provider_changed` event; `providers.search` (limit default 10) →
  `[RemoteTrack]`; `downloads.list` → `[DownloadJob]`; `downloads.add` → the `DownloadJob`.
  With `enqueue` (M6): a reused `Done` job's song is enqueued at once (rescan first if it
  isn't in the library; still missing → `internal`); otherwise `job id → position` goes
  into `pending_enqueue` (last call wins). The download bridge removes the entry on
  `Failed`, or on `Finished` after the rescan and song lookup, sending `Enqueue` before it
  emits `download_finished` (lookup miss or enqueue error → warning only).
  Provider errors: unknown → `not_found`, unavailable/shut down → `unavailable`, failed →
  `provider_failed` (502).
- `player.seek` reports the clamped target as position (the engine seeks asynchronously).
  A stopped player always reports position 0 for the same reason.
- `queue.add`: exactly one of `songs`/`tags`; ids must exist (`not_found`) and not be
  missing (`invalid_params`).
- `library.songs`: `limit` default 100, capped at 1000; `sort`/`played` map onto
  `SongQuery`.
- `library.reset_plays`: returns the `Song`; emits `song_updated` only when plays were
  removed; unknown id → `not_found`.
- `rescan()`: one at a time (mutex), on a **second** `Library` connection in
  `spawn_blocking`, so the library thread and the player stay responsive (WAL; other writers
  wait up to the 5 s busy timeout). Emits `library_changed` only if the scan changed something.
- `status()`, `queue()`, `snapshot()` are public for the WS layer.
- `daemon.info` → `DaemonInfo {name: "yamp", version, pid}`. `daemon.shutdown` replies `{}`
  and fires the shutdown `Notify` 100 ms later; `shutdown_requested()` resolves on it (also
  if it fired before the call).
- Error mapping: `InvalidTag`/`InvalidEdit` → `invalid_params`, `Meta` → `internal`, `SongNotFound` → `not_found`,
  `NoMatch` → `no_match`, `EmptyLibrary` → `empty_library`, closed services → `unavailable`.

## Media session (spec 028)
`media::start(player, library)` = `start_with(.., yamp_media::connect)` (tests pass the
fake). The backend's `CommandHandler` only queues OS commands on an unbounded channel; a
forwarder task sends them to the player in order (`Toggle`, `Next`, `Prev`, `Stop`; errors
logged). Player semantics apply: toggle with nothing loaded plays the library.
One bridge task subscribes to player events **before** reading `player.state()` for the
initial snapshot, then applies events in order: `TrackChanged` → track (title, artist,
album from the library; duration from the event, else the song; a lookup failure keeps a
`Song <id>` placeholder) and position 0; `StatusChanged` → state; `Position` → position;
`QueueChanged` with no current → empty. After each, it publishes the normalized snapshot
if it differs from the last successful one (failures: warn once until one succeeds;
playback unaffected). A lag resyncs from `player.state()`. `MediaSession::shutdown` stops
the task, which calls `Backend::shutdown`.

## Lyrics (spec 005)
`lookup_lyrics(id, Mode)`: reads song, lyrics and check on the library thread; lyrics with
source `user` → `Kept` (manual) / skip (auto); `Auto` also skips songs
with any lyrics or a check. Then `Lrclib::lookup` (title, artist, album, duration). On an
answer: stores the check (`found`/`not_found`/`instrumental`); on `Found` stores the lyrics
(`lrc` if synced, else `plain`; source `lrclib`) unless the user wrote lyrics meanwhile
(→ `Kept`), and emits `song_updated`. A lookup error stores nothing and maps to
`provider_failed`. A miss never deletes lyrics fetched earlier.
`library.fetch_lyrics` = `Mode::Manual` + `song_detail` → `LyricsFetch`.
**Auto-fetch** (L5): the player bridge calls `AutoFetch::request(id)` for every
`track_changed` with a song. Ids go through an unbounded channel to one worker task (weak
reference to the dispatcher; ends when the bridge or the dispatcher is gone); a `pending`
set (id added on request, removed when the worker is done) keeps an id from being queued
twice. The worker reads `lyrics.auto_fetch` when it takes the id (off → no request), then
runs `lookup_lyrics(id, Auto)`; results are logged at `info`, errors at `warn` (nothing
stored, so the next play retries).

## Settings
`settings.get` returns `library_path`, `downloads_subdir`, `volume`, `lyrics_auto_fetch`,
`agent_instruction`, and read-only `bind`/`port`.
`settings.set` validates (library path: absolute after `~` expansion and an existing dir;
subdir: relative, no `..`; volume ≤ 100), saves the file atomically, then applies: a volume
change goes to the player; a `library_path` change sends `SetLibraryRoot` and starts a
background rescan (the reply doesn't wait for it). `player.volume` only updates the in-memory
config (`note_volume`); it is saved by the next `settings.set` or by `flush` at shutdown.

## Running as a service
`contrib/yamp.service` is a systemd **user** unit (`ExecStart=%h/.cargo/bin/yamp --daemon`,
`Restart=on-failure`, ordered after PipeWire/PulseAudio). SIGTERM is the normal stop path.
Logs go to stdout; color codes are only used when stdout is a terminal, so the journal stays
clean.

## Config
File: `$XDG_CONFIG_HOME/yamp/config.toml` (fallback `~/.config`; relative XDG values are
ignored, per the XDG spec). Written with defaults on
first run. Fields (all optional):

| Field | Default |
|---|---|
| `library_path` | `$HOME/Music` |
| `bind` | `127.0.0.1` |
| `port` | `7373` |
| `db_path` | `$XDG_DATA_HOME/yamp/library.db` (fallback `~/.local/share`) |
| `volume` | `70` (0..=100) |
| `providers.ytdlp.subdir` | `downloads` (relative to `library_path`) |
| `providers.ytdlp.binary` | `auto` (`managed` / `path`; read at startup) |
| `lyrics.auto_fetch` | `true` (setting `lyrics_auto_fetch`) |
| `agent_instruction` | empty; built-in `/llms.txt` instructions |

On Windows, config uses `%APPDATA%\yamp\config.toml`, while data, state and daemon logs
use `%LOCALAPPDATA%\yamp`; the default library is `%USERPROFILE%\Music`. The daemon
handles Ctrl+C and console close/shutdown events on Windows as well as the portable
`daemon.shutdown` request. Child-process creation for provider dependencies is hidden
from the console.

## Agent instruction
`agent_instruction` is daemon-wide UTF-8 text served by `/llms.txt`. Empty or whitespace-only
content selects the built-in instruction. `settings.get` returns it and `settings.set`
normalizes an empty value back to the built-in behavior; the TUI edits it with its external
editor. OpenAPI remains generated and links to `/llms.txt` rather than embedding the text.

## Invariants / gotchas
- Unknown keys are rejected (`deny_unknown_fields`) so typos fail loudly.
- Empty paths mean "use the default"; a leading `~` is expanded to `$HOME`.
- `Config::save` writes atomically (temp file + rename); use it for settings changes.
- `Paths::from_vars` takes an env lookup closure so tests never touch the real environment.
