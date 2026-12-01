---
status: done
spec: docs/specs/001-yamp-v1.md
depends_on: [docs/plans/archive/002-daemon-api.md]
---
# Plan 003: Provider module and yt-dlp provider

## Scope
The `yamp-provider` crate (trait, manager, download jobs), the yt-dlp implementation and
its wiring into the dispatcher, REST, WS events and the agent index.

## Files / modules touched
- `crates/yamp-provider/`: `lib.rs` (Provider trait, RemoteTrack), `manager.rs` (registry, job queue), `ytdlp/{mod,search,download,progress}.rs`, `tests/fixtures/`
- `crates/yamp-proto/` (provider/download methods, DTOs, events)
- `crates/yampd/`: `dispatch.rs`, `http/routes.rs`, `index.rs`
- `docs/modules/provider.md`

## Tasks
- [x] 1. [M] `Provider` trait, `RemoteTrack`, `DownloadJob` (queued/running/done/failed + progress), `ProviderManager` with a registry, a concurrency limit of 2, in-memory job list and event emission. Verify: tests with a fake provider.
- [x] 2. [M] yt-dlp detection (`PATH`, version) and the `available` flag. Search runs `yt-dlp ytsearchN:<q> -J --flat-playlist` and parses the result tolerantly into `RemoteTrack`s. Verify: parser tests on recorded JSON fixtures plus a manual search.
- [x] 3. [L] Download: format selection per D11 (m4a, else mp3 via ffmpeg if present, else a clear error), output template into `<library>/<subdir>/`, `--newline --progress-template` parsing, cancellation on shutdown. On success: add the file to the library and emit `download_finished` + `library_changed`. Verify: progress parser tests on fixtures, a manual real download that plays afterwards.
- [x] 4. [M] Proto methods + REST (`/providers`, `/providers/{name}/search`, `/downloads`) + WS events + index/OpenAPI entries. Verify: route tests with the fake provider; the index lists the new routes.
- [x] 5. [S] Module docs and the README section on yt-dlp/ffmpeg requirements.

## Review notes
- Spec coverage: provider trait, manager (2 concurrent, in-memory jobs), yt-dlp detection,
  search, D11 downloads, progress, cancellation, REST/WS/index all match spec 001. Review
  fix: an empty search `q` is rejected as `invalid_params` instead of reaching yt-dlp.
- Additions beyond the spec: error code `provider_failed` (502); `download_finished`
  carries `{job, song}` and is sent after the rescan, so clients can queue the song at once.
- Known limits:
  - Every finished download rescans the whole library (serialized by the scan lock);
    slow on very large libraries.
  - If `library_path` changes while a job runs, the file lands outside the new library:
    the job's `path` is absolute and `song` is `null`.
  - A lag on the manager's event channel (unlikely: progress is throttled) drops a
    `Finished` event, so no rescan runs for it until the next one.
  - The WS `snapshot` has no download jobs: clients (plan 004) call `downloads.list` on
    connect and then follow `download_*` events.
  - Jobs are in memory only; a daemon restart forgets them and cancels running ones.
