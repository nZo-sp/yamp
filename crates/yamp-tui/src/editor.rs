//! Runs `$VISUAL` / `$EDITOR` (default `vi`) on a temporary file. The caller must hand the
//! terminal over first (leave raw mode and the alternate screen, stop reading input).

use anyhow::Context;

/// Lets the user edit `text`; returns the saved contents. `ext` picks the temp file's
/// extension (for editor syntax highlighting).
pub async fn edit(text: &str, ext: &str) -> anyhow::Result<String> {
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
    let result = run_editor(&path).await;
    let saved = match result {
        Ok(()) => tokio::fs::read_to_string(&path)
            .await
            .with_context(|| format!("reading {}", path.display())),
        Err(e) => Err(e),
    };
    let _ = tokio::fs::remove_file(&path).await;
    saved
}

async fn run_editor(path: &std::path::Path) -> anyhow::Result<()> {
    // Through `sh` so editor values with arguments (`code -w`) work; the path is passed as
    // `$1`, never spliced into the script.
    let status = tokio::process::Command::new("sh")
        .arg("-c")
        .arg(r#"${VISUAL:-${EDITOR:-vi}} "$1""#)
        .arg("yamp-editor")
        .arg(path)
        .status()
        .await
        .context("starting the editor")?;
    anyhow::ensure!(status.success(), "editor exited with {status}");
    Ok(())
}
