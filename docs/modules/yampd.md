# Module: yampd (daemon library)

## Purpose
The daemon, run by `yamp --daemon` (see `yamp.md`): loads the config, sets up logging,
hosts the services and the dispatcher that every API call goes through.

## Main files
- `crates/yampd/src/lib.rs`: `run_daemon_with(dev_play, watch_parent, extras)` /
  `run_daemon` (no extras) (tracing setup: `RUST_LOG`, default
  `info`, ANSI only on a TTY; current-thread tokio runtime; `run()`; graceful shutdown on
  SIGINT/SIGTERM/Windows console events/`daemon.shutdown`; SIGHUP ignored on Unix),
  `client_addr()` (config `bind:port`,
  unspecified bind → loopback) and `daemon_log_path()` (`Paths::state_dir/daemon.log`).
  Embedding (spec 044): `Extras { providers: Vec<EmbeddedProvider> }` (default empty),
  `EmbeddedProvider::new(name, factory)` where the factory is an async
  `FnOnce(ProviderEnv) -> Arc<dyn Provider>` called once at startup, `ProviderEnv { dir }`
  = `<data_dir>/providers/<name>` (created first).
- `crates/yampd/src/config.rs`: `Paths` (per-platform resolution of the config file, data, state and music dirs) and `Config` (TOML;
  `downloads.subdir`, `providers: Vec<ProviderEntry>`, `recorder`, `agent_instruction`).
- `crates/yampd/src/settings.rs`: `SettingsStore` (live config, `settings.set`, saving).
- `crates/yampd/src/http/`: HTTP server (see `api.md`).
- `crates/yampd/src/dispatch.rs`: `Dispatcher` (D2) and player/library → proto conversions;
  tests in `dispatch_tests.rs`.
- `crates/yampd/src/media.rs`: OS media session bridge (spec 028, see *Media session*);
  tests in `media_tests.rs`.
- `crates/yampd/src/song_file.rs`: song file removal on delete (spec 034): `remove(root,
  rel_path, trash)` → `Trashed` | `Renamed {rel_path, reason}`; `os_trash` (`trash` crate).
- `crates/yampd/src/eq.rs`: `EqRuntime` (see *Equalizer*), curve/target conversions
  between proto, library and audio, `checked_curve` (D2 ranges via `EqCurve::validate`).
- `crates/yampd/src/lyrics.rs`: lyrics lookups (child module of `dispatch`, see *Lyrics*).

