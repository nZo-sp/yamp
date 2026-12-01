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
        Self {
            kind,
            label,
            text: text.into(),
        }
    }

    pub fn on_key(&mut self, key: KeyEvent) -> PromptKey {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Enter => return PromptKey::Submit,
            KeyCode::Esc => return PromptKey::Cancel,
            KeyCode::Backspace => {
                self.text.pop();
            }
            KeyCode::Char('u') if ctrl => self.text.clear(),
            KeyCode::Char('w') if ctrl => {
                let keep = self.text.trim_end().rfind(' ').map_or(0, |i| i + 1);
                self.text.truncate(keep);
            }
            KeyCode::Char(c) if !ctrl => self.text.push(c),
            _ => {}
        }
        PromptKey::Editing
    }

    pub fn draw(&self, f: &mut Frame, area: Rect) {
        let label = format!(" {}: ", self.label);
        let cursor_x = area.x + (label.chars().count() + self.text.chars().count()) as u16;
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
}
