//! The quit prompt (spec 002 S4, spec 007 T3): `Stop the daemon too?`, defaulting to
//! yes (`[Y/n]`) for a daemon this process started and to no (`[y/N]`) for one it attached to.

use crossterm::event::{KeyCode, KeyEvent};

/// State of the quit flow.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum QuitPrompt {
    #[default]
    Hidden,
    /// Waiting for the answer. `owned`: this process started the daemon, so Enter stops it.
    Asking { owned: bool },
    /// `daemon.shutdown` was sent; quit on its reply, on disconnect or on timeout.
    Stopping,
}

/// What a key in the [`QuitPrompt::Asking`] state means.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answer {
    /// Stop the daemon, then quit (`y`; Enter when owned).
    StopDaemon,
    /// Quit and leave the daemon running (`n`; Enter when not owned).
    KeepDaemon,
    /// Don't quit (Esc).
    Cancel,
    /// Any other key: keep asking.
    None,
}

pub fn answer(key: KeyEvent, owned: bool) -> Answer {
    match key.code {
        KeyCode::Enter if owned => Answer::StopDaemon,
        KeyCode::Enter => Answer::KeepDaemon,
        KeyCode::Char('y' | 'Y') => Answer::StopDaemon,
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
            QuitPrompt::Asking { owned: true } => {
                Some("Stop the daemon too? [Y/n]  (Esc: don't quit)")
            }
            QuitPrompt::Asking { owned: false } => {
                Some("Stop the daemon too? [y/N]  (Esc: don't quit)")
            }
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
        for owned in [true, false] {
            assert_eq!(answer(key(KeyCode::Char('y')), owned), Answer::StopDaemon);
            assert_eq!(answer(key(KeyCode::Char('Y')), owned), Answer::StopDaemon);
            assert_eq!(answer(key(KeyCode::Char('n')), owned), Answer::KeepDaemon);
            assert_eq!(answer(key(KeyCode::Esc), owned), Answer::Cancel);
            assert_eq!(answer(key(KeyCode::Char('q')), owned), Answer::None);
        }
        assert_eq!(answer(key(KeyCode::Enter), true), Answer::StopDaemon);
        assert_eq!(answer(key(KeyCode::Enter), false), Answer::KeepDaemon);
    }
}
