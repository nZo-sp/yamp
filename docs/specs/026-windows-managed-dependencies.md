# Spec 026: Windows managed provider dependencies

Status: **agreed** (2026-12-04; interview answers).

Depends on `docs/specs/023-managed-ytdlp.md` and `docs/specs/022-windows.md`;
supersedes parts of spec 023 M4–M6 (see WMD3, WMD4). Touches `yamp-provider`,
`yampd`, `yamp-proto`, `yamp-tui` and the README.

## Problem

The Windows provider path has two user-facing failures:

1. Running yt-dlp (search, download, version probes) can flash a console
   window. The provider's child processes (`ytdlp/mod.rs` `run()`, the download
   spawn, the `taskkill` cancel helper) are created without `CREATE_NO_WINDOW`.
2. A download without ffmpeg ends with `Postprocessing: ffmpeg not found`.
   Downloads always pass `--embed-metadata`, which is an ffmpeg postprocessor,
   so even a native m4a download fails when ffmpeg is missing.

Also, on Windows `auto` currently downloads yt-dlp at startup without asking.
Dependency downloads should happen only with the user's consent, from a modal
that explains what is missing.

## Goals

1. No console window appears for any provider subprocess on Windows.
2. A download without ffmpeg succeeds for tracks with an m4a stream.
3. yamp never downloads yt-dlp or ffmpeg without an explicit user action.
4. A missing dependency is offered through a TUI modal (download / cancel)
   at the moment an operation needs it, with progress and cancellation.
5. A managed copy is used immediately after a successful install, without
   restarting yamp.
6. An existing managed yt-dlp keeps being updated in the background at startup.

## Decisions

| # | Decision | Why |
|---|---|---|
| WMD1 | Every provider child process (yt-dlp, ffmpeg/JS-runtime probes, `taskkill`) is built by one helper: direct exec, stdin null, stdout/stderr piped, `kill_on_drop`, and on Windows `CREATE_NO_WINDOW`. No shell. | One place to get the flags right; probes must not flash either. |
| WMD2 | Without a working ffmpeg, downloads drop `--embed-metadata` and request `bestaudio[ext=m4a]` only. yamp's own rename and library metadata are unchanged; the file just carries no yt-dlp-embedded tags. | m4a needs no postprocessing; this removes the reported failure. |
| WMD3 | `auto` uses PATH first, then the managed copy, on **all** platforms (spec 023 M5 had Windows prefer managed). A usable PATH copy means no prompt, no management. `managed` prefers the managed copy, then PATH; `path` uses PATH only. PATH copies are never modified. | User choice; one precedence rule; existing installations respected. |
| WMD4 | The first install of yt-dlp always needs consent, on every platform: startup never downloads a missing yt-dlp (supersedes spec 023 M4/M6 for first install). When no yt-dlp is usable and a managed build exists for the platform, the provider is unavailable and lists `ytdlp` in `installable`. | Network and disk actions need user approval; one code path for all platforms. |
| WMD5 | An existing managed yt-dlp that is the selected executable is updated in the background at startup (spec 023 M4), keeping the current copy on failure. A managed copy that is not selected (PATH wins under `auto`) is left alone. | Keeps the copy current without delaying startup or touching unused files. |
| WMD6 | Managed ffmpeg is installed only on request and never updated automatically. | User choice; ffmpeg is large and changes rarely matter for yamp. |
| WMD7 | `providers.install` accepts `ytdlp` with the same progress/cancel contract as `ffmpeg`. A successful install verifies the checksum (spec 023 M3), probes the copy and selects it at once. Cancelling or failing removes partial files and keeps any existing copy. | Reuses the existing API and installer. |
| WMD8 | A download that fails because the track has no m4a and ffmpeg is missing reports a machine-readable need (`needs: "ffmpeg"`) on the failed job. The TUI uses it to offer the ffmpeg modal. | The need is only known after yt-dlp resolves formats; the TUI must not parse error text. |
| WMD9 | The dependency modal is an explicit consent boundary: **Download** starts the install and shows its progress; **Cancel** (or `Esc`) closes it, leaves the operation unstarted and cancels a running install. After a successful install the original operation is retried once. | Consent, no surprises, no restart. |

