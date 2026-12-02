---
status: done
spec: docs/specs/011-tui-panes.md
depends_on: [docs/plans/archive/014-play-stats.md]
---
# Plan 015: TUI shell (nav pane, focus, key bar, toasts, backdrop)

## Scope
Spec 011: N1, N2, F1, F2, K1, T1, T2, T3, P1, and the status bar / shadow part of R1.
The panes stay the ones that exist today (Now playing: queue; Library: library; Download:
jobs; Logs: logs); plan 016 adds the new ones. The Settings button arrives with plan 017.

## Files / modules touched
- `crates/yamp-tui/src/app.rs`: `View` switching by `Alt+N` / `Alt+←/→`, `Pane` focus per
  view, key routing (popup → pane → global), `C` only in the queue pane, toasts, quit dialog.
- `crates/yamp-tui/src/views/mod.rs`: nav pane (replaces header tabs), key bar (replaces
  status bar), toast and backdrop drawing (replaces `shadow`), focused-border style.
- `crates/yamp-tui/src/mouse.rs`: `Hit::Nav(View)`, `Hit::Key(KeyEvent)`, pane-focus clicks.
- `crates/yamp-tui/src/notice.rs`: toast lifetime (info 3 s, error 5 s).
- `crates/yamp-tui/src/views/{quit,help}.rs`: quit dialog, keymap sections and hints.
- Docs: `docs/modules/tui.md`, README.

## Tasks
- [x] 1. [M] Nav pane: rounded box titled `yamp` with the view buttons (active highlighted), `Alt+1…4`, `Alt+←/→`, click (`Hit::Nav`); connection state in the title colour + `disconnected · retry in Ns` text (N1, N2) + tests. The full player layout now needs 20 main rows (was 22), so 24-row terminals keep it.
- [x] 2. [M] Focus: `Pane` enum, panes per view with remembered focus, `Tab`/`S-Tab` cycle panes (no longer views), click focuses, focused border/title highlight, routing popup → pane → global; `C` only with the queue pane focused (F1, F2) + tests. Panes for now: `Queue` + `Lyrics` (while shown), `Library`, `Jobs`, `Logs`; KEYMAP splits `Now playing` (v, r) from `Queue`.
- [x] 3. [M] Key bar: bottom row from the focused pane's / top popup's `KEYMAP` hints + `? help`, key highlighted, `Hit::Key` click = key press (K1) + tests. Messages stay right-aligned on the same row until task 4.
- [x] 4. [M] Toasts and quit dialog: remove the status bar; bottom-right toast (info 3 s, error 5 s, newest replaces), no `connected` toast on first connect when `owns_daemon`, `reconnected` after a drop; quit prompt as a dialog (T1–T3) + tests.
- [x] 5. [S] Full backdrop under popups instead of the shadow (P1) + test. The backdrop dims nav + main; the key bar (popup hints) and the toast (drawn last) stay bright.
- [x] 6. [S] Help overlay, module doc, README, AGENTS index.

## Review notes
Reviewed against spec 011 N1, N2, F1, F2, K1, T1–T3, P1 and R1 (status bar, shadow): all in.
Known limits, left to plans 016/017 as planned:
- `/` (search popup) and `Ctrl-P` (finder) are still global keys and `j`/`k` still move lists;
  016 removes the finder and `j`/`k`, 017 the search popup, so F2's global list is final only then.
- The nav pane has 4 sections (`Alt+1…4`); Settings (`Alt+5`) comes with 017.
- The big visualizer (`v`, `r`, `◂ N fps ▸`) is still there; 016 removes it.
- The backdrop uses fixed grey colours, so colours behind a popup are lost (the text stays
  readable). The key bar and toasts are never dimmed.
- A toast covers the bottom-right rows of the main area while shown.
