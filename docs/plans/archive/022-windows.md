---
status: done
spec: removed; implemented behavior is documented in the module docs
depends_on: [docs/plans/archive/023-managed-ytdlp.md]
---
# Plan 022: Windows support

## Scope

Implement the Windows 11+/x86_64 support in spec 022, including native
per-user paths, detached auto-start, graceful console shutdown, editor and
filename portability, yt-dlp progress decoding, Windows-safe tests, and CI
release artifacts.

## Files / modules touched

- `crates/yamp/src/auto.rs`: Windows detached child creation.
- `crates/yampd/src/{config,lib}.rs`: Windows paths and console shutdown.
- `crates/yamp-tui/src/{settings,editor}.rs`: Windows TUI config path and editor.
- `crates/yamp-provider/src/ytdlp/{progress,download}.rs`: UTF-8 progress and
  Windows filename rules.
- `crates/yampd/src/{testutil.rs,scan.rs}` and related tests: conditional
  Unix-only helpers/tests and portable temporary paths.
- `.github/workflows/` and release documentation: Windows build/test and zip
  checksum artifact; local cross-build instructions.
- `docs/modules/{yamp,yampd,provider,tui}.md`, `README` and `AGENTS.md`.

## Tasks

- [x] 1. [M] Add platform-aware path resolution for daemon and TUI config:
  `%APPDATA%`, `%LOCALAPPDATA%`, `%USERPROFILE%`, with injected-environment
  tests and unchanged XDG behavior on Unix.
- [x] 2. [M] Port auto-start and daemon shutdown: Windows process creation
  flags, Ctrl+C/console close handling, and compile/test coverage while
  preserving Unix signal behavior.
- [x] 3. [M] Port TUI editing and yt-dlp progress: `notepad`/`cmd /C` editor
  selection and UTF-8 progress decoding plus Windows encoding argument.
- [x] 4. [M] Make downloaded filenames valid and stable on Windows, including
  invalid characters, trailing dots/spaces and reserved device names; add
  focused tests.
- [x] 5. [S] Gate Unix-only test helpers and assumptions (`symlink`,
  `PermissionsExt`, `/tmp`) and make the remaining tests compile on Windows.
- [x] 6. [M] Add Windows CI for x86_64 MSVC, configure static CRT, and produce
  tagged zip/checksum artifacts; document local `cargo-xwin`/MSVC builds.
- [x] 7. [S] Run the Windows Terminal smoke test, update module docs/README and
  AGENTS index, then record any remaining limitations.

## Review notes

The managed yt-dlp prerequisite is complete. GitHub Actions is available for
the Windows/Linux release workflow in Task 6. Windows build and Windows
Terminal smoke testing were completed successfully. README, module
documentation, and the AGENTS index were updated. No remaining limitations
were identified beyond the scope recorded in spec 022.
