# Spec 024: Layered TUI key and mouse routing

Status: **draft** (2026-12-04; interview answers).

Touches `yamp-tui` routing, modal state, help/key-bar bindings, mouse handling, and
the TUI module documentation.

## Problem

Input precedence is currently encoded in several independent places. Key handling,
focus checks, key-bar context, filter-row detection, popup mouse layers, and list
mouse gating can disagree when a prompt or modal is open. The help keymap is also
maintained separately from the handlers.

## Goals

1. Represent active input precedence as one derived stack of layers.
2. Preserve all existing key behavior and precedence.
3. Use the same stack for keyboard dispatch, mouse dispatch, focus/context
   decisions, and popup/list mouse gating.
4. Make layer bindings declarative so dispatch, help, and the key bar share one
   source of truth.
5. Unify quit, help, delete-confirm, and existing popups in the modal-layer model.

## Decisions

| # | Decision | Why |
|---|---|---|
| K1 | Derive `layers()` from current `App` state on every input event; do not register or unsubscribe layers. | Prevents stale handlers and avoids mutable-borrow coordination when modal state changes. |
| K2 | Use one modal stack for song/output popups and quit/help/delete-confirm states. | All modal-like UI gets identical precedence, blocking, Esc, focus, hint, and mouse treatment. |
| K3 | Keep dispatch owned by `App`; layers describe precedence and bindings while existing view/app handlers perform actions. | This is a behavior-preserving refactor and avoids introducing a broad context/lifetime API. |
| K4 | Route mouse events through the same layer stack, not merely through a separately computed popup number. | Keyboard and mouse cannot select different active layers. |
| K5 | Keep pinned zones: Ctrl-C and section navigation are above blocking layers; player/global fallback is below prompts and other blocking layers. | Prompts must still permit emergency/navigation keys while text input must not consume playback commands. |
| K6 | A layer declares bindings with key, action identity, and help label; the declaration feeds dispatch matching, key-bar hints, and help output. | Removes the current hand-synchronization between `App` handlers and `KEYMAP`. |
| K7 | Blocking is explicit. A blocking layer consumes ignored keys instead of allowing lower layers to handle them; pinned-top bindings still run first. | Replaces scattered `has_focus()` guards while preserving prompt, output-popup, and confirmation behavior. |

## Behaviour

`layers()` is ordered from highest precedence to lowest. It contains pinned-top
bindings, the active modal/form/prompt layers, the focused pane, then the
player/global fallback. A key is offered to each layer in order. A handled key
stops. An ignored key continues unless the layer is blocking; pinned-top bindings
are evaluated before blocking layers.

Opening or closing a modal-like UI changes only the relevant `App` state. The next
call to `layers()` reflects the new stack. Esc-close behavior belongs to the active
modal layer. View switching closes the modal stack as it does today.

Mouse events use the active layer stack to determine whether the event is ignored,
handled by the top popup, or forwarded to the view/list layer. Existing hit
testing and click actions remain unchanged unless required to apply the stack.
Key-bar clicks continue to synthesize a `KeyEvent` and therefore use keyboard
routing.

Bindings are declarative data associated with a layer/section. The help overlay
and key bar render the same binding data used by routing. Existing labels,
sections, key tokens, and visible behavior remain unchanged.

## Acceptance

- Existing `app.rs` key-routing tests continue to pass, with additions for layer
  precedence, blocking, pinned-top keys, and modal-stack transitions.
- Prompt text input cannot trigger player/global fallback commands.
- Ctrl-C and section navigation work over prompts and confirmations as before.
- Esc closes the active modal/prompt and does not close lower layers.
- Focus, filter-row context, key-bar hints, help sections, popup mouse routing,
  and list-click gating all derive from the same active layer model.
- Help and key-bar bindings do not duplicate routing definitions.
- Workspace tests and formatting pass.

## Out of scope

- Changing user-visible key assignments or precedence.
- Moving all handlers into view-owned traits or redesigning `Action`.
- Adding new input commands.
- Changing hit geometry, mouse gestures, or rendering beyond state needed for the
  unified modal/layer model.

## Risks

- Modal state migration can accidentally alter draw or timeout behavior.
- Declarative bindings may expose duplicate or context-sensitive keys that the
  current hand-written map tolerates.
- Mouse hit layers are frame-derived, so routing must remain compatible with hits
  from the last draw.
