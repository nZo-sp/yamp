# Spec 025: auto-started daemon lives with its TUI

Status: **implemented** (2026-12-04; user interview). From `docs/intent/daemon.md`.

Touches the `yamp` binary (`auto.rs`, `main.rs`) and `yampd` (`run_daemon`).

## Problem

When plain `yamp` finds no daemon, it starts `yamp --daemon` detached: its own process
group, SIGHUP ignored, and `DETACHED_PROCESS` on Windows. Closing the terminal kills
the TUI but the player keeps playing, and the only way to stop it is `yamp --stop`. The
user wants a `yamp` that started its own daemon to behave like one program: when the
terminal goes away, the music stops too. This must work the same way on Linux and
Windows.

## Goals

1. A daemon auto-started by `yamp` stops whenever that `yamp` process ends for any
   reason: normal quit, terminal/console window closed, crash, or kill (including
   `SIGKILL`/Task Manager).
2. The daemon still shuts down gracefully (save volume, cancel downloads, stop audio).
3. Same mechanism on Unix and Windows.
4. A daemon that outlives the terminal is still possible through `yamp --daemon` or the
   systemd unit; plain `yamp` attaches to it as today.

## Decisions

| # | Decision | Why |
|---|---|---|
| C1 | The auto-started daemon is a child process whose stdin is a pipe held by the parent `yamp`. The daemon reads stdin until EOF or a read error, then runs its normal graceful shutdown. | The OS closes the pipe when the parent dies, however it dies, on both Unix and Windows. No signals, job objects or `PR_SET_PDEATHSIG` are needed, and shutdown stays graceful. |
| C2 | The watch is turned on by an internal flag `--child`, valid only with `--daemon` and not shown in the usage text. `yamp --daemon` alone never watches stdin. | A foreground or systemd daemon must not stop because its stdin is a terminal or `/dev/null`. |
| C3 | When the owning `yamp` ends, the daemon stops even if other clients (TUIs, `--addr`, HTTP) are attached. | User decision: the daemon belongs to the TUI that started it. Simple and predictable. |
| C4 | No flag or setting brings back the detached auto-start. A persistent daemon is `yamp --daemon` or the systemd unit. | User decision. |
| C5 | Keep the child in its own process group (Unix) / `CREATE_NEW_PROCESS_GROUP` + `CREATE_NO_WINDOW` (Windows); drop `DETACHED_PROCESS`. SIGHUP stays ignored in the daemon. | The pipe is the only lifetime link. The child must not also get terminal Ctrl-C or console events: they would trigger a second, racing shutdown path and are not needed. |
| C6 | When the TUI returns (quit or error), `yamp` closes the pipe and waits up to 5 s for the child to exit before it exits itself. | The shell prompt comes back only after the audio has stopped. Bounded so a stuck daemon can't hang the terminal. |
| C7 | The owned quit flow from spec 021 is unchanged: no prompt, `daemon.shutdown` is sent. | It already stops the daemon. The pipe is the fallback when the TUI can't send it. |

## Behaviour

- `yamp` with a daemon already answering: attach, as today. The daemon is not tied to
  this terminal.
- `yamp` with no daemon: spawn `current_exe --daemon --child` with stdin piped and
  stdout/stderr appended to `daemon.log`. Poll and report startup failures as today.
  Run the TUI while holding the pipe.
- A concurrent `yamp` won the port (not `owned`): our child has already exited with a
  bind error. Nothing changes.
- Terminal closed (Unix SIGHUP to the TUI; Windows `CTRL_CLOSE_EVENT` to the TUI
  process), panic, or kill: the process ends, the OS closes the pipe, and the daemon logs
  `parent process gone` and shuts down.
- Normal quit: the TUI sends `daemon.shutdown` (C7), then `yamp` drops the pipe and
  waits up to 5 s for the child (C6). If it is still running after that, `yamp` warns on
  stderr and exits. The daemon is not killed.
- Data on stdin is read and ignored. Only EOF or an error counts.

## Risks

- A grandchild that inherited the pipe's write end would keep the daemon alive.
  Rust's std creates the parent end non-inheritable (CLOEXEC on Unix, non-inheritable
  handle on Windows), and the TUI only spawns the lyrics editor. Covered by a test that
  drops the parent end.
- A user who relied on the daemon surviving the terminal loses that silently. The README
  says to use `yamp --daemon` / systemd instead.

## Out of scope

- Keeping the daemon alive while other clients are attached (C3).
- A `--detach` flag or config setting (C4).
- Changes to `--addr`, `--stop`, or the systemd unit.
