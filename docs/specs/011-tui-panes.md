# Spec 011: TUI panes, focus and sections

Status: **agreed** (2026-12-02; user notes + interview answers; items marked *(agent)* were
chosen by the agent and are open to change).

Touches `yamp-tui` (and `yamp` only for the settings file path if needed). No daemon or API
change.

## Problem
The TUI is a set of views with mostly global keys, plus three popups (search, finder, song)
that overlap the views. The same key does different things depending on a hidden mode;
clearing the queue works from anywhere; the queue is only visible in Now playing even though
the Library acts on it; searching the library and the network happens in one confusing popup;
the status bar mixes connection state, prompts, messages and hints.

## Goals
1. The screen is made of **panes**; exactly one has focus, it is highlighted, and keys act on
   it. A pane's item keys are the same in every section it appears in.
2. Navigation between sections is a pane of its own at the top, with `Alt+N` shortcuts and
   mouse clicks.
3. A bottom **key bar**, common to all sections, shows the focused pane's keys and is
   clickable.
4. Every list pane can be filtered instantly from a **filter row** at its top; the Library
   filters the whole library as you type. The finder popup and the search popup go away.
5. Download gets the network search; Settings is a new section (stored TUI preferences).

## Decisions
| # | Decision | Why |
|---|---|---|
| N1 | **Nav pane:** a rounded bordered pane at the top, title `yamp` (coloured), holding the section buttons `Now playing │ Library │ Download │ Logs │ Settings`, the active one highlighted. It is never focused. `Alt+1`…`Alt+5` open a section; `Alt+←`/`Alt+→` go to the previous/next one *(agent)*; a click on a button opens it. Focus then goes to that section's default pane (or the pane focused last time in it). | Terminals don't report a bare `Alt` press, so "press Alt to focus the bar" isn't possible; `Alt+N`, `Alt+←/→` and clicks cover it. |
| N2 | **Connection state** lives in the nav pane: the `yamp` title colour (green connected, yellow connecting, red disconnected) and, when not connected, a short text on its right (`disconnected · retry in 2s`). | It must stay visible; a toast would disappear. |
| F1 | **Focus:** `Tab`/`Shift-Tab` cycle the panes of the current section; a click inside a pane focuses it. The focused pane has a highlighted border (bold, accent colour) and title; others are dim. Popups take focus while open. | User choice. |
| F2 | **Key routing:** popup → focused pane → global keys. Global keys (all sections): `space` toggle, `n`/`p` next/prev, `+`/`-` volume, `←`/`→` seek, `L` loop, `s` stop, `Tab`/`S-Tab`, `Alt+N`, `?` help, `q`/`Ctrl-C` quit. Everything else belongs to a pane (e.g. `C` clear queue works only with the queue pane focused). | User choice: keys act on the focused pane. |
| F3 | **No `j`/`k`** anywhere: lists move with `↑`/`↓` (`g`/`G` top/bottom, `PgUp`/`PgDn` page). `J`/`K` keep their meaning where they move an item (queue) or scroll (song popup lyrics). | User choice: arrows are enough. |
| L1 | **List pane** (one reusable component): a filter row as row 0, then the items; cursor, scrolling, mouse hits (spec 009 M1–M2), its `KEYMAP` section. Used by queue, library, download results, download jobs and logs. | User choice: one component, one behaviour. |
| L2 | **Filter row:** reached with `↑` from the first item, or `/` from anywhere in the pane *(agent)*. While the cursor is on it, it takes every printable key (including `space`, `n`, `p`, which then don't reach the global map); `↓`/`Enter` go to the first item, `Esc` clears the query if not empty, else goes to the first item. Filtering is instant (nucleo, as spec 009 F2) on the pane's display lines; blank = all, in the pane's own order. | User choice (the filter is a row). Typing-anywhere would remove all letter keys. |
| L3 | **Same keys everywhere:** a pane's item keys don't depend on the section. Queue: `Enter` jump, `d`/`Del` remove, `J`/`K` move (disabled while filtered: moving inside a filtered list is ambiguous), `C` clear, `i` song popup. Library: `Enter` play now, `a` end, `A` next, `i` song popup, `o` sort, `u` never played, `t` tag expression, `x` clear filters, `P` play tags, `R` rescan. | User choice. |
| K1 | **Key bar:** one row at the bottom of every section: the focused pane's (or top popup's) hinted keys from `KEYMAP`, then `? help`. Each entry shows the key highlighted and its label; a click = pressing the key. It replaces the status bar. | User choice. |
| T1 | **Toasts** replace the status bar messages: a small box in the bottom-right corner above the key bar; info lasts 3 s, errors (red) 5 s; a newer one replaces the older *(agent)*. All toasts are still logged. | User choice. |
| T2 | **Connected toast:** none on the first connect when this TUI started the daemon (`owns_daemon`); otherwise `connected` on the first connect and `reconnected` after a drop. | User choice. |
| T3 | **Quit prompt** becomes a small dialog (`Stop the daemon too? [Y/n]` / `[y/N]`, same rules as spec 007). | The status bar is gone. |
| P1 | **Popups** (song popup, metadata form, quit dialog, help) draw over a **full backdrop**: every cell of the screen under them is dimmed. No shadow. | User choice. |
| S1 | **Now playing:** player box (as today), below it **lyrics** pane (left) and **queue** pane (right), or stacked under 80 columns. The lyrics pane is always shown in the full layout: timed lyrics roll (spec 005/008), plain lyrics show as static text (scrollable when focused), none → `no lyrics`. Compact layout: player box + queue only. The big visualizer (`v`, `r`) is removed. | User choice. |
| S2 | **Library:** a one-line **mini player** at the top (state icon, title — artist, progress, time, volume; clickable transport symbols), then the **library** pane (left, ~60 %) and the **queue** pane (right); stacked under 100 columns *(agent)*. Default focus: library. | User choice: show the always-active keys and the queue the library acts on. |
| S3 | **Library data:** the TUI loads every song matching the daemon-side filters (`t` tag expression, `u` never played, `o` sort) with `library.songs` pages of 1000 (as the finder did), and reloads on library change, reconnect, or when one of those changes. The filter row then matches instantly on the loaded songs (`title — artist · album  #tag …`, so `#rock` matches tags). Blank query = the sort order; non-blank = best match first. The filter line shows `sort:`, `never played` and the tag expression when set. | User agreed: the old server paging can't filter as you type. |
| S4 | **Download:** a **search** pane (query in its filter row, `Enter` searches the chosen provider; `o` next provider; results show `✓` when already in the library) and the **jobs** pane below. Remote result keys as the old search popup (`Enter`/`a`/`A` download + enqueue, `d` download only, `i` on a `✓` hit). The search is remote only. | User choice: the library has its own filter. |
| S5 | **Logs:** one list pane (filter row filters log lines). | Same component. |
| S6 | **Settings:** a list of settings, `←`/`→` or `Enter` change the selected one. First (only) setting: **spectrum fps** (10/20/30). Stored in `$XDG_CONFIG_HOME/yamp/tui.toml` (TUI side, per user), loaded at start, written on change. | User choice: TUI-side file. |
| R1 | **Removed:** search popup (`/` global), finder popup (`Ctrl-P`), status bar, popup shadow, big visualizer (`v`, `r`, `◂ N fps ▸`), `j`/`k`. | Replaced by the above. |

## Behaviour notes
- The spectrum subscription (spec 006) is wanted while Now playing shows the full layout, at
  the Settings fps.
- The song popup keeps its keys (minus `j`/`k`); `Enter` there still enqueues now.
- The help overlay `?` stays, listing every section and pane.
- Mouse: popups still block what's under them (spec 009 M4); the nav pane, key bar and mini
  player don't react under a popup.

## Risks
- `Alt+N` arrives as `ESC` + key in many terminals; crossterm decodes it, but a slow link can
  split it into `Esc` then `N`. Clicks and `Alt+←/→` remain.
- Loading the whole library into the TUI: fine for tens of thousands of songs (the finder
  already did); larger libraries load in pages and filter what has arrived.
- Big rewrite of the TUI's view layer: done in three plans so each step ships working.

## Out of scope
- Daemon settings (music folder, provider…) in the Settings section.
- Rebindable keys, themes.
- Filtering the queue by fields other than the display line.
