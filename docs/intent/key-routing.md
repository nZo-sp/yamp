# Intent: layered key routing in the TUI

Status: **specced** (2026-12-04): see `docs/specs/024-key-routing.md` and plans
`archive/024-key-routing-part1.md` / `archive/024-key-routing-part2.md`. The open questions below are answered there.

## Problem
TUI key routing works, but the code for it is scattered:
- `App::on_key` (`crates/yamp-tui/src/app.rs`) already handles keys layer by layer, but
  the order lives in a hand-written chain: quit prompt → help → delete confirm →
  Alt-nav → top modal or focused pane → (`Ignored`) focus guard / Esc pops modal →
  `global_key`.
- The quit prompt, help and delete confirm are separate `App` fields, not modals.
  Each one has its own check.
- Four functions each work out "what is on top" with their own `match (modal, pane)`:
  `on_key`, `has_focus`, `hint_context` and `filter_row_focused`. Mouse handling
  (`on_list`, the popup layer numbers in `mouse.rs`) is a fifth copy.
- `KEYMAP` (`views/help.rs`) is kept in sync with the handlers by hand.

## Idea
Use one stack of input layers. A key goes to the top layer first. Each layer either
handles it or passes it down. Opening a modal puts it on top; closing it gives precedence
back to the layer below.

## Already agreed (2026-12-03)
- **Derive the stack, don't register it.** `fn layers(&self) -> Vec<Layer>` is built
  from the app state on every key (e.g. `enum Layer { Quit, Help, ConfirmDelete,
  Modal(Modal), Pane(Pane), Player }`). There are no subscriber callbacks and no
  unsubscribe on close, so no dead layer can keep eating keys, and there are no
  `&mut App` borrow fights. Opening or closing a modal is just a push or pop on
  `App.modals`.
- **Pinned zones:**
  - top, always first: Ctrl-C and `Alt+N` / `Alt+←/→` section switching, which work even
    over prompts (N1);
  - bottom, the fallback: player and global keys (space, `n`/`p`/`s`/`L`, volume, seek,
    Tab, `q`, `?`). They must stay *below* prompts, or typing in a filter would
    skip tracks.
- **Layers can block.** A layer can stop keys it ignores from going further down (text
  prompts, the Output popup, confirm dialogs), but the pinned-top keys still get through.
  This replaces `has_focus()`. Esc-closes-modal becomes the modal layer's own job.
- The same `layers()` replaces the other copies: `has_focus`, `hint_context`, mouse popup
  layers and `on_list` gating.
- Behavior must stay exactly the same: this is a refactor. The current `app.rs` key tests
  are the safety net.

## Still open
- **Declarative bindings:** each layer declares `(key, action, help label)` as data, so
  dispatch, the key bar and the help popup all come from one table, replacing
  hand-synced `KEYMAP`. Is this in scope, or a follow-up plan?
- Should the quit prompt, help and delete confirm become entries of `App.modals` (one
  modal stack), or stay separate fields that `layers()` reads?
- Where should dispatch live: a `match` in `App`, or a trait on the view structs
  (`fn on_key(&mut self, key, ctx) -> Outcome`) with a small context for shared state
  (`Store`, settings)?
- Should mouse events go through the same stack (one router for both), or should the
  stack only feed `mouse.rs` its layer number?
- How to split it: probably (1) the layer stack + blocking with the same behavior, (2)
  the other functions moved onto `layers()`, (3) declarative bindings, if in scope.
