//! Runs `$VISUAL` / `$EDITOR` (default `vi`, or `notepad` on Windows) on a temporary file. The caller must hand the
//! terminal over first (leave raw mode and the alternate screen, stop reading input).

use anyhow::Context;

/// Lets the user edit `text`; returns the saved contents. `ext` picks the temp file's
/// extension (for editor syntax highlighting). An empty `configured` value uses
/// `VISUAL`, `EDITOR`, then the platform default.
pub async fn edit(text: &str, ext: &str, configured: &str) -> anyhow::Result<String> {
    let path = std::env::temp_dir().join(format!(
        "yamp-{}-{}.{ext}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos())
    ));
    tokio::fs::write(&path, text)
        .await
        .with_context(|| format!("writing {}", path.display()))?;
    let result = run_editor(&path, configured).await;
    let saved = match result {
        Ok(()) => tokio::fs::read_to_string(&path)
            .await
            .with_context(|| format!("reading {}", path.display())),
        Err(e) => Err(e),
    };
    let _ = tokio::fs::remove_file(&path).await;
    saved
}

async fn run_editor(path: &std::path::Path, configured: &str) -> anyhow::Result<()> {
    let command = with_wait(selected_command(configured, |name| {
        std::env::var(name).ok()
    }));
    #[cfg(windows)]
    let status = tokio::process::Command::new("cmd")
        // `raw_arg`: `arg` would escape the quotes as `\"`, which `cmd` doesn't understand, so
        // the editor got a mangled path. `/S` strips only the outer pair of quotes, so a quoted
        // editor path and the quoted file path both survive.
        .raw_arg(windows_command_line(&command, path))
        .status()
        .await
        .context("starting the editor")?;
    #[cfg(unix)]
    let status = tokio::process::Command::new("sh")
        // Through `sh` so editor values with arguments (`code -w`) work; the path is passed as
        // `$1`, never spliced into the script.
        .arg("-c")
        .arg(r#"eval "$1 \"\$2\"""#)
        .arg("yamp-editor")
        .arg(command)
        .arg(path)
        .status()
        .await
        .context("starting the editor")?;
    anyhow::ensure!(status.success(), "editor exited with {status}");
    Ok(())
}

/// `cmd` arguments running `command` on `path`.
#[cfg_attr(not(windows), allow(dead_code))]
fn windows_command_line(command: &str, path: &std::path::Path) -> String {
    format!(r#"/S /C "{command} "{}"""#, path.display())
}

/// VS Code returns at once unless told to wait, so yamp would read the file back before it
/// was edited and delete it while still open; add `--wait` when it is missing.
fn with_wait(command: String) -> String {
    let trimmed = command.trim_start();
    // The program is the first word, or the whole quoted part when it starts with a quote.
    let (program, rest) = match trimmed.strip_prefix('"') {
        Some(quoted) => quoted.split_once('"').unwrap_or((quoted, "")),
        None => trimmed
            .split_once(char::is_whitespace)
            .unwrap_or((trimmed, "")),
    };
    let mut words = rest.split_whitespace();
    let name = program.rsplit(['/', '\\']).next().unwrap_or(program);
    let is_code = ["code", "code.cmd", "code.exe"]
        .iter()
        .any(|n| name.eq_ignore_ascii_case(n));
    if is_code && !words.any(|w| w == "--wait" || w == "-w") {
        format!("{command} --wait")
    } else {
        command
    }
}

fn selected_command(configured: &str, mut env: impl FnMut(&str) -> Option<String>) -> String {
    if !configured.trim().is_empty() {
        return configured.to_string();
    }
    env("VISUAL")
        .filter(|s| !s.trim().is_empty())
        .or_else(|| env("EDITOR").filter(|s| !s.trim().is_empty()))
        .unwrap_or_else(|| {
            #[cfg(windows)]
            {
                "notepad".into()
            }
            #[cfg(unix)]
            {
                "vi".into()
            }
        })
}

#[cfg(test)]
mod tests {
    use super::{selected_command, windows_command_line, with_wait};

    #[test]
    fn code_gets_wait() {
        assert_eq!(with_wait("code".into()), "code --wait");
        assert_eq!(with_wait("Code.cmd -n".into()), "Code.cmd -n --wait");
        assert_eq!(
            with_wait(r#""C:\Program Files\VS Code\bin\code.cmd""#.into()),
            r#""C:\Program Files\VS Code\bin\code.cmd" --wait"#
        );
        assert_eq!(with_wait("/usr/bin/code".into()), "/usr/bin/code --wait");
        assert_eq!(with_wait("code --wait".into()), "code --wait");
        assert_eq!(with_wait("code -w".into()), "code -w");
        assert_eq!(with_wait("notepad".into()), "notepad");
        assert_eq!(with_wait("codium".into()), "codium");
    }

    #[test]
    fn windows_line_keeps_quotes() {
        let path = std::path::Path::new(r"C:\Users\A B\AppData\Local\Temp\yamp-1-2.lrc");
        assert_eq!(
            windows_command_line("notepad", path),
            r#"/S /C "notepad "C:\Users\A B\AppData\Local\Temp\yamp-1-2.lrc"""#
        );
    }

    #[test]
    fn configured_command_wins() {
        assert_eq!(
            selected_command("code --wait", |_| Some("emacs".into())),
            "code --wait"
        );
    }

    #[cfg(unix)]
    #[test]
    fn environment_fallback_order() {
        assert_eq!(
            selected_command("", |name| match name {
                "VISUAL" => Some("nvim".into()),
                "EDITOR" => Some("vi".into()),
                _ => None,
            }),
            "nvim"
        );
        assert_eq!(
            selected_command("", |name| (name == "EDITOR").then(|| "nano".into())),
            "nano"
        );
        assert_eq!(selected_command("", |_| None), "vi");
    }

    #[cfg(windows)]
    #[test]
    fn windows_default_editor() {
        assert_eq!(selected_command("", |_| None), "notepad");
    }
}
