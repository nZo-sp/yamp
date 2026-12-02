---
status: done
spec: docs/specs/011-tui-panes.md
depends_on: [docs/plans/archive/015-tui-shell.md]
---
# Plan 016: TUI panes (list pane, queue, library, lyrics)

## Scope
Spec 011: F3, L1, L2, L3, S1, S2, S3, S5, and the finder / big visualizer / `j`/`k` part
of R1.

## Files / modules touched
- `crates/yamp-tui/src/views/list_pane.rs` (new): `ListPane` (filter row, cursor, scroll,
  nucleo filter, mouse rows, `/`, `Esc` rules).
- `crates/yamp-tui/src/views/queue.rs` (new, out of `now_playing.rs`): the shared queue pane.
- `crates/yamp-tui/src/views/{library,logs,download,now_playing}.rs`: on `ListPane`;
  Library load-all + mini player layout; lyrics pane always shown; visualizer removed.
- `crates/yamp-tui/src/views/finder.rs`: removed (loader moves to the library).
- `crates/yamp-tui/src/{app,mouse,fuzzy}.rs`, `views/{mod,help}.rs`.
- Docs: `docs/modules/tui.md`, README.

## Tasks
- [x] 1. [L] `ListPane` component: filter row as row 0, `↑` from the first item / `/` to reach it, typing filters instantly, `↓`/`Enter`/`Esc` rules, cursor/scroll/mouse; Logs on it (L1, L2, S5) + tests.
- [x] 2. [M] Queue pane on `ListPane`, shared by any view; keys `Enter`/`d`/`J`/`K`/`C`/`i`, `J`/`K` disabled while filtered; drop `j`/`k` everywhere (L3, F3) + tests.
- [x] 3. [L] Library on `ListPane`: load every song matching `t`/`u`/`o` in pages of 1000 (reload on change/reconnect/filter change), instant filter, blank = sort order; remove the finder popup and `Ctrl-P` (S3) + tests.
- [x] 4. [M] Library view layout: one-line mini player (clickable transport) on top, library + queue panes side by side, stacked under 100 columns (S2) + tests.
- [x] 5. [M] Now playing: lyrics pane always shown in the full layout (timed roll, plain static + scroll when focused, `no lyrics`), hidden in compact; remove the big visualizer `v`/`r` (S1) + tests.
- [x] 6. [S] Download jobs on `ListPane` (filter row) + test.
- [x] 7. [S] Help overlay, module doc, README.

## Review notes
- Task 1: `/` is the list panes' filter key (L2), so the search popup moved to `Ctrl-F`
  until plan 017 replaces it with the Download search pane.
- Task 2: `J`/`K` on a filtered queue give an info toast instead of doing nothing. `/` is
  not in the key bar (the filter row shows it); the help overlay lists it.
- Task 3: the library pane's `x` also clears the filter row (reload only when tags or
  never-played were set). `Esc` on an empty filter row now always leaves it (before, a
  pane with no items kept the cursor there, hiding the owner's keys such as `t`/`u`).
- Task 5: `lrc` lyrics without any stamp show as plain text. The spectrum rate is fixed at
  10 fps (`SPECTRUM_FPS`); plan 017's settings can make it configurable.
- Task 6: the jobs pane filters `provider state title`, so `failed` or `running` narrows the
  list. The cursor stays on its job (by id) as jobs arrive, newest first.
- Review: the diff covers F3, L1–L3, S1–S3, S5 and the finder / big visualizer / `j`/`k`
  part of R1. Known limits: the search popup (`Ctrl-F`) and the Download view's footer hint
  line stay until plan 017 adds the Download search pane; the list pane's filter matches the
  display line only (no per-column filter syntax).