## Behaviour

### Startup and discovery

The provider probes, in parallel: yt-dlp on PATH, the managed yt-dlp (if the
file exists and the setting isn't `path`), ffmpeg on PATH, the managed ffmpeg,
and the JS runtimes (as today). It selects yt-dlp per WMD3 and ffmpeg as today
(PATH wins, else a working managed copy). If the selected yt-dlp is the
managed copy, its update runs in the background (WMD5). With no usable yt-dlp:
`available = false`, `installable` contains `ytdlp` when a managed build exists
for the platform, and the message says `yt-dlp not installed` (or `... no
managed build for this platform`). Nothing is downloaded.

### Search

When the user submits a provider search and the provider is unavailable with
`ytdlp` installable, the TUI opens the dependency modal for yt-dlp instead of
searching. Download → `providers.install ytdlp`, progress in the modal; when
`provider_changed` reports the provider available, the modal closes and the
search runs once. Cancel → the modal closes with a notice
(`yt-dlp not installed`). A failed install shows its error in the modal; the
user can retry or cancel.

### Download

With ffmpeg missing, downloads run per WMD2. If yt-dlp reports no m4a format,
the job fails with the existing actionable message and `needs: "ffmpeg"`. The
next time the user starts a download of that track in the Download view, and
ffmpeg is installable, the TUI opens the ffmpeg modal; Download installs it and
then queues the download once; Cancel leaves it unqueued. The existing `f`
(install ffmpeg) and `c` (cancel install) keys stay.

### Process creation

The helper (WMD1) is the only way provider code creates child processes. It
keeps the existing timeouts, Unix process group for downloads and the Windows
`taskkill /T` tree kill. The daemon's own detached state is not relied on.

## API and configuration

- `providers.install { name, component }`: `component` may be `ytdlp` or `ffmpeg`.
- `ProviderInfo.installable`: may contain `ytdlp` (WMD4) and/or `ffmpeg`.
- `DownloadJob.needs: Option<String>` (absent unless set): a component whose
  absence caused the failure (`ffmpeg`).
- `providers.ytdlp.binary = "auto" | "managed" | "path"` keeps its values;
  `auto` now means PATH first on Windows too (WMD3).

No system-wide installation, PATH change or Windows installer.

## Testing and acceptance

- The process helper sets no-window flags on Windows (`cargo check --target
  x86_64-pc-windows-msvc` builds; a unit test on the helper's configuration
  where std exposes it), and every provider spawn goes through it.
- Download args: without ffmpeg there is no `--embed-metadata` and no `-x`;
  with ffmpeg, unchanged.
- Startup tests (fake executables): PATH/managed yt-dlp combinations under all
  three settings; no network access when yt-dlp is missing; `installable`
  contains `ytdlp`; a selected managed copy is updated, an unselected one isn't.
- Install tests (fake release server): `ytdlp` install with progress, checksum
  failure, cancellation removes the partial file and keeps the old copy, the
  provider becomes available and selects the managed copy.
- A no-m4a failure without ffmpeg sets `needs: "ffmpeg"` on the job and in
  `download_failed`.
- TUI tests: search with yt-dlp missing opens the modal; Download sends
  `providers.install ytdlp`, completion retries the search once; Cancel
  sends nothing (or cancels the install) and shows a notice; ffmpeg modal on a
  `needs: "ffmpeg"` track.
- Manual Windows smoke test (CI only builds): fresh data dir, no yt-dlp/ffmpeg
  on PATH → search prompts, install, search and download with no console
  window; restart → managed copy used and updated in the background.
- Existing Unix tests keep passing.

## Out of scope

- Managing Deno, Node or Bun.
- Updating managed ffmpeg (WMD6).
- System-wide installs, PATH edits, a Windows installer or service.
- Changing the format policy beyond WMD2.

## Risks

- `CREATE_NO_WINDOW` can't be tested on Linux; the Windows smoke test is the
  real check.
- Unix users relying on `auto` to fetch yt-dlp silently now get a prompt (WMD4).
- Files downloaded without ffmpeg carry no yt-dlp-embedded tags; library
  metadata still comes from yamp.
