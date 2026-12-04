# Module: yamp (the binary)

## Purpose
The single shipped executable (spec 002). Parses args and runs the daemon (`yampd` crate),
the TUI (`yamp-tui` crate), or both.

## Main files
- `crates/yamp/src/main.rs`: `Mode` + `parse` (`--daemon [--dev-play]`, `--addr HOST:PORT`,
  `--stop`, `-h`; `--addr`/`--dev-play` conflicts per spec 002 S2, `--stop` excludes
  `--daemon`/`--dev-play`), `resolve` (for `--stop --addr`), `main`.
- `crates/yamp/src/auto.rs`: `probe(addr, timeout)`, `attach_or_start(addr, exe, log)`,
  `stop(addr) -> Stopped`; `http(addr, verb, path, timeout)` is the shared raw HTTP/1.0
  request.

## Modes
| Args | Runs |
|---|---|
| none | `Auto`: `attach_or_start`, then the TUI at `yampd::client_addr()` with `owned_pid` |
| `--daemon [--dev-play]` | `yampd::run_daemon` (foreground, logs to stdout) |
| `--addr HOST:PORT` | `yamp_tui::run(addr, None)` |
| `--stop [--addr HOST:PORT]` | `auto::stop` at `--addr` or `yampd::client_addr()` |

## Auto mode
1. `probe`: blocking `TcpStream`, `GET /daemon HTTP/1.0` with `Host: localhost` (the guard
   only accepts loopback names, whatever the bind address), 500 ms connect/read/write
   timeouts. A daemon = status 200 and a `DaemonInfo` body with `name == "yamp"`.
2. No daemon: spawn `current_exe() --daemon` with `process_group(0)` on Unix, or detached,
   new-process-group and no-console-window flags on Windows, stdin null, and stdout+stderr
   appended to `yampd::daemon_log_path()`. The `Child` is dropped without killing, so the
   daemon outlives `yamp`; it also ignores SIGHUP on Unix.
3. Poll `probe` every 100 ms for ≤ 10 s. Child exited first or timeout → error with the log
   path and its last 15 lines; the TUI is not started.
4. `owned` = the answering pid is our child's (a concurrent `yamp` may have won the port).

## Stop (spec 007 T2)
`probe`; no daemon → `Stopped::NotRunning` (prints `no yamp daemon at ADDR`, exit 0).
Else `POST /daemon/shutdown` (non-200 or no reply → error), then poll `probe` every 100 ms
until it stops answering (≤ 10 s, else error) → `Stopped::Stopped(pid)`.
`--addr` is resolved to every address and the first one where `probe` answers is used
(`localhost` may resolve to `::1` first while the daemon listens on `127.0.0.1`).

## Gotchas
- A port taken by another program is reported via the child's bind error in the log tail.
