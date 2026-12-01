# Spec 007: stop the daemon (`--stop`, attached quit prompt)

## Goal
Make it easy to stop a background daemon:
- `yamp --stop` stops the running daemon from the command line.
- A TUI attached to a daemon it did not start also asks, on quit, whether to stop it,
  with **no** as the default (Enter keeps today's behavior: the daemon keeps running).

Amends spec 002: S4 (quit prompt only for an owned daemon) and the out-of-scope item
"Stopping a daemon the TUI did not start from inside the TUI".

## Decisions
| # | Decision | Why |
|---|---|---|
| T1 | **`yamp --stop [--addr HOST:PORT]`.** Address from `--addr`, else from the config (as auto mode, spec 002 S7). Not valid with `--daemon`/`--dev-play`. | Same address rules as the other modes. |
| T2 | **Stop = probe, `POST /daemon/shutdown`, wait.** If no yamp daemon answers `GET /daemon`, print `no yamp daemon at ADDR` and exit 0. Else send `POST /daemon/shutdown` (raw HTTP over `TcpStream`, `Host: localhost`, as the probe), then poll the probe every 100 ms until it stops answering (≤ 10 s); print `stopped the yamp daemon (pid N)`. Timeout or a non-200 reply → error, exit non-zero. | Idempotent; the wait means the port is free when `--stop` returns (scripts can restart right after). No new dependency. |
| T3 | **Attached quit prompt.** `q`/`Ctrl-C` while connected to a daemon this TUI did not start (auto-attached or `--addr`) asks `Stop the daemon too? [y/N]`: Enter/`n` quit and leave it running (default), `y` stops it then quits, Esc cancels. The owned prompt (`[Y/n]`, default stop) is unchanged. Disconnected → quit without asking, as today. | User choice: default no, so pressing Enter keeps the old outcome. |

## Behavior details
- Stopping from the attached prompt uses the same flow as the owned one (`daemon.shutdown`
  over WS, quit on reply/disconnect/2 s).
- Other TUIs connected to a stopped daemon show "reconnecting", as with any shutdown.
- A second `Ctrl-C` while asking still quits, leaving the daemon running.

## Risks
- Attached users now press one more key to quit (`q` then Enter). Accepted (user request).

## Out of scope
- Stopping a daemon that doesn't answer HTTP (hung): use `pkill`.
- A pid file or signals.
