---
status: done
spec: removed; implemented behavior is documented in docs/modules/provider.md
depends_on: []
---
# Plan 023: Managed yt-dlp

## Scope

Implement spec 023 so yamp can manage stable yt-dlp releases, select managed
or PATH executables, detect JS/ffmpeg dependencies, and provide an explicit
ffmpeg opt-in flow.

## Files / modules touched

- `crates/yamp-provider/src/ytdlp/`: executable resolution, managed binary
  download/update, checksum verification and dependency detection.
- `crates/yamp-provider/src/manager.rs`: lifecycle, status and fallback.
- `crates/yampd/src/{config,dispatch,lib}.rs`: setting, startup path and
  provider status/action plumbing.
- `crates/yamp-proto/src/`: provider status and optional ffmpeg action DTOs.
- `crates/yamp-tui/src/{views/download,app}.rs`: status, opt-in prompt and
  progress/error display.
- `docs/modules/{provider,proto,yampd,tui}.md`, README and `AGENTS.md`.

## Tasks

- [x] 1. [M] Add managed binary paths, `binary` configuration validation and
  platform-aware source resolution: Unix PATH-first/no managed download when
  installed, Windows managed-first, with unit tests.
- [x] 2. [L] Implement release download, checksum verification, atomic
  install/update and a background update task (`Updater::spawn`) with fake
  HTTP/filesystem tests.
- [x] 3. [L] Wire resolution and the startup update into the daemon (provider
  switches to the managed copy once installed), add PATH fallback and
  dependency detection for yt-dlp, JS runtime and ffmpeg; expose provider
  status.
- [x] 4. [L] Backend for the explicit ffmpeg opt-in (M10, M11): installer for
  the yt-dlp FFmpeg-Builds archive (checksum, zip / tar.xz extraction of
  `ffmpeg` + `ffprobe` + licence into `<data_dir>/bin`), managed-ffmpeg
  detection at startup and `--ffmpeg-location`, `Provider::install` and
  manager install tracking (progress, cancel, shutdown), `installable` and
  `install` in provider status, `providers.install` /
  `providers.install_cancel` methods + HTTP routes, `provider_changed` event;
  tests with a fake release.
- [x] 5. [M] TUI: show provider status in the download view, offer the ffmpeg
  opt-in when `installable` lists it, show progress/errors and allow cancel.
- [x] 6. [S] Update module docs, README and AGENTS index; run Unix tests and
  record platform packaging/licensing limitations.

## Decisions during the plan

- 2026-12-03 (user): ffmpeg comes from the `latest` release of
  `yt-dlp/FFmpeg-Builds` (Linux x64/arm64, Windows x64/x86/arm64; no macOS
  build, so no opt-in there); archives are extracted with Rust crates (`zip`,
  `tar`, `lzma-rust2`). Recorded as M10/M11 in the spec. Task 4 (was [M])
  split into tasks 4 [L] and 5 [M].

## Review notes
