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
