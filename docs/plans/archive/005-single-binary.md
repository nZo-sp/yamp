---
status: done
spec: docs/specs/002-single-binary.md
depends_on: [docs/plans/archive/002-daemon-api.md, docs/plans/archive/004-tui.md]
---
# Plan 005: single `yamp` binary

## Scope
Merge daemon and TUI into one `yamp` executable with auto / `--daemon` / `--addr` modes,
`daemon.info` + `daemon.shutdown` API methods, and the TUI quit prompt (spec 002).

## Files / modules touched
- `crates/yamp-proto/src/method.rs`, `dto.rs`, `tests.rs`: `daemon.info`, `daemon.shutdown`, `DaemonInfo`.
- `crates/yampd/src/dispatch.rs`, `http/routes.rs`, tests: dispatcher arms, routes, shutdown notifier.
- `crates/yampd/src/main.rs` → `lib.rs`: `pub fn run_daemon`, public config access, SIGHUP ignored.
- `crates/yamp-tui/src/main.rs` → `lib.rs`: `pub fn run(addr, owned_pid)`; `app.rs`: quit prompt.
- New `crates/yamp/` (bin `yamp`): args, detection, spawn, wait.
- `contrib/yampd.service` → `contrib/yamp.service`, `README.md`, `docs/modules/{proto,api,yampd,tui}.md`, new `docs/modules/yamp.md`, `AGENTS.md` index.

## Tasks
- [x] 1. [M] Proto + daemon: `Method::DaemonInfo {}` / `DaemonShutdown {}`, `DaemonInfo` DTO, dispatcher arms (shutdown fires a `Notify` the daemon main loop selects on next to the signals), `GET /daemon` + `POST /daemon/shutdown` routes. Tests: proto round trip, dispatcher, route.
- [x] 2. [M] Restructure: `yampd` and `yamp-tui` become libs (`yampd::run_daemon(dev_play)`, `yampd::client_addr()` per S7, `yamp_tui::run(addr, owned_pid: Option<u32>)`); new `crates/yamp` bin with arg parsing (`--daemon`, `--dev-play`, `--addr`, `--help`, S2 conflicts) and tests; daemon ignores SIGHUP. No-arg mode temporarily runs the TUI at the config address. Verify: `cargo test`, run `--daemon` and `--addr`.
- [x] 3. [M] Auto mode: `probe(addr)` (raw HTTP `GET /daemon`, 500 ms, S6) with tests against a test server and a non-yamp listener; spawn detached child (process group, log file S3); wait loop (S8); ownership by pid (S9). Verify by running `yamp` with and without a daemon up.
- [x] 4. [M] TUI quit prompt (S4): only when `owned_pid` matches and connected; Y/Enter → `daemon.shutdown`, wait ≤ 2 s, quit; `n` → quit; Esc → cancel. Help overlay + status bar text. Tests on the key handling.
- [x] 5. [S] Docs: README (install, modes, stopping the daemon, `cargo uninstall yampd`), `contrib/yamp.service`, module docs (new `yamp.md`, update `yampd.md`, `tui.md`, `proto.md`, `api.md`), AGENTS.md index.

## Review notes
Diff checked against spec 002: S1–S9 implemented and run by hand in a pty with a temp
HOME (start + attach, daemon survives the TUI, Enter stops, `n` keeps, attached TUI quits
without asking, startup failure prints the log tail).

Known limits:
- A spawned daemon that exits while the TUI runs stays a zombie until `yamp` exits (the
  `Child` is dropped, never waited). Harmless.
- `daemon.log` is appended to forever (no rotation).
- The binary links the whole daemon stack (audio, SQLite) even for `--addr`; release size
  is ~10 MB.
- Detection is by port only (no pid/lock file, per spec): a non-yamp server on the port
  makes auto mode fail with the daemon's bind error.
- Any local process can call `daemon.shutdown` (same trust model as the rest of the API).
