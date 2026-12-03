# Intent: Windows support

Status: **specced** (2026-12-03). See `docs/specs/022-windows.md` and
`docs/plans/022-windows.md`.
Related: `docs/intent/managed-ytdlp.md` (yt-dlp on Windows comes from there).

## Idea
Ship `yamp` as a single `yamp.exe` that works on Windows (daemon, TUI, auto start/attach).

## Already found (code read, 2026-12-02; not compiled for Windows yet)
The architecture is portable: cpal (WASAPI), crossterm, TCP loopback between TUI and daemon,
bundled SQLite, library `rel_path`s are already `/`-separated. Unix-only spots to fix:

1. `crates/yamp/src/auto.rs` `spawn_detached`: `process_group(0)` is Unix-only. Windows:
   `creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW)`.
2. `crates/yampd/src/lib.rs` `shutdown_signal`: `tokio::signal::unix` (SIGTERM/SIGHUP).
   Windows: `ctrl_c` + `tokio::signal::windows::ctrl_close` / `ctrl_shutdown`.
   `yamp --stop` is HTTP and already portable.
3. Paths: `yampd/src/config.rs` and `yamp-tui/src/settings.rs` need `HOME` + XDG. Windows:
   `%APPDATA%\yamp` (config), `%LOCALAPPDATA%\yamp` (data/state/logs),
   `%USERPROFILE%\Music` (library).
4. `yamp-provider/src/ytdlp/progress.rs`: `OsStringExt::from_vec` is Unix-only. Decode UTF-8
   and pass `--encoding utf-8` to yt-dlp (Windows Python otherwise uses the console code page).
5. `yamp-tui/src/editor.rs`: `sh -c` with `vi` default. Windows: `cmd /C`, default `notepad`.
6. `yamp-provider/src/ytdlp/download.rs` `file_name`: only strips `/` and control chars.
   Also replace `<>:"\|?*\`, trim trailing dots/spaces, avoid reserved names (`CON`, `NUL`, ...).
7. Tests: `cfg(unix)` for `scan.rs` symlink test, `testutil.rs` `PermissionsExt`, `/tmp` paths.

## Notes
- Build: `x86_64-pc-windows-msvc` with `+crt-static` (no VC runtime needed); Windows CI job
  or `cargo-xwin` from Linux. No Windows target/cross-compiler on the dev machine yet.
- Legacy conhost may render block/LED glyphs poorly; Windows Terminal is fine.
- Renaming/tagging a playing file should work (Rust opens with `FILE_SHARE_DELETE`); verify.

## Decisions made in spec 022
- Windows 11+, x86_64 MSVC, with GitHub Actions releases and documented local
  cross-compilation.
- Windows Terminal is the supported terminal; legacy conhost is best-effort.
- Existing auto mode launches the daemon child when needed; no Windows service
  or installer is planned.
