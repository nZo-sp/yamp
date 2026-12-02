---
status: done
spec: docs/specs/013-tui-daemon-settings.md
depends_on: [docs/plans/archive/017-tui-download-settings.md]
---
# Plan 019: Daemon settings in the TUI Settings section

## Scope
All of spec 013: fetch/set daemon settings from the TUI, Daemon/TUI groups in the Settings
pane, `Auto lyrics` toggle, editable `Library folder` / `Downloads folder` (with the
library confirm), read-only `Address`. No daemon or proto change.

## Files / modules touched
- `crates/yamp-tui/src/app.rs`: `Tag::Settings` / `Tag::SettingsSet`, daemon settings state
  (`Option<proto::Settings>` + the connect it was fetched for), fetch on Settings view per
  connect (like `providers_for`), new `Action`s from the view → `settings.set`, reply/error
  handling (toasts), text-input focus so global keys don't fire while editing.
- `crates/yamp-tui/src/views/settings.rs`: row kinds (local choice, daemon toggle, daemon
  path, read-only, heading), grouped drawing, inline `Prompt` edit + `[y/N]` confirm,
  mouse rows skip headings.
- `crates/yamp-tui/src/views/mod.rs`: new `Action` variant(s) for a daemon setting change.
- `crates/yamp-tui/src/views/help.rs`: Settings keys (`⏎` edit path, `Esc` cancel).
- Docs: `docs/modules/tui.md`, AGENTS index/current state, plan 018 (`depends_on` + task 6).

## Tasks
- [x] 1. [M] App plumbing: daemon settings state, `settings.get` when the Settings view shows and nothing was fetched for this connect (D4), `settings.set` from a new `Action::DaemonSetting(patch)`, reply replaces values + info toast, error → error toast, values kept (D8). Tests with the fake client (fetch once per connect, reply/error handling).
- [x] 2. [M] Settings view rows: `Item` gains kinds (heading, local choice, daemon toggle, daemon path, read-only); Daemon/TUI groups (D1), `Auto lyrics` on/off (D5), `Address` dimmed + note (D9), `…`/`—` when no values (D4); cursor and mouse skip headings; pane title no longer says `tui.toml`. Tests: cursor movement over headings, toggle emits the patch, no change without values.
- [x] 3. [M] Path editing: `Enter`/double-click opens the inline prompt with the current value (D6), `Enter` sends (unchanged → nothing), `Esc` cancels; `Library folder` asks `[y/N]` first (D7); the pane reports text input so global keys don't fire; keymap/help updated. Tests for edit/send/cancel/confirm.
- [x] 4. [S] Real run (daemon + TUI: toggle lyrics, change downloads folder, bad library path → toast, good one → rescan). Update `docs/modules/tui.md`, AGENTS index + current state, plan 018 (`depends_on` this plan; task 6 reuses the fetch/set plumbing).

## Review notes
Diff reviewed against spec 013 (D1–D9): all covered; no daemon or proto change.
Beyond the plan: `Prompt` gained a text cursor (D6 needs `←`/`→`), so every prompt
(library tags/play, song `add tag`, metadata form) now edits in place.

Known limits:
- Values changed by another client stay stale until the next connect (no settings event).
- `Connecting` shows `—` like disconnected; only a connected TUI shows `…` while waiting.
- A path edit left open across a disconnect still sends on `Enter`; the `unavailable`
  error comes back as a toast.
- An open edit survives switching sections and comes back as it was.
- Real run done with a pty driver (no screen capture): toggle, downloads folder, bad and
  good library folder (rescan logged), toasts, quit prompt.
