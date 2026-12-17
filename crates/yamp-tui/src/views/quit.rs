//! The quit prompt (spec 002 S4, spec 007 T3): `Stop the daemon too? [y/N]`, shown only for
//! a daemon this process attached to (one it started is stopped without asking, spec 041
//! D4; see `quit_flow`).

use crossterm::event::{KeyCode, KeyEvent};

use crate::route::{Binding, KeyPat, Phase, lookup};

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
    /// Stop the daemon, then quit (`y`).
    StopDaemon,
    /// Quit and leave the daemon running (`n`, Enter).
    KeepDaemon,
    /// Don't quit (Esc).
    Cancel,
    /// Any other key: keep asking.
    None,
}

/// The quit prompt's keys (spec 024 `Overlay(Quit)`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuitKey {
    /// Enter: the default answer (keep the daemon).
    Default,
    Yes,
    No,
    Cancel,
}

/// The quit prompt's table (no help section: the dialog says it).
pub const QUIT_KEYS: &[Binding<QuitKey>] = &[
    Binding {
        pats: &[(KeyPat::any(KeyCode::Enter), QuitKey::Default)],
        keys: "⏎",
        help: "the default answer",
        bar: None,
    },
    Binding {
        pats: &[
            (KeyPat::any(KeyCode::Char('y')), QuitKey::Yes),
            (KeyPat::any(KeyCode::Char('Y')), QuitKey::Yes),
        ],
        keys: "y",
        help: "stop the daemon, then quit",
        bar: None,
    },
    Binding {
        pats: &[
            (KeyPat::any(KeyCode::Char('n')), QuitKey::No),
            (KeyPat::any(KeyCode::Char('N')), QuitKey::No),
        ],
        keys: "n",
        help: "quit, leave the daemon running",
        bar: None,
    },
    Binding {
        pats: &[(KeyPat::any(KeyCode::Esc), QuitKey::Cancel)],
        keys: "Esc",
        help: "don't quit",
        bar: None,
    },
];

pub fn answer(key: KeyEvent) -> Answer {
    match lookup(&[QUIT_KEYS], key, Phase::Bubble) {
        Some(QuitKey::Yes) => Answer::StopDaemon,
        Some(QuitKey::Default | QuitKey::No) => Answer::KeepDaemon,
        Some(QuitKey::Cancel) => Answer::Cancel,
        None => Answer::None,
    }
}

impl QuitPrompt {
    /// Whether the dialog is on screen.
    pub fn shown(self) -> bool {
        self != QuitPrompt::Hidden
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
        assert_eq!(answer(key(KeyCode::Char('y'))), Answer::StopDaemon);
        assert_eq!(answer(key(KeyCode::Char('Y'))), Answer::StopDaemon);
        assert_eq!(answer(key(KeyCode::Char('n'))), Answer::KeepDaemon);
        assert_eq!(answer(key(KeyCode::Esc)), Answer::Cancel);
        assert_eq!(answer(key(KeyCode::Char('q'))), Answer::None);
        assert_eq!(answer(key(KeyCode::Enter)), Answer::KeepDaemon);
    }
}
