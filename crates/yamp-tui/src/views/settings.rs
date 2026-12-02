//! Settings section (spec 011 S6): the TUI preferences, one row each. `←`/`→` pick the
//! previous / next value, `Enter` the next one (wrapping); the app saves at once.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Frame;
use ratatui::layout::{Constraint, Rect};
use ratatui::style::{Color, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Cell, Paragraph, Row, Table};

use super::Action;
use crate::app::Pane;
use crate::mouse::{Hit, Hits, ListId};
use crate::settings::{FPS_CHOICES, TuiSettings};

/// The settings, in display order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Item {
    SpectrumFps,
}

const ITEMS: &[Item] = &[Item::SpectrumFps];

impl Item {
    fn label(self) -> &'static str {
        match self {
            Item::SpectrumFps => "Spectrum fps",
        }
    }

    fn about(self) -> &'static str {
        match self {
            Item::SpectrumFps => "live equalizer rate in Now playing",
        }
    }

    /// The choices and the index of the current one.
    fn choices(self, s: &TuiSettings) -> (Vec<String>, usize) {
        match self {
            Item::SpectrumFps => (
                FPS_CHOICES.iter().map(u32::to_string).collect(),
                FPS_CHOICES
                    .iter()
                    .position(|f| *f == s.spectrum_fps)
                    .unwrap_or(0),
            ),
        }
    }

    /// Moves the value `step` choices along; `wrap` = past the end goes round.
    fn step(self, s: &mut TuiSettings, step: isize, wrap: bool) -> bool {
        let (choices, i) = self.choices(s);
        let n = choices.len() as isize;
        let j = i as isize + step;
        let j = if wrap {
            j.rem_euclid(n)
        } else {
            j.clamp(0, n - 1)
        } as usize;
        if j == i {
            return false;
        }
        match self {
            Item::SpectrumFps => s.spectrum_fps = FPS_CHOICES[j],
        }
        true
    }
}

#[derive(Debug, Default)]
pub struct Settings {
    cursor: usize,
}

impl Settings {
    /// `↑`/`↓`/`g`/`G` select, `←`/`→`/`Enter` change `s` (→ [`Action::SettingsChanged`]).
    pub fn on_key(&mut self, key: KeyEvent, s: &mut TuiSettings) -> Action {
        if key
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
        {
            return Action::Ignored;
        }
        let last = ITEMS.len() - 1;
        let item = ITEMS[self.cursor];
        let changed = match key.code {
            KeyCode::Up => {
                self.cursor = self.cursor.saturating_sub(1);
                return Action::Redraw;
            }
            KeyCode::Down => {
                self.cursor = (self.cursor + 1).min(last);
                return Action::Redraw;
            }
            KeyCode::Char('g') | KeyCode::Home => {
                self.cursor = 0;
                return Action::Redraw;
            }
            KeyCode::Char('G') | KeyCode::End => {
                self.cursor = last;
                return Action::Redraw;
            }
            KeyCode::Left => item.step(s, -1, false),
            KeyCode::Right => item.step(s, 1, false),
            KeyCode::Enter => item.step(s, 1, true),
            _ => return Action::Ignored,
        };
        if changed {
            Action::SettingsChanged
        } else {
            Action::Redraw
        }
    }

    /// Mouse: puts the cursor on row `i`.
    pub fn select(&mut self, i: usize) -> bool {
        if i < ITEMS.len() {
            self.cursor = i;
            true
        } else {
            false
        }
    }

    pub fn draw(&self, f: &mut Frame, area: Rect, s: &TuiSettings, hits: &Hits, focused: bool) {
        hits.push(area, Hit::Pane(Pane::Settings));
        let block = super::pane_block(" Settings (saved in tui.toml) ", focused);
        let inner = block.inner(area);
        f.render_widget(block, area);
        let rows = ITEMS.iter().enumerate().map(|(i, item)| {
            let (choices, current) = item.choices(s);
            let mut spans = vec![Span::raw("◂ ")];
            for (j, c) in choices.iter().enumerate() {
                if j > 0 {
                    spans.push(Span::raw("  "));
                }
                spans.push(if j == current {
                    Span::styled(format!("[{c}]"), Style::new().fg(Color::Yellow).bold())
                } else {
                    Span::styled(format!(" {c} "), Style::new().dim())
                });
            }
            spans.push(Span::raw(" ▸"));
            let row = Row::new([
                Cell::from(item.label()),
                Cell::from(Line::from(spans)),
                Cell::from(Span::styled(item.about(), Style::new().dim())),
            ]);
            if i == self.cursor && focused {
                row.reversed()
            } else {
                row
            }
        });
        let table = Table::new(
            rows,
            [
                Constraint::Length(14),
                Constraint::Length(20),
                Constraint::Min(0),
            ],
        );
        f.render_widget(table, inner);
        let list = Rect {
            height: inner.height.min(ITEMS.len() as u16),
            ..inner
        };
        hits.push(
            list,
            Hit::List {
                list: ListId::Settings,
                first: 0,
            },
        );
        if inner.height > ITEMS.len() as u16 + 1 {
            let help = Rect {
                y: inner.y + ITEMS.len() as u16 + 1,
                height: 1,
                ..inner
            };
            f.render_widget(
                Paragraph::new("←/→ change · ⏎ next value · saved at once").dim(),
                help,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(c: KeyCode) -> KeyEvent {
        KeyEvent::new(c, KeyModifiers::NONE)
    }

    #[test]
    fn arrows_clamp_and_enter_wraps() {
        let mut v = Settings::default();
        let mut s = TuiSettings::default();
        assert_eq!(v.on_key(key(KeyCode::Left), &mut s), Action::Redraw);
        assert_eq!(s.spectrum_fps, 10, "no value before the first");
        assert_eq!(
            v.on_key(key(KeyCode::Right), &mut s),
            Action::SettingsChanged
        );
        assert_eq!(s.spectrum_fps, 20);
        v.on_key(key(KeyCode::Right), &mut s);
        assert_eq!(v.on_key(key(KeyCode::Right), &mut s), Action::Redraw);
        assert_eq!(s.spectrum_fps, 30);
        assert_eq!(
            v.on_key(key(KeyCode::Enter), &mut s),
            Action::SettingsChanged
        );
        assert_eq!(s.spectrum_fps, 10, "Enter wraps");
        v.on_key(key(KeyCode::Left), &mut s);
        assert_eq!(s.spectrum_fps, 10);
    }

    #[test]
    fn other_keys_fall_through() {
        let mut v = Settings::default();
        let mut s = TuiSettings::default();
        assert_eq!(v.on_key(key(KeyCode::Char('n')), &mut s), Action::Ignored);
        let alt = KeyEvent::new(KeyCode::Right, KeyModifiers::ALT);
        assert_eq!(v.on_key(alt, &mut s), Action::Ignored);
        assert_eq!(v.on_key(key(KeyCode::Down), &mut s), Action::Redraw);
        assert!(v.select(0));
        assert!(!v.select(1));
    }
}
