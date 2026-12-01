# Module: API server (yampd `http`)

## Purpose
The single localhost HTTP server (D1, D8): REST routes over the `Dispatcher`. WebSocket and
the agent index live here too (plan 002 tasks 4–5).

## Main files
- `crates/yampd/src/http/routes.rs`: `ROUTES`, the route table (`Route { verb, path, method,
  summary, params, example }`, `Param { name, loc: Path|Query|Body, ty, required, doc }`).
- `crates/yampd/src/http/mod.rs`: `router(Dispatcher)`, `serve(listener, d, shutdown)`, the
  generic handler and param conversion.
- `crates/yampd/src/http/guard.rs`: `local_only` middleware.
- `crates/yampd/src/http/errors.rs`: `HttpError` (`ApiError` → status + `ErrorBody`).
- Tests: `http/tests.rs` (`tower::ServiceExt::oneshot` per route, guard), fixture in
  `src/testutil.rs`.

## Request flow
`ROUTES` entry → one generic handler: params = JSON body object, then query, then path
(later wins) → `Method::from_parts(route.method, params)` → `Dispatcher::dispatch` → `200`
with the JSON result, or `ErrorBody` with `ErrorCode::http_status()`.
- Body: parsed as JSON whatever the `Content-Type` (so `curl -d '{...}'` works); empty body
  = `{}`; non-object → `invalid_request`.
- Query and path strings are converted to the declared `Ty` (lists comma-separated); an
  undeclared query key → `invalid_params`. Unknown body fields are rejected by `Method`.
- Unknown path → JSON `404 not_found`; wrong verb → axum's empty `405`.

## Guard (D8)
Every request (fallback included) needs `Host` = `localhost`, `127.0.0.1` or `[::1]` (any
port, case-insensitive); a missing Host is rejected. An `Origin` header, if present, must be
`http(s)://` + one of those. Otherwise `403 forbidden`.

## Invariants / gotchas
- Adding an endpoint = add a `Method` (proto) + its dispatcher arm + a `ROUTES` entry. Routes
  sharing a path are merged into one axum `MethodRouter`.
- Path params use axum `{name}` syntax and are percent-decoded.
