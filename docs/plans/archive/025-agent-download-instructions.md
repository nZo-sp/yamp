---
status: done
spec: docs/specs/019-agent-download-instructions.md
depends_on: []
---
# Plan 025: Agent download instructions

## Scope

Add the agent download/tagging policy to the generated Markdown API index and
update the API module documentation and docs index.

## Files / modules touched

- `crates/yampd/src/http/index.rs`
- `docs/modules/api.md`
- `AGENTS.md`
- `docs/specs/019-agent-download-instructions.md`

## Tasks

- [x] 1. [S] Add the download/tagging workflow to the Markdown agent index and tests.
- [x] 2. [S] Update API module documentation and finish the plan review.

## Review notes

- The behavioral policy is Markdown-only because it is guidance for an LLM; the
  existing OpenAPI operations already describe the calls needed to follow it.
- `cargo test -p yampd http::index::tests` passed.
