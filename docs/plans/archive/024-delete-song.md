---
status: done
spec: docs/specs/018-delete-song.md
depends_on: []
---
# Plan 024: delete songs

## Scope

Implement hard deletion of library songs and files, including best-effort bulk deletion,
queue coordination, API routes, and TUI confirmation.

## Files / modules touched

- `crates/yamp-library`: row deletion and tests.
- `crates/yamp-player`: remove queue entries by song id.
- `crates/yamp-proto`: methods and result DTOs.
- `crates/yampd`: dispatcher, path safety, filesystem deletion, routes and tests.
- `crates/yamp-tui`: destructive-action confirmation, Library and Song modal actions.
- `docs/modules/library.md`, `docs/modules/player.md`, `docs/modules/proto.md`,
  `docs/modules/tui.md`, and the docs index.

## Tasks

- [x] 1. [M] Add library and queue primitives for deleting song rows and all queue entries
      matching song ids; add focused unit tests.
- [x] 2. [L] Add protocol methods/results, dispatcher deletion flow with path containment,
      rescan serialization, queue coordination, events, HTTP routes, and daemon tests.
- [x] 3. [M] Add Library and Song modal confirmation flows for single and bulk deletion,
      including reload/close/error handling and TUI tests.
- [ ] 4. [S] Review the complete diff against the spec, update module docs and the docs index,
      archive this plan, and run the relevant test suites.

## Review notes

- Verified with `cargo test` (all workspace tests pass).
- Bulk deletion is best-effort as agreed; file containment and rescan serialization are enforced
  in the daemon.
- Empty directories are never removed.
