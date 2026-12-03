# AGENTS.md

Rules for any agent working in this repo. Read this file first, then read only the docs
the index below points you to for your current task.

## Workflow: interview → spec → plan → task → review

1. **Interview**: ask the user about anything unclear before designing. Ask about decisions
   that change the architecture or behavior. Don't ask about things you can check in the
   code or settle with a sensible default.
2. **Spec**: write `docs/specs/NNN-slug.md`. It covers *what* and *why*: goals, decisions,
   API and behavior, risks, out of scope. It must not change once a plan based on it is
   active, unless the user agrees.
3. **Plan**: write `docs/plans/NNN-slug.md`. It covers *how*: the files and modules touched
   and an ordered checklist of tasks. Each task must be small enough to do and verify on its
   own, and is tagged with an effort size (see *Session budget*).
4. **Task**: do the tasks one at a time, in order. Tick each one off in the plan as soon as
   it is done and verified (tests or run), then commit (see *Git* below) before starting
   the next task. If reality differs from the plan, update the plan first, then the code.
5. **Review**: when all tasks are done, review the diff against the spec and plan
   (correctness, gaps, leftovers). Update the module docs and the index, then set the plan's
   status to `done` and commit.

### Session budget
Every task in a plan carries an effort size: `S` = 1, `M` = 2, `L` = 4, `XL` = 8 points.
- In one session, keep going to the next task without asking only while the combined size of
  the tasks done in this session stays within one `XL` (8 points). Never chain two `XL` tasks.
- When the next task would go past the budget, stop after committing the current one and
  report to the user. They decide whether to continue.
- If a task turns out bigger than its size, re-size it in the plan; the budget counts the new size.

### Git
The repo uses a **local** git repository only: no remote, never push.
- Commit once per finished task, after it is verified and ticked off in the plan. The
  commit includes the code, the plan tick and any doc updates for that task.
- Never commit half-done or failing work. If a task can't be finished, stop and tell the
  user instead of committing.
- Message format: `<plan NNN> task N: <short summary>`, e.g. `002 task 3: add deck mixer`.
  Use `<plan NNN> review: ...` for the review commit, and a plain short summary for small
  requests that skipped the plan.
- Before starting a task, check that `git status` is clean. If it isn't, ask the user
  what to do with the leftover changes.
- The review step can use `git diff <first-task-commit>^..HEAD` to see the plan's full diff.
- Don't rewrite history (no amend, rebase or reset of existing commits) unless the user
  asks.

### Skipping
A request may skip interview, spec and plan when it is small. Small means:
- a bug fix, tweak or refactor confined to one area,
- no new public behavior, API endpoint or dependency,
- no design decision the user would want to weigh in on.

Small requests still need a **task** and a **review**, and must update the module docs if
they change how a module works. When in doubt, ask the user.

### Splitting
If a spec covers several independent subsystems, or a plan grows past about 10 tasks or
spans unrelated modules, split it into several plans (`NNN-slug-part1.md`, `...-part2.md`,
or separately named plans). Each plan links back to its spec and lists the plans it depends
on. A very large spec can be split into several specs in the same way.

### One active plan
- Only **one** plan may have `status: active` at any time. It is the one recorded in
  *Current state* below.
- Finish it (`done`) or park it (`paused`, with a note saying why) before activating
  another.
- New ideas that come up mid-plan go into a new plan with `status: draft`, not into the
  active one.

### Plan file format
```markdown
---
status: draft | active | paused | done
spec: docs/specs/NNN-slug.md
depends_on: [docs/plans/...]
---
# Plan NNN: <title>
## Scope
## Files / modules touched
## Tasks
- [ ] 1. [M] ...
- [ ] 2. [S] ...
## Review notes
```

## Documentation folder
`docs/` is the map of the codebase. Use it so you can work on one section of the code
without reading everything.

- `docs/specs/`: specs (what and why).
- `docs/plans/`: plans and task checklists (how), with their status. Finished (`done`)
  plans move to `docs/plans/archive/`; their `depends_on` links point there.
- `docs/intent/`: parked feature ideas, not yet specced, with the decisions agreed so far.
  Start from one of these when its work is picked up.
- `docs/modules/<module>.md`: one file per code area. It records the module's purpose,
  main files, public interfaces, data flow, invariants and gotchas. Create it when the
  module is first created, and update it whenever a change alters any of those things.

Keep docs short and factual. Describe what the code *is*, not its history; git keeps the
history.

## Current state
Draft: `docs/plans/018-ytmusic-cookies.md`. No active plan.
(spec 012). Parked ideas are in `docs/intent/`.
Plans 001–017, 019 and 020 are `done` (archived).

