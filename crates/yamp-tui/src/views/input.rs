//! A one-line text prompt (settings paths, song tags, metadata fields). It takes every key while open.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Frame;
use ratatui::layout::{Position, Rect};
use ratatui::style::Stylize;
use ratatui::text::{Line, Span};

use crate::route::{Binding, KeyPat, Phase, lookup};

#[derive(Debug, Clone)]
pub struct Prompt {
    pub label: &'static str,
    pub text: String,
    /// Text cursor, in chars from the start (`0..=text.chars().count()`).
    cursor: usize,
}

#[derive(Debug, PartialEq, Eq)]
pub enum PromptKey {
    /// Still editing.
    Editing,
    Submit,
    Cancel,
}

/// A text prompt's keys (spec 024 K6); the form and the prompts share them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextKey {
    Submit,
    Cancel,
    Left,
    Right,
    /// `Home` / `C-a`.
    Home,
    /// `End` / `C-e`.
    End,
    Backspace,
    Delete,
    /// `C-u`: erase before the cursor.
    ClearBefore,
    /// `C-w`: erase the word before the cursor.
    DeleteWord,
    /// A typed char (not with Ctrl).
    Type,
}

const ENDS: &[(KeyPat, TextKey)] = &[
    (KeyPat::any(KeyCode::Enter), TextKey::Submit),
    (KeyPat::any(KeyCode::Esc), TextKey::Cancel),
];

const MOVES: &[(KeyPat, TextKey)] = &[
    (KeyPat::any(KeyCode::Left), TextKey::Left),
    (KeyPat::any(KeyCode::Right), TextKey::Right),
    (KeyPat::any(KeyCode::Home), TextKey::Home),
    (KeyPat::ctrl(KeyCode::Char('a')), TextKey::Home),
    (KeyPat::any(KeyCode::End), TextKey::End),
    (KeyPat::ctrl(KeyCode::Char('e')), TextKey::End),
];

/// Erasing and typing (grouped under the `C-u  C-w` row).
const EDITS: &[(KeyPat, TextKey)] = &[
    (KeyPat::ctrl(KeyCode::Char('u')), TextKey::ClearBefore),
    (KeyPat::ctrl(KeyCode::Char('w')), TextKey::DeleteWord),
    (KeyPat::any(KeyCode::Backspace), TextKey::Backspace),
    (KeyPat::any(KeyCode::Delete), TextKey::Delete),
    (KeyPat::text(KeyModifiers::CONTROL), TextKey::Type),
];

const MOVE_ROW: Binding<TextKey> = Binding {
    pats: MOVES,
    keys: "← → Home End",
    help: "move the text cursor",
    bar: None,
};

const EDIT_ROW: Binding<TextKey> = Binding {
    pats: EDITS,
    keys: "C-u  C-w",
    help: "clear before the cursor / delete word",
    bar: None,
};

/// A prompt's table (help section `Prompts`).
pub const PROMPT_KEYS: &[Binding<TextKey>] = &[
    Binding {
        pats: ENDS,
        keys: "⏎  Esc",
        help: "submit / cancel",
        bar: Some("submit/cancel"),
    },
    MOVE_ROW,
    EDIT_ROW,
];

/// A form field's text keys (help section `Song form`, after the field keys).
pub const FORM_TEXT_KEYS: &[Binding<TextKey>] = &[
    Binding {
        pats: ENDS,
        keys: "⏎  Esc",
        help: "save / cancel (empty clears a field)",
        bar: Some("save/cancel"),
    },
    MOVE_ROW,
    EDIT_ROW,
];

impl Prompt {
    pub fn new(label: &'static str, text: impl Into<String>) -> Self {
        let text = text.into();
        Self {
            label,
            cursor: text.chars().count(),
            text,
        }
    }

    /// The text cursor, in chars from the start.
    pub fn cursor(&self) -> usize {
        self.cursor
    }

    /// Byte offset of char `i`.
    fn byte(&self, i: usize) -> usize {
        self.text
            .char_indices()
            .nth(i)
            .map_or(self.text.len(), |(b, _)| b)
    }

    /// A key on the prompt ([`PROMPT_KEYS`]); a key not in the table does nothing.
    pub fn on_key(&mut self, key: KeyEvent) -> PromptKey {
        match lookup(&[PROMPT_KEYS], key, Phase::Bubble) {
            Some(k) => self.on_text(k, key),
            None => PromptKey::Editing,
        }
    }

