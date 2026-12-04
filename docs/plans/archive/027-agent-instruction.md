---
status: done
spec: removed; implemented behavior is documented in docs/modules/api.md, docs/modules/proto.md, docs/modules/tui.md, and docs/modules/yampd.md
depends_on: []
---
# Plan 027: Editable agent instruction

## Scope

Add a persisted daemon instruction override, expose it through the settings protocol and
agent-discovery documents, and add an external-editor row to the TUI Settings section.

## Files / modules touched

- `crates/yampd/src/config.rs`, `settings.rs`, `http/index.rs`, and related tests
- `crates/yamp-proto/src/dto.rs`, `method.rs`
- `crates/yampd/src/http/routes.rs`, `dispatch.rs`
- `crates/yamp-tui/src/views/settings.rs`, `app.rs`
- `docs/modules/api.md`, `docs/modules/yampd.md`, `docs/modules/proto.md`, `docs/modules/tui.md`

## Tasks

- [x] 1. [M] Extend config, protocol, settings dispatch, and agent documents. `cargo check --workspace` passed; workspace tests passed except the pre-existing timing-sensitive `yamp-audio` pause test.
- [x] 2. [L] Add the Settings row and external-editor save flow. `cargo test -p yamp-tui --lib` passed.
- [x] 3. [M] Run focused/full validation and update module documentation. `cargo fmt --all -- --check`, `cargo check --workspace`, and focused tests passed.

## Review notes

The configured instruction is trimmed before persistence; empty/whitespace-only values restore
the default. `/llms.txt` reads the live daemon setting, while OpenAPI exposes the stable
`externalDocs` link. The full workspace test run had one unrelated timing-sensitive
`yamp-audio` failure on the first run; all affected package suites pass.
