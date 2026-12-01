---
status: done
spec: docs/specs/007-stop-daemon.md
depends_on: [docs/plans/archive/005-single-binary.md]
---
# Plan 011: stop the daemon

## Scope
`yamp --stop` and the attached-TUI quit prompt (default no), per spec 007.

## Files / modules touched
- `crates/yamp/src/main.rs` (`Mode::Stop`, parse, usage), `crates/yamp/src/auto.rs`
  (`stop(addr)`).
- `crates/yamp-tui/src/views/quit.rs` (prompt variant with default), `crates/yamp-tui/src/app.rs`
  (`request_quit`).
- Docs: `docs/modules/yamp.md`, `docs/modules/tui.md`, `README.md`, `AGENTS.md` index.

## Tasks
- [x] 1. [M] `--stop`: parse (+ conflicts), `auto::stop` (probe, raw `POST /daemon/shutdown`,
  wait until gone), usage; tests for parse and stop against a fake server.
- [x] 2. [M] TUI: attached quit prompt `[y/N]` (default keep), owned `[Y/n]` unchanged; tests.
- [x] 3. [S] Docs: yamp/tui modules, README.

## Review notes
- Diff matches spec 007. Workspace tests and clippy are clean. `--stop` was checked against a
  real daemon (temp XDG dirs, port 7399): stop, idempotent re-stop, `--addr localhost:…`.
- `--stop --addr` resolves every address and picks the first one that answers (found while
  testing: `localhost` → `::1` first).
- Not run end to end: the TUI prompt (no tmux in the dev env). It is covered by unit tests
  and reuses the owned prompt's stop flow.
- Known limit: the prompt's default is fixed when it opens. A `q` pressed before the
  `daemon.info` reply arrives gives an owning TUI the `[y/N]` default (the safe side).
