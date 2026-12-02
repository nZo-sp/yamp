# Spec 014: Library refinement (tag filter syntax, selection)

## Goal
The Library pane has two ways to filter: the filter row (fuzzy text) and the `t` tag
expression (with `x` to clear and `P` to play tags). Users mix them up. Fold tag filtering
into the filter row with a small syntax, drop `t`/`x`/`P`, and add a Midnight Commander
style multi-selection to the Library and Queue panes so play/enqueue/remove work on many
entries at once. Queue keys get tidied up at the same time.

Source: `docs/intent/library-refinement.md`.

## Decisions

| # | Decision | Why |
|---|---|---|
| D1 | **Removed Library keys:** `t` (tag expression prompt), `x` (clear filter/tags/never-played) and `P` (play tags). The Library pane keeps no daemon-side tag filter: it loads every song matching `u`/`o` as today, and tag terms filter on the client. `Esc` on the filter row still clears the query. `u` and `o` stay. | One place to filter. The pane already holds every song, so local tag matching costs nothing. |
| D2 | **Tag syntax in the Library filter row:** the query is split into tokens on spaces (outside double quotes). A token starting with `#` is a tag term, `-#` a negated tag term; every other token is fuzzy text, matched as today. Inside a tag term, `\|` separates alternatives (`#rock\|metal` = rock OR metal). Tag terms AND together and with the text. A tag with spaces is quoted: `#"hip hop"`, `#"hip hop"\|jazz`. Tags compare after the stored normalization (trim + lowercase), exactly (no fuzzy, no prefix). | Picked by the user. `#` matches how tags are shown (`#a #b`). |
| D3 | **Incomplete terms** (`#`, `-#`, an empty alternative in `#rock\|`, an unclosed quote) are ignored while typing; they never show an error. An unknown tag matches nothing. | Typing must not flicker an error. |
| D4 | **Tag hint:** while the last token is a non-empty, unquoted `#prefix` / `-#prefix` that is not itself a known tag, the filter row's info shows the known tags starting with that prefix (`#rock #rockabilly …`, as many as fit). Known tags = the tags of the loaded songs. | Helps you find tags without a separate list. |
| D5 | **Order:** with fuzzy text, rows are best match first (as today). With only tag terms, rows stay in list order. Highlight marks cover the text part only. | Tag terms are a yes/no filter. |
| D6 | **Selection keys** (Library and Queue panes, on the items, not on the filter row): `Ins` toggles the highlighted row and moves the cursor down. `*` toggles all **shown** rows: if any shown row is unselected, it selects every shown row, else it deselects them. | Picked by the user. Two presses always clear, unlike a pure invert. |
| D7 | **Selection and the filter:** changing the filter keeps the selection, including rows the filter now hides. `Ins`/`*` change only shown rows. The actions (D8, D10) use the **whole** selection, hidden rows included. To clear a selection that has hidden rows, clear the filter first and then press `*` (twice if not all rows were selected). The filter row's info shows `N selected` while N > 0, so hidden selected rows are never a surprise. | Picked by the user (intent). |
| D8 | **Library actions:** `Enter` (play now), `A` (next), `a` (end) use the selection if it isn't empty, in list order (the pane's sort order, not the order you picked them). Otherwise they use the highlighted row, as today. After the action the selection is cleared. | Picked by the user. The selection is used up, so a second `Enter` doesn't add the songs again. |
| D9 | **Library selection lifetime:** kept by song id across filter edits, `u`/`o` reloads and library changes. Ids missing from a finished load are dropped. | Ids are stable. Indices change on reload. |
| D10 | **Queue `Del`:** removes every selected entry, or the highlighted one if nothing is selected, with **one** `queue.remove {indices}` request (D13). `d` is removed. On the filter row `Del` still edits the query. | Picked by the user. Atomic, one event. |
| D11 | **Queue `C` removed.** To clear the queue: `*` then `Del` (with no filter). | Picked by the user. |
| D12 | **Queue move:** `Alt+↑` / `Alt+↓` move the highlighted entry up/down (the old `J`/`K`, same rules: the cursor follows at once, an info toast while filtered). Moving ignores the selection. `J`/`K` are removed from the queue pane (the song popup keeps its own `J`/`K` lyrics scroll). | Picked by the user. |
| D13 | **Queue selection lifetime:** by entry index, cleared whenever the queue changes (`queue_changed`, a snapshot), because indices shift. | Entries have no stable id, and the same song can appear twice. |
| D14 | **Look:** selected rows are drawn yellow bold (the cursor row stays reversed on top). | Same as MC. |

## API / behavior

### `queue.remove` (proto, dispatcher, player, HTTP)
`queue.remove` takes **exactly one** of `index` (as today) or `indices: [usize]` (checked
by the dispatcher, like `queue.add`'s songs/tags). With `indices`:
- duplicates collapse; an empty list is `invalid_params`; any index out of range is an
  error and nothing is removed;
- the entries are removed in one step, with one `queue_changed` event;
- if the current entry is removed: while playing or paused, the first remaining entry after
  it plays (the queue stops if none is left after it). While stopped, current points to
  that entry (or none). This is the same rule as a single remove.
HTTP: `DELETE /queue/{index}` stays. New `POST /queue/remove` with body `{"indices": [..]}`.

### TUI
- Library pane: no `tags` state, prompt, `t`/`x`/`P`. The filter row gets D2–D5 and the
  `N selected` info (next to `sort:`, `never played`, `loading…`).
- `ListPane`: selection support (D6, D7, D14) for any owner that opts in. Library and Queue
  opt in. Logs, Download and Settings don't.
- Help `KEYMAP`, the key bar and `docs/modules/tui.md` are updated with the new keys.

## Risks
- `Ins` is missing on some compact keyboards. Accepted for now. Another binding can be
  added later.
- Terminals may not report `Alt+↑/↓` (some send them as escape sequences crossterm still
  decodes. A few may swallow them). Check this in the real run.
- Tag terms only use the tags in each loaded song. That is already the case for the `#a #b`
  column.

## Out of scope
- Tag syntax in the queue pane or the Download panes.
- Mouse selection (Ctrl/Shift-click).
- Moving a selected block in the queue.
- Removing `queue.add {tags}` or the daemon's tag expressions (the API keeps them).
