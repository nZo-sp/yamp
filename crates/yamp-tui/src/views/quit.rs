//! The quit prompt (spec 002 S4, spec 007 T3): `Stop the daemon too?`, defaulting to
//! yes (`[Y/n]`) for a daemon this process started and to no (`[y/N]`) for one it attached to.

use crossterm::event::{KeyCode, KeyEvent};

use crate::route::{Binding, KeyPat, Phase, lookup};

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

/// The quit prompt's keys (spec 024 `Overlay(Quit)`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuitKey {
    /// Enter: the default answer.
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

pub fn answer(key: KeyEvent, owned: bool) -> Answer {
    match lookup(&[QUIT_KEYS], key, Phase::Bubble) {
        Some(QuitKey::Default) if owned => Answer::StopDaemon,
        Some(QuitKey::Default) => Answer::KeepDaemon,
        Some(QuitKey::Yes) => Answer::StopDaemon,
        Some(QuitKey::No) => Answer::KeepDaemon,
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
