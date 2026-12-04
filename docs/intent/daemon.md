# Intent: auto-started daemon lives with its TUI

Status: **specced** (2026-12-04). See `docs/specs/025-child-daemon.md` and
`docs/plans/archive/025-child-daemon.md`.

## Idea
When `yamp` starts and no daemon is running, start the daemon as a subprocess instead of a
detached background daemon, so closing the terminal closes the player too. Must behave the
same on Windows.
