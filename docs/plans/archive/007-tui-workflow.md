---
status: done
spec: docs/specs/003-metadata-and-tui.md
depends_on: [docs/plans/archive/004-tui.md, docs/plans/archive/006-metadata-daemon.md]
---
# Plan 007: TUI workflow (status bar, logs, queue selection, song and search modals)

## Scope
Part B of spec 003: T1–T5, TUI only. Uses the API from plan 006 (`player.jump`,
`queue.remove`/`queue.move`, `library.update_song`, `downloads.add enqueue`).

Design choices made here (spec left them to the plan, or settled with the user):
- **Messages (T1)**: `Notice { text, level: Info | Error, until: Option<Instant> }`; errors
  expire after 5 s, info messages when replaced. Expiry is one more `select!` branch
  (`sleep_until` on the earliest deadline), like the quit prompt's `stop_deadline`, so the
  loop still has no timer while idle.
- **Key hints (T1)**: each `KEYMAP` entry gets a `hint: Option<&str>` (a short label; the
  full descriptions are too long for one line); the status bar's right side shows the
  hinted entries of the focused context (modal first, else a focused prompt, else view),
  then `? help`, whole entries dropped from the right to fit. Same table as `?`, so they
  can't drift.
- **Log timestamps (T2)**: UTC `HH:MM:SS` from `SystemTime` (user choice: no new
  dependency). The header says `UTC`.
- **Log entries (T2)**: a `Log` ring buffer (500) in `App`; one `log(level, text)` call
  also used by `notice()`, so every status-bar message is logged.
- **Queue cursor (T3)**: an index into `Store.queue`, clamped when the queue shrinks; it
  stays put on `track_changed`. `J`/`K` send `queue.move` and move the cursor with the
  entry optimistically (the `queue_changed` event confirms).
- **Modals (T4, T5)**: `App.modals: Vec<Modal>` (`Song`, `Search`; topmost last, max
  depth 2), drawn over the view. The modal state stays in `App` fields (`song`, later
  `search`): there is only ever one of each. Keys go to the top modal first, then the
  global map (except while a text field has focus); `Esc` the modal ignores pops it.
  Switching views (`Tab`, `/`) closes all modals. `i` inside the search modal stacks the
  song modal on top (`Esc` returns to search).
- **Song edit (T4, M4)**: inline form in the song modal (user choice): fields title /
  artist / album / year / genre, `Tab`/`↑↓` move, `Enter` saves (`library.update_song`
  with only the changed fields), `Esc` cancels. `file_written: false` → the warning goes to
  the status bar (as info) and the log.
- **Library filter key (T5)**: `/` opens the search modal everywhere; the Library text
  filter moves to `f` (user choice); `t` stays the tag filter.
- **Search (T5)**: on submit, `library.songs {q, limit: 10}` and `providers.search {limit:
  10}` on the current provider, each with `Tag::*(generation)`; `o` in the modal cycles
  providers. "Already in library" marker: per remote hit, `library.songs {q: "[<id>]",
  limit: 1}` (path substring match; LIKE wildcards are literal).
- **Remote hit actions**: `Enter` = `downloads.add enqueue now`, `a`/`A` = `end`/`next`,
  `d` = no enqueue. A hit already in the library acts like the library song instead.

## Files / modules touched
- `crates/yamp-tui/src/app.rs`: notices/timer, log, modal stack and key routing, tabs,
  new `Tag`s.
- `crates/yamp-tui/src/state.rs`: queue cursor helpers if needed.
- `crates/yamp-tui/src/views/`: `mod.rs` (status bar, modal drawing), `help.rs` (hint
  flags, new keys), new `logs.rs`, `now_playing.rs` (cursor), `song.rs` (modal + form),
  new `search.rs`, `download.rs` (jobs list only), `library.rs` (`f` filter).
- Docs: `docs/modules/tui.md`, README (TUI section), `AGENTS.md`.

## Tasks
- [x] 1. [M] Status bar (T1): `Notice` with level and expiry, `select!` timer branch;
  right side key hints from `KEYMAP` `hint` flags per context. Tests: expiry/replacement
  logic, hints for each view fit/truncate.
- [x] 2. [M] Logs tab (T2): `Log` ring buffer (500), UTC timestamps; entries for failed
  commands, daemon `error` events, connect/disconnect, download queued/finished/failed,
  `library_changed`, rescans and queue edits sent from this TUI, every notice. `Logs` view:
  `↑↓`/`jk`/`g`/`G`, follows the tail unless scrolled up. Tests: cap, follow/scroll.
- [x] 3. [M] Queue selection (T3): cursor in Now playing (starts on the current entry,
  scrolls into view, stays put on track change, clamped on shrink); styles playing `▶` +
  accent, selected reversed, combined. `Enter` jump, `d`/`Del` remove, `J`/`K` move
  down/up (cursor follows). Tests: cursor rules, the sent methods.
- [x] 4. [L] Song modal (T4): the Song tab becomes a modal over any view; tabs: Now
  playing, Library, Download, Logs. `i` from library row, queue entry, finished download;
  `Esc` closes. Existing keys (tags, lyrics editor, enqueue) keep working inside it; modal
  key routing and drawing; shows year/genre. Tests: open/close from each view, routing.
- [x] 5. [M] Song metadata form (T4, M4): `E` opens the inline form; sends only changed
  fields; empty title rejected locally; `file_written: false` warning to status + log; the
  modal refreshes on `song_updated`. Tests: changed-fields diff, year parsing, warning.
- [x] 6. [L] Search modal (T5): `/` from any view (Library filter → `f`); one field; on
  submit parallel library + remote searches (10 each, generations), two sections filling
  in as replies arrive; `o` cycles provider; per-hit in-library lookup and marker; library
  hit `Enter`/`a`/`A`/`i`; remote hit `Enter`/`a`/`A`/`d` via `downloads.add enqueue`, `i`
  on a marked hit; `Esc` closes. Tests: stale replies dropped, actions → methods, marker.
- [x] 7. [M] Download tab = jobs list (T5): remove the search pane and provider picker
  from `download.rs`; list shows provider, state, progress, path; keys `↑↓`/`jk`/`g`/`G`,
  `Enter`/`a`/`A` enqueue, `i` song modal. Tests: updated `download.rs` tests.
- [x] 8. [S] Help, docs, manual check: `KEYMAP` + `docs/modules/tui.md` + README TUI
  section + `AGENTS.md`; manual pty run against a real daemon: hints, error expiry, logs,
  queue edits, song edit (writable and read-only file), search → download → auto-play.

## Review notes
Diff (`46de546^..HEAD`) checked against spec 003 part B: T1–T5 implemented as planned.
- Manual check (pty, temp library with a read-only file, isolated daemon): key hints per
  view/modal, error expiry after 5 s, Logs entries, queue jump/move/remove, song form on a
  writable file and on a read-only one (warning in the status bar and log), search modal
  from any view with both sections filling in, `✓` marker, `Enter` on a marked hit plays
  the library song without a new download, `d` on a remote hit queues a job (shown in the
  Download tab with its provider) and its failure is logged.
- Not checked by hand: a real download → auto-play. YouTube answered every download from
  this machine with "Sign in to confirm you're not a bot", so jobs failed. The marker was
  checked with a fake `… [<id>].wav` file; the daemon side of `enqueue` was checked in
  plan 006.
- Known limits: the search modal fetches `providers.list` once per connect (a provider that
  becomes available later shows after a reconnect); `o` reruns both searches, not only the
  remote one; the `?` overlay is one column under ~140 columns and is clipped at the
  bottom of short terminals (longer now with the Search section).
