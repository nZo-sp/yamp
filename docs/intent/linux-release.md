# Intent: Linux release binary

Status: **parked** (2026-12-04). Not specced yet; start with the interview, then
spec + plan.

## Idea
Publish a ready-made Linux build of `yamp` with each tagged release, next to the current
Windows zip (`.github/workflows/ci.yml`, job `windows-release`).

## Already agreed (2026-12-04)
- Add a Linux binary to the GitHub release.
- No one-line install script (`curl | sh`) and no self-update.

## Still open
- Targets: `x86_64` only, or also `aarch64` for a NAS (see `streaming.md`)?
- glibc vs musl (static). cpal needs ALSA (`libasound`) at build and run time; a static
  musl build needs a static ALSA, or the daemon has to run without an audio device.
- Packaging: a bare binary or a `.tar.gz` with README and a SHA-256 file like the Windows
  zip. A systemd user unit example for running `yampd` headless?
- Does CI only build (as today), or also run the tests on Linux?
