# Module: API server (yampd `http`)

## Purpose
The single localhost HTTP server (D1, D8): REST routes and the `/ws` WebSocket over the
`Dispatcher`. The agent index lands here too (plan 002 task 5).

## Main files
- `crates/yampd/src/http/routes.rs`: `ROUTES`, the route table (`Route { verb, path, method,
  summary, params, example }`, `Param { name, loc: Path|Query|Body, ty, required, doc }`).
- `crates/yampd/src/http/mod.rs`: `router(Dispatcher)`, `serve(listener, d, shutdown)`, the
  generic handler and param conversion.
- `crates/yampd/src/http/ws.rs`: `/ws` handler.
- `crates/yampd/src/http/guard.rs`: `local_only` middleware.
- `crates/yampd/src/http/errors.rs`: `HttpError` (`ApiError` → status + `ErrorBody`).
- Tests: `http/tests.rs` (`tower::ServiceExt::oneshot` per route, guard), `http/ws_tests.rs`
  (real server on an ephemeral port + `tokio-tungstenite`), fixture in `src/testutil.rs`.

## Request flow
`ROUTES` entry → one generic handler: params = JSON body object, then query, then path
(later wins) → `Method::from_parts(route.method, params)` → `Dispatcher::dispatch` → `200`
with the JSON result, or `ErrorBody` with `ErrorCode::http_status()`.
- Body: parsed as JSON whatever the `Content-Type` (so `curl -d '{...}'` works); empty body
  = `{}`; non-object → `invalid_request`.
- Query and path strings are converted to the declared `Ty` (lists comma-separated); an
  undeclared query key → `invalid_params`. Unknown body fields are rejected by `Method`.
- Unknown path → JSON `404 not_found`; wrong verb → axum's empty `405`.

## WebSocket (`GET /ws`)
Per client: subscribe to `Dispatcher::subscribe()` **before** sending the `snapshot` event, then
one `select!` loop over socket reads, a response mpsc (capacity 64) and the event broadcast.
- Each text message is parsed with `Request::parse` and dispatched on its own task, so a slow
  call (rescan) doesn't hold up events or other requests; responses may come out of order.
  Parse errors get an error response (`id` null if unreadable); binary messages are rejected.
- Writes are awaited inline: a slow reader backs up into the broadcast buffer (256). On
  `Lagged`, or on a `Push::Resync`, the client gets a fresh `snapshot` instead of the lost
  events.
- The guard covers the upgrade request too (blocks cross-site WebSocket hijacking).

## Guard (D8)
Every request (fallback included) needs `Host` = `localhost`, `127.0.0.1` or `[::1]` (any
port, case-insensitive); a missing Host is rejected. An `Origin` header, if present, must be
`http(s)://` + one of those. Otherwise `403 forbidden`.

## Invariants / gotchas
- Adding an endpoint = add a `Method` (proto) + its dispatcher arm + a `ROUTES` entry. Routes
  sharing a path are merged into one axum `MethodRouter`.
- Path params use axum `{name}` syntax and are percent-decoded.
