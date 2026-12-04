---
status: done
spec: removed; implemented behavior is documented in docs/modules/tui.md
depends_on: []
---
# Plan 021: editor and quit-flow bugs

## Scope

Implement the TUI-only editor configuration and ownership-aware quit behavior from spec 021.

## Files / modules touched

- `crates/yamp-tui/src/settings.rs`: persisted editor preference and fallback selection.
- `crates/yamp-tui/src/editor.rs`: configurable command execution and tests.
- `crates/yamp-tui/src/app.rs`: pass the selected editor and stop owned daemons directly.
- `crates/yamp-tui/src/views/settings.rs`: editor row and edit handling.
- `crates/yamp-tui/src/views/quit.rs`: quit state helpers/tests if needed.
- `docs/modules/tui.md`: settings, editor, and quit-flow documentation.
- `AGENTS.md`: documentation index.

## Tasks

- [x] 1. [L] Implement the editor setting/fallback and direct shutdown for owned daemons,
  with focused unit tests for settings, editor invocation, and quit behavior.
- [x] 2. [M] Verify the full TUI test suite, update module/index docs, review the diff against
  spec 021, archive the completed plan, and commit the review.

## Review notes

- `cargo test --workspace` passes.
- Owned TUI quits now shut down directly; attached TUI retains `[y/N]`.
- Editor setting is persisted in `tui.toml` and falls back through `VISUAL`, `EDITOR`, `vi`.