## Docs index: what to read and when
Keep this table in sync. Add a row whenever a doc is created, and remove the row when a
doc is deleted.

| Doc | Read when |
|---|---|
| `docs/specs/001-yamp-v1.md` | Any work on v1: architecture, decisions, API, queue behavior |
| `docs/specs/002-single-binary.md` | Single `yamp` binary: auto/daemon/TUI modes, detection, quit prompt |
| `docs/specs/003-metadata-and-tui.md` | Download metadata, song edit API, queue ops; TUI status bar, logs, queue selection, song modal, search modal |
| `docs/specs/004-tui-polish.md` | TUI polish: transport buttons, LED volume, animation, popup shadow, mouse |
| `docs/specs/005-lyrics-fetch.md` | Lyrics fetching (LRCLIB), check marker, manual fetch, rolling synced lyrics |
| `docs/specs/006-live-spectrum.md` | Live spectrum: sink tap, FFT bands, `spectrum.subscribe`, TUI equalizer + big visualizer |
| `docs/specs/007-stop-daemon.md` | `yamp --stop`, attached-TUI quit prompt (default no) |
| `docs/specs/008-lyrics-sync.md` | Lyrics with mismatched duration: fallback hits, needs-sync flag, `[+T]`/`[-T]` gap tags |
| `docs/specs/009-mouse-lists-finder.md` | Mouse on lists (click/double-click/wheel, popups), `Ctrl-P` fuzzy finder (nucleo) |
| `docs/specs/010-play-stats.md` | Play stats: what counts as a play, `plays` history, sort/filter by plays, reset, TUI columns |
| `docs/specs/011-tui-panes.md` | TUI redesign: nav pane, focus + panes, list pane with filter row, key bar, toasts, backdrop, Library/Download/Settings sections |
| `docs/specs/012-ytmusic-cookies.md` | `ytmusic` provider (InnerTube search, music.youtube.com downloads), browser cookies for yt-dlp (auto-detect, setting, TUI row) |
| `docs/plans/018-ytmusic-cookies.md` | Draft: tasks for spec 012 |
| `docs/plans/archive/025-agent-download-instructions.md` | Done: Markdown agent rules for tagging downloads and maintaining one hour per requested category |
| `docs/specs/013-tui-daemon-settings.md` | Daemon settings in the TUI Settings section: Daemon/TUI groups, lyrics toggle, path edit, read-only address |
| `docs/specs/014-library-refinement.md` | Library filter row tag syntax (`#tag`, `-#tag`, `\|`), `t`/`x`/`P` removed, `Ins`/`*` selection in Library + Queue, `queue.remove {indices}`, queue `Alt+↑/↓` |
| `docs/specs/015-library-mini-spectrum.md` | Optional one-line audio-reactive spectrum bar in the Library mini-player |
| `docs/specs/016-queue-shuffle.md` | Shuffle the current queue while keeping the current song fixed |
| `docs/specs/017-library-tags-marquee.md` | Selected Library Tags cell marquee for reading long tag lists |
| `docs/specs/018-delete-song.md` | Hard-delete songs and files, best-effort bulk deletion, queue coordination, API and TUI confirmation |
| `docs/specs/019-agent-download-instructions.md` | Markdown agent instructions for tagging downloads and maintaining one hour of listening per requested category |
| `docs/specs/020-audio-device.md` | Audio device recovery, persisted output selection, API/events, and TUI picker |
| `docs/plans/archive/026-audio-device.md` | Done: audio device recovery, persistence, API/events, and TUI output picker (spec 020) |
| `docs/intent/audio-device.md` | Specced: audio device auto-recovery + TUI output picker; links to spec 020 and plan 026 |
| `docs/intent/loudness.md` | Parked: EBU R128 loudness normalization; agreed points and open questions |
| `docs/intent/windows.md` | Parked: Windows single-exe support; Unix-only spots found, open questions |
| `docs/intent/managed-ytdlp.md` | Parked: auto-download + self-update yt-dlp; proposed approach, open questions |
| `docs/intent/delete-song.md` | Parked: delete a song from library + disk (API, queue, TUI confirm); proposed approach, open questions |
| `docs/plans/archive/020-library-refinement.md` | Done: filter row tag syntax + hint, `t`/`x`/`P` removed, `ListPane` selection (`Ins`/`*`) in Library + Queue, `queue.remove {indices}`, queue `Del`/`Alt+↑/↓`; review notes list known limits |
| `docs/plans/archive/021-library-mini-spectrum.md` | Done: optional one-line spectrum bar in the Library mini-player |
| `docs/plans/archive/022-queue-shuffle.md` | Done: current queue shuffle in player, API, REST/WebSocket, and TUI |
| `docs/plans/archive/023-library-tags-marquee.md` | Done: selected Library Tags cell marquee |
| `docs/plans/archive/024-delete-song.md` | Done: hard-delete songs and files, best-effort bulk deletion, queue coordination, API and TUI confirmation |
| `docs/plans/archive/019-tui-daemon-settings.md` | Done: daemon settings in the TUI Settings section (fetch/set plumbing, Daemon/TUI groups, lyrics toggle, path edit + library confirm, `Prompt` text cursor); review notes list known limits |
| `docs/plans/archive/017-tui-download-settings.md` | Done: Download search pane (`ListPane` search mode), Settings section + `tui.toml`, search popup and `Ctrl-F` removed (spec 011 part 3); review notes list known limits |
| `docs/plans/archive/016-tui-panes.md` | Done: list pane + filter row on every list, shared queue pane, Library load-all + mini player, lyrics pane, finder/visualizer/`j`/`k` removed (spec 011 part 2); review notes list known limits |
| `docs/plans/archive/015-tui-shell.md` | Done: nav pane + `Alt+N`, pane focus + `Tab`, clickable key bar, toasts, quit dialog, popup backdrop (spec 011 part 1); review notes list known limits |
| `docs/plans/archive/014-play-stats.md` | Done: `plays` history, play counting in the player, `library.songs` `sort`/`played`, `library.reset_plays`, TUI `Plays`/`Last` columns, `o`/`u`, song popup `X`; review notes list known limits |
| `docs/plans/archive/013-mouse-lists-finder.md` | Done: mouse on lists (row hits, popup layers, double-click, wheel), `nucleo` fuzzy finder (`Ctrl-P`); review notes list known limits |
| `docs/plans/archive/012-lyrics-sync.md` | Done: lyrics sync (fallback hits, needs-sync flag, `library.mark_lyrics_synced`, LRC gap tags, TUI `S`); review notes list known limits |
| `docs/plans/archive/011-stop-daemon.md` | Done: `yamp --stop`, attached-TUI quit prompt `[y/N]`; review notes list known limits |
| `docs/plans/archive/010-live-spectrum.md` | Done: spectrum analyzer + sink tap, `spectrum.subscribe` per WS connection, TUI live equalizer, big visualizer (`v`, `r`, `◂`/`▸`); review notes list known limits |
| `docs/plans/archive/009-lyrics-fetch.md` | Done: LRCLIB client, lyrics source/checks, `library.fetch_lyrics`, auto-fetch on play, TUI LRC parser + rolling lyrics panel, song modal `F`; review notes list known limits |
| `docs/plans/archive/008-tui-polish.md` | Done: frame tick, smooth progress, animation, popup shadow, boombox player box, tape-deck keys, mouse; review notes list known limits |
| `docs/plans/archive/007-tui-workflow.md` | Done: TUI status bar + key hints, Logs tab, queue selection, song modal + metadata form, search modal, jobs-only Download tab; review notes list known limits |
| `docs/plans/archive/001-daemon-core.md` | Done: workspace, config, library/DB/scanner, audio engine, queue, player actor; review notes list known limits |
| `docs/plans/archive/002-daemon-api.md` | Done: proto types, dispatcher, HTTP/WS server, agent index, settings; review notes list known limits |
| `docs/plans/archive/003-provider-ytdlp.md` | Done: provider trait/manager, yt-dlp search/download, REST/WS wiring; review notes list known limits |
| `docs/plans/archive/004-tui.md` | Done: TUI client (views, WS client, keymap); review notes list known limits |
| `docs/plans/archive/006-metadata-daemon.md` | Done: download metadata (resolve/rename/tag), song edit API, year/genre, identity, queue editing, dedup, auto-enqueue; review notes list known limits |
| `docs/plans/archive/005-single-binary.md` | Done: single `yamp` binary, daemon.info/shutdown, quit prompt; review notes list known limits |
| `docs/modules/proto.md` | Wire types: methods, DTOs, events, WS envelopes, error codes |
| `docs/modules/api.md` | HTTP server: route table, generic handler, Host/Origin guard, error responses |
| `docs/modules/library.md` | Library DB schema, tags/lyrics queries, scanner, tag expressions |
| `docs/modules/audio.md` | Audio engine: decoder, resampler, node pipeline, outputs, flush/position logic |
| `docs/modules/player.md` | Queue logic (commands, effects, edge-case choices), player actor |
| `docs/modules/provider.md` | Provider trait, ProviderManager (download jobs), yt-dlp provider |
| `docs/modules/tui.md` | TUI library: WS client, state store, event loop, views, keymap, mouse, finder |
| `docs/modules/yampd.md` | Daemon library: config file, startup, shutdown |
| `docs/modules/yamp.md` | The `yamp` binary: arg modes, auto start/attach |
