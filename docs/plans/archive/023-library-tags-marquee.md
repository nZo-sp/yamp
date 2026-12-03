---
status: done
spec: docs/specs/017-library-tags-marquee.md
depends_on: []
---
# Plan 023: Library tags marquee

## Scope

Implement the selected-row Tags marquee described by spec 017.

## Files / modules touched

- `crates/yamp-tui/src/views/anim.rs`: marquee timing helper behavior/tests if
  needed.
- `crates/yamp-tui/src/views/library.rs`: selected Tags cell rendering and
  visibility predicate.
- `crates/yamp-tui/src/app.rs`: include an overflowing selected Library Tags cell
  in the frame animation predicate.
- `docs/modules/tui.md`, `AGENTS.md`: document the behavior and index.

## Tasks

- [x] 1. [M] Add pure selected-tag marquee rendering and tests, including
  selection/filter/reset behavior and preservation of normal truncation.
- [x] 2. [S] Integrate the marquee into TUI animation scheduling and verify
  focused/unfocused Library and non-overflow cases.
- [x] 3. [S] Review against the spec, update module/index docs, archive this
  plan, and run the relevant test suite.

## Review notes

- Implemented with the existing pure marquee helper and frame clock.
- Only the selected Library Tags cell animates when its rendered content
  overflows; non-selected rows retain normal truncation and filtering marks.
- `cargo test -p yamp-tui` passes (145 tests).
