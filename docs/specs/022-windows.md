# Spec 022: Windows support

Status: **draft** (2026-12-03; interview answers).

Touches `yamp`, `yampd`, `yamp-tui`, `yamp-provider`, CI and release
documentation.

## Problem

The yamp architecture is portable, but several Unix-specific process, signal,
path, editor, filename and test assumptions currently prevent a Windows build.
Windows users should be able to run the same single `yamp.exe` in auto,
daemon and TUI modes.

## Goals

1. Build and release an x86_64 Windows executable with the MSVC ABI and no
   separate Visual C++ runtime installation.
2. Make daemon startup, shutdown, configuration, TUI settings, editing,
   yt-dlp progress and downloaded filenames work on Windows.
3. Keep the existing auto mode: starting `yamp` attaches to an existing daemon
   or launches a detached daemon child, then runs the TUI. Do not add a
   Windows service or installer in this work.
4. Keep Unix behavior unchanged and cover Windows-specific behavior with
   conditional tests where practical.

## Decisions

| # | Decision | Why |
|---|---|---|
| W1 | Target Windows 11 and newer, x86_64 only, using `x86_64-pc-windows-msvc` with `+crt-static`. | Windows Terminal and current WASAPI/crossterm behavior are the supported baseline; avoiding ARM and legacy Windows keeps the first port focused. |
| W2 | GitHub Actions is the canonical release build; also document local cross-compilation with `cargo-xwin` or an MSVC-capable environment. | Releases are reproducible while contributors can validate changes without waiting for CI. |
| W3 | Release artifacts are zip archives containing `yamp.exe`, a short README/license bundle, and a SHA-256 checksum. | Windows users should receive one directly runnable binary with a verifiable download; no installer is required. |
| W4 | Windows Terminal is the supported terminal. Legacy conhost is best-effort and not a release gate. | Windows Terminal renders the TUI's block and LED glyphs reliably. |
| W5 | Auto mode remains the startup mechanism. The daemon child uses Windows detached/no-window/new-process-group creation flags and is not installed as a service. | The existing product model is one command that owns a daemon process for the TUI session; a service lifecycle is separate scope. |
| W6 | Configuration and TUI settings use `%APPDATA%\yamp`; data, state and daemon logs use `%LOCALAPPDATA%\yamp`; the default library is `%USERPROFILE%\Music`. | These are the per-user Windows locations corresponding to the current config/data/state/library split. |
| W7 | Windows shutdown listens for Ctrl+C and console close/shutdown events; the HTTP shutdown endpoint remains the portable stop path. | Windows has no SIGTERM/SIGHUP equivalent, while console and API shutdown both need graceful cleanup. |
| W8 | The default lyrics editor is `notepad`; an explicit editor command is launched through `cmd /C` on Windows and through `sh -c` on Unix. | The default editor exists on a baseline Windows install and preserves existing shell-command settings. |
| W9 | Downloaded names sanitize Windows separators and reserved characters, trim trailing spaces/dots, and avoid reserved device names, while retaining the existing Unix sanitization. | Files must be creatable on both filesystems without changing user-visible metadata more than necessary. |
| W10 | yt-dlp progress is decoded as UTF-8 and yt-dlp receives `--encoding utf-8` on Windows. | Python's console code page must not turn progress output into invalid filenames or unreadable text. |

## Behaviour

### Process lifecycle

`yamp` with no arguments probes and attaches to an existing daemon. If none
answers, it starts `current_exe --daemon` with stdin detached, daemon logs
redirected to the existing state log, and Windows detached-process,
new-process-group and no-console-window flags. The parent polls as today and
starts the TUI only after the daemon answers.

`--stop` continues to use HTTP and does not depend on Windows signals. A
daemon started in foreground mode exits gracefully on Ctrl+C or console close
/ shutdown. The existing `daemon.shutdown` path remains graceful and is used
by the owned TUI quit flow.

### User paths

On Windows, path resolution accepts the native environment variables above
instead of requiring `HOME` or XDG variables. Tests continue to inject an
environment lookup closure. Unix keeps its XDG behavior, including ignoring
relative XDG values.

### Compatibility and errors

The executable keeps the existing command-line modes and loopback HTTP
protocol. Missing Windows environment variables produce a clear startup error.
Windows-only behavior must not be emulated by checking the host OS at runtime
when a compile-time platform branch is more appropriate.

## Testing and release acceptance

- `cargo test --workspace` passes on Unix.
- A Windows CI job compiles and tests the workspace for the selected target.
- Windows unit tests cover path resolution, editor command selection,
  filename sanitization and process/signal-specific compilation branches.
- A manual Windows Terminal smoke test covers first-run config creation,
  auto-start/attach, playback, TUI quit, `--stop`, editing lyrics, and a
  download whose filename contains Windows-invalid characters.
- The release workflow emits the executable zip and checksum for the tagged
  version.

## Out of scope

- Windows service installation, scheduled tasks, Startup-folder integration or
  an installer.
- Windows ARM builds, Windows versions before 11, and legacy conhost quality.
- Bundling yt-dlp or ffmpeg; see `docs/intent/managed-ytdlp.md`.
- Changing the wire protocol, database schema, audio behavior or CLI surface.

## Risks

- Console close/shutdown delivery differs across terminal hosts; HTTP shutdown
  remains the reliable explicit path.
- Windows process creation flags and detached-child behavior need validation
  on a real Windows runner.
- The Windows filename rules can cause collisions after sanitization; existing
  deduplication and rename handling must be preserved.
- Some third-party crates may expose Windows compile issues not visible in
  Unix-only tests.
