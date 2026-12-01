# Module: yamp (the binary)

## Purpose
The single shipped executable (spec 002). Parses args and runs the daemon (`yampd` crate),
the TUI (`yamp-tui` crate), or both.

## Main files
- `crates/yamp/src/main.rs`: `Mode` + `parse` (`--daemon [--dev-play]`, `--addr HOST:PORT`,
  `-h`; `--addr`/`--dev-play` conflicts per spec S2), `main`.

## Modes
| Args | Runs |
|---|---|
| none | `Auto`: TUI at `yampd::client_addr()` |
| `--daemon [--dev-play]` | `yampd::run_daemon` (foreground, logs to stdout) |
| `--addr HOST:PORT` | `yamp_tui::run(addr, None)` |
