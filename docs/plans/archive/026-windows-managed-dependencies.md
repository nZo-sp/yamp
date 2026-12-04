---
status: done
spec: removed; implemented behavior is documented in docs/modules/provider.md, docs/modules/proto.md, and docs/modules/tui.md
depends_on: [docs/plans/archive/023-managed-ytdlp.md, docs/plans/archive/022-windows.md]
---
# Plan 026: Windows managed provider dependencies

## Scope
Hidden provider subprocesses, ffmpeg-free m4a downloads, consent-only yt-dlp install
(`providers.install ytdlp`), PATH-first `auto`, `needs` on failed jobs, and the TUI
dependency modal. Spec 026, all decisions.

## Files / modules touched
- `crates/yamp-provider/src/ytdlp/{mod,download,startup,binary,managed}.rs` + tests
- `crates/yamp-provider/src/{lib,manager}.rs` (error with a need, job `needs`)
- `crates/yamp-proto/src/dto.rs` (`DownloadJob.needs`)
- `crates/yampd/src/dispatch.rs` (job mapping)
- `crates/yamp-tui/src/{app,route}.rs`, `views/{dependency,download,mod}.rs` (modal),
  `app_routing_tests.rs` + goldens
- `docs/modules/{provider,tui,proto}.md`, README, spec 023 note

## Tasks
- [x] 1. [S] Process helper (WMD1): one `command(bin)` builder in `ytdlp/mod.rs` (stdin
  null, piped out/err, `kill_on_drop`, Windows `CREATE_NO_WINDOW`); `run()`, the download
  spawn and `taskkill` use it. Verify: tests + `cargo check --target x86_64-pc-windows-msvc
  -p yamp-provider`.
- [x] 2. [S] Downloads without ffmpeg (WMD2): no `--embed-metadata` when ffmpeg is
  missing. Verify: `download_tests` args cases.
- [x] 3. [M] Resolution + startup (WMD3–WMD5): `auto` = `[path, managed]` on all
  platforms, managed only when selected; startup never installs a missing yt-dlp;
  `installable` lists `ytdlp` when unavailable and an asset exists; messages. Verify:
  `binary.rs` table, `startup_tests`.
- [x] 4. [M] `install("ytdlp")` (WMD7): `Updater` reports byte progress and cleans its
  `.part` on drop (cancel); on success probe + select managed, clear the message,
  `ProviderChanged`. Verify: `managed_tests`/`startup_tests` with the fake release server
  (progress, checksum failure, cancel, becomes available).
- [x] 5. [M] `needs` (WMD8): provider error carrying a component; manager stores it on
  the job; `DownloadJob.needs` in proto + daemon mapping; set on the no-m4a failure.
  Verify: download, manager, proto and dispatch tests.
- [x] 6. [M] TUI dependency modal for yt-dlp (WMD9): overlay layer + keys (`⏎` download,
  `Esc` cancel, cancels a running install), progress/error render, opened by a search
  when `ytdlp` is installable, retries the search once when the provider becomes
  available. Verify: TUI tests.
- [x] 7. [S] TUI ffmpeg modal: starting a download of a track whose last job failed with
  `needs: "ffmpeg"` opens the modal; on success the download is queued once. Verify: TUI
  tests.
- [x] 8. [S] Docs: `provider.md`, `tui.md`, `proto.md`, README (Downloads/Windows), note
  in spec 023 that 026 supersedes M4–M6 for first install and Windows `auto`.

Total: 12 points (two sessions: 1–5 = 8, then 6–8).

## Review notes
- Task 1: a full `cargo check --target x86_64-pc-windows-msvc` can't run on the dev box
  (`aws-lc-sys` needs the Windows SDK headers); the `cfg(windows)` helper code was
  type-checked standalone with `rustc --target x86_64-pc-windows-msvc --emit=metadata`.
  The CI release build covers the rest.
- Task 6: the modal is `Overlay::Dependency` (`views/dependency.rs`, state in
  `App.dependency`), mouse ignored like the quit prompt. A `cancelled` install error no
  longer toasts (also for the ffmpeg `c` key); the modal shows its own install's errors.
- Task 7: the check sits on `Action::Command(DownloadAdd)` (`App::download_need`): the
  track's newest job (by id) must be `failed` with `needs` that the provider lists in
  `installable`. The modal's `Retry::Command` resends the `downloads.add` once
  `ProviderInfo.ffmpeg` is `true`.
- Manual Windows smoke test (spec 026 *Testing*) is for the user; CI only builds.
- Review: the diff covers WMD1–WMD9 and every automated item in the spec's *Testing and
  acceptance*; workspace tests, clippy and fmt pass on Linux. The `providers.install`
  route summary now names `ytdlp` too. Open: the manual Windows smoke test.
