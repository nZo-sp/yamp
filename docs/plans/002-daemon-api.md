---
status: active
spec: docs/specs/001-yamp-v1.md
depends_on: [docs/plans/archive/001-daemon-core.md]
---
# Plan 002: Daemon API (HTTP, WebSocket, agent index)

## Scope
The shared command layer (`yamp-proto` plus a dispatcher) and the single axum server: REST
routes, the WebSocket request/response and event protocol, the localhost guards, the
generated Markdown index and OpenAPI, and the settings endpoints. Provider routes come in
plan 003.

## Files / modules touched
- `crates/yamp-proto/`: `method.rs` (Method enum + params), `dto.rs` (results: Song, Queue, Status, Settings, ...), `event.rs`, `envelope.rs` (WS request/response), `error.rs`
- `crates/yampd/`: `dispatch.rs`, `http/{mod,routes,guard,errors,ws}.rs`, `index.rs` (llms.txt + OpenAPI), `settings.rs`, `testutil.rs`
- `yamp-player` keeps its own types; `yampd` converts them to proto DTOs (proto stays free of
  library/audio deps so the TUI links it cheaply).
- `contrib/yampd.service` (systemd user unit)
- `docs/modules/{proto,api}.md`

## Tasks
- [x] 1. [M] `yamp-proto`: serde types for every method in the spec (player, queue, library, settings), results, `Event` (tagged `{"event","data"}`), WS envelopes (`{id, method, params}` / `{id, result|error}`), error codes. Verify: JSON round-trip tests and snapshot tests of the wire format.
- [x] 2. [M] Dispatcher in `yampd`: `async fn dispatch(Method) -> Result<Value, ApiError>` routing to the player actor, library and settings. Settings `PUT` persists the config, and a `library_path` change triggers a rescan. Verify: unit tests with NullOutput.
- [x] 3. [M] axum server on `127.0.0.1:<port>`: every REST route in the spec mapped onto `dispatch`, JSON error bodies with status codes, Host/Origin guard middleware (D8). Verify: `tower::ServiceExt::oneshot` tests per route plus guard rejection tests.
- [x] 4. [M] `/ws`: snapshot on connect, fan-out of broadcast events (a lagging client gets a fresh snapshot instead of an unbounded buffer), request/response through `dispatch`. Verify: integration test with `tokio-tungstenite` (connect, snapshot, command, event).
- [ ] 5. [M] Agent index: `/` and `/llms.txt` Markdown generated from one route table (description, method, path, body, curl example), `/openapi.json` via `utoipa` from the same route definitions. Verify: test that every registered route appears in both; read the Markdown by hand.
- [ ] 6. [M] End-to-end integration test: start the server with a temp library of generated WAVs and NullOutput, then run `play` → `next` → `enqueue now` → `play rock,live` → tags/lyrics edit → `clear` over HTTP while a WS client checks the events.
- [ ] 7. [S] `contrib/yampd.service` (systemd user unit), README usage section, module docs. Verify: `systemctl --user start yampd` and `curl localhost:7373/` work.

## Review notes
