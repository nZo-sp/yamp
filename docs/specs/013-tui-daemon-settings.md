# Spec 013: Daemon settings in the TUI Settings section

## Goal
The TUI Settings section (spec 011 S6) shows only TUI preferences (`tui.toml`). The daemon
already exposes its own settings through `settings.get` / `settings.set`. Show them in the
same section so the common daemon options can be changed without editing `config.toml`.
This also lays the groundwork that plan 018 (spec 012 Y9, `YouTube cookies` row) builds on.

## Decisions

| # | Decision | Why |
|---|---|---|
| D1 | **Rows:** the Settings pane has two groups: **Daemon** (`config.toml`) and **TUI** (`tui.toml`). Daemon rows in order: `Library folder` (`library_path`), `Downloads folder` (`downloads_subdir`), `Auto lyrics` (`lyrics_auto_fetch`), `Address` (`bind:port`, read-only). TUI rows: `Spectrum fps` as today. A group heading row is not selectable. | Keeps one Settings place; the headings say which file a value lives in. |
| D2 | **Volume is not a row.** The player controls it live and it is saved at shutdown. | It would duplicate the volume control and fight it. |
| D3 | **`db_path` is not shown.** It isn't in the API, and changing it live would mean reopening the DB. | Out of reach without daemon changes. |
| D4 | **Fetching:** the TUI sends `settings.get` when the Settings section is shown and no reply exists for the current connection (same rule as `providers.list` in Download). Until the reply comes, or while disconnected, daemon rows show `…` / `—` and can't be changed. | Values must come from the daemon; a reconnect may be a different daemon. |
| D5 | **Toggle:** `Auto lyrics` is an `on`/`off` choice row like `Spectrum fps` (`←`/`→`/`Enter`). A change sends `settings.set {lyrics_auto_fetch}` at once. | Same feel as the existing row. |
| D6 | **Path rows:** `Enter` (or a double-click) on a path row edits the value in place with the one-line prompt (`Prompt<K>`), filled with the current value. `Enter` sends, `Esc` cancels. `←`/`→` move the text cursor while editing and do nothing on a path row otherwise. An unchanged value sends nothing. | The daemon does the validation (absolute + existing dir; relative, no `..`). |
| D7 | **Library folder confirm:** after `Enter` on a changed `Library folder`, the row asks `rescan library at <path>? [y/N]`; only `y` sends. | A library root change starts a full rescan. |
| D8 | **Replies:** the `settings.set` reply (the full `Settings`) replaces the shown values. An error (e.g. `invalid_params`) → error toast with the daemon message; the shown values stay as they were. A success shows an info toast `saved to config.toml`. | One source of truth: the daemon. |
| D9 | **Read-only row:** `Address` is dimmed with the note `edit config.toml + restart`. It can be selected (so the note is readable) but not changed. | Changing the address of the connection in use is a footgun. |

## API / behavior
No daemon or proto change: uses the existing `settings.get` / `settings.set` and `Settings` DTO.
Other clients changing settings aren't pushed (no settings event); the TUI refetches on the
next connect. Re-opening the section doesn't refetch on the same connection.

## Risks
- Another client changes a setting while the TUI shows the section: values are stale until
  reconnect. Acceptable; a `settings_changed` event is out of scope.
- Typing in the prompt must not trigger global keys (the pane must report it has focus of
  text input, like the song form).

## Out of scope
- Volume, `db_path`, editable `bind`/`port`.
- A settings change event.
- The `YouTube cookies` row (plan 018).
