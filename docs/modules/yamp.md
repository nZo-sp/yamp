# Module: yamp (the binary)

## Purpose
The single shipped executable (spec 002). Parses args and runs the daemon (`yampd` crate),
the TUI (`yamp-tui` crate), or both.

## Main files
- `crates/yamp/src/main.rs`: `main` = `yamp::run(Extras::default())`.
- `crates/yamp/src/lib.rs` (lib target, spec 044 *Embedding*): `run(extras: Extras)`
  (today's whole executable) and re-exports `yampd::{Extras, EmbeddedProvider,
  ProviderEnv}`. A custom build (e.g. one embedding a download provider) is a crate whose
  binary, named `yamp`, calls `yamp::run` with its extras; the auto-started daemon is
  `<current exe> --daemon`, so it gets them too. `Mode` + `parse` (`--daemon [--dev-play] [--child]`,
  `--addr HOST:PORT`, `--stop`, `-h`; `--addr`/`--dev-play` conflicts per spec 002 S2,
  `--stop` excludes `--daemon`/`--dev-play`, `--child` needs `--daemon` and is internal,
  not in the usage text), `resolve` (for `--stop --addr`).
- `crates/yamp/src/auto.rs`: `probe(addr, timeout)`, `attach_or_start(addr, exe, log) ->
  Daemon {info, child: Option<OwnedChild>}`, `OwnedChild::release(timeout)`,
  `stop(addr) -> Stopped`; `http(addr, verb, path, timeout)` is the shared raw HTTP/1.0
  request.

## Modes
| Args | Runs |
|---|---|
| none | `Auto`: `attach_or_start`, then the TUI at `yampd::client_addr()` with `owned_pid` |
| `--daemon [--dev-play]` | `yampd::run_daemon_with(dev_play, false, extras)` (foreground, logs to stdout) |
| `--daemon --child` | internal: as above, plus stop on stdin EOF (spec 025) |
| `--mcp` | Local MCP over stdio. Starts an independent daemon on the first tool call if needed. |
| `--addr HOST:PORT` | `yamp_tui::run(addr, None)` |
| `--stop [--addr HOST:PORT]` | `auto::stop` at `--addr` or `yampd::client_addr()` |

## Local MCP

`mcp.rs` serves stdio with the Rust MCP SDK. `mcp/routes.rs` maps an allowlist
of daemon routes to tool schemas and loopback HTTP calls. Initialization and
listing work before `auto::ensure_daemon` runs. The first call that needs the
daemon uses the configured local address and starts the current executable in
standalone daemon mode if needed. This retains `Extras` in a custom build.
Provider discovery reports online availability. The resource `yamp://llms.txt`
reads the daemon's current agent guide.

## Auto mode
1. `probe`: blocking `TcpStream`, `GET /daemon HTTP/1.0` with `Host: localhost` (the guard
   only accepts loopback names, whatever the bind address), 500 ms connect/read/write
   timeouts. A daemon = status 200 and a `DaemonInfo` body with `name == "yamp"`.
2. No daemon: spawn `current_exe() --daemon --child` with stdin **piped**,
   `process_group(0)` on Unix or new-process-group + no-console-window flags on Windows,
   and stdout+stderr appended to `yampd::daemon_log_path()`.
3. Poll `probe` every 100 ms for ≤ 10 s. Child exited first or timeout → error with the log
   path and its last 15 lines; the TUI is not started.
4. The answering pid is our child's → `Daemon.child = Some(OwnedChild)` (holds the `Child`
   and the pipe's write end); otherwise a concurrent `yamp` won the port and our child is
   dropped (its pipe closes too).
5. `main` runs the TUI with `owned_pid`, then `release(5 s)`: drop the pipe, poll
   `try_wait`; still running → a stderr note, no kill.

### Lifetime link (spec 025)
The daemon's only tie to `yamp` is the stdin pipe: when `yamp` ends for any reason
(quit, terminal/console closed, crash, kill) the OS closes the write end, the daemon sees
EOF and shuts down gracefully, even with other clients attached. Its own process group
keeps terminal Ctrl-C/console events away from it, and it ignores SIGHUP. A daemon that
must outlive the terminal is `yamp --daemon` (or the systemd unit); auto mode then
attaches without a pipe.

## Windows support
The supported Windows target is Windows 11+, x86_64, using the MSVC ABI with a statically
linked CRT. Windows Terminal is the release-quality terminal. The release workflow emits
a zip containing `yamp.exe`, the short README/license bundle, and a SHA-256 checksum; there
is no installer or Windows service. Local cross-compilation may use `cargo-xwin` or an MSVC
environment.

## Stop (spec 007 T2)
`probe`; no daemon → `Stopped::NotRunning` (prints `no yamp daemon at ADDR`, exit 0).
Else `POST /daemon/shutdown` (non-200 or no reply → error), then poll `probe` every 100 ms
until it stops answering (≤ 10 s, else error) → `Stopped::Stopped(pid)`.
`--addr` is resolved to every address and the first one where `probe` answers is used
(`localhost` may resolve to `::1` first while the daemon listens on `127.0.0.1`).

## Gotchas
- A port taken by another program is reported via the child's bind error in the log tail.
- Anything that inherits the pipe's write end keeps the daemon alive. std creates it
  non-inheritable (CLOEXEC / non-inheritable handle); keep it that way.
