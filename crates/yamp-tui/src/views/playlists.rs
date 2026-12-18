//! Playlists view (spec 050 D11): the playlists pane (60 %) beside the queue pane,
//! stacked under [`SIDE_MIN_WIDTH`] columns, like the Library view. The pane is a
//! [`ListPane`] over the playlist names, mirrored from `Store.playlists`. The name modal
//! ([`NamePrompt`]) serves rename and save as.

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::Frame;
use ratatui::layout::{Constraint, Flex, Layout, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use yamp_proto::{Method, PlaylistId, PlaylistInfo};

use super::input::{Prompt, PromptKey};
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
        let Some(k) = lookup(&[PLAYLISTS_KEYS], key, Phase::Bubble) else {
            return Action::Ignored;
        };
        if let PlaylistKey::List(a) = k {
            return if self.pane.list(a) {
                Action::Redraw
            } else {
                Action::Ignored
            };
        }
        let Some(p) = self.selected() else {
            return Action::Ignored;
        };
        let id = p.id;
        match k {
            PlaylistKey::List(_) => Action::Ignored,
            PlaylistKey::Open => Action::Playlist(Method::PlaylistsOpen { id }),
            PlaylistKey::Append => Action::Playlist(Method::PlaylistsAppend { id }),
            PlaylistKey::Rename => Action::PlaylistName(NameTarget::Rename {
                id,
                old: p.name.clone(),
            }),
            PlaylistKey::Delete => Action::DeletePlaylist {
                id,
                name: p.name.clone(),
            },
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
    Open,
    Append,
    Rename,
    Delete,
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
    Binding {
        pats: &[(KeyPat::any(KeyCode::Enter), PlaylistKey::Open)],
        keys: "⏎",
        help: "open: replace the queue and play",
        bar: Some("open"),
    },
    Binding {
        pats: &[(KeyPat::any(KeyCode::Char('a')), PlaylistKey::Append)],
        keys: "a",
        help: "add the songs to the end of the queue",
        bar: Some("append"),
    },
    Binding {
        pats: &[(KeyPat::any(KeyCode::Char('r')), PlaylistKey::Rename)],
        keys: "r",
        help: "rename",
        bar: Some("rename"),
    },
    Binding {
        pats: &[(KeyPat::any(KeyCode::Delete), PlaylistKey::Delete)],
        keys: "Del",
        help: "delete the playlist (asks first; the songs stay)",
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

/// What the name modal's name is for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NameTarget {
    /// Rename this playlist (the old name pre-fills the field).
    Rename { id: PlaylistId, old: String },
    /// Save the queue as a new playlist (the field starts empty).
    SaveAs,
}

/// The name modal (`Modal::Name`): one text field; `⏎` confirms, `Esc` cancels.
#[derive(Debug)]
pub struct NamePrompt {
    pub target: NameTarget,
    pub prompt: Prompt,
}

impl NamePrompt {
    pub fn new(target: NameTarget) -> Self {
        let text = match &target {
            NameTarget::Rename { old, .. } => old.clone(),
            NameTarget::SaveAs => String::new(),
        };
        Self {
            target,
            prompt: Prompt::new("name", text),
        }
    }

    /// A key in the field. A blank name does nothing; an unchanged one just closes.
    pub fn on_key(&mut self, key: KeyEvent) -> Action {
        match self.prompt.on_key(key) {
            PromptKey::Editing => Action::Redraw,
            PromptKey::Cancel => Action::CloseModal,
            PromptKey::Submit => {
                let name = self.prompt.text.trim().to_string();
                match &self.target {
                    _ if name.is_empty() => Action::Redraw,
                    NameTarget::Rename { old, .. } if *old == name => Action::CloseModal,
                    NameTarget::Rename { id, .. } => {
                        Action::Playlist(Method::PlaylistsRename { id: *id, name })
                    }
                    NameTarget::SaveAs => {
                        Action::Playlist(Method::PlaylistsSave { name: Some(name) })
                    }
                }
            }
        }
    }

    fn title(&self) -> &'static str {
        match self.target {
            NameTarget::Rename { .. } => " Rename playlist ",
            NameTarget::SaveAs => " Save the queue as ",
        }
    }
}

/// The name modal's layer (`Modal(Name)`): takes every key.
pub struct NameModal<'a>(pub &'a mut Option<NamePrompt>);

impl KeyLayer for NameModal<'_> {
    fn on_key(&mut self, key: KeyEvent, phase: Phase, _: &mut Ctx) -> Flow<Action> {
        if phase == Phase::Capture {
            return Flow::Pass;
        }
        match self.0 {
            Some(p) => p.on_key(key).or_block(),
            None => Flow::Handled(Action::CloseModal),
        }
    }
}

/// The name modal: a small box centred in `area`, the field and its hints.
pub fn draw_name_popup(f: &mut Frame, area: Rect, app: &App) {
    let Some(p) = &app.name_prompt else {
        return;
    };
    let width = area.width.min(56);
    let [popup] = Layout::horizontal([Constraint::Length(width)])
        .flex(Flex::Center)
        .areas(area);
    let [popup] = Layout::vertical([Constraint::Length(4.min(area.height))])
        .flex(Flex::Center)
        .areas(popup);
    let inner = app.theme.floating(f, area, popup, p.title());
    let [field, hints] = Layout::vertical([Constraint::Length(1); 2]).areas(inner);
    p.prompt.draw(f, field);
    f.render_widget(app.theme.hints(&[("⏎", "save"), ("Esc", "cancel")]), hints);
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
