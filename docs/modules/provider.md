# Module: yamp-provider

## Purpose
Download providers (D11) and the `ProviderManager` that runs download jobs. No library or
wire-format knowledge: a finished job reports its file path and the daemon adds it to the
library.

## Main files
- `crates/yamp-provider/src/lib.rs`: `Provider` trait, `RemoteTrack`, `Progress`, `Error`, `BoxFuture`.
- `crates/yamp-provider/src/manager.rs`: `ProviderManager`, `DownloadJob`, `JobState`,
  `Event`, `ProviderInfo`; tests (fake provider) in `manager_tests.rs`.

## Provider trait
`name()`, `available()`, `search(query, limit)`, `download(track, dest_dir, &watch::Sender<Progress>) -> PathBuf`.
Methods return `BoxFuture` so the trait stays dyn-compatible (`Arc<dyn Provider>`).
Dropping a `download` future must clean up (kill the child process).

## ProviderManager
`new(providers, dest_dir)`, cloneable. `providers()`, `search(name, q, limit)`,
`download(name, id) -> DownloadJob` (needs a runtime), `jobs()` (oldest first),
`subscribe()`, `set_dest_dir`, `shutdown()`.
- Jobs: `Queued → Running → Done | Failed`. At most 2 run at once (fair semaphore, FIFO).
- `download` of a track that is already queued/running returns that job.
- Track metadata comes from a cache of the last 500 search results; an unknown id gets
  `RemoteTrack::from_id` (title = id).
- `dest_dir` is read when the job is queued and created when it starts.
- Events: `Updated(job)` (queued, started, progress throttled to 1 per 250 ms),
  `Finished(job)` (with `path`), `Failed(job)` (with `error`). Each carries the full job.
- Keeps at most 100 finished jobs (oldest dropped). In memory only.
- `shutdown()` aborts all tasks (dropping download futures), marks unfinished jobs failed
  ("cancelled") without events, and refuses new downloads.

## Errors
`UnknownProvider(name)`, `Unavailable(name)` (provider not available or manager shut
down), `Failed(msg)`.

## yt-dlp provider (`ytdlp/`)
Name `ytdlp`. `YtDlp::detect()` runs `yt-dlp --version` (10 s timeout) at startup; a
missing or broken binary gives `available() == false` (logged at `warn`), never an error.
- `ytdlp/mod.rs`: `YtDlp`, `run()` helper (child with `kill_on_drop`, timeout; non-zero exit
  → `Failed("yt-dlp: <last stderr line>")`).
- `ytdlp/search.rs`: `yt-dlp --no-warnings -J --flat-playlist -- ytsearchN:<q>` (N clamped
  to 1..=50, 30 s timeout). Parsing is tolerant: only `id` is required; title falls back to
  the id, uploader = `uploader | channel | uploader_id`, duration (int or float seconds) →
  ms, url = `webpage_url | url`. Live/upcoming streams and nested playlists are skipped.
  Empty query → `Failed`.
- Fixtures: `tests/fixtures/search_*.json` (one recorded, one hand-made odd cases).
  `cargo test -p yamp-provider real_search -- --ignored` searches for real.
- YouTube sometimes omits uploader fields in flat results; `uploader` is then `None`.
