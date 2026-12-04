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
    let command = selected_command(configured, |name| std::env::var(name).ok());
    #[cfg(windows)]
    let status = tokio::process::Command::new("cmd")
        .arg("/C")
        .arg(format!(r#"{command} "{}""#, path.display()))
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
    use super::selected_command;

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
