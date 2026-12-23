# Module: API server (yampd `http`)

## Purpose
The single localhost HTTP server (D1, D7, D8): REST routes and the `/ws` WebSocket over the
`Dispatcher`, plus the generated agent index. `GET /daemon` (`daemon.info`) and
`POST /daemon/shutdown` (`daemon.shutdown`) let the `yamp` binary detect and stop the
daemon (see `yamp.md`).

## Main files
- `crates/yampd/src/http/routes.rs`: `ROUTES`, the route table (`Route { verb, path, method,
  summary, params, example }`, `Param { name, loc: Path|Query|Body, ty, required, doc }`; `Ty::Object` / `ObjList` are
  body-only, a path/query value for them is `invalid_params`).
- `crates/yampd/src/http/mod.rs`: `router(Dispatcher)`, `serve(listener, d, shutdown)`, the
  generic handler and param conversion.
- `crates/yampd/src/http/ws.rs`: `/ws` handler.
- `crates/yampd/src/http/index.rs`: `markdown(base)` and `openapi(base)`.
- `crates/yampd/src/http/guard.rs`: `local_only` middleware.
- `crates/yampd/src/http/errors.rs`: `HttpError` (`ApiError` → status + `ErrorBody`).
- Tests: `http/tests.rs` (`tower::ServiceExt::oneshot` per route, guard), `http/ws_tests.rs`
  (real server on an ephemeral port + `tokio-tungstenite`), `src/e2e_tests.rs` (HTTP over a
  raw `TcpStream` driving the spec's command sequence while a WS client checks events; its
  `Events` helper buffers unmatched events, since event order between kinds isn't fixed;
  a second test covers playlists: save as, open, edit → dirty).
  Fixture in `src/testutil.rs`.

## Request flow
`ROUTES` entry → one generic handler: params = JSON body object, then query, then path
(later wins) → `Method::from_parts(route.method, params)` → `Dispatcher::dispatch` → `200`
with the JSON result, or `ErrorBody` with `ErrorCode::http_status()`.
- Body: parsed as JSON whatever the `Content-Type` (so `curl -d '{...}'` works); empty body
  = `{}`; non-object → `invalid_request`.
- Query and path strings are converted to the declared `Ty` (lists comma-separated); an
  undeclared query key → `invalid_params`. Unknown body fields are rejected by `Method`.
- Unknown path → JSON `404 not_found`; wrong verb → axum's empty `405`.

