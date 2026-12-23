---
status: active
spec: docs/specs/046-local-mcp.md
depends_on: []
---
# Plan 046 — Local MCP control

## Scope

Implement local MCP in the public executable and verify compatibility with the sibling custom build.

## Files and modules

- `crates/yamp` for the shared CLI, stdio server and daemon startup.
- `crates/yampd` and `crates/yamp-proto` for route metadata, ordered playback and the agent guide.
- Cargo manifests, lockfiles, reference and module docs for build and integration.

## Tasks

- [x] 1. [L] Implement the stdio server, discovery and lazy daemon startup. Verify MCP initialization without a daemon, status on first use, shared daemon identity and ownership.
- [ ] 2. [L] Expose route-backed playback, library, playlist and download tools. Verify ordered playback, live guide, job handling and provider availability. Document registration and check both builds.

## Review notes

Task 1 passed the Windows `yamp` tests and a stdio smoke test with two MCP processes, an independent daemon and a foreign local listener.

Run focused tests and check the documented local client flow. Record any client surfaces that require manual verification.
