# Intent: managed yt-dlp (auto-download + self-update)

Status: **parked** (2026-12-02). Not specced yet; start with the interview, then spec + plan.
Related: `docs/intent/windows.md` (needed for a working single-exe Windows install).

## Idea
yamp downloads yt-dlp itself and keeps it up to date, so users don't install it by hand.

## Already agreed (user, 2026-12-02)
- The provider automatically downloads the latest yt-dlp and self-updates it on every launch.

## Proposed approach (not yet agreed)
- Managed copy at `<data_dir>/bin/yt-dlp.exe` (Windows) / `yt-dlp_linux` (standalone build,
  no Python needed).
- First run: download from `github.com/yt-dlp/yt-dlp/releases/latest/download/...` with the
  existing `reqwest`, verify against the release `SHA2-256SUMS` (adds a `sha2` dependency).
- Every launch: `yt-dlp -U` (or `--update-to nightly`) in the background; startup isn't
  blocked, the current copy serves meanwhile.
- Then hand the path to the existing `YtDlp::detect_with(bin, ffmpeg)`.
- Windows locks a running `.exe`: `-U` handles its own swap; any replace we do ourselves
  must happen before jobs start.

## Still open
- JS runtime: recent yt-dlp wants an external one (Deno) for full YouTube formats. Verify;
  if so, does the bootstrapper fetch Deno too?
- ffmpeg: also auto-download (~80 MB+) or keep m4a-only without it (current behavior)?
- Precedence: a `yt-dlp` on `PATH` vs the managed copy.
- Update channel: stable or nightly; configurable?
- Offline / failed update behavior and how it's shown (log, TUI toast, `providers.list`).
