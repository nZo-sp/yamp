# Module: yampd (daemon binary)

## Purpose
The `yampd` binary: loads the config, sets up logging and hosts the services. Later plans add
the dispatcher and HTTP/WS server here.

## Main files
- `crates/yampd/src/main.rs`: args, tracing setup (`RUST_LOG`, default `info`),
  current-thread tokio runtime, `run()`, graceful shutdown on SIGINT/SIGTERM.
- `crates/yampd/src/config.rs`: `Paths` (XDG resolution) and `Config` (TOML).

## Startup
1. Open the DB at `db_path`, move it to the library thread (`LibraryHandle`).
2. Start the player on cpal; if no device opens, warn and use a null output (48 kHz stereo).
3. Scan `library_path` in the background on a **second** `Library` connection
   (`spawn_blocking`), so the library thread and the player stay responsive. WAL lets reads
   proceed; other writers wait up to the 5 s busy timeout.
4. `--dev-play`: once the scan is done, send `Play` (whole library shuffled). Player events are logged at `debug`,
   errors at `warn` (`RUST_LOG=debug` to follow playback).
5. On SIGINT/SIGTERM: send `Stop` (2 s timeout), then exit.

## Config
File: `$XDG_CONFIG_HOME/yamp/config.toml` (fallback `~/.config`; relative XDG values are
ignored, per the XDG spec). Written with defaults on
first run. Fields (all optional):

| Field | Default |
|---|---|
| `library_path` | `$HOME/Music` |
| `bind` | `127.0.0.1` |
| `port` | `7373` |
| `db_path` | `$XDG_DATA_HOME/yamp/library.db` (fallback `~/.local/share`) |
| `volume` | `70` (0..=100) |
| `providers.ytdlp.subdir` | `downloads` (relative to `library_path`) |

## Invariants / gotchas
- Unknown keys are rejected (`deny_unknown_fields`) so typos fail loudly.
- Empty paths mean "use the default"; a leading `~` is expanded to `$HOME`.
- `Config::save` writes atomically (temp file + rename); use it for settings changes.
- `Paths::from_vars` takes an env lookup closure so tests never touch the real environment.
