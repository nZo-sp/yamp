# Spec 002: single `yamp` binary

## Goal
Ship one executable, `yamp`, that replaces `yampd` and the TUI binary:

| Invocation | Behavior |
|---|---|
| `yamp` | **Auto.** If a yamp daemon answers at the configured address, run only the TUI (attach). Otherwise start a detached daemon, wait until it answers, then run the TUI. |
| `yamp --daemon [--dev-play]` | Daemon only, in the foreground (what `yampd` does today). |
| `yamp --addr HOST:PORT` | TUI only, connected to the given address. Never starts a daemon. |
| `yamp -h` / `--help` | Usage. |

This replaces the v1 non-goal "Auto-starting the daemon from the TUI" (spec 001).

## Decisions
| # | Decision | Why |
|---|---|---|
| S1 | **One binary, `yamp`.** `yampd` and `yamp-tui` become library crates; a new thin `crates/yamp` binary crate parses args and calls into them. No `yampd` binary is shipped. | User choice. |
| S2 | **Daemon mode is a flag** (`--daemon`), not a subcommand. `--dev-play` is only valid with `--daemon`. `--addr` is not valid with `--daemon`. | User choice. |
| S3 | **Detached daemon.** Auto mode spawns `current_exe() --daemon` as a child in its own process group (so Ctrl-C in the terminal doesn't reach it), stdin null, stdout+stderr appended to `$XDG_STATE_HOME/yamp/daemon.log` (fallback `~/.local/state`). The daemon ignores SIGHUP. It keeps running after the TUI exits. | Music keeps playing after quit if wanted; the log stays out of the TUI's screen. |
| S4 | **Quit prompt only for a daemon this TUI started.** On quit the TUI asks `Stop the daemon too? [Y/n]`: Enter/`y` stops it (default), `n` quits and leaves it running, Esc cancels the quit. An attached TUI (daemon already running, or `--addr`) quits without asking. If the connection is down at quit time, it quits without asking. | User choice; default is stop. |
| S5 | **New API methods** `daemon.info` (`GET /daemon` → `{"name": "yamp", "version", "pid"}`) and `daemon.shutdown` (`POST /daemon/shutdown` → `{}`, then the daemon runs its normal graceful shutdown, as on SIGTERM). Available over REST and WS like every method. | `info` lets auto mode tell a yamp daemon apart from another program on the port and learn its pid; `shutdown` lets the TUI stop the daemon without signals/libc. Localhost-only guard (D8) still applies. |
| S6 | **Detection** = HTTP `GET /daemon` on the configured address (raw HTTP/1.1 over `TcpStream`, no new dependency), 500 ms timeout. A 200 with `name == "yamp"` means "running". Anything else (refused, timeout, other reply) means "not running". | Cheap, no false positive from an unrelated server. |
| S7 | **Address** for auto mode comes from the daemon config file (`bind`, `port`; loaded with `Config::load_or_init`, so first run writes defaults). An unspecified bind (`0.0.0.0` / `::`) is contacted at `127.0.0.1` / `[::1]`. | Same config for daemon and client; no `--addr` needed. |
| S8 | **Startup wait.** After spawning, poll detection every 100 ms for up to 10 s. If the child exits first, or the time runs out, print an error with the log path and the last lines of the log, and exit non-zero (no TUI). | Clear failure instead of a TUI stuck on "reconnecting". |
| S9 | **Ownership = pid match.** The TUI treats the daemon as its own (S4) only if `daemon.info.pid` equals the spawned child's pid. If two `yamp` start at once, one daemon loses the port bind and exits; the losing `yamp` sees the other's daemon answer but with another pid, so it attaches without the quit prompt. | Avoids stopping a daemon another TUI started. |

## Behavior details
- `--daemon` mode logs to stdout exactly like `yampd` today (systemd unit: `ExecStart=%h/.cargo/bin/yamp --daemon`).
- TUI-only and auto modes never install a tracing subscriber writing to the terminal.
- `daemon.shutdown` replies first, then shuts down; WS clients see the connection drop.
  After sending it, the TUI waits for the reply (≤ 2 s) and exits.
- Installation becomes `cargo install --path crates/yamp`.

## Risks
- A daemon started by auto mode outlives the terminal; users must know how to stop it
  (quit prompt, `curl -X POST .../daemon/shutdown`, or `pkill`). Documented in the README.
- The stale `yampd` binary may remain in `~/.cargo/bin` after upgrade; README notes `cargo uninstall yampd`.

## Out of scope
- Starting the daemon via systemd/socket activation from the TUI.
- A pid file or lock file (detection is by port).
- Stopping a daemon the TUI did not start from inside the TUI.
