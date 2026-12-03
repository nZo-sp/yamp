# Spec 021: editor and quit-flow bugs

Status: **implemented** (2026-12-03; user interview).

## Problem

Lyrics editing currently depends on implicit shell environment state and does not provide a
reliable user-configurable editor choice. The quit flow also asks whether to stop the daemon
when the current TUI started that daemon, even though the answer is already known.

## Goals

1. Make lyrics editing configurable and reliable while retaining the conventional environment
   editor behavior.
2. Stop an auto-started daemon immediately when its TUI quits, without showing a confirmation
   modal.
3. Keep the confirmation modal for a TUI attached to a daemon it did not start, defaulting to
   leaving that daemon running.

## Decisions

| # | Decision | Why |
|---|---|---|
| B1 | Add an `editor` string to the TUI settings file. An empty/unset value falls back to `VISUAL`, then `EDITOR`, then `vi`. | Users can persist a preferred editor without changing their shell environment; existing behavior remains the fallback. |
| B2 | Editor values may include arguments (`code --wait`), using the existing shell invocation with the temporary file supplied as a positional argument. | GUI editors commonly need a wait flag; the path must remain safely passed as an argument. |
| B3 | When quitting a connected TUI that owns the daemon, send `daemon.shutdown` immediately and quit after the existing reply/disconnect/timeout handling. | Ownership is already established by the auto-start path, so no confirmation is needed. |
| B4 | When quitting an attached TUI, retain the modal and `[y/N]` default. | An attached client must not stop another user's daemon by default. |
| B5 | Keep editor and quit behavior client-side; no daemon/API changes. | Both bugs are local to the TUI and existing daemon shutdown method. |

## Behaviour

- `tui.toml` accepts `editor = "..."`; unknown fields remain invalid.
- The Settings view shows and edits the editor value as a TUI path-like text setting.
- An empty editor setting is treated as unset and uses `VISUAL`, `EDITOR`, or `vi`.
- A missing editor, failed launch, non-zero exit, or unreadable temporary file produces the
  existing error toast and does not submit lyrics.
- `q`/`Ctrl-C` while connected and owning the daemon sends `daemon.shutdown` without displaying
  `QuitPrompt::Asking`; the existing two-second safety timeout remains.
- `q`/`Ctrl-C` while attached displays the existing prompt; `Enter` leaves the daemon running,
  while `y` stops it.
- Disconnected quit behavior is unchanged.

## Risks

- Shell command strings are user-controlled local configuration and retain the current `sh -c`
  execution model; the temporary path continues to be passed through `$1` rather than spliced
  into the command.
- A GUI editor that daemonizes without waiting may return before the file is edited; users can
  select a wait flag such as `code --wait`.

## Out of scope

- A daemon-wide editor setting or API field.
- Editor discovery, validation, or a command picker.
- Changes to the explicit `--addr` attachment mode beyond the existing attached quit prompt.
