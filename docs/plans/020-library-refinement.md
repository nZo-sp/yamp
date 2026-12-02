---
status: active
spec: docs/specs/014-library-refinement.md
depends_on: [docs/plans/archive/016-tui-panes.md, docs/plans/archive/017-tui-download-settings.md]
---
# Plan 020: Library refinement (tag filter syntax, selection)

## Scope
All of spec 014: `queue.remove {indices}`, the Library filter row's tag syntax and tag hint,
removal of `t`/`x`/`P`, `ListPane` selection (`Ins`/`*`), selection-aware Library actions,
queue `Del` on the selection, `Alt+↑/↓` move, removal of queue `d`/`C`/`J`/`K`.

## Files / modules touched
- `crates/yamp-proto/src/method.rs` (+ tests): `QueueRemove { index?, indices? }`.
- `crates/yamp-player/src/queue.rs`, `actor.rs`: `Queue::remove_many`, the command.
- `crates/yampd/src/dispatch.rs` (+ tests), `http/routes.rs`: exactly-one check, `POST /queue/remove`.
- `crates/yamp-tui/src/tag_filter.rs` (new): query parser + tag matching + hint.
- `crates/yamp-tui/src/views/list_pane.rs`: optional tag terms per item, selection.
- `crates/yamp-tui/src/views/library.rs`, `queue.rs`, `help.rs`, `app.rs`.
- Docs: `docs/modules/{proto,api,player,tui}.md`, `AGENTS.md` index.

## Tasks
- [x] 1. [M] Daemon: `queue.remove` takes exactly one of `index`/`indices`. `Queue::remove_many`
  (dedup, range check before any change, one step, same current-entry rule as `remove`), the
  actor command, the dispatcher check, `POST /queue/remove`. Tests in queue, proto and
  dispatch. Update the proto/api/player module docs.
- [x] 2. [M] `tag_filter.rs`: `parse(query) -> Parsed { text, terms }` (space tokens outside
  quotes, `#`/`-#` terms, `|` alternatives, `"…"` quoting, incomplete terms dropped, tags
  normalized), `Parsed::matches(tags)`, `hint(query, known_tags)` (D4). Unit tests for
  every D2/D3 example.
- [x] 3. [M] `ListPane` tag filtering: owners can give per-item tags (`set_lines` variant
  or `set_tags`). The filter uses `tag_filter` for tag terms and `Fuzzy` for the text part
  (D5 order, marks on text only). Library: drop `tags` state, prompt, `t`/`x`/`P`, `tags:`
  info. Load by `u`/`o` only. Add the tag hint to the filter row info. Fix tests.
- [x] 4. [M] `ListPane` selection (opt-in): marked item set, `Ins` (toggle + down), `*`
  (all/none over shown rows), only on the items, yellow bold rows (D14), `marked()` /
  `set_marked()` / `clear_marked()` for owners. Unit tests.
- [x] 5. [M] Library selection: opt in, keep the selection by song id across reloads (drop
  ids missing after a finished load), `Enter`/`A`/`a` on the selection in list order then
  clear, `N selected` info. Tests.
- [x] 6. [M] Queue selection: opt in, clear on every queue change, `Del` → one
  `queue.remove {indices}` (or the highlighted index), drop `d` and `C`, `Alt+↑/↓` replace
  `J`/`K` (same rules). `App::describe` for the new remove. Tests.
- [ ] 7. [S] Help `KEYMAP` + key bar entries (Queue ones, `Ins`/`A-↑`/`A-↓` tokens done in
  task 6: the key bar tests needed them), `docs/modules/tui.md`, real run (tag syntax,
  hint, selection over filter changes, queue `*`+`Del`, `Alt+↑/↓` in the terminal).

## Review notes
