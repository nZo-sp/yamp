# Spec 023: Managed yt-dlp

Status: **draft** (2026-12-03; interview answers).

> Superseded in part by spec 026 (`026-windows-managed-dependencies.md`): the first
> install of yt-dlp always needs consent (`providers.install ytdlp`), so M4–M6 apply only to
> an existing, selected managed copy, and `auto` prefers PATH on Windows too (WMD3–WMD5).

Touches `yamp-provider`, `yampd`, `yamp-tui`, configuration, and release
documentation.

## Problem

Downloads currently depend on users installing yt-dlp, and potentially
ffmpeg, separately. That is especially awkward for the Windows single-binary
distribution. yamp should manage yt-dlp while retaining a usable fallback for
existing installations.

## Goals

1. Download the latest stable standalone yt-dlp binary into the yamp data
   directory on first use.
2. Check for and perform yt-dlp updates in the background on daemon launch.
3. Prefer the managed or PATH executable according to a user setting.
4. Fall back to a working PATH executable, with a warning, when management
   fails.
5. Detect a system JavaScript runtime for yt-dlp without downloading one.
6. Detect system ffmpeg; if absent, expose an explicit opt-in download action
   rather than silently downloading a large dependency.

## Decisions

| # | Decision | Why |
|---|---|---|
| M1 | Manage the stable standalone yt-dlp release, not Python or a virtual environment. | One executable is simplest to ship on Windows and Unix. |
| M2 | Store the managed binary at `<data_dir>/bin/yt-dlp.exe` on Windows and `<data_dir>/bin/yt-dlp` on Unix. | It is per-user, outside the library, and follows existing data-directory ownership. |
| M3 | Verify downloads against the release checksum manifest before replacing the current binary. | A failed or partial download must never replace a working executable. |
| M4 | Update in the background at daemon startup; the current executable remains usable while an update is checked. | Startup should not wait on the network. |
| M5 | Add a setting choosing `managed`, `path`, or `auto`. In `auto`, Unix prefers a usable PATH installation and does not download a managed copy; Windows prefers the managed copy and falls back to PATH. | Linux users with package-managed dependencies should not receive duplicate downloads, while Windows keeps the self-contained default. |
| M6 | On initial managed-download or update failure, warn and use PATH if a usable executable exists; otherwise expose the provider as unavailable. | Network failures should not break existing installations. |
| M7 | Detect Deno, Node or another yt-dlp-supported JavaScript runtime from PATH, but do not download one. | Avoid another bundled runtime and its update/security burden. |
| M8 | Detect ffmpeg from PATH. If present, never download a managed copy. If missing, the provider reports that conversion is unavailable and the TUI offers an explicit opt-in download. | ffmpeg is large; users must consent before downloading it, and existing Linux packages should be respected. |
| M9 | Use stable yt-dlp releases only; no nightly setting. | Stable is the predictable default for downloads. |
| M10 | The opt-in ffmpeg is the `latest` GPL static build from `yt-dlp/FFmpeg-Builds`, verified against its `checksums.sha256`; `ffmpeg`, `ffprobe` and the licence are extracted into `<data_dir>/bin`. No macOS build exists, so macOS gets no opt-in. Added 2026-12-03 with the user. | Builds patched for yt-dlp, with published checksums, for the platforms yamp targets. |
| M11 | Archives (`.zip` on Windows, `.tar.xz` on Linux) are extracted with Rust crates, not a system `tar`. Added 2026-12-03 with the user. | Same behaviour in the Windows single executable; no external tool needed. |

## Behaviour

At daemon startup, the provider manager resolves the configured executable.
`managed` requires the managed copy, `path` requires PATH, and `auto` uses
PATH first on Unix and managed first on Windows. On Unix, a usable PATH
executable suppresses managed yt-dlp download/update. On Windows, a missing
managed copy may be downloaded in the background and PATH remains the fallback.
A new binary is downloaded to a temporary file, checksum-verified, made
executable where applicable, and atomically renamed into place.

The update task runs independently of active downloads. It never removes the
last known-good managed copy. Failures are logged and surfaced through provider
status; they do not prevent the daemon from starting when PATH fallback works.

The provider reports whether yt-dlp, a JavaScript runtime and ffmpeg are
available, and which executable is selected. Existing download behavior
continues when only yt-dlp is available; operations needing ffmpeg fail with an
actionable message and the TUI may offer the explicit ffmpeg download.

## API and configuration

Add a provider configuration setting for executable selection:
`providers.ytdlp.binary = "auto" | "managed" | "path"`, default `"auto"`.
Expose the selected source and dependency availability through
`providers.list`; no download API is added unless the TUI opt-in action needs
one, in which case it must be an explicit provider command and report progress.

## Testing and acceptance

- Unit tests cover setting validation, platform binary names, checksum
  verification, atomic replacement, platform-specific source precedence,
  Unix suppression of managed downloads, and PATH fallback.
- Fake executable tests cover update failure without losing the previous copy.
- Provider status reports JS runtime and ffmpeg availability.
- The TUI can explicitly request an ffmpeg download and shows progress/errors.
- Unix workspace tests continue to pass.
- Windows builds use the managed `.exe` path and do not assume shell scripts.

## Out of scope

- Downloading or managing Deno/Node.
- Automatic ffmpeg downloads without an explicit user action.
- yt-dlp nightly builds.
- Installing system-wide dependencies or modifying PATH.
- A general package manager or installer.

## Risks

- Release URLs and checksum manifest formats can change.
- ffmpeg redistribution and platform archive layouts require license and
  packaging review.
- A background update can race with a download; replacement must preserve
  the currently running executable on Windows.
