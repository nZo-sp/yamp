---
status: active
spec: docs/specs/050-playlists.md
depends_on: [docs/plans/050-playlists-part1.md]
---
# Plan 050 part 2: Playlists in the TUI

## Scope
The Playlists view, the queue-pane title and its save keys, and the name modal (spec D11
and *TUI*).

## Files / modules touched
- `crates/yamp-tui/src/state.rs`: `Store.playlists` (snapshot + `playlists_changed`);
  `queue.playlist` comes with `Queue`.
- `crates/yamp-tui/src/app.rs` (+ `app/`): `View::Playlists` after Library in the nav
  order, `Pane::Playlists`, `Tag`s for the `playlists.*` replies, a name-modal state, and
  the delete confirmation (reusing `DeletePrompt`).
- `crates/yamp-tui/src/views/playlists.rs` (new): the table pane and `draw_view`, laid out
  like `library.rs`.
- `crates/yamp-tui/src/views/queue.rs`: the title with the name and `• modified`, and the
  `w`/`W` keys.
- `crates/yamp-tui/src/views/{mod,help}.rs`, `mouse.rs`: nav entry, key bar, help, hits.
- Docs: `docs/modules/tui.md`, `docs/reference.md`, `CHANGELOG.md`, the `AGENTS.md` state.

## Tasks
- [x] 1. [S] Store: `playlists: Vec<PlaylistInfo>` filled from the snapshot and the event.
  Store tests.
- [x] 2. [M] Playlists view (read-only): `View::Playlists` in the nav after Library, and
  a `ListPane` table (Name, Songs, Time, Edited) with a filter row and a `●` on the
  linked playlist. The queue pane sits beside it (stacked under 100 columns). Colours
  come only from theme roles, so the view-guard test passes. Render tests at the wide and
  narrow sizes.
- [x] 3. [M] View actions: `⏎` → `playlists.open`, `a` → `playlists.append`, `Del` →
  confirm `Delete playlist "X"?` → `playlists.delete`, `r` → name modal (pre-filled) →
  `playlists.rename`. Errors show as toasts. Key bar and help entries. Key tests.
- [x] 4. [M] Name modal and saving from the queue: a `Prompt` popup (one field, `⏎`/`Esc`)
  shared by rename and save as. In the queue pane (every view), the title reads
  ` Queue · <name> ` plus ` • modified ` when dirty. `w` → `playlists.save` (opens the
  modal when unlinked), `W` → the modal → `playlists.save {name}`. Toasts:
  `saved "X"` / `name taken`. Tests for the keys, the title and the toasts.
- [x] 5. [S] Mouse: nav hit for the new view, a click selects a row, and a double click
  opens (same as the Library pane). Test.
- [ ] 6. [S] Docs (`tui.md`, `reference.md`, `CHANGELOG.md`, the `AGENTS.md` current
  state). Review the whole of plan 050 against the spec, set both parts to `done`, and
  delete the spec and plans once they are documented. The manual TUI check is left to
  the user.

## Review notes
- Task 2: with 8 sections the padded nav labels need 82 columns, so below that the
  labels drop their padding (`views::draw_nav`); `Alt+8` added for the last section.
- Task 4: the queue title keeps its count (` Queue (2) · road • modified `); `w`/`W` sit
  last in `QUEUE_KEYS` so the narrow key bar keeps its old entries; an empty queue gives
  an info toast instead of sending a save the daemon would reject.
