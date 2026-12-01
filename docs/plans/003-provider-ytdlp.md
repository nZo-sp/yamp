---
status: active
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
- [ ] 3. [L] Download: format selection per D11 (m4a, else mp3 via ffmpeg if present, else a clear error), output template into `<library>/<subdir>/`, `--newline --progress-template` parsing, cancellation on shutdown. On success: add the file to the library and emit `download_finished` + `library_changed`. Verify: progress parser tests on fixtures, a manual real download that plays afterwards.
- [ ] 4. [M] Proto methods + REST (`/providers`, `/providers/{name}/search`, `/downloads`) + WS events + index/OpenAPI entries. Verify: route tests with the fake provider; the index lists the new routes.
- [ ] 5. [S] Module docs and the README section on yt-dlp/ffmpeg requirements.

## Review notes
