# Spec 024: DOM-style key routing in the TUI

Status: **draft** (2026-12-04, from the interview; replaces the reverted first draft).
Source: `docs/intent/key-routing.md`. Touches `yamp-tui` only.

## Problem
Key precedence is a hand-written chain in `App::on_key` (quit prompt → help → delete
confirm → Alt-nav → top modal or focused pane → focus guard / Esc pops modal →
`global_key`). Four more functions (`has_focus`, `hint_context`, `filter_row_focused`,
the mouse gating in `on_mouse`/`on_list`) each work out "what is on top" again with their
own `match (modal, pane)`. `KEYMAP` (`views/help.rs`) is kept in sync with the handlers by
hand.

## Goals
1. Keys are dispatched like DOM events: a **propagation path** of layers, a **capture**
   phase (root → target) and a **bubble** phase (target → root). Each handler lets the
   event go on, handles it, or blocks it.
2. Each layer owns its handler (a trait on the view/layer structs), not a `match` in `App`.
3. Each layer declares its bindings as data. That table drives dispatch, the key bar and
   the `?` help, so `KEYMAP` is no longer hand-synced.
4. Focus, key bar context, filter-row detection and mouse gating come from the same path.
5. User-visible behavior stays exactly the same: same keys, same precedence, and the same
   help and key bar text.

## Decisions
| # | Decision | Why |
|---|---|---|
| K1 | The path is **derived** from `App` state when a key arrives (`App::path() -> Path`), not registered. It is fixed for the whole dispatch, as in the DOM. | No dead listeners and no unsubscribe step. A handler that closes a modal doesn't change who sees the rest of this event. |
| K2 | **Two phases.** Capture runs root → target, then bubble runs target → root. The target is the deepest layer. It runs once, in the bubble phase. | The pinned-top keys (Ctrl-C, Alt-nav) are capture handlers. The pinned-bottom keys (player, global) are bubble handlers on an ancestor. Neither needs a special case. |
| K3 | A handler returns `Flow`: `Pass` (go on), `Handled(Action)` (act, stop) or `Block` (stop, do nothing). There is no act-and-continue. | Matches today's behavior, and one key can never fire two actions. |
| K4 | Handlers are a trait on the layer structs: `fn on_key(&mut self, key, phase, ctx: &mut Ctx) -> Flow`. `Ctx` gives shared read state (`Store`, settings, daemon settings). Effects that need `App` are returned as an `Action`, and `App` runs it after dispatch. | DOM-like ownership, and views never borrow `&mut App`. |
| K5 | The quit prompt, help and delete confirm stay separate `App` fields. The path builder reads them. They don't move into `App.modals`. | `switch_view` clearing modals, mouse layer numbers and the stopping timer stay unchanged. |
| K6 | Each layer has a const **binding table** of entries (key patterns → a layer action enum, help keys text, help text, optional bar label). The handler looks the key up in its table and matches on the action. Text inputs also have a catch-all pattern for typed characters. A key that isn't in a table can't do anything. | One source for dispatch, key bar and help. It also allows rebinding later (out of scope here). |
| K7 | Mouse keeps its hit-testing in `mouse.rs`. The path tells it whether mouse is ignored, which popup layer is on top and whether list ops are gated. | The path is the only source of "what is on top", without redesigning mouse handling. |

## Layer tree
```
Root                       capture: Ctrl-C (quit now if quit prompt shown, else ask)
├─ Overlay (exclusive)     quit prompt | help | delete confirm — at most one is the target
└─ Main                    capture: Alt+1…9, Alt+←/→    bubble: player + global keys
   ├─ Modal(Song)          bubble: Esc closes;  children: SongForm | SongPrompt |
   │                                            SongLyricsFormat | SongResetConfirm
   ├─ Modal(Output)        blocks everything it doesn't handle
   └─ Pane(p)              children: Filter(p) (filter row / search field) | SettingsEdit
```
- When an overlay is shown, the path is `Root → Overlay`. Main is not on it, so Alt-nav
  and the global keys don't run, which is today's behavior.
- When a modal is open, the path is `Root → Main → Modal(top) → [sub-layer]`. The pane is
  not on it, which is also today's behavior.
- Otherwise the path is `Root → Main → Pane(focused) → [Filter | SettingsEdit]`.
- **Blocking layers** (they `Block` any key they don't handle in bubble): every overlay,
  Modal(Output), the Song sub-layers, SettingsEdit. This replaces `has_focus()`.
  Filter layers don't block: today keys they ignore (←/→ seek, Tab) reach the global
  keys, and that stays so.
- The key bar context is the target layer's section (`Song form`, `Prompts`, `Filter`,
  `Search field`, `Song`, `Output`, or the pane's). Help groups the tables by section.
  The `Mouse` section stays as static text.

## Behavior details to keep
These are easy to break and are covered by tests before the refactor:
- Ctrl-C asks (or quits right away when the quit prompt is asking or stopping). Under
  `Stopping`, every other key is dropped.
- Help closes on any key, including Alt-nav, and that key does nothing else.
- In the delete confirm, `y`/Enter deletes, `n`/Esc cancels, and any other key is blocked
  with the confirm still open.
- Tab/BackTab do nothing while a modal is open. `o` opens Output only in Now playing.
- Esc in a Song sub-layer closes that sub-layer, not the modal.
- A key-bar click sends a `KeyEvent` through the same dispatch.

## Acceptance
- The existing `app.rs` tests pass unchanged. New tests lock the behavior above, including
  a routing matrix (target layer × representative keys) written *before* the refactor.
- The help overlay and the key bar render byte-for-byte as before, checked by golden
  tests written before the refactor.
- `KEYMAP`, `has_focus`, `filter_row_focused` and the `match (modal, pane)` copies are gone.
  `hint_context` and the mouse gating read the path.
- A test checks that every entry in every table has a help line, and that no two entries
  in one layer share a key.
- `cargo test --workspace`, `cargo clippy` and `cargo fmt --check` pass.

## Out of scope
- Changing any key, label or precedence. Bindings that users can rebind.
- Mouse events walking the path (mouse gets only the derived facts, K7).
- Moving the quit prompt, help or delete confirm into `App.modals`.

## Risks
- **Borrows:** the dispatcher needs a `&mut` to one layer plus `&Ctx` at the same time.
  `App` resolves each path entry to a disjoint borrow (`layer_mut(id) -> (&mut dyn
  KeyLayer, Ctx)`) one entry at a time.
- **Shared list keys:** list navigation is one `ListPane` handler, but help gives it
  different wording per view ("select a queue entry"). Each pane's table keeps its own
  text and maps those keys to a `List(..)` action forwarded to its `ListPane`.
- **Help text:** some help rows show ranges or grouped keys (`A-1…5`, `↑↓ g G`). A table
  entry carries its display text explicitly, rather than having it derived from the
  patterns, so the help output stays identical.
