//! A one-line text prompt (search, tag filter, ...). It takes every key while open.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Frame;
use ratatui::layout::{Position, Rect};
use ratatui::style::Stylize;
use ratatui::text::{Line, Span};

#[derive(Debug, Clone)]
pub struct Prompt<K> {
    /// What the prompt is for.
    pub kind: K,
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

impl<K> Prompt<K> {
    pub fn new(kind: K, label: &'static str, text: impl Into<String>) -> Self {
        let text = text.into();
        Self {
            kind,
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

    /// `←`/`→`/`Home`/`End` (`C-a`/`C-e`) move the cursor; `Backspace`/`Delete` erase
    /// around it; `C-u` erases up to it, `C-w` the word before it.
    pub fn on_key(&mut self, key: KeyEvent) -> PromptKey {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let len = self.text.chars().count();
        self.cursor = self.cursor.min(len);
        match key.code {
            KeyCode::Enter => return PromptKey::Submit,
            KeyCode::Esc => return PromptKey::Cancel,
            KeyCode::Left => self.cursor = self.cursor.saturating_sub(1),
            KeyCode::Right => self.cursor = (self.cursor + 1).min(len),
            KeyCode::Home => self.cursor = 0,
            KeyCode::Char('a') if ctrl => self.cursor = 0,
            KeyCode::End => self.cursor = len,
            KeyCode::Char('e') if ctrl => self.cursor = len,
            KeyCode::Backspace if self.cursor > 0 => {
                self.cursor -= 1;
                let b = self.byte(self.cursor);
                self.text.remove(b);
            }
            KeyCode::Delete if self.cursor < len => {
                let b = self.byte(self.cursor);
                self.text.remove(b);
            }
            KeyCode::Char('u') if ctrl => {
                let b = self.byte(self.cursor);
                self.text.replace_range(..b, "");
                self.cursor = 0;
            }
            KeyCode::Char('w') if ctrl => {
                let b = self.byte(self.cursor);
                let keep = self.text[..b].trim_end().rfind(' ').map_or(0, |i| i + 1);
                self.text.replace_range(keep..b, "");
                self.cursor = self.text[..keep].chars().count();
            }
            KeyCode::Char(c) if !ctrl => {
                let b = self.byte(self.cursor);
                self.text.insert(b, c);
                self.cursor += 1;
            }
            _ => {}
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
        let mut p = Prompt::new((), "search", "ab");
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
        let mut p = Prompt::new((), "path", "/müsic");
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

        let mut p = Prompt::new((), "path", "a bc de");
        p.on_key(key(KeyCode::Left));
        p.on_key(key(KeyCode::Left));
        p.on_key(key(KeyCode::Left));
        p.on_key(KeyEvent::new(KeyCode::Char('w'), KeyModifiers::CONTROL));
        assert_eq!((p.text.as_str(), p.cursor()), ("a  de", 2));
        p.on_key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
        assert_eq!((p.text.as_str(), p.cursor()), (" de", 0));
    }
}
