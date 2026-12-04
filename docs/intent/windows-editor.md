# Intent: fix the external editor on Windows

Status: **parked** (2026-12-04). Bug, probably small enough to skip spec + plan
(see *Skipping* in `AGENTS.md`); needs a Windows machine to verify.

## Problem (reported 2026-12-04)
Opening the external editor from the TUI (lyrics `e`, agent instructions) is broken on
Windows:
- Default editor (`notepad`): Notepad shows an error that the file name is not in the
  correct format.
- `code` (VS Code): opens a file at the temp path, but it is empty, and saving it fails.

## Code involved
`crates/yamp-tui/src/editor.rs`: `edit()` writes the text to
`%TEMP%\yamp-<pid>-<nanos>.<ext>`, runs the editor, reads the file back, then deletes it.
On Windows `run_editor()` runs `cmd /C` with one argument built as
`format!(r#"{command} "{}""#, path.display())`.

## Likely causes (unverified)
1. **Quoting.** `Command::arg` escapes the embedded `"` as `\"` using the MSVCRT rules, but
   `cmd.exe` does not understand `\"`. The editor then receives a path like
   `\"C:\...\yamp-1-2.lrc\"`, which Notepad rejects as a bad file name and VS Code
   opens as a new, non-existent file (empty, cannot be saved). Fix direction: pass the
   command line with `CommandExt::raw_arg` (tokio's `Command` has it on Windows), or skip
   `cmd` when the command has no arguments; make sure paths with spaces still work.
2. **Non-blocking editors.** `code` without `--wait` returns at once, so yamp reads the
   unchanged file and deletes it while VS Code still has it open; a later save fails
   because the file is gone. Fix direction: document `code --wait` in the setting's help
   and `docs/reference.md`, and/or warn when the editor returns very quickly with no
   change.

## Still open
- Confirm on Windows which cause (or both) is real: log the exact command line, or try
  `code --wait` with the quoting fixed.
- Should yamp add `--wait` automatically for known GUI editors (`code`, `subl`), or only
  document it?
- Add a Windows-only test for the built command line (cannot run in CI; CI only builds).
