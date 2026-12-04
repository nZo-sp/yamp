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
Active: none. Paused: none.
Draft: `docs/plans/018-ytmusic-cookies.md`.
(spec 012). Parked ideas are in `docs/intent/`.
Completed implementation details are kept in `docs/modules/`; obsolete archived plans are
removed after their corresponding work is documented.

## Docs index: what to read and when
Keep this table in sync. Add a row whenever a doc is created, and remove the row when a
doc is deleted.

| Doc | Read when |
|---|---|
| `docs/specs/028-media-keys-and-session.md` | Cross-platform media keys and OS playback metadata |
| `docs/specs/012-ytmusic-cookies.md` | `ytmusic` provider (InnerTube search, music.youtube.com downloads), browser cookies for yt-dlp (auto-detect, setting, TUI row) |
| `docs/plans/018-ytmusic-cookies.md` | Draft: tasks for spec 012 |
| `docs/plans/archive/028-media-keys-and-session.md` | Done: tasks for spec 028; Windows smoke test still pending |
| `docs/reference.md` | Human-facing daemon, TUI, HTTP API, lyrics, and download reference |
| `docs/intent/loudness.md` | Parked: EBU R128 loudness normalization; agreed points and open questions |
| `docs/intent/delete-song.md` | Parked: delete a song from library + disk (API, queue, TUI confirm); proposed approach, open questions |
| `docs/intent/windows-auto-update.md` | Parked: startup GitHub release checks and confirmed Windows updates |
| `docs/intent/streaming.md` | Parked: phone web UI + audio streamed from a headless (NAS) daemon; open questions |
| `docs/intent/linux-release.md` | Parked: Linux binary in the GitHub release (no install script) |
| `docs/intent/windows-editor.md` | Parked bug: external editor broken on Windows (Notepad bad file name, VS Code empty/unsaveable); likely `cmd` quoting and missing `--wait` |
| `docs/intent/audio-effects.md` | Parked: runtime-configurable node pipeline for effects, parametric EQ first |
| `docs/modules/proto.md` | Wire types: methods, DTOs, events, WS envelopes, error codes |
| `docs/modules/api.md` | HTTP server: route table, generic handler, Host/Origin guard, error responses |
| `docs/modules/library.md` | Library DB schema, tags/lyrics queries, scanner, tag expressions |
| `docs/modules/audio.md` | Audio engine: decoder, resampler, node pipeline, outputs, flush/position logic |
| `docs/modules/player.md` | Queue logic (commands, effects, edge-case choices), player actor |
| `docs/modules/provider.md` | Provider trait, ProviderManager (download jobs), yt-dlp provider |
| `docs/modules/tui.md` | TUI library: WS client, state store, event loop, views, keymap, mouse, finder |
| `docs/modules/media.md` | OS media session crate: snapshot model, `Backend` trait, fake, MPRIS/SMTC backends |
| `docs/modules/yampd.md` | Daemon library: config file, startup, shutdown |
| `docs/modules/yamp.md` | The `yamp` binary: arg modes, auto start/attach |
