//! Logs tab: the TUI's own activity history (in memory, last `CAP` entries), newest at
//! the bottom. Follows the tail unless scrolled up.

use std::cell::Cell;
use std::collections::VecDeque;
use std::time::{SystemTime, UNIX_EPOCH};

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Color, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use super::Action;
use crate::app::Pane;
use crate::mouse::{Hit, Hits, ListId};
use crate::notice::Level;

/// Entries kept; older ones are dropped.
pub const CAP: usize = 500;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// UTC `HH:MM:SS`.
    pub time: String,
    pub level: Level,
    pub text: String,
}

#[derive(Debug, Default)]
pub struct Logs {
    entries: VecDeque<Entry>,
    /// Index of the bottom visible entry while scrolled; `None` = follow the tail.
    bottom: Option<usize>,
    /// Entry rows at the last draw (scrolling needs it to stop at the top).
    height: Cell<usize>,
}

/// UTC `HH:MM:SS` of `secs` since the epoch.
fn fmt_utc(secs: u64) -> String {
    let s = secs % 86_400;
    format!("{:02}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
}

impl Logs {
    pub fn push(&mut self, level: Level, text: String) {
        let secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        self.push_at(fmt_utc(secs), level, text);
    }

    fn push_at(&mut self, time: String, level: Level, text: String) {
        if self.entries.len() == CAP {
            self.entries.pop_front();
            // Keep the same entry at the bottom while scrolled.
            if let Some(b) = &mut self.bottom {
                *b = b.saturating_sub(1);
            }
        }
        self.entries.push_back(Entry { time, level, text });
    }

    #[cfg(test)]
    pub fn texts(&self) -> Vec<&str> {
        self.entries.iter().map(|e| e.text.as_str()).collect()
    }

    /// The bottom visible entry: the scroll position, but never above the first full
    /// screen.
    fn effective_bottom(&self) -> Option<usize> {
        let last = self.entries.len().checked_sub(1)?;
        let min = self.height.get().max(1).min(self.entries.len()) - 1;
        Some(self.bottom.unwrap_or(last).clamp(min, last))
    }

    fn scroll_to(&mut self, bottom: usize) {
        let last = self.entries.len().saturating_sub(1);
        let min = self
            .height
            .get()
            .max(1)
            .min(self.entries.len())
            .saturating_sub(1);
        let b = bottom.clamp(min, last);
        self.bottom = (b < last).then_some(b);
    }

    pub fn on_key(&mut self, key: KeyEvent) -> Action {
        let Some(cur) = self.effective_bottom() else {
            return match key.code {
                KeyCode::Up | KeyCode::Down | KeyCode::Char('j' | 'k' | 'g' | 'G') => {
                    Action::Redraw
                }
                _ => Action::Ignored,
            };
        };
        match key.code {
            KeyCode::Up | KeyCode::Char('k') => self.scroll_to(cur.saturating_sub(1)),
            KeyCode::Down | KeyCode::Char('j') => self.scroll_to(cur + 1),
            KeyCode::Char('g') => self.scroll_to(0),
            KeyCode::Char('G') => self.bottom = None,
            _ => return Action::Ignored,
        }
        Action::Redraw
    }

    pub fn draw(&self, f: &mut Frame, area: Rect, hits: &Hits, focused: bool) {
        hits.push(area, Hit::Pane(Pane::Logs));
        let title = if self.bottom.is_some() {
            " Log (UTC) · scrolled, G follows "
        } else {
            " Log (UTC) "
        };
        let block = super::pane_block(title, focused);
        let inner = block.inner(area);
        f.render_widget(block, area);
        let rows = inner.height as usize;
        self.height.set(rows);
        let Some(bottom) = self.effective_bottom() else {
            f.render_widget(Paragraph::new("nothing logged yet").dim(), inner);
            return;
        };
        let top = (bottom + 1).saturating_sub(rows);
        hits.push(
            inner,
            Hit::List {
                list: ListId::Logs,
                first: top,
            },
        );
        let lines: Vec<Line> = self
            .entries
            .range(top..=bottom)
            .map(|e| {
                let style = match e.level {
                    Level::Info => Style::new(),
                    Level::Error => Style::new().fg(Color::Red),
                };
                Line::from(vec![
                    Span::raw(format!("{}  ", e.time)).dim(),
                    Span::styled(e.text.clone(), style),
                ])
            })
            .collect();
        f.render_widget(Paragraph::new(lines), inner);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::KeyModifiers;

    fn key(c: KeyCode) -> KeyEvent {
        KeyEvent::new(c, KeyModifiers::NONE)
    }

    fn logs(n: usize, height: usize) -> Logs {
        let mut l = Logs::default();
        for i in 0..n {
            l.push_at("00:00:00".into(), Level::Info, format!("e{i}"));
        }
        l.height.set(height);
        l
    }

    #[test]
    fn formats_utc_time_of_day() {
        assert_eq!(fmt_utc(0), "00:00:00");
        assert_eq!(fmt_utc(86_400 + 3_600 * 13 + 60 * 5 + 9), "13:05:09");
    }

    #[test]
    fn keeps_the_last_cap_entries() {
        let l = logs(CAP + 3, 10);
        assert_eq!(l.entries.len(), CAP);
        assert_eq!(l.entries.front().unwrap().text, "e3");
        assert_eq!(l.entries.back().unwrap().text, format!("e{}", CAP + 2));
    }

    #[test]
    fn follows_the_tail_unless_scrolled_up() {
        let mut l = logs(20, 5);
        assert_eq!(l.effective_bottom(), Some(19));
        l.on_key(key(KeyCode::Up));
        assert_eq!(l.bottom, Some(18));
        // New entries don't move a scrolled view.
        l.push_at("t".into(), Level::Info, "new".into());
        assert_eq!(l.effective_bottom(), Some(18));
        // `g` stops at the first full screen; `↑` can't go above it.
        l.on_key(key(KeyCode::Char('g')));
        assert_eq!(l.effective_bottom(), Some(4));
        l.on_key(key(KeyCode::Char('k')));
        assert_eq!(l.effective_bottom(), Some(4));
        // Scrolling back down to the last entry follows again.
        l.on_key(key(KeyCode::Char('G')));
        assert_eq!(l.bottom, None);
        l.on_key(key(KeyCode::Up));
        l.on_key(key(KeyCode::Down));
        assert_eq!(l.bottom, None);
        // Everything fits: nothing to scroll.
        let mut l = logs(3, 5);
        l.on_key(key(KeyCode::Up));
        assert_eq!(l.bottom, None);
    }

    #[test]
    fn dropping_old_entries_keeps_a_scrolled_view_in_place() {
        let mut l = logs(CAP, 5);
        l.on_key(key(KeyCode::Up));
        let shown = l.entries[l.effective_bottom().unwrap()].text.clone();
        l.push_at("t".into(), Level::Info, "new".into());
        assert_eq!(l.entries[l.effective_bottom().unwrap()].text, shown);
    }
}