## Startup
1. Open the DB at `db_path`, move it to the library thread (`LibraryHandle`).
2. Build the LRCLIB client (`Lrclib::default()`) and the providers (`start_providers`):
   embedded providers first (name valid and unused, folder created, factory awaited, the
   provider's `name()` must match), then one `ExternalProvider`
   per `[[providers]]` entry (provider dir `<data_dir>/providers/<name>`). A name taken
   twice fails startup. The `ProviderManager` gets the downloads folder
   (`Config::downloads_dir()` = `library_path/downloads.subdir`) and the work root
   `<data_dir>/work`, where every download runs in its own folder.
   Embedded providers then start `ProviderManager::update` at once; in the background,
   each external provider runs `info` (`refresh`, then `notify_changed` →
   `provider_changed`) and, with `auto_update`, `update`.
3. Start the player on cpal; if no device opens, warn and use a null output (48 kHz stereo).
4. Start the media session (`media::start`; unavailable → warning, daemon goes on).
   Recover recording sessions left open by a crash (`SessionStore::recover` on
   `data_dir/recordings`). Build the `Dispatcher` (with the recorder on `CpalBackend`), bind `bind:port` (fails fast if busy) and spawn the HTTP server
   (see `api.md`), then run `Dispatcher::rescan` in the background.
5. `--dev-play`: once the scan is done, send `Play` (whole library shuffled). Player events are logged at `debug`,
   errors at `warn` (`RUST_LOG=debug` to follow playback).
6. On SIGINT/SIGTERM, Windows console events, `daemon.shutdown`, or (with `watch_parent`,
   spec 025) EOF/error on stdin: a `parent-watch` thread reads stdin and discards data;
   the parent `yamp` holds the pipe's write end, so the OS closes it however the parent
   ends (logged `parent process gone`). Then: stop accepting HTTP, clear/unregister the
   media session (≤ 1 s), cancel downloads (`ProviderManager::shutdown`), stop a running recording (final WAV header,
   session `stopped`), send `Stop` (2 s timeout), wait ≤ 1 s for open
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
- `providers.list` → `[ProviderInfo]` (version and message from the provider's
  `ProviderStatus`, the running or last failed update as `update`); `providers.update
  {name}` starts `ProviderManager::update` → `ProviderInfo`; manager `ProviderChanged` → `provider_changed` event; `providers.search` (limit default 10) →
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
- `library.delete_song(s)` (spec 034): under the scan mutex. Looks the songs up (unknown →
  `failed`), sends `RemoveSongs` to the player, then per song on a blocking thread: a
  `missing` song has no file step; otherwise the canonical file must be inside the library
  root, goes to the OS trash, or on a trash error is renamed to `<name>.yamp-deleted`
  (`<name>.N.yamp-deleted` on collision; logged at `warn`). If the rename fails too, the
  song goes to `failed` with both errors and keeps its row. Then one library delete per
  song. `renamed` lists deleted songs that took the rename path. Emits `library_changed`
  if anything was deleted. Tests replace the trash with `set_trash` (testutil removes the
  file), so they never touch the user's trash. On Windows the `trash` crate uses COM
  (`IFileOperation`) on the `spawn_blocking` thread; that the files reach the Recycle Bin
  is not yet verified by hand.
  Then re-reads the link's stored ids and, if `playlists.list` changed (DB cascade),
  emits `playlists_changed` and a `queue_changed` with the new `dirty` (see *Playlists*).
- `rescan()`: one at a time (mutex), on a **second** `Library` connection in
  `spawn_blocking`, so the library thread and the player stay responsive (WAL; other writers
  wait up to the 5 s busy timeout). Emits `library_changed` only if the scan changed something.
- `status()`, `queue()`, `snapshot()` are public for the WS layer.
- `daemon.info` → `DaemonInfo {name: "yamp", version, pid}`. `daemon.shutdown` replies `{}`
  and fires the shutdown `Notify` 100 ms later; `shutdown_requested()` resolves on it (also
  if it fired before the call).
- Error mapping: `InvalidTag`/`InvalidEdit`/`InvalidEq`/`InvalidPlaylist` → `invalid_params`, `Meta` → `internal`,
  `SongNotFound`/`PlaylistNotFound` → `not_found`, `NameTaken` → `name_taken`,
  `NoMatch` → `no_match`, `EmptyLibrary` → `empty_library`, closed services → `unavailable`.

## Playlists (spec 050)
`crates/yampd/src/playlists.rs` (child module of `dispatch`). `Inner.link:
Mutex<Option<Link {id, name, ids}>>` is the queue's playlist link, in memory only (gone
after a restart, like the queue). `queue_link(queue_ids)` turns it into `QueueLink`, with
`dirty = queue ids != link.ids` (D8); `queue_dto`, `snapshot` and the player-event bridge
(`QueueChanged`) all fill `Queue.playlist` through it. `Snapshot.playlists` =
`playlists.list`.
- `playlists.open`: empty playlist → `invalid_params`. Sets the link **before** sending
  `Replace`, so the bridged `queue_changed` carries it (restored if `Replace` fails). If the
  queue already held the same ids the player emits nothing, so the daemon sends
  `queue_changed` itself.
- `playlists.append`: `Enqueue {Songs(ids), End}` (missing songs included, D9); link
  untouched. Empty playlist → `invalid_params`.
- `playlists.save {name?}`: empty queue → `invalid_params`. `name` → `create_playlist`;
  none → `set_playlist_songs` on the linked id (unlinked → `invalid_params`). Either way
  links the queue to the result, emits `playlists_changed` then `queue_changed`.
- `playlists.rename`: emits `playlists_changed`; if linked, updates `link.name` and emits
  `queue_changed`. `playlists.delete` replies `{}`, emits `playlists_changed`; deleting the
  linked one drops the link and emits `queue_changed`.
- `queue.clear` drops the link before `Clear`; if the queue was already empty (no player
  event) and it was linked, the daemon sends `queue_changed` itself.
- Other queue edits keep the link (D4). Link-only changes never go through the player.

## Equalizer (specs 038, 039)
`EqRuntime` (one `Arc`, created before the player) is shared by the player's resolver and
the `Dispatcher`. It holds the song last resolved, the `active` target, the preview
(`owner` connection + unsaved curve) and a `Notify` for changes.
- **Resolver** (`EqRuntime::resolver(library)`, in `PlayerConfig.eq`): reads `eq_state`
  and `eq_resolve(song)` (default when no song) on the library thread; a load ends any
  preview; records `song`/`active`; plays the preview curve if any, else the profile.
  `enabled = false` → curve `None` (a preview is heard only while enabled). A library
  error → EQ off with a warning.
