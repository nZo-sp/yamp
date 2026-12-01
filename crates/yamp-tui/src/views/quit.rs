//! The quit prompt shown when this process started the daemon (spec 002 S4):
//! `Stop the daemon too? [Y/n]`.

use crossterm::event::{KeyCode, KeyEvent};

/// State of the quit flow.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum QuitPrompt {
    #[default]
    Hidden,
    /// Waiting for the answer.
    Asking,
    /// `daemon.shutdown` was sent; quit on its reply, on disconnect or on timeout.
    Stopping,
}

/// What a key in the [`QuitPrompt::Asking`] state means.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answer {
    /// Stop the daemon, then quit (Enter, `y`: the default).
    StopDaemon,
    /// Quit and leave the daemon running (`n`).
    KeepDaemon,
    /// Don't quit (Esc).
    Cancel,
    /// Any other key: keep asking.
    None,
}

pub fn answer(key: KeyEvent) -> Answer {
    match key.code {
        KeyCode::Enter | KeyCode::Char('y' | 'Y') => Answer::StopDaemon,
        KeyCode::Char('n' | 'N') => Answer::KeepDaemon,
        KeyCode::Esc => Answer::Cancel,
        _ => Answer::None,
    }
}

impl QuitPrompt {
    /// Status bar text, if the prompt is shown.
    pub fn text(self) -> Option<&'static str> {
        match self {
            QuitPrompt::Hidden => None,
            QuitPrompt::Asking => Some("Stop the daemon too? [Y/n]  (Esc: don't quit)"),
            QuitPrompt::Stopping => Some("stopping the daemon…"),
        }
    }
}

#[cfg(test)]
mod tests {
    use crossterm::event::KeyModifiers;

    use super::*;

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    #[test]
    fn answers() {
        assert_eq!(answer(key(KeyCode::Enter)), Answer::StopDaemon);
        assert_eq!(answer(key(KeyCode::Char('y'))), Answer::StopDaemon);
        assert_eq!(answer(key(KeyCode::Char('Y'))), Answer::StopDaemon);
        assert_eq!(answer(key(KeyCode::Char('n'))), Answer::KeepDaemon);
        assert_eq!(answer(key(KeyCode::Esc)), Answer::Cancel);
        assert_eq!(answer(key(KeyCode::Char('q'))), Answer::None);
    }
}
