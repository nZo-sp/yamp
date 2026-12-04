---
status: done
spec: removed; implemented behavior is documented in docs/modules/yamp.md and docs/modules/yampd.md
depends_on: []
---
# Plan 025: auto-started daemon lives with its TUI

## Scope
Spec 025 in full: stdin-pipe lifetime link between `yamp` and the daemon it auto-starts,
on Unix and Windows.

## Files / modules touched
- `crates/yampd/src/lib.rs`: `run_daemon(dev_play, watch_stdin)`, stdin watcher, extra
  shutdown arm.
- `crates/yamp/src/main.rs`: `--child` parsing, auto mode keeps the child guard.
- `crates/yamp/src/auto.rs`: spawn with piped stdin, Windows flags, `Owned` child guard
  (close pipe + bounded wait).
- `crates/yamp/tests/` (new): end-to-end test on the real binary.
- Docs: `docs/modules/yamp.md`, `docs/modules/yampd.md`, `README.md`.

## Tasks
- [x] 1. [M] yampd: `run_daemon` takes `watch_stdin`; when set, a std thread reads stdin
  until EOF/error and resolves a oneshot that `run` selects on next to the signals and
  `daemon.shutdown` (log `parent process gone`). Watcher is a function over `impl Read`,
  unit-tested (EOF fires, error fires, data ignored). Update `yampd.md`.
- [x] 2. [M] yamp: parse `--child` (only with `--daemon`, hidden from usage);
  `attach_or_start` spawns `--daemon --child` with piped stdin, no `DETACHED_PROCESS`;
  returns the child + stdin in `Daemon` when we spawned it; `main` keeps it for the TUI's
  lifetime, then drops stdin and waits ≤ 5 s (warn if still running). Parse tests.
  Update `yamp.md`, README.
- [x] 3. [M] End-to-end test (`crates/yamp/tests/child_daemon.rs`): run the built
  `yamp --daemon --child` with temp XDG/APPDATA dirs and a free port, wait until it
  answers, drop its stdin, assert it exits within 5 s with status success; and the
  same without `--child` keeps running when stdin is closed (then stop it via API).

## Review notes
- Diff matches spec 025 C1–C7. Verified on Linux by the unit test (EOF/error/data), the
  end-to-end test (`--child` exits on stdin close; plain `--daemon` doesn't), and by hand:
  real `yamp` in a pty killed with SIGHUP and SIGKILL → daemon logged `parent process
  gone` and exited in ~200 ms.
- Not verified: Windows (no MSVC toolchain here for the C deps). The Windows change is only
  the dropped `DETACHED_PROCESS` flag; the pipe mechanism is std. CI only builds (no tests);
  on Windows, run `cargo test -p yamp --test child_daemon` and check console close by hand.
- The normal-quit path (`release` after the TUI returns) was not driven end to end; it
  reuses the same pipe close and a bounded `try_wait`.
- Also fixed: the README still described the pre-spec-021 owned quit prompt.