- **Dispatch**: `eq.save` checks the curve, saves, ends the preview; `eq.delete` (missing
  → `not_found`, default → `invalid_params`); a genre target on either → `invalid_params`; `eq.reorder`, `eq.set`, `eq.preview`
  (from `ws.rs`) all end in `eq_refresh`: `Command::RefreshEq`, `changed()`, return the
  new `EqState` (`eq_state()`: profiles with the song DTO for song targets, switches,
  `active`, `preview`, `player.eq_headroom_db()`, and every preset in `EQ_PRESETS` with
  `overridden` = a tag profile of that name exists). A tag edit or a metadata
  edit (`library.update_song`) of the loaded song, and a rescan that changed anything
  while a song is loaded, send `RefreshEq` (its genre preset may change). Metadata edits, song deletes and rescans that changed something call
  `changed()` (song profiles show or lose their song). The player's `EqHeadroomChanged`
  (volume with loudness on, curve) also calls `changed()`.
- **`eq_bridge`** task (weak ref): on each `changed()` it builds `EqState` and emits
  `eq_changed` only if it differs from the last one sent. Track changes reach it through
  the resolver's `changed()` when `active` or the preview changed.
- `snapshot()` includes `eq` and `recorder` (the recorder status).

## Recorder (spec 047)
- `crates/yampd/src/recorder.rs`: the `recorder.*` handlers (`Dispatcher::recorder_*`),
  wire mapping, `rec_err` (`AlreadyRecording`/`NotRecording`/`SessionBusy` → 409,
  `NoSuchSource` → 404, `NoSuchSession` → `not_found`, capture failure → `unavailable`) and
  `event_sink`: recorder events go straight into the broadcast channel from the recorder's
  threads (`recorder_state`, `recorder_level` with peaks on the spectrum u8 scale via
  `yamp_audio::spectrum::level`).
- Recorder calls block (file I/O, joining the capture thread): run on `spawn_blocking`.
- Default source: `recorder.source` from the config if it is still listed, else the
  backend default (loopback of the default output). `recorder.start` saves the source it
  used (`SettingsStore::remember_recorder_source`).
- `recorder.update` (not while recording: `session_busy`): name trimmed, not empty;
  segments must have `start < end`, end within the duration, be in order and not overlap;
  empty strings/tags are dropped. Tags are not validated against the library tag rules
  here (that happens on save, plan 047 part 3).
