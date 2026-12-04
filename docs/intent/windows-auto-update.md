# Intent: Windows automatic application updates

Status: **parked** (2026-12-04). Not specced yet; start with the interview, then
spec + plan.

## Idea

Keep the Windows yamp executable current by checking GitHub releases automatically
when yamp starts.

## Already agreed (roadmap interview, 2026-12-04)

- Check for a newer GitHub release automatically at startup.
- Ask the user for confirmation before downloading an update.
- After the confirmed download finishes, apply the update and restart yamp.
- This intent covers the Windows release only.

## Spec direction

- Use the published Windows release artifact and verify it before applying it.
- Keep the currently installed executable available until the replacement is
  ready, so a failed download or verification does not leave yamp unusable.
- Coordinate the update with the daemon/TUI lifecycle so the application can
  restart cleanly.

## Still open

- Which GitHub repository/release channel and version comparison rules to use.
- Whether the check runs in the TUI, daemon, or both, and how an already-running
  daemon is updated.
- The update artifact format, checksum/signature verification, and replacement
  strategy when the install directory is not writable.
- How the confirmation is presented when yamp starts without an interactive TUI.
- Whether update failures are retried or only reported until the next startup.
