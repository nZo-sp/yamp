//! Playlists view (spec 050 D11): the playlists pane (60 %) beside the queue pane,
//! stacked under [`SIDE_MIN_WIDTH`] columns, like the Library view. The pane is a
//! [`ListPane`] over the playlist names, mirrored from `Store.playlists`.

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use yamp_proto::{PlaylistId, PlaylistInfo};

use super::list_pane::{ListAction, ListPane, highlighted, list_moves};
use super::{Action, fit, fmt_ago, fmt_ms, now_secs};
use crate::app::{App, Pane};
use crate::mouse::{Hit, Hits, ListId};
use crate::route::{Binding, Ctx, Flow, KeyLayer, KeyPat, LayerId, Phase, lookup};
use crate::theme::{Palette, Theme};

/// Narrower than this, the queue pane goes under the playlists pane instead of beside it.
const SIDE_MIN_WIDTH: u16 = 100;

#[derive(Debug, Default)]
pub struct PlaylistsView {
    /// The playlists as last synced from the store (sorted by name); the pane's items.
    pub list: Vec<PlaylistInfo>,
    pub pane: ListPane,
}

impl PlaylistsView {
    /// Mirrors `Store.playlists`; the cursor stays on its playlist.
    pub fn sync(&mut self, list: &[PlaylistInfo]) {
        if self.list == list {
            return;
        }
        let keep = self
            .selected()
            .map(|p| p.id)
            .and_then(|id| list.iter().position(|p| p.id == id));
        self.list = list.to_vec();
        let lines = self.list.iter().map(|p| p.name.clone()).collect();
        self.pane.set_lines(lines, keep);
    }

    /// The playlist under the cursor.
    pub fn selected(&self) -> Option<&PlaylistInfo> {
        self.pane.selected_item().and_then(|i| self.list.get(i))
    }

    /// A key on the playlists pane: the filter row's keys while there, else
    /// [`PLAYLISTS_KEYS`].
    pub fn on_key(&mut self, key: KeyEvent) -> Action {
        if self.pane.on_filter() {
            return self.pane.filter_action(key);
        }
        match lookup(&[PLAYLISTS_KEYS], key, Phase::Bubble) {
            Some(PlaylistKey::List(a)) if self.pane.list(a) => Action::Redraw,
            _ => Action::Ignored,
        }
    }

    /// Draws the pane; `linked` is the playlist the queue is linked to (marked `●`).
    pub fn draw(
        &self,
        f: &mut Frame,
        area: Rect,
        hits: &Hits,
        focused: bool,
        linked: Option<PlaylistId>,
        theme: &Theme,
    ) {
        hits.push(area, Hit::Pane(Pane::Playlists));
        let title = format!(" Playlists ({}) ", self.list.len());
        let inner = theme.pane(f, area, title, focused);
        let widths = columns(inner.width);
        let header = row(
            &widths,
            &COLUMNS.map(|c| (c.to_string(), Vec::new())),
            Style::new().bold(),
            theme.palette,
        );
        let now = now_secs();
        self.pane.draw_with(
            f,
            inner,
            hits,
            ListId::Playlists,
            focused,
            "no playlists",
            "",
            Some(header),
            theme,
            |i, marks| {
                let p = &self.list[i];
                let mark = if Some(p.id) == linked { "●" } else { "" };
                let cells = [
                    (mark.to_string(), Vec::new()),
                    (p.name.clone(), marks.to_vec()),
                    (p.songs.to_string(), Vec::new()),
                    (fmt_ms(p.duration_ms), Vec::new()),
                    (fmt_ago((p.updated_ms / 1000) as i64, now), Vec::new()),
                ];
                row(&widths, &cells, Style::new(), theme.palette)
            },
        );
    }
}

/// The Playlists view: the playlists pane (left, 60 %) and the queue pane (right),
/// stacked (playlists on top) under [`SIDE_MIN_WIDTH`] columns.
pub fn draw_view(f: &mut Frame, area: Rect, app: &App) {
    let split = [Constraint::Percentage(60), Constraint::Percentage(40)];
    let [list, queue] = if area.width >= SIDE_MIN_WIDTH {
        Layout::horizontal(split).areas(area)
    } else {
        Layout::vertical(split).areas(area)
    };
    let linked = app.store.queue.playlist.as_ref().map(|l| l.id);
    app.playlists.draw(
        f,
        list,
        &app.hits,
        app.focused(Pane::Playlists),
        linked,
        &app.theme,
    );
    super::queue::draw(f, queue, app);
}

