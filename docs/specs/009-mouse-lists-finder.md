# Spec 009: Mouse on lists, fuzzy finder

Status: **agreed** (2026-12-01; interview answers, finder keys chosen by the agent).

Touches `yamp-tui` only. No daemon or API change.

## Problem
The mouse works on the player box and the header tabs only (spec 004 left lists out). Lists
need the keyboard to move. Finding one song means opening the Library, typing a filter and
submitting it, or the search popup, which waits for Enter and also hits the network.

## Goals
1. Every list in the TUI can be used with the mouse: click to select, double-click to act,
   wheel to scroll.
2. One key, in any view, opens a finder that filters the whole library as you type, like
   fzf, and plays or queues the hit without leaving the current view.

## Decisions
| # | Decision | Why |
|---|---|---|
| M1 | **Click** (left button down) on a list row moves that list's cursor to the row. **Double-click** = two left clicks on the same row of the same list within 400 ms (crossterm has no double-click event); it does what `Enter` does there. The first click of the pair has already selected the row. | User choice. |
| M2 | **Wheel** over a list moves its cursor by 3 rows per notch, through the same code as `j`/`k` (so the Library goes to the next/previous page at the edges the way the keys do). Over Logs and the song popup's lyrics it scrolls 3 lines. | One rule; scrolling follows the cursor because the lists keep the cursor in view. |
| M3 | **Where:** queue (double-click = jump), Library (= enqueue now), Download jobs (= `Enter` on a finished job), Logs (wheel only), search popup library and remote hits (= `Enter`), song popup tags (click/wheel select; double-click does nothing) and lyrics (wheel), finder hits (= `Enter`). The lyrics panel, help overlay and quit prompt don't react. | User choice: everything, popups included. |
| M4 | **Popups:** while a popup is open, only the topmost popup's areas react; clicks elsewhere do nothing (`Esc` still closes). The player box and tabs don't react while a popup is open, as today. | A click must never act on a view hidden under a popup. |
| M5 | **Hit areas:** each list records, while drawing, one area per visible row with its list and item index (the first visible index comes from the `ListState` offset after rendering). Hits carry the popup layer they were drawn in. | Same frame-recorded `Hits` as spec 004; no layout math duplicated. |
| F1 | **Finder:** `Ctrl-P` in any view (also over a popup) opens a centred popup with a query line and a hit list. The TUI loads every song (`library.songs`, pages of 1000 until `total`) when the finder opens and again when the library changes or the connection comes back while it is open; it matches what has loaded so far while loading (`loading 1000/4200…`). | User choice: local matching, instant. |
| F2 | **Matching:** `nucleo-matcher` (fzf-like, smart case, Unicode-normalized so `e` matches `é`). The text of a song is its display line `title — artist · album  #tag #tag` (missing parts left out); the query is split on spaces, every word must match (fzf syntax such as `^`, `$`, `'`, `!` works). Hits sorted by score, ties in library order. Empty query = all songs in library order. Matched characters are highlighted; missing songs are dim, as in the Library. | User choice (nucleo, title/artist/album/tags). Matching on the shown line makes highlighting exact. |
| F3 | **Finder keys:** typing edits the query (`Backspace`, `Ctrl-U`, `Ctrl-W` as in other prompts). `↑`/`↓` or `Ctrl-K`/`Ctrl-J` move. `Enter` play now and close. `Tab` play next, `Ctrl-E` add at the end; both keep the finder open (status bar `added …`) so several songs can be queued. `Ctrl-O` opens the song popup on top. `Esc` (or `Ctrl-P` again) closes. | Letters must go to the query, so actions use `Enter`/`Tab`/Ctrl keys. |
| F4 | **Dependency:** `nucleo-matcher` 0.3 (MPL-2.0, from the Helix editor; deps `memchr`, `unicode-segmentation`), used by `yamp-tui` only. | User choice. |

## Behaviour notes
- The finder's song list is kept while the TUI runs and reloaded only when stale (library
  revision or connection changed), so reopening it is instant.
- With 20 000+ songs, matching runs on every key on the UI thread; nucleo handles that in a
  few ms. No background thread.
- Double-click timing uses the event time in the app, so it is testable with a fake clock.

## Risks
- Terminals that don't send mouse events (or with mouse capture off) lose nothing: every
  action keeps its key.
- `Ctrl-P` may be taken by a terminal multiplexer setup; the help lists it, and it can be
  rebound later if needed.

## Out of scope
- Dragging (queue reorder by drag, selection ranges), right-click menus.
- Mouse in the metadata form and the text prompts.
- Matching in the daemon, a fuzzy API method for agents.
- Multi-select in the finder.
