# Module: yamp (the binary)

## Purpose
The single shipped executable (spec 002). Parses args and runs the daemon (`yampd` crate),
the TUI (`yamp-tui` crate), or both.

## Main files
- `crates/yamp/src/main.rs`: `Mode` + `parse` (`--daemon [--dev-play]`, `--addr HOST:PORT`,
  `-h`; `--addr`/`--dev-play` conflicts per spec S2), `main`.
- `crates/yamp/src/auto.rs`: `probe(addr, timeout)` and `attach_or_start(addr, exe, log)`.

## Modes
| Args | Runs |
|---|---|
| none | `Auto`: `attach_or_start`, then the TUI at `yampd::client_addr()` with `owned_pid` |
| `--daemon [--dev-play]` | `yampd::run_daemon` (foreground, logs to stdout) |
| `--addr HOST:PORT` | `yamp_tui::run(addr, None)` |

## Auto mode
1. `probe`: blocking `TcpStream`, `GET /daemon HTTP/1.0` with `Host: localhost` (the guard
   only accepts loopback names, whatever the bind address), 500 ms connect/read/write
   timeouts. A daemon = status 200 and a `DaemonInfo` body with `name == "yamp"`.
2. No daemon: spawn `current_exe() --daemon` with `process_group(0)` (terminal Ctrl-C
   doesn't reach it), stdin null, stdout+stderr appended to `yampd::daemon_log_path()`.
   The `Child` is dropped without killing, so the daemon outlives `yamp`; it also ignores
   SIGHUP.
3. Poll `probe` every 100 ms for ≤ 10 s. Child exited first or timeout → error with the log
   path and its last 15 lines; the TUI is not started.
4. `owned` = the answering pid is our child's (a concurrent `yamp` may have won the port).

## Gotchas
- A port taken by another program is reported via the child's bind error in the log tail.
