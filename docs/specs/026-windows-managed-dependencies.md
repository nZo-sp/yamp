# Spec 026: Windows managed provider dependencies

Status: **draft** (2026-12-04).

Depends on `docs/specs/023-managed-ytdlp.md` and `docs/specs/022-windows.md`.
Touches `yamp-provider`, `yampd`, `yamp-tui`, the provider protocol and Windows
documentation.

## Problem

The Windows provider path has two user-facing failures:

1. Running yt-dlp for search or download can open a console window. The
   provider already starts a child process and captures its output, but its
   Windows child creation does not request a no-console process.
2. A download can reach yt-dlp postprocessing without a usable ffmpeg, producing
   `Postprocessing: ffmpeg not found` instead of giving the user a setup choice.

The Windows single-binary experience should discover existing dependencies,
offer managed installation only with consent, use managed copies immediately
after installation, and keep those copies current.

## Goals

1. Run yt-dlp and its provider-side helper processes as hidden subprocesses on
   Windows; no terminal window appears for search, download, dependency
   detection or installation.
2. On daemon/provider startup, detect usable PATH and managed yt-dlp and ffmpeg
   copies before accepting provider operations.
3. When a required Windows dependency is missing, show a TUI modal explaining
   what is missing and offering **Download managed dependency** or **Cancel**.
4. Download and verify the accepted dependency in the background with progress,
   cancellation and an actionable error.
5. Select the managed executable immediately after a successful install. Later
   searches/downloads must use that managed copy without restarting yamp.
6. On startup, check for updates to managed dependencies in the background and
   preserve the last known-good copy if the check or update fails.

## Decisions

| # | Decision | Why |
|---|---|---|
| WMD1 | All Windows yt-dlp commands use `tokio::process::Command` directly, with piped stdout/stderr and `CREATE_NO_WINDOW`; no `cmd.exe`, shell or visible console is used. | Search and download are already subprocess operations; the missing creation flag causes the popout. |
| WMD2 | Apply the no-window process policy to provider version probes, yt-dlp searches/downloads and any provider-launched ffmpeg/helper process. | A probe or postprocessor must not briefly flash a console either. |
| WMD3 | Discovery checks PATH first as an existing installation, then the per-user managed locations from spec 023. PATH copies are never overwritten or updated by yamp. | Existing user installations remain usable and yamp does not become a system installer. |
| WMD4 | A missing dependency is represented in provider status as installable and is offered by the TUI when the user starts an operation that needs it. Search requires yt-dlp; conversion/postprocessing requires ffmpeg. | Discovery can be complete at startup without silently downloading large binaries or blocking operations that do not need ffmpeg. |
| WMD5 | The modal is an explicit consent boundary. Cancel leaves the operation unstarted (or reports that the operation was cancelled); yamp never downloads yt-dlp or ffmpeg silently on Windows. | Dependency downloads are network and disk actions that need user approval. |
| WMD6 | A successful managed install atomically replaces the target, re-probes it, updates provider status and is the source for subsequent operations. | A restart should not be required, and an unverified binary must never be selected. |
| WMD7 | Managed yt-dlp and managed ffmpeg are checked for updates when the daemon opens. Checks/downloads run in the background, do not delay TUI startup, and retain the current copy on failure. | Startup remains responsive while managed dependencies are maintained. |
| WMD8 | Every managed archive/binary is checksum-verified and installed in the existing `<data_dir>/bin` location, using the platform-specific assets and Rust extraction already established by spec 023. | Reuse the existing trust, path and Windows archive rules instead of adding a second installer. |
| WMD9 | A missing ffmpeg does not prevent provider search. A download that can use a native m4a stream may remain available without ffmpeg; a conversion-required download must prompt before it starts and must never invoke yt-dlp with an unusable ffmpeg path. | ffmpeg is not technically required for every track, while avoiding the reported postprocessing failure. |

## Behaviour

### Startup and discovery

On Windows daemon startup, the provider probes:

- yt-dlp on PATH;
- the managed yt-dlp executable;
- ffmpeg/ffprobe on PATH;
- the managed ffmpeg directory and both required executables.