- Sessions live in `data_dir/recordings`; tests use `dir/recordings` and
  `yamp_recorder::recorder::fake::FakeBackend` (`TestDaemon.capture`).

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
`agent_instruction`, `reserve_db`, read-only `bind`/`port`, and the provider fields
(spec 044 E11): `providers` (saved), `providers_started` and `providers_editable`, both
fixed at `SettingsStore::new` from the started config (`bind.is_loopback()`), and
`providers_restart` (saved ≠ started). `settings.set providers` replaces the saved list:
`forbidden` unless editable, `invalid_params` for a name in `with_embedded` (the
`Extras` providers' names, set in `run`), name and command trimmed, then the shared
`Config::validate` (name rules, unique, non-empty command). Nothing reloads: the running
providers stay until a restart.
`settings.set` validates (library path: absolute after `~` expansion and an existing dir;
subdir: relative, no `..`; volume ≤ 100; reserve 0..=12), saves the file atomically, then
applies: a volume change goes to the player; a `reserve_db` change sends `SetReserve`; a `library_path` change sends `SetLibraryRoot` and starts a
background rescan (the reply doesn't wait for it). `player.volume` only updates the in-memory
config (`note_volume`); it is saved by the next `settings.set` or by `flush` at shutdown.

## Running as a service
`contrib/yamp.service` is a systemd **user** unit (`ExecStart=%h/.cargo/bin/yamp --daemon`,
`Restart=on-failure`, ordered after PipeWire/PulseAudio). SIGTERM is the normal stop path.
Logs go to stdout; color codes are only used when stdout is a terminal, so the journal stays
clean.

## Release builds
`.github/workflows/ci.yml` runs on a `v*` tag push (and manual dispatch, which skips
publishing). `windows-release` builds `yamp.exe` with a static CRT; `linux-release` runs
`contrib/linux-release.sh <tag>`; `macos-release` (`macos-latest`, arm64) runs
`contrib/macos-release.sh <tag>`; `publish` waits for all three, collects the artifacts
and creates the GitHub release. No tests run in CI.

All archives ship `LICENSE` and `THIRD-PARTY-LICENSES.txt`, the license notices of every
crate linked into the binary (required by MIT/Apache/BSD; MPL-2.0 crates such as
symphonia also need their source location). It is generated at packaging time by
`cargo about generate --locked -o … contrib/about.hbs`, configured by `about.toml` (targets,
accepted licenses; the three release targets). A dependency under a license not in `accepted` fails the release:
check it and add it there. CI installs `cargo-about` with `taiki-e/install-action`.

`contrib/linux-release.sh` builds with `cargo zigbuild` for
`x86_64-unknown-linux-gnu.2.28`, linking with `--allow-shlib-undefined` (the build host's
`libasound.so` references newer glibc symbols that are libasound's own). It then fails
unless the binary's NEEDED libraries are only libasound/glibc ones and no `GLIBC_`
version is above 2.28 (`--check <binary>` runs just this check). Output:
`yamp-<tag>-linux-x86_64.tar.gz` (`yamp`, `README.md`, `LICENSE`,
`THIRD-PARTY-LICENSES.txt`, `yamp.service`) + `.sha256`. Custom builds (spec 044) set
`YAMP_MANIFEST` (Cargo.toml to build and run `cargo about` on), `YAMP_PACKAGE` (default
`yamp`; its binary must be named `yamp`) and `YAMP_ARCHIVE` (name prefix, default
`yamp`); README, LICENSE, `yamp.service`, `about.toml` and the template still come from
this repo.
Locally it runs in `ghcr.io/rust-cross/cargo-zigbuild` with `libasound2-dev pkg-config`
and `cargo-about` (`cargo install cargo-about --locked --features cli`).
A static (musl) build is ruled out: ALSA's PipeWire/Pulse plugins are loaded with `dlopen`.

`contrib/macos-release.sh <tag> [binary]` (spec 048 D2) builds `aarch64-apple-darwin`
(needs a macOS host) or, given a binary, only packages it (dry runs on Linux). Output:
`yamp-<tag>-macos-aarch64.tar.gz` (`yamp`, `README.md`, `LICENSE`,
`THIRD-PARTY-LICENSES.txt`) + `.sha256` (`shasum -a 256`); root-owned entries with bsdtar
or GNU tar. Unsigned: the README tells users to clear the quarantine flag. The job has
not run on GitHub yet (plan 048 task 8).
CI pins zig 0.16.0 (`mlugg/setup-zig`) and installs `cargo-zigbuild` with
`taiki-e/install-action`. The Linux job has not run on GitHub yet: trigger it by hand
(*Actions → CI → Run workflow*) before the next tag; `publish` first runs on the next
`v*` tag.

## Config
File: `$XDG_CONFIG_HOME/yamp/config.toml` (fallback `~/.config`; relative XDG values are
ignored, per the XDG spec). Written with defaults on
first run. An old `[providers.<name>]` table fails parsing with a hint about the new
format. Fields (all optional):

| Field | Default |
|---|---|
| `library_path` | `$HOME/Music` |
| `bind` | `127.0.0.1` |
| `port` | `7373` |
| `db_path` | `$XDG_DATA_HOME/yamp/library.db` (fallback `~/.local/share`) |
| `volume` | `70` (0..=100) |
| `audio.reserve_db` | `6.0` (0..=12; EQ level reserve, spec 045; `settings.set reserve_db` applies it live) |
| `downloads.subdir` | `downloads` (relative to `library_path`; setting `downloads_subdir`) |
| `[[providers]]` | none (downloads disabled). Each: `name` (`[a-z0-9_-]+`, unique), `command` (absolute path or bare name in `PATH`), `args` (`[]`), `auto_update` (`true`); read at startup |
| `lyrics.auto_fetch` | `true` (setting `lyrics_auto_fetch`) |
| `recorder.source` | absent (last source recorded from; written by `recorder.start`) |
| `recorder.subdir` | `recordings` (relative to `library_path`, no `..`; where saved recordings go) |
| `agent_instruction` | empty; built-in `/llms.txt` instructions |

On Windows, config uses `%APPDATA%\yamp\config.toml`, while data, state and daemon logs
use `%LOCALAPPDATA%\yamp`; the default library is `%USERPROFILE%\Music`. On macOS (spec
048 D1) config, data and state are all `~/Library/Application Support/yamp` (`XDG_*`
ignored; `Paths::macos(home)`, pure and tested on every host); the library is `~/Music`. The daemon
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