## Agent index (D7)
`GET /` and `GET /llms.txt` serve Markdown (`text/markdown`); `GET /openapi.json` serves an
OpenAPI 3.0.3 document. Route documentation is generated from `ROUTES` (no `utoipa`), while
the Markdown index reads the live `agent_instruction` setting on each request,
with the base URL from the settings' `bind:port`. The Markdown has an intro (errors, tag
syntax, mandatory agent download rules: tag every download with bare tags such as `alt-rock`
or `italian` (no `facet:` prefix), fetch its lyrics, prefer the library for ordinary playback,
and check recordings for duplicates before downloading), one `###` per route (summary, params, a curl example with path/query sample values
and the route's `example` body), and a WebSocket section listing every method with all its
routes (`queue.remove` has two: `DELETE /queue/{index}` and `POST /queue/remove`);
  `queue.shuffle` is `POST /queue/shuffle` and keeps the current song at its index;
  `audio.devices` is `GET /audio/devices` and `audio.set_device` is `POST /audio/device`
  (`{id}`; an id not in the probed list → `invalid_params`). The dispatcher builds
  `AudioStatus` from the injectable `DevicesFn` (cpal probe on the blocking pool, keeping the
  open and requested ids) and `PlayerHandle::active_output()`. A changed `output_device`
  (`audio.set_device` or `settings.set`) sends `Command::SetOutput` and emits
  `audio_devices_changed`; the player's `OutputChanged` becomes `audio_output_changed` with a
  fresh status.
  Recorder routes (spec 047): `GET /recorder/sources`, `GET /recorder` (status),
  `POST /recorder/{start,pause,resume,stop}`, `GET /recorder/sessions`,
  `GET|PUT|DELETE /recorder/sessions/{id}`, `GET /recorder/sessions/{id}/waveform`
  (`from_ms`, `to_ms`, `buckets` query), `GET /recorder/sessions/{id}/gaps`
  (`threshold_db`, `min_gap_ms` query), `POST /recorder/sessions/{id}/preview` (body
  `from_ms`, `to_ms`), `POST /recorder/preview/stop`, `POST /recorder/sessions/{id}/save`; section
  title `Recorder`.
  OpenAPI
operations carry `operationId` (`.` → `_`), an `externalDocs` link to `/llms.txt`, path/query
`parameters`, a JSON `requestBody`
built from body params, and `x-ws-method`; result schemas are left open (`{}`).

The `/llms.txt` instruction override is read from the live daemon settings for every
request. It is plain text supplied by the user; route and OpenAPI documentation remain
generated from the route table.

## WebSocket (`GET /ws`)
Per client: subscribe to `Dispatcher::subscribe()` **before** sending the `snapshot` event, then
one `select!` loop over socket reads, a response mpsc (capacity 64) and the event broadcast.
- Each text message is parsed with `Request::parse` and dispatched on its own task, so a slow
  call (rescan) doesn't hold up events or other requests; responses may come out of order.
  Parse errors get an error response (`id` null if unreadable); binary messages are rejected.
- Writes are awaited inline: a slow reader backs up into the broadcast buffer (256). On
  `Lagged`, or on a `Push::Resync`, the client gets a fresh `snapshot` instead of the lost
  events.
- `spectrum.subscribe` is answered in `ws.rs`, not dispatched (`SpectrumFeed` per
  connection): it keeps the rate and the playback state (from the snapshot and
  `status_changed`), and runs an `interval` only while the rate is non-zero **and** the
  state is Playing. Each tick calls `player.spectrum().frame(&mut seen)` and sends a
  `spectrum` event (bands and `peaks`) to this client only when it returns `Some`. Bad `fps` →
  `invalid_params`; over REST the dispatcher answers `invalid_request` ("websocket only").
  The index lists it only in the WebSocket section (route tests exempt it).
- `eq.preview` is handled in `ws.rs` too: each connection gets an id (`AtomicU64`), and
  `Dispatcher::eq_preview(conn, curve)` makes that connection the preview's owner. A drop
  guard calls `eq_connection_closed(conn)` however the connection ends, which ends the
  preview only if this connection still owns it. Over REST → `invalid_request` (after the
  curve check).
- The guard covers the upgrade request too (blocks cross-site WebSocket hijacking).

## Guard (D8)
Every request (fallback included) needs `Host` = `localhost`, `127.0.0.1` or `[::1]` (any
port, case-insensitive); a missing Host is rejected. An `Origin` header, if present, must be
`http(s)://` + one of those. Otherwise `403 forbidden`.

## Invariants / gotchas
- Adding an endpoint = add a `Method` (proto) + its dispatcher arm + a `ROUTES` entry (with a
  summary, documented params and, for bodies, an `example`); the index picks it up. Tests
  fail if a method has no route or an example uses an undeclared field. Routes
  sharing a path are merged into one axum `MethodRouter`.
- Verbs: `GET`, `POST`, `PUT`, `PATCH` (`library.update_song`), `DELETE`.
- `Ty::Object` params (EQ `target`, `curve`) are body-only; given in a query or path →
  `invalid_params`.
- EQ routes: `GET /eq` (`eq.get`), `PUT /eq` (`eq.set`), `POST /eq/{save,delete,reorder}`.
  `eq.preview` is answered in `ws.rs` like `spectrum.subscribe` (see *WebSocket*).
- Path params use axum `{name}` syntax and are percent-decoded.
- `forbidden` (403) comes from the guard and also from `settings.set providers` on a
  daemon whose `bind` isn't loopback (spec 044 E11).
- Index sections come from the first path segment (`title()`); `/providers` and
  `/downloads` share the "Downloads" section. Curl samples substitute `{id}` = 1,
  `{tag}` = rock, `{name}` = example.
