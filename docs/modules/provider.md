# Module: yamp-provider

## Purpose
Download providers (D11) and the `ProviderManager` that runs download jobs. No library or
wire-format knowledge: a finished job reports its file path and the daemon adds it to the
library.

## Main files
- `crates/yamp-provider/src/lyrics/`: LRCLIB lyrics client (see *Lyrics*).
- `crates/yamp-provider/src/lib.rs`: `Provider` trait, `RemoteTrack`, `TrackMeta`, `Progress`, `Error`, `BoxFuture`.
- `crates/yamp-provider/src/manager.rs`: `ProviderManager`, `DownloadJob`, `JobState`,
  `Event`, `ProviderInfo`; tests (fake provider) in `manager_tests.rs`.

## Provider trait
`name()`, `available()`, `status() -> ProviderStatus` (default empty: `source`, `version`,
`js_runtime`, `ffmpeg: Option<bool>`, `message`, `installable`; may change at runtime),
`install(component, &watch::Sender<Progress>)` (default `Err(Invalid)`; dropping it cancels),
`search(query, limit)`, `download(track, dest_dir, &watch::Sender<Progress>) -> Download { path, meta: Option<TrackMeta> }`;
the manager stores both on the job.
Methods return `BoxFuture` so the trait stays dyn-compatible (`Arc<dyn Provider>`).
Dropping a `download` future must clean up (kill the child process).

## ProviderManager
`new(providers, dest_dir)`, cloneable. `providers()` (`ProviderInfo { name, available, status }`), `search(name, q, limit)`,
`download(name, id) -> DownloadJob` (needs a runtime), `jobs()` (oldest first),
`subscribe()`, `set_dest_dir`, `shutdown()`.
- Jobs: `Queued → Running → Done | Failed`. At most 2 run at once (fair semaphore, FIFO).
  A failed job has `error` (the message) and, when the provider returned
  `Error::Needs { component, .. }`, `needs = Some(component)` (spec 026 WMD8).
- `download` of a track that is already queued/running returns that job; so does one with
  a `Done` job whose file still exists (newest first, no event). Deleted file → new job.
- Track metadata comes from a cache of the last 500 search results; an unknown id gets
  `RemoteTrack::from_id` (title = id).
