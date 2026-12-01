# Module: yamp-tui (binary `yamp`)

## Purpose
Terminal client (`ratatui` + `crossterm`). Talks to the daemon only over `/ws` (D2) and
never starts it.

## Main files
- `crates/yamp-tui/src/main.rs`: args (`--addr HOST:PORT`, default `127.0.0.1:7373`),
  current-thread tokio runtime, `ratatui::init()`/`restore()`.
- `crates/yamp-tui/src/client.rs`: `Client<T>` + connection task.
- `crates/yamp-tui/src/state.rs`: `Store` (daemon state mirror) and `Conn`.
- `crates/yamp-tui/src/app.rs`: `App` event loop, keymap, `View` (tab order), `Tag` (what a
  reply is for).
- `crates/yamp-tui/src/views/`: rendering. `mod.rs`: header tabs, status bar, `fmt_ms`;
  `now_playing.rs`: song, progress gauge, volume/loop, queue with the current entry marked.

## Data flow
- `Client::spawn(url)` starts one task that owns the WebSocket. `Client::request(method,
  tag)` sends a request; replies, events and connection changes all come back on one
  unbounded channel as `ClientMsg<T>` (`Connected`, `Disconnected {error, retry_in}`,
  `Event`, `Reply {tag, reply}`). Request ids are assigned and correlated inside the task.
- Reconnect: backoff 250 ms doubling to 5 s, reset after a successful connect. Requests
  made while disconnected, or pending when the connection drops, get an immediate
  `unavailable` reply.
- The daemon sends a `snapshot` on every connect, so `Store` needs no other resync.
  `Store::apply(Event)` updates status/queue/downloads; `library_rev` is bumped on
  `library_changed` so views know to refetch.
- `App::run`: one `select!` over terminal input and the client channel; redraws only when
  a handler returns "dirty" (no timers while idle).

## Keymap
Global (every view): `space` toggle, `n`/`p` next/prev, `+`/`-` volume ±5, `←`/`→` seek
±5 s, `L` loop, `s` stop, `C` clear queue, `Tab`/`Shift-Tab` switch view, `q`/`Ctrl-C`
quit (the daemon keeps running).
Commands are fire-and-forget (`Tag::Command`): only an error reply is shown, in the status
bar, which also shows daemon `error` events. The next command clears it.

## Invariants / gotchas
- Volume and seek update `Store` optimistically before the request, so repeated keys add
  up; the daemon's event then confirms or corrects the value.
- `ratatui::init()` installs a panic hook that restores the terminal; keep all terminal
  setup through it (and `restore()` on normal exit).
- Unknown server messages are skipped, so a newer daemon doesn't break the client.
- While disconnected the last known state stays on screen; the status bar shows the
  connection state.
