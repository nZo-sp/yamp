---
status: active
spec: docs/specs/023-managed-ytdlp.md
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
- [ ] 4. [M] Add explicit ffmpeg opt-in download through the API and TUI,
  including progress, cancellation/error handling and tests.
- [ ] 5. [S] Update module docs, README and AGENTS index; run Unix tests and
  record platform packaging/licensing limitations.

## Review notes
