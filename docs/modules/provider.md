# Module: yamp-provider

## Purpose
Download providers (D11) and the `ProviderManager` that runs download jobs. No library or
wire-format knowledge: a finished job reports its file path and the daemon adds it to the
library.

## Main files
- `crates/yamp-provider/src/lyrics/`: LRCLIB lyrics client (see *Lyrics*).
- `crates/yamp-provider/src/contract.rs`: external provider contract, protocol 1 (spec
  044): `Line<R>` (`result` | `progress` | `error`, tagged by `type`; `to_json`, `print`,
  `parse` → `None` for invalid lines), `InfoResult`, `SearchResult`/`Track`,
  `DownloadResult`/`Meta`, `UpdateResult`, `Progress`; `PROTOCOL`, `ENV_PROTOCOL`,
  `ENV_PROVIDER_DIR`. Optional fields are omitted when `None`; unknown fields are ignored.
  Public so Rust providers can depend on the crate. Tests: `contract_tests.rs`.
- `crates/yamp-provider/src/bin/yamp-provider-example.rs`: reference provider ("local
  folder": search = file names under `$YAMP_EXAMPLE_DIR`, ids = relative `/` paths,
  download = chunked copy with progress, aborts when stdin closes, update = no-op). The
  folder comes from a leading `--dir` (config `args`) or `$YAMP_EXAMPLE_DIR`. Test hooks
  (leading args): `--fault` (`error`, `exit`, `noresult`, `hang`, `garbage`, `protocol`,
  `outside`), `--delay-ms`. Not in release builds (they build
  `--package yamp` only). Tests: `tests/example_provider.rs` (runs the bin).
- `crates/yamp-provider/src/external/`: `ExternalProvider` (+ `ExternalConfig { name,
  command, args, provider_dir, info_timeout 15 s, search_timeout 60 s,
  cancel_grace 3 s }`). Unavailable ("not checked yet") until `refresh()` runs `info`;
  failure, timeout or protocol ≠ 1 → unavailable with the reason as message. `update`
  runs `update` then always `refresh()`. `process.rs` runs one operation: config args +
  subcommand, env `YAMP_PROTOCOL`/`YAMP_PROVIDER_DIR` (dir created), stdin/stdout/stderr
  piped, own process group on Unix, `CREATE_NO_WINDOW` on Windows plus a Job Object of
  its own (`job.rs`, spec 044 E10: `KILL_ON_JOB_CLOSE`, assigned right after spawn; if
  that fails, a warning and process-only kills). The job lives as long as the operation,
  so closing it stops anything the provider left running. Errors (prefixed
  `<name>: `): error line, else last non-empty stderr line on nonzero exit, else `exited
  with code N`; exit 0 without `result` fails. Dropping the operation (cancel, timeout)
  closes stdin, waits `cancel_grace` on a spawned task, then kills the group (`kill --
  -PGID`; Windows: `TerminateJobObject`) and removes the work folder. `download` passes
  the manager's work folder as `--work-dir` and returns the result path joined to it
  (the manager checks and moves it); a failed or cancelled download removes the folder
  once the process is gone. Meta trimmed, empty title → track title.
  Tests: `tests/external_provider.rs` (runs the example bin; `cancel_kills_the_providers_children`
  uses its `grandchild`/`heartbeat` hooks, on every OS). `job.rs` is the crate's only
  `unsafe` (module-level `allow(unsafe_code)`, `SAFETY` comments).
- `crates/yamp-provider/src/lib.rs`: `Provider` trait, `RemoteTrack`, `TrackMeta`, `Progress`, `Error`, `BoxFuture`.
- `crates/yamp-provider/src/workdir.rs`: per-download work folders (`create`,
  `check_inside`, `move_unique`, `RemoveOnDrop`), used by the manager.
