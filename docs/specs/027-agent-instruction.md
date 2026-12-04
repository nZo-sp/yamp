---
status: active
---
# Spec 027: Editable agent instruction

## Goal

Let the user replace yamp's built-in agent instructions from the TUI Settings section. The
instruction is daemon-wide because it controls the HTTP agent-discovery documents.

## Behavior

- `Config` stores an optional `agent_instruction` string in `config.toml`.
- An empty or whitespace-only configured value means no override; `/llms.txt` uses the
  existing built-in instruction.
- A non-empty configured value replaces the built-in instruction in `/llms.txt`.
- The OpenAPI document keeps its existing generated content and adds an `externalDocs` link
  to `/llms.txt`; the configured instruction is not duplicated into OpenAPI metadata.
- `settings.get` returns the current instruction and `settings.set` accepts it. Setting it to
  an empty string restores the built-in behavior.
- The Settings section has a daemon row for the instruction. Enter temporarily leaves the
  TUI, opens the configured external editor with the current instruction, and submits the
  edited contents through `settings.set`. Cancelling or an editor error leaves the setting
  unchanged. The configured TUI editor fallback behavior is reused.

## Out of scope

- Editing the generated route documentation or OpenAPI schema.
- Per-client or per-workspace instructions.
- New authentication or validation beyond accepting UTF-8 text.

## Risks

- The instruction is user-controlled text served to local HTTP clients, so it must be rendered
  as text and not interpreted as markup or JSON.
- Editor handoff temporarily restores the terminal, as with lyrics editing.