The provider publishes the selected source and missing/installable components
through `providers.list` and `provider_changed`. A managed copy is preferred
when the configured source is `managed` or `auto`, while a usable PATH copy
remains the fallback described by spec 023.

If a managed dependency is selected, its update check starts in the
background. An update failure is visible in provider status but does not
disable the installed copy. Update/install operations must not replace an
executable that is still in use; the existing Windows side-by-side/rename
strategy remains required.

### Search

Before a provider search, the TUI checks the provider status. If yt-dlp is
missing or currently being installed, it opens a dependency modal rather than
launching a visible or failing child process. Accepting starts the managed
yt-dlp install and shows its progress; completion refreshes status and retries
the original search once. Declining returns to the search view with a concise
notice.

### Download

Before queueing a remote track, the TUI uses provider status to determine
whether yt-dlp and the selected download mode have their dependencies. If
ffmpeg is required and missing, the modal identifies ffmpeg and offers the same
managed-install choice. A queued job must not begin until the selected
executable and required ffmpeg are verified.

If the user declines, the operation is not silently retried with a different
format. If a native m4a-only download is valid without ffmpeg, it may proceed
using the existing no-conversion path. If yt-dlp nevertheless reports that
postprocessing needs ffmpeg, the job fails with an actionable provider error
and offers the dependency modal on the next user action.

### Process creation

The provider has one Windows-aware child-spawn path used by probes, search,
downloads and installer helpers. It:

- executes the resolved path directly;
- sets stdin to null and captures stdout/stderr;
- sets `CREATE_NO_WINDOW` (and does not attach a new console);
- retains timeout and kill-on-drop/process-tree cleanup behavior.

The implementation must not rely on the parent daemon's detached state to hide
provider children.

## API and configuration

Reuse `providers.list`, `providers.install`, `providers.install_cancel` and
`provider_changed`. Extend provider status only as needed to distinguish:

- `yt-dlp` and `ffmpeg` availability;
- PATH versus managed source;
- an install/update in progress;
- an update/install error;
- components that can be installed on this Windows platform.

If yt-dlp installation is exposed through `providers.install`, it is the
`ytdlp` component and follows the same progress/cancellation contract as
ffmpeg. Existing `providers.ytdlp.binary = "auto" | "managed" | "path"`
remains valid; this spec changes Windows first-use prompting and process
creation, not the setting's meaning.

No system-wide installation, PATH mutation or Windows installer is added.

## Testing and acceptance

- Windows tests verify that provider child commands use no-console creation
  flags and do not invoke a shell.
- Search and download integration tests use fake Windows-compatible
  executables and confirm stdout/stderr capture, status handling and no
  visible-console configuration.
- Startup tests cover all combinations of PATH/managed yt-dlp and ffmpeg,
  including managed selection after installation and PATH fallback.
- Installer tests cover checksum failure, cancellation, atomic replacement,
  missing `ffprobe`, update failure and preservation of the last good copy.
- TUI tests cover the missing-yt-dlp and missing-ffmpeg modal choices,
  progress, retry after acceptance, cancellation and decline.
- A Windows smoke test searches and downloads with no terminal popout, first
  with dependencies absent and then using the managed copies.
- A Windows smoke test starts yamp with managed dependencies present and
  verifies that update checks do not block startup or break an active copy.
- The existing Unix process behavior and spec 023 managed-dependency tests
  continue to pass.

## Out of scope

- Managing Deno, Node or Bun.
- Installing dependencies system-wide or editing PATH.
- A Windows service, installer or scheduled updater.
- Automatic dependency downloads without a user action.
- Changing yt-dlp format policy beyond preventing an unusable ffmpeg
  postprocessing invocation.

## Risks

- `CREATE_NO_WINDOW` and process-tree cleanup need validation on Windows
  Terminal and the supported Windows runner.
- yt-dlp may launch ffmpeg itself; the selected managed directory and
  executable validation must agree with yt-dlp's `--ffmpeg-location` rules.
- Prompting before a download cannot know every format decision without doing
  network work; the provider must retain a clear, retryable error path when
  ffmpeg becomes necessary only after format resolution.