    /// Runs a text key (`key` gives the typed char): `←`/`→`/`Home`/`End` (`C-a`/`C-e`)
    /// move the cursor; `Backspace`/`Delete` erase around it; `C-u` erases up to it, `C-w`
    /// the word before it.
    pub fn on_text(&mut self, k: TextKey, key: KeyEvent) -> PromptKey {
        let len = self.text.chars().count();
        self.cursor = self.cursor.min(len);
        match k {
            TextKey::Submit => return PromptKey::Submit,
            TextKey::Cancel => return PromptKey::Cancel,
            TextKey::Left => self.cursor = self.cursor.saturating_sub(1),
            TextKey::Right => self.cursor = (self.cursor + 1).min(len),
            TextKey::Home => self.cursor = 0,
            TextKey::End => self.cursor = len,
            TextKey::Backspace if self.cursor > 0 => {
                self.cursor -= 1;
                let b = self.byte(self.cursor);
                self.text.remove(b);
            }
            TextKey::Delete if self.cursor < len => {
                let b = self.byte(self.cursor);
                self.text.remove(b);
            }
            TextKey::Backspace | TextKey::Delete => {}
            TextKey::ClearBefore => {
                let b = self.byte(self.cursor);
                self.text.replace_range(..b, "");
                self.cursor = 0;
            }
            TextKey::DeleteWord => {
                let b = self.byte(self.cursor);
                let keep = self.text[..b].trim_end().rfind(' ').map_or(0, |i| i + 1);
                self.text.replace_range(keep..b, "");
                self.cursor = self.text[..keep].chars().count();
            }
            TextKey::Type => {
                if let KeyCode::Char(c) = key.code {
                    let b = self.byte(self.cursor);
                    self.text.insert(b, c);
                    self.cursor += 1;
                }
            }
        }
        PromptKey::Editing
    }

    pub fn draw(&self, f: &mut Frame, area: Rect) {
        let label = format!(" {}: ", self.label);
        let cursor_x = area.x + (label.chars().count() + self.cursor) as u16;
        f.render_widget(
            Line::from(vec![Span::raw(label).bold(), Span::raw(self.text.as_str())]),
            area,
        );
        f.set_cursor_position(Position::new(
            cursor_x.min(area.right().saturating_sub(1)),
            area.y,
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    #[test]
    fn edits_and_submits() {
        let mut p = Prompt::new("search", "ab");
        assert_eq!(p.on_key(key(KeyCode::Char('c'))), PromptKey::Editing);
        p.on_key(key(KeyCode::Backspace));
        p.on_key(key(KeyCode::Char(' ')));
        p.on_key(key(KeyCode::Char('d')));
        assert_eq!(p.text, "ab d");
        p.on_key(KeyEvent::new(KeyCode::Char('w'), KeyModifiers::CONTROL));
        assert_eq!(p.text, "ab ");
        p.on_key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
        assert_eq!(p.text, "");
        assert_eq!(p.on_key(key(KeyCode::Enter)), PromptKey::Submit);
        assert_eq!(p.on_key(key(KeyCode::Esc)), PromptKey::Cancel);
    }

    #[test]
    fn cursor_moves_and_edits_in_place() {
        let mut p = Prompt::new("path", "/müsic");
        assert_eq!(p.cursor(), 6, "starts at the end");
        p.on_key(key(KeyCode::Left));
        p.on_key(key(KeyCode::Left));
        p.on_key(key(KeyCode::Left));
        p.on_key(key(KeyCode::Backspace));
        assert_eq!((p.text.as_str(), p.cursor()), ("/msic", 2));
        p.on_key(key(KeyCode::Char('u')));
        assert_eq!((p.text.as_str(), p.cursor()), ("/music", 3));
        p.on_key(key(KeyCode::Delete));
        assert_eq!(p.text, "/muic");
        p.on_key(key(KeyCode::Home));
        p.on_key(key(KeyCode::Left));
        assert_eq!(p.cursor(), 0);
        p.on_key(key(KeyCode::Char('x')));
        assert_eq!(p.text, "x/muic");
        p.on_key(key(KeyCode::End));
        p.on_key(key(KeyCode::Right));
        assert_eq!(p.cursor(), 6);

        let mut p = Prompt::new("path", "a bc de");
        p.on_key(key(KeyCode::Left));
        p.on_key(key(KeyCode::Left));
        p.on_key(key(KeyCode::Left));
        p.on_key(KeyEvent::new(KeyCode::Char('w'), KeyModifiers::CONTROL));
        assert_eq!((p.text.as_str(), p.cursor()), ("a  de", 2));
        p.on_key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
        assert_eq!((p.text.as_str(), p.cursor()), (" de", 0));
    }
}
