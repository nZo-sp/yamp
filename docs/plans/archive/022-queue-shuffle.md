---
status: done
spec: docs/specs/016-queue-shuffle.md
depends_on: []
---
# Plan 022: current queue shuffle

## Scope
Implement the current-queue shuffle operation across queue logic, daemon/API, and TUI.

## Files / modules touched
- `crates/yamp-player/src/queue.rs`, `actor.rs`
- `crates/yamp-proto/src/method.rs`
- `crates/yampd/src/dispatch.rs`, HTTP route/index tests
- `crates/yamp-tui/src/views/queue.rs`, app/help tests as needed
- `docs/modules/player.md`, `docs/modules/api.md`, `docs/modules/tui.md`
- `docs/intent/bugs.md`

## Tasks
- [x] 1. [M] Add queue and player shuffle behavior with deterministic tests.
- [ ] 2. [M] Add the `queue.shuffle` method, dispatcher, REST route, and protocol/API tests.
- [x] 3. [M] Add the TUI queue action, key/help text, and client request tests.
- [x] 4. [S] Review the implementation, update module docs and bug intent, archive the plan.

## Review notes
- Current song/index remain fixed; empty, one-entry, and no-current queues are covered.
- `cargo test -p yamp-player -p yamp-proto -p yampd -p yamp-tui` passes.