- `crates/yamp-provider/src/manager.rs`: `ProviderManager`, `DownloadJob`, `JobState`,
  `Event`, `ProviderInfo`; tests (fake provider) in `manager_tests.rs`.

## Provider trait
`name()`, `available()`, `status() -> ProviderStatus` (default empty: `version`,
`message`; may change at runtime), `update(&watch::Sender<Progress>)` (default
`Err(Invalid)`; dropping it cancels),
`search(query, limit)`, `download(track, work_dir, &watch::Sender<Progress>) -> Download { path, meta: Option<TrackMeta> }`;
`work_dir` is a fresh empty folder outside the library and `path` must be a file inside
it; the manager moves it and stores the final path and `meta` on the job.
Methods return `BoxFuture` so the trait stays dyn-compatible (`Arc<dyn Provider>`).
Dropping a `download` future must clean up (kill the child process).

## ProviderManager
`new(providers, dest_dir, work_root)`, cloneable. `providers()` (`ProviderInfo { name, available, status }`), `search(name, q, limit)`,
`download(name, id) -> DownloadJob` (needs a runtime), `jobs()` (oldest first),
`subscribe()`, `set_dest_dir`, `shutdown()`.
- Jobs: `Queued → Running → Done | Failed`. At most 2 run at once (fair semaphore, FIFO).
  A failed job has `error` (the message).
- `download` of a track that is already queued/running returns that job; so does one with
  a `Done` job whose file still exists (newest first, no event). Deleted file → new job.
- Track metadata comes from a cache of the last 500 search results; an unknown id gets
  `RemoteTrack::from_id` (title = id).
- `dest_dir` is read when the job is queued and created when it starts.
- Work folders: each running job gets `<work_root>/<provider>-<pid>-<n>` (all providers,
  embedded or external), so partial and temporary files never land in the library where
  a scan would pick them up. On success the result must be a file inside it
  (canonicalized; else the job fails with `<provider>: result path is not inside the
  work folder`); it is moved to `dest_dir` with ` (2)`, ` (3)`... on conflict (copy +
  remove across file systems). The folder is removed when the job ends, fails or is
  cancelled.
- Events: `Updated(job)` (queued, started, progress throttled to 1 per 250 ms),
  `Finished(job)` (with `path` and the provider's `meta`, if any), `Failed(job)` (with `error`). Each carries the full job.
- Keeps at most 100 finished jobs (oldest dropped). In memory only.
- Updates (spec 044): `update(name) -> ProviderInfo` spawns `Provider::update` and tracks
  one `Update { running, progress, error }` per provider (`ProviderInfo.update`); a
  running one is returned as is. Unavailable providers can update. Success removes the
  entry; failure keeps it (with the last progress) until the next update. Each change
  emits `Event::ProviderChanged(ProviderInfo)` (progress throttled to 250 ms). Updates
  can't be cancelled. `notify_changed(name)` emits `ProviderChanged` for a change made
  outside the manager (the daemon calls it after an external provider's first `info`).
- `shutdown()` aborts all tasks (updates included; a running update gets `error = "cancelled"`) (dropping download futures), marks unfinished jobs failed
  ("cancelled") without events, and refuses new downloads.

## Daemon wiring
`yampd` registers the build's embedded providers (`Extras`, see `yampd.md`) plus one
`ExternalProvider` per `[[providers]]` config entry at startup; the public build has no
provider of its own. It exposes the manager through the dispatcher
(`providers.{list,search,update}`, `downloads.{list,add}`); manager events become
`download_progress` / `download_finished` / `download_failed` (see `yampd.md`). Error
mapping: `UnknownProvider` → `not_found`, `Unavailable` → `unavailable`, `Failed` →
`provider_failed` (502). User-facing requirements are in the README ("Downloads").

## Errors
`UnknownProvider(name)`, `Unavailable(name)` (provider not available or manager shut
down), `Invalid(msg)` (request the provider can't act on → `invalid_params`), `Failed(msg)`.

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
