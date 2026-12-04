# Intent: managed yt-dlp (auto-download + self-update)

Status: **specced** (2026-12-03). See `docs/specs/023-managed-ytdlp.md` and
`docs/plans/archive/023-managed-ytdlp.md`.
Related: `docs/specs/022-windows.md` (needed for a working single-exe Windows install).

## Idea
yamp downloads yt-dlp itself and keeps it up to date, so users don't install it by hand.

## Already agreed (user, 2026-12-02)
- The provider automatically downloads the latest yt-dlp and self-updates it on every launch.

## Spec direction
- Managed copy at `<data_dir>/bin/yt-dlp.exe` on Windows and
  `<data_dir>/bin/yt-dlp` on Unix.
- Download and checksum-verify stable releases before atomic replacement.
- Update in the background; preserve the last known-good copy.
- Select managed or PATH through a setting; `auto` is PATH-first on Unix and
  managed-first on Windows.
- Detect a system JavaScript runtime and ffmpeg; do not silently download either.
- On Linux/Unix, an installed `yt-dlp` or `ffmpeg` on PATH is used as-is and
  does not trigger a managed download.

## Decisions made in spec 023
- Detect a system JavaScript runtime; do not download one.
- Detect system ffmpeg and offer an explicit opt-in download when missing.
- Make managed/PATH precedence configurable, defaulting to managed-first
  fallback.
- Use stable yt-dlp releases and fall back to PATH with a warning on failures.
