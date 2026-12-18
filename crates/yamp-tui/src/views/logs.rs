//! Logs tab: the TUI's own activity history (in memory, last `CAP` entries), newest at
//! the bottom. Follows the tail unless scrolled up.

use std::collections::VecDeque;
use std::time::{SystemTime, UNIX_EPOCH};

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Color, Style};
use ratatui::text::Line;

use super::Action;
use super::list_pane::{ListAction, ListPane, highlighted_parts};
use crate::app::Pane;
use crate::mouse::{Hit, Hits, ListId};
use crate::notice::Level;
use crate::route::{Binding, Ctx, Flow, KeyLayer, KeyPat, LayerId, Phase, lookup};
use crate::theme::Theme;

/// Entries kept; older ones are dropped.
pub const CAP: usize = 500;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// UTC `HH:MM:SS`.
    pub time: String,
    pub level: Level,
    pub text: String,
}

#[derive(Debug)]
pub struct Logs {
    entries: VecDeque<Entry>,
    /// The list (S5): one line per entry, `HH:MM:SS  text`; follows the tail while its
    /// cursor is on the last entry.
    pub pane: ListPane,
}

impl Default for Logs {
    fn default() -> Self {
        Self {
            entries: VecDeque::new(),
            pane: ListPane::tail(),
        }
    }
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
        let mut keep = self.pane.selected_item();
        if self.entries.len() == CAP {
            self.entries.pop_front();
            // Keep the cursor on the same entry.
            keep = keep.and_then(|i| i.checked_sub(1));
        }
        self.entries.push_back(Entry { time, level, text });
        let lines = self
            .entries
            .iter()
            .map(|e| format!("{}  {}", e.time, e.text))
            .collect();
        self.pane.set_lines(lines, keep);
    }

    #[cfg(test)]
    pub fn texts(&self) -> Vec<&str> {
        self.entries.iter().map(|e| e.text.as_str()).collect()
    }

    /// A key on the log pane: the filter row's keys while there, else [`LOGS_KEYS`].
    pub fn on_key(&mut self, key: KeyEvent) -> Action {
        if self.pane.on_filter() {
            return self.pane.filter_action(key);
        }
        match lookup(&[LOGS_KEYS], key, Phase::Bubble) {
            Some(a) if self.pane.list(a) => Action::Redraw,
            _ => Action::Ignored,
        }
    }

    pub fn draw(&self, f: &mut Frame, area: Rect, hits: &Hits, focused: bool, theme: &Theme) {
        hits.push(area, Hit::Pane(Pane::Logs));
        let title = if self.pane.at_end() {
            " Log (UTC) "
        } else {
            " Log (UTC) · scrolled, G follows "
        };
        let inner = theme.pane(f, area, title, focused);
        self.pane.draw(
            f,
            inner,
            hits,
            ListId::Logs,
            focused,
            "nothing logged yet",
            theme,
            |i, marks| {
                let e = &self.entries[i];
                let style = match e.level {
                    Level::Info => Style::new(),
                    Level::Error => Style::new().fg(Color::Red),
                };
                let time = format!("{}  ", e.time);
                let spans = highlighted_parts(
                    &[(&time, Style::new().dim()), (&e.text, style)],
                    marks,
                    theme.palette.highlight,
                );
                Line::from(spans)
            },
        );
    }
}

/// The log pane's table (help section `Logs`): list keys only.
pub const LOGS_KEYS: &[Binding<ListAction>] = &[
    Binding {
        pats: &[
            (KeyPat::plain(KeyCode::Up), ListAction::Up),
            (KeyPat::plain(KeyCode::Down), ListAction::Down),
            (KeyPat::plain(KeyCode::PageUp), ListAction::PageUp),
            (KeyPat::plain(KeyCode::PageDown), ListAction::PageDown),
        ],
        keys: "↑↓  PgUp PgDn",
        help: "move",
        bar: None,
    },
    Binding {
        pats: &[
            (KeyPat::plain(KeyCode::Char('g')), ListAction::Top),
            (KeyPat::plain(KeyCode::Home), ListAction::Top),
            (KeyPat::plain(KeyCode::Char('G')), ListAction::Bottom),
            (KeyPat::plain(KeyCode::End), ListAction::Bottom),
        ],
        keys: "g G",
        help: "top / bottom (follow)",
        bar: Some("top/follow"),
    },
    Binding {
        pats: &[(KeyPat::plain(KeyCode::Char('/')), ListAction::Filter)],
        keys: "/",
        help: "filter the log lines",
        bar: None,
    },
];

/// The log pane (spec 024 `Pane`); on its filter row the `Filter` layer has the keys.
impl KeyLayer for Logs {
    fn on_key(&mut self, key: KeyEvent, phase: Phase, _: &mut Ctx) -> Flow<Action> {
        if phase == Phase::Capture || self.child().is_some() {
            return Flow::Pass;
        }
        Logs::on_key(self, key).or_pass()
    }
    fn child(&self) -> Option<LayerId> {
        self.pane.on_filter().then_some(LayerId::Filter(Pane::Logs))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::{KeyCode, KeyModifiers};

    fn key(c: KeyCode) -> KeyEvent {
        KeyEvent::new(c, KeyModifiers::NONE)
    }

    fn logs(n: usize) -> Logs {
        let mut l = Logs::default();
        for i in 0..n {
            l.push_at("00:00:00".into(), Level::Info, format!("e{i}"));
        }
        l
    }

    fn selected(l: &Logs) -> &str {
        &l.entries[l.pane.selected_item().unwrap()].text
    }

    #[test]
    fn formats_utc_time_of_day() {
        assert_eq!(fmt_utc(0), "00:00:00");
        assert_eq!(fmt_utc(86_400 + 3_600 * 13 + 60 * 5 + 9), "13:05:09");
    }

    #[test]
    fn keeps_the_last_cap_entries() {
        let l = logs(CAP + 3);
        assert_eq!(l.entries.len(), CAP);
        assert_eq!(l.entries.front().unwrap().text, "e3");
        assert_eq!(l.entries.back().unwrap().text, format!("e{}", CAP + 2));
    }

    #[test]
    fn follows_the_tail_unless_moved_up() {
        let mut l = logs(20);
        assert_eq!(selected(&l), "e19");
        l.on_key(key(KeyCode::Up));
        assert_eq!(selected(&l), "e18");
        // New entries don't move a scrolled view.
        l.push_at("t".into(), Level::Info, "new".into());
        assert_eq!(selected(&l), "e18");
        // Back on the last entry, it follows again.
        l.on_key(key(KeyCode::Char('G')));
        l.push_at("t".into(), Level::Info, "newer".into());
        assert_eq!(selected(&l), "newer");
    }

    #[test]
    fn filters_log_lines() {
        let mut l = logs(5);
        l.push_at("12:00:00".into(), Level::Error, "boom".into());
        l.on_key(key(KeyCode::Char('/')));
        for c in "boom".chars() {
            l.on_key(key(KeyCode::Char(c)));
        }
        assert_eq!(l.pane.shown(), [5]);
        l.on_key(key(KeyCode::Down));
        assert_eq!(selected(&l), "boom");
    }

    #[test]
    fn dropping_old_entries_keeps_a_scrolled_view_in_place() {
        let mut l = logs(CAP);
        l.on_key(key(KeyCode::Up));
        let shown = selected(&l).to_string();
        l.push_at("t".into(), Level::Info, "new".into());
        assert_eq!(selected(&l), shown);
    }
}
