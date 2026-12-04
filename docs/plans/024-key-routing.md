---
status: active
spec: docs/specs/024-key-routing.md
depends_on: []
---
# Plan 024: Layered TUI key and mouse routing

## Scope

Implement spec 024 as a behavior-preserving refactor of `yamp-tui` input routing,
including the unified modal stack, declarative bindings, and shared mouse/key
layer selection.

## Files / modules touched

- `crates/yamp-tui/src/app.rs`: layer model, modal state, key/mouse routing,
  focus/context derivation.
- `crates/yamp-tui/src/mouse.rs`: shared layer routing inputs if needed.
- `crates/yamp-tui/src/views/help.rs`: declarative binding definitions and help
  rendering.
- `crates/yamp-tui/src/views/mod.rs`: key-bar binding lookup.
- `crates/yamp-tui/src/views/{quit,input,song,settings}.rs`: modal/prompt state
  integration as required.
- `docs/modules/tui.md`, `docs/AGENTS.md` or repository `AGENTS.md`: module/index
  documentation updates as appropriate.

## Tasks

- [ ] 1. [M] Define the derived layer and binding types, and represent quit,
      help, and delete-confirm as entries in the unified modal-layer model.
- [ ] 2. [L] Implement App-owned keyboard dispatch with pinned-top bindings,
      blocking layers, modal Esc handling, and unchanged existing actions.
- [ ] 3. [M] Replace independent `has_focus`, `hint_context`,
      `filter_row_focused`, and popup-layer decisions with the derived layer
      stack.
- [ ] 4. [M] Convert help/key-bar routing metadata to declarative bindings and
      remove duplicate `KEYMAP` definitions.
- [ ] 5. [M] Route mouse events and list gating through the same layer stack,
      preserving existing hit behavior.
- [ ] 6. [S] Add/adjust regression tests, update module docs and the docs index,
      run the workspace verification, and complete the review.

## Review notes