/// The header; the first column is the `●` link mark.
const COLUMNS: [&str; 5] = ["", "Name", "Songs", "Time", "Edited"];

/// Column widths for `width` cells (one-cell gaps).
fn columns(width: u16) -> [u16; 5] {
    let areas: [Rect; 5] = Layout::horizontal([
        Constraint::Length(1),
        Constraint::Fill(1),
        Constraint::Length(5),
        Constraint::Length(8),
        Constraint::Length(6),
    ])
    .spacing(1)
    .areas(Rect::new(0, 0, width, 1));
    areas.map(|r| r.width)
}

/// One table row: each cell cut or padded to its width, the name's filter marks
/// highlighted, the link mark in the `active` colour, numbers right-aligned.
fn row(
    widths: &[u16; 5],
    cells: &[(String, Vec<usize>); 5],
    style: Style,
    p: &Palette,
) -> Line<'static> {
    let mut spans = Vec::new();
    for (i, ((text, marks), &w)) in cells.iter().zip(widths).enumerate() {
        if i > 0 {
            spans.push(Span::styled(" ", style));
        }
        let cut = fit(text, usize::from(w));
        let pad = usize::from(w).saturating_sub(Line::raw(cut.as_str()).width());
        let right = (2..=4).contains(&i);
        if right {
            spans.push(Span::styled(" ".repeat(pad), style));
        }
        let base = if i == 0 { style.patch(p.active) } else { style };
        spans.extend(highlighted(&cut, marks, base, p.highlight));
        if !right {
            spans.push(Span::styled(" ".repeat(pad), style));
        }
    }
    Line::from(spans)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlaylistKey {
    List(ListAction),
}

/// The playlists pane's table (help section `Playlists`).
pub const PLAYLISTS_KEYS: &[Binding<PlaylistKey>] = &[
    Binding {
        pats: list_moves!(PlaylistKey::List),
        keys: "↑↓  g G  PgUp PgDn",
        help: "move",
        bar: None,
    },
    Binding {
        pats: &[(
            KeyPat::plain(KeyCode::Char('/')),
            PlaylistKey::List(ListAction::Filter),
        )],
        keys: "/",
        help: "filter the names",
        bar: None,
    },
];

/// The playlists pane (spec 024 `Pane`); on its filter row the `Filter` layer has the
/// keys.
impl KeyLayer for PlaylistsView {
    fn on_key(&mut self, key: KeyEvent, phase: Phase, _: &mut Ctx) -> Flow<Action> {
        if phase == Phase::Capture || self.child().is_some() {
            return Flow::Pass;
        }
        PlaylistsView::on_key(self, key).or_pass()
    }
    fn child(&self) -> Option<LayerId> {
        self.pane
            .on_filter()
            .then_some(LayerId::Filter(Pane::Playlists))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    pub fn info(id: PlaylistId, name: &str) -> PlaylistInfo {
        PlaylistInfo {
            id,
            name: name.into(),
            songs: 3,
            duration_ms: 185_000,
            updated_ms: 0,
        }
    }

    #[test]
    fn sync_keeps_the_cursor_on_its_playlist() {
        let mut v = PlaylistsView::default();
        v.sync(&[info(1, "a"), info(2, "b"), info(3, "c")]);
        v.pane.select_item(1);
        assert_eq!(v.selected().unwrap().id, 2);
        // A new playlist sorts before it: the cursor follows `b`.
        v.sync(&[info(4, "0"), info(1, "a"), info(2, "b"), info(3, "c")]);
        assert_eq!(v.selected().unwrap().id, 2);
        // It goes: the cursor stays on the same row.
        v.sync(&[info(4, "0"), info(1, "a"), info(3, "c")]);
        assert_eq!(v.selected().unwrap().id, 3);
    }

    #[test]
    fn columns_fill_the_width() {
        let w = columns(60);
        assert_eq!(w.iter().sum::<u16>() + 4, 60);
        assert_eq!(w[0], 1);
    }
}