- `dest_dir` is read when the job is queued and created when it starts.
- Events: `Updated(job)` (queued, started, progress throttled to 1 per 250 ms),
  `Finished(job)` (with `path` and the provider's `meta`, if any), `Failed(job)` (with `error`). Each carries the full job.
- Keeps at most 100 finished jobs (oldest dropped). In memory only.
- Installs (spec 023, M8): `install(name, component) -> ProviderInfo` checks the component
  is in `status().installable` (else `Invalid`), spawns `Provider::install` and tracks one
  `Install { component, running, progress, error }` per provider (a running one is returned
  as is, whatever the component). `cancel_install(name)` aborts it (`error = "cancelled"`,
  no-op if none runs). Success removes the entry; failure keeps it until the next install.
  Each change emits `Event::ProviderChanged(ProviderInfo)` (progress throttled to 250 ms).
- `shutdown()` aborts all tasks (installs included) (dropping download futures), marks unfinished jobs failed
  ("cancelled") without events, and refuses new downloads.

## Daemon wiring
`yampd` registers `YtDlp::start(Setup::new(..))` at startup and exposes the manager through the
dispatcher (`providers.{list,search}`, `downloads.{list,add}`); manager events become
`download_progress` / `download_finished` / `download_failed` (see `yampd.md`). Error
mapping: `UnknownProvider` → `not_found`, `Unavailable` → `unavailable`, `Failed` →
`provider_failed` (502). User-facing requirements are in the README ("Downloads").

## Errors
`UnknownProvider(name)`, `Unavailable(name)` (provider not available or manager shut
down), `Invalid(msg)` (request the provider can't act on → `invalid_params`), `Failed(msg)`,
`Needs { component, message }` (failed for lack of an installable component; displays as
`message`, → `provider_failed`).

## yt-dlp provider (`ytdlp/`)
Name `ytdlp`. The executable in use (`Current { bin, source, version, message }`) sits
behind an `RwLock` and can change at runtime; `available()` = it has a version. A
search/download reads the path once when it starts. `YtDlp::detect()` /
`detect_with(bin, ffmpeg)` (tests, manual checks) probe one PATH executable; a missing or
broken yt-dlp gives `available() == false`, a missing ffmpeg gives `has_ffmpeg() == false`
(both logged at `warn`), never an error. `status()` reports source, version, JS runtime,
ffmpeg and the message.
All yt-dlp calls pass `--ignore-config` so a user config can't change formats or output.
- `ytdlp/binary.rs` (spec 023 M2, spec 026 WMD3): `BinarySetting` (`auto` default |
  `managed` | `path`, lowercase serde), `BinarySource` (`managed` | `path`), `Platform`
  (`current()`, `ytdlp_name()`), `managed_path(data_dir, platform)` =
  `<data_dir>/bin/yt-dlp[.exe]`, and `resolve(setting) -> Resolution { order }`, the same
  on every platform: `auto` → `[path, managed]`, `managed` → `[managed, path]`, `path` →
  `[path]`. `Resolution::select(usable)` picks the first usable source.
- `ytdlp/startup.rs` (spec 023 M7–M8, spec 026 WMD3–WMD5): `Setup { setting, path_bin,
  managed_bin, ffmpeg, js_runtimes, updater, ffmpeg_installer }`; `Setup::new(setting,
  data_dir)` = real commands (`yt-dlp`, `ffmpeg`, `JS_RUNTIMES` = deno, node, bun) and
  `Updater::new`. `YtDlp::start(setup) -> (Arc<YtDlp>, Option<JoinHandle>)`: probes PATH
  yt-dlp, the managed copy (only if it exists and the setting isn't `path`) and ffmpeg in
  parallel, JS runtimes in order (first that runs `--version` wins; detection only,
  nothing passed to yt-dlp), applies `resolve` and selects. **Startup never installs
  yt-dlp.** With nothing usable: message `yt-dlp not installed` (and `installable` lists
  `ytdlp`), `yt-dlp not installed (no managed build for this platform)`, or (setting
  `path`) `yt-dlp not found on PATH`. The `updater` is kept on `YtDlp` unless the setting
  is `path`. Only when the managed copy is **selected** does an update run, on a task
  holding a `Weak`: on success it re-probes the copy and selects the new version; on
  failure (or a copy that doesn't run) the current executable stays and the message gets
  the error plus `(keeping the installed copy)`. An unselected managed copy (PATH wins
  under `auto`) is left alone. Tests: `startup_tests.rs` (fake scripts, fake release
  server; Unix only). A working PATH ffmpeg wins, else a running managed copy gives
  `Ffmpeg::Managed(dir)`.
- `ytdlp/ffmpeg.rs` (M8, M10, M11): `ffmpeg_asset(os, arch)` (yt-dlp FFmpeg-Builds `latest`:
  linux64/linuxarm64 `.tar.xz`, win64/win32/winarm64 `.zip`; macOS → `None`).
  `FfmpegInstaller::install(progress)`: `checksums.sha256` → streams the archive to
  `bin/.<asset>.<pid>.part` (byte progress, SHA-256), then on a blocking thread unpacks
  `bin/ffmpeg[.exe]`, `bin/ffprobe[.exe]` (both required) and `LICENSE.txt` →
  `ffmpeg-LICENSE.txt` to `.part` files and renames them into place, ffmpeg last. Failures
  remove the parts and keep existing files. Cancelling during the download removes the
  archive; unpacking, once started, runs to the end. `zip` (deflate via zlib-rs), `tar`,
  `lzma-rust2` (pure Rust). Tests: `ffmpeg_tests.rs` (archives built in the test).
- `YtDlp` ffmpeg state: `Ffmpeg::{Missing, OnPath, Managed(dir)}` behind an `RwLock`;
  `Managed` adds `--ffmpeg-location <dir>`. `status().installable` lists `ytdlp` when no
  yt-dlp is usable and a yt-dlp updater exists, and `ffmpeg` when ffmpeg is missing and an
  installer exists; `install("ffmpeg")` installs, checks `ffmpeg -version`
  and switches to `Managed`. `install("ytdlp")` (spec 026 WMD7) runs
  `Updater::ensure_latest_with(progress)`, probes `--version` of the managed copy and
  selects it (`source = managed`, message cleared); `Invalid` if yt-dlp already works or
  there is no updater (no build, or setting `path`). The manager's `ProviderChanged`
  carries the now-available provider.
- `ytdlp/managed.rs` (M1–M4, M9): `Updater` keeps the managed copy at the latest stable
  release (`RELEASE_BASE_URL` = GitHub `releases/latest/download`). `asset_name(os, arch,
  musl)` / `current_asset()` map the platform to the standalone asset (`yt-dlp_linux`,
  `_linux_aarch64`, `_musllinux[_aarch64]`, `_macos`, `yt-dlp.exe`, `_x86.exe`,
  `_arm64.exe`; others → `None`, no managed copy). `ensure_latest_with(progress)` fetches
  `SHA2-256SUMS` (`parse_sums`), returns `UpToDate` if the local file's SHA-256 matches
  (no binary fetch, so no version parsing), else streams the asset to
  `bin/.<asset>.<pid>.part` while hashing and reporting byte progress, rejects a mismatch, sets mode 755 (Unix) and
  renames it over the target → `Installed` / `Updated`. Any failure, or dropping the
  future (cancel), removes the temp file (`TempFile` guard, shared with the ffmpeg
  installer) and keeps the old copy. `ensure_latest()` = the same without progress. Windows: the old `.exe` is first renamed to `<name>.old`
  (restored on failure, removed when possible) since a running exe can't be overwritten.
  `spawn()` runs it on a background task and logs the outcome (the daemon uses
  `YtDlp::start` instead). HTTP: 15 s connect, 60 s
  per-read timeout. Tests: `managed_tests.rs` (axum fake release); `cargo test -p
  yamp-provider real_managed -- --ignored --nocapture` installs the real release.
- `ytdlp/mod.rs`: `YtDlp`; `std_command()`/`command()`, the only builders of child
  processes (direct exec, stdin null, stdout/stderr piped, Windows `CREATE_NO_WINDOW`;
  `command()` adds `kill_on_drop`); `run()` helper (timeout; non-zero exit
  → `Failed("yt-dlp: <last stderr line>")`).
- `ytdlp/search.rs`: `yt-dlp --no-warnings -J --flat-playlist -- ytsearchN:<q>` (N clamped
  to 1..=50, 30 s timeout). Parsing is tolerant: only `id` is required; title falls back to
  the id, uploader = `uploader | channel | uploader_id`, duration (int or float seconds) →
  ms, url = `webpage_url | url`. Live/upcoming streams and nested playlists are skipped.
  Empty query → `Failed`.
- `ytdlp/download.rs` (D11): accepts only `[A-Za-z0-9_-]{1,64}` ids and always downloads
  `https://www.youtube.com/watch?v=<id>` into `-P <dest_dir>` with `-o "%(uploader)s -
  %(title)s [%(id)s].%(ext)s"`. With ffmpeg: `-f "bestaudio[ext=m4a]/bestaudio" -x
  --audio-format "m4a>m4a/mp3"` (m4a kept, anything else → mp3). Without: `-f
  bestaudio[ext=m4a]`; yt-dlp's "Requested format is not available" becomes a clear
  "no m4a ... ffmpeg not installed" `Error::Needs { component: "ffmpeg" }`. Windows also passes `--encoding utf-8`. The final path comes from `--print
  after_move:yamp-file %(filepath)s` and must exist. With ffmpeg only,
  `--embed-metadata` writes yt-dlp's own tags (it is a postprocessor; without ffmpeg the
  m4a carries none).
- Metadata + rename (M1, M3): `--print after_move:yamp-meta %(.{title,uploader,…})j` gives
  the raw fields as JSON → `resolve_meta` (fallback title: `track.title`) → the file is
  renamed to `file_name()`: `Artist - Title [id].ext` (or `Title [id].ext`), separators and
  Windows-invalid characters → `_`, control chars dropped, no leading `.`, trailing spaces
  or dots, and reserved Windows device names prefixed with `_`; `Artist - Title` is capped
  at 180 bytes on a char boundary. A missing/unparsable meta line → `meta: None`, no rename
  (warning). An existing target or a failed rename keeps yt-dlp's name (warning).
- Cancellation: yt-dlp runs in its own process group on Unix; Windows uses `taskkill /T`
  for the process tree. Dropping the future before it exits kills yt-dlp and ffmpeg; on
  drop or failure, this id's `*.part`, `*.part-Frag*` and `*.ytdl` files (names containing
  `[<id>]`) are removed.
- `ytdlp/meta.rs` (M1, M2): `RawMeta::from_json` (yt-dlp info fields; `artists` list
  joined when `artist` is missing) and `resolve_meta(raw, fallback_title) -> TrackMeta`.
  `track` present → title = track, artist = `artist` or the uploader. Else the video
  title is cleaned and split on the first ` - `/` – `/` — `/` -- `: artist = `artist`,
  else the left part, else the uploader (or channel) minus ` - Topic`/`VEVO`. Cleaning
  drops `()`/`[]`/`【】` groups containing a noise word (official, video, audio, lyrics,
  testo, visual(izer), hq, hd, 4k, remaster(ed), …) and a trailing unbracketed run of
  noise words/years only if it holds a marker (official, hq, hd, remastered, …), so
  `Video Games` survives. Surrounding quotes are removed. If cleaning empties the title,
  the raw title (then the fallback) is kept. Year: `release_year`, else `upload_date`
  `YYYY`. Tests: `meta_tests.rs` (title table).
- `ytdlp/progress.rs`: `--newline --progress --progress-template "download:yamp-progress
  <status> <downloaded> <total> <estimate> <speed> <eta>"` on stdout. `NA`, negative or
  non-numeric fields → `None`; total falls back to the estimate; percent capped at 100,
  `finished` = 100.
- Fixtures: `tests/fixtures/search_*.json` and `download_*.stdout` (one recorded, one odd each), and
  `fake-yt-dlp` (test stand-in that runs `$DEST/fake.sh` from the `-P` folder).
  Manual checks: `cargo test -p yamp-provider real_ -- --ignored --nocapture` (a real
  search, and a real download that is decoded afterwards).
- YouTube sometimes omits uploader fields in flat results; `uploader` is then `None`.

## Lyrics (`lyrics/`, spec 005)
`Lrclib::new(base_url)` / `Lrclib::default()` (`https://lrclib.net/api`), cloneable;
`lookup(&LyricsQuery { title, artist, album, duration_ms }) -> Result<LyricsResult>` with
`LyricsResult = Found { text, synced, needs_sync } | Instrumental | NotFound`. HTTP via `reqwest`
(rustls, 10 s timeout, `User-Agent: yamp/<version>`).
- With artist + duration: `GET /get` (`track_name`, `artist_name`, `duration` in whole
  seconds, `album_name` if known). A hit with lyrics or `instrumental` wins; 404 or an empty
  record → `GET /search` (`track_name`, `artist_name` if known).
- `best_hit`: hits within ±2 s of the song: synced > plain; then (artist known only) the
  synced hit with the closest duration, `needs_sync = true` (spec 008); then an
  instrumental hit within ±2 s. First hit per class. A hit without a duration counts as
  within range unless the search is title-only. Without an artist (title-only search) a
  hit must have a matching duration. `/get` hits are never `needs_sync`.
  No artist and no duration → `NotFound` without a request.
- `Err(Failed("lrclib: …"))` on network errors, timeouts, bad JSON and any non-404 HTTP
  error (incl. 429); callers must not record those as "checked".
- Tests: `lrclib_tests.rs` (best-hit table; local axum stub for get/search/errors);
  `cargo test -p yamp-provider real_lrclib -- --ignored --nocapture` hits the real service.
