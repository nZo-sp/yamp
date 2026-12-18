//! Library pane (spec 011, S3): every song matching the daemon-side filters (never
//! played, sort), loaded in pages of [`PAGE`], on a [`ListPane`] whose filter row matches
//! the loaded songs as you type: fuzzy text plus tag terms (`#a|b`, `-#a`, spec 014).
//! `Ins`/`*` mark songs; the marks are kept by song id across reloads (spec 014 D8/D9).

use std::cell::Cell;
use std::collections::HashSet;
use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use yamp_proto::{EnqueuePosition, Method, Song, SongId, SongPage, SongSort};

use super::anim;
use super::list_pane::{ListAction, ListPane, highlighted, list_moves};
use super::{Action, FetchTarget, fit, fmt_ago, fmt_ms, now_secs};
use crate::app::{App, Pane};
use crate::fuzzy::song_line;
use crate::mouse::{Hit, Hits, ListId};
use crate::route::{Binding, Ctx, Flow, KeyLayer, KeyPat, LayerId, Phase, lookup};
use crate::theme::{Palette, Theme};

/// Songs per `library.songs` request while loading (the daemon's maximum page).
pub const PAGE: u32 = 1000;

#[derive(Debug)]
pub struct Library {
    pub sort: SongSort,
    /// Show only songs never played (daemon-side).
    pub never_played: bool,
    /// The songs loaded so far, in the daemon's order; the pane's items (same indices).
    pub songs: Vec<Song>,
    /// The matching song count, from the last page.
    pub total: u64,
    pub pane: ListPane,
    /// Load generation; pages of older loads are dropped.
    pub generation: u64,
    pub loading: bool,
    /// What the songs were loaded for (library revision, connection count); `None`
    /// forces a load.
    pub loaded_for: Option<(u64, u64)>,
    /// A daemon-side filter changed: the next first page puts the cursor on the top row.
    reset_cursor: bool,
    /// The marked song ids (D9). The pane's marks are the truth for the loaded songs
    /// ([`Self::sync_marked`]); ids not loaded yet wait here until a load finishes.
    marked: HashSet<SongId>,
    marquee: Cell<Option<(SongId, Instant)>>,
}

impl Default for Library {
    fn default() -> Self {
        Self {
            sort: SongSort::Default,
            never_played: false,
            songs: Vec::new(),
            total: 0,
            pane: ListPane::selectable(),
            generation: 0,
            loading: false,
            loaded_for: None,
            reset_cursor: false,
            marked: HashSet::new(),
            marquee: Cell::new(None),
        }
    }
}

impl Library {
    /// The request for the page starting at `offset`.
    pub fn page_method(&self, offset: usize) -> Method {
        Method::Songs {
            q: None,
            tags: None,
            sort: self.sort,
            played: self.never_played.then_some(false),
            limit: Some(PAGE),
            offset: Some(offset as u32),
        }
    }

    /// Starts a new load (the caller sends [`Self::page_method`]`(0)` with the returned
    /// generation). The old songs stay until the first page arrives.
    pub fn start_load(&mut self, key: (u64, u64)) -> u64 {
        self.generation += 1;
        self.loading = true;
        self.loaded_for = Some(key);
        self.generation
    }

    /// A page of the current load arrived (`offset` = where it starts). Returns the
    /// offset of the next page to request, if any.
    pub fn add_page(&mut self, offset: usize, page: SongPage) -> Option<usize> {
        let keep = self.song().map(|s| s.id);
        self.sync_marked();
        if offset == 0 {
            self.songs.clear();
        }
        let got = page.songs.len();
        self.songs.extend(page.songs);
        self.total = page.total;
        self.relist(keep);
        if offset == 0 && std::mem::take(&mut self.reset_cursor) {
            self.pane.select(0);
        }
        let next = self.songs.len();
        if got > 0 && (next as u64) < self.total {
            Some(next)
        } else {
            self.loading = false;
            // Marked ids missing from a finished load are gone.
            let loaded: HashSet<SongId> = self.songs.iter().map(|s| s.id).collect();
            self.marked.retain(|id| loaded.contains(id));
            None
        }
    }

    /// Applies a `song_updated` event (its line too, so the filter sees new tags).
    pub fn patch(&mut self, song: &Song) {
        if let Some(s) = self.songs.iter_mut().find(|s| s.id == song.id) {
            *s = song.clone();
            let keep = self.song().map(|s| s.id);
            self.sync_marked();
            self.relist(keep);
        }
    }

    /// Gives the pane the songs' lines, the cursor on song `keep` if still there and the
    /// marks on the marked ids.
    fn relist(&mut self, keep: Option<SongId>) {
        let keep = keep.and_then(|id| self.songs.iter().position(|s| s.id == id));
        self.pane.set_tagged_lines(
            self.songs.iter().map(song_line).collect(),
            self.songs.iter().map(|s| s.tags.clone()).collect(),
            keep,
        );
        let marked = (self.songs.iter().enumerate())
            .filter(|(_, s)| self.marked.contains(&s.id))
            .map(|(i, _)| i);
        self.pane.set_marked(marked.collect::<Vec<_>>());
    }

    /// Copies the pane's marks (`Ins`/`*`) of the loaded songs into [`Self::marked`];
    /// call before `songs` changes.
    fn sync_marked(&mut self) {
        for s in &self.songs {
            self.marked.remove(&s.id);
        }
        let ids = self
            .pane
            .marked()
            .into_iter()
            .filter_map(|i| self.songs.get(i));
        self.marked.extend(ids.map(|s| s.id).collect::<Vec<_>>());
    }

    /// The marked song ids in list order (ids not loaded yet last), then clears the marks.
    fn take_marked(&mut self) -> Vec<SongId> {
        self.sync_marked();
        let mut ids: Vec<SongId> = self
            .pane
            .marked()
            .iter()
            .map(|&i| self.songs[i].id)
            .collect();
        let loaded: HashSet<SongId> = ids.iter().copied().collect();
        let mut rest: Vec<SongId> = self
            .marked
            .drain()
            .filter(|id| !loaded.contains(id))
            .collect();
        rest.sort_unstable();
        ids.extend(rest);
        self.pane.clear_marked();
        ids
    }

    pub fn clear_marked(&mut self) {
        self.marked.clear();
        self.pane.clear_marked();
    }

    fn delete_targets(&mut self) -> Vec<SongId> {
        self.sync_marked();
        let mut ids: Vec<_> = self
            .songs
            .iter()
            .filter(|s| self.marked.contains(&s.id))
            .map(|s| s.id)
            .collect();
        let loaded: HashSet<SongId> = ids.iter().copied().collect();
        let mut rest: Vec<_> = self
            .marked
            .iter()
            .copied()
            .filter(|id| !loaded.contains(id))
            .collect();
        rest.sort_unstable();
        ids.extend(rest);
        ids
    }

    /// Loads `songs` as one complete page (tests).
    #[cfg(test)]
    pub fn set_songs(&mut self, songs: Vec<Song>) {
        let total = songs.len() as u64;
        self.start_load((0, 0));
        self.add_page(0, SongPage { songs, total });
    }

    /// The song under the cursor.
    pub fn song(&self) -> Option<&Song> {
        self.pane.selected_item().and_then(|i| self.songs.get(i))
    }

    /// Never played or the sort changed: load again.
    fn reload(&mut self) -> Action {
        self.loaded_for = None;
        self.reset_cursor = true;
        Action::Fetch(FetchTarget::Library)
    }

    /// A key on the library pane: the filter row's keys while there, else
    /// [`LIBRARY_KEYS`].
    pub fn on_key(&mut self, key: KeyEvent) -> Action {
        if self.pane.on_filter() {
            return self.pane.filter_action(key);
        }
        let Some(k) = lookup(&[LIBRARY_KEYS], key, Phase::Bubble) else {
            return Action::Ignored;
        };
        match k {
            LibraryKey::List(a) => {
                if self.pane.list(a) {
                    Action::Redraw
                } else {
                    Action::Ignored
                }
            }
            LibraryKey::PlayNow => self.enqueue(EnqueuePosition::Now),
            LibraryKey::AddEnd => self.enqueue(EnqueuePosition::End),
            LibraryKey::AddNext => self.enqueue(EnqueuePosition::Next),
            LibraryKey::Info => self.song().map_or(Action::Ignored, |s| Action::Open(s.id)),
            LibraryKey::Delete => self.delete(),
            LibraryKey::Sort => {
                self.sort = match self.sort {
                    SongSort::Default => SongSort::Recent,
                    SongSort::Recent => SongSort::MostPlayed,
                    SongSort::MostPlayed => SongSort::Title,
                    SongSort::Title => SongSort::Default,
                };
                self.reload()
            }
            LibraryKey::NeverPlayed => {
                self.never_played = !self.never_played;
                self.reload()
            }
            LibraryKey::Rescan => Action::Command(Method::Rescan {}),
        }
    }

    fn delete(&mut self) -> Action {
        let mut ids = self.delete_targets();
        if ids.is_empty() {
            ids.extend(self.song().map(|s| s.id));
        }
        if ids.is_empty() {
            Action::Ignored
        } else {
            Action::Delete(ids)
        }
    }

    /// `Enter`/`A`/`a` (D8): the marked songs if any (then the marks are cleared), else
    /// the song under the cursor.
    fn enqueue(&mut self, position: EnqueuePosition) -> Action {
        let mut ids = self.take_marked();
        if ids.is_empty() {
            ids.extend(self.song().map(|s| s.id));
        }
        if ids.is_empty() {
            return Action::Ignored;
        }
        Action::Command(Method::QueueAdd {
            songs: Some(ids),
            tags: None,
            position,
        })
    }

    /// What the filter row shows on the right: sort, never played, loading progress.
    fn info(&self) -> String {
        let mut parts = Vec::new();
        parts.push(format!("sort: {}", sort_label(self.sort)));
        if self.never_played {
            parts.push("never played".into());
        }
        if self.loading {
            parts.push(format!("loading {}/{}…", self.songs.len(), self.total));
        }
        parts.join(" · ")
    }

    pub fn draw(&self, f: &mut Frame, area: Rect, hits: &Hits, focused: bool, theme: &Theme) {
        hits.push(area, Hit::Pane(Pane::Library));
        let list = area;
        let title = format!(" Library ({}) ", self.total);
        let inner = theme.pane(f, list, title, focused);
        let widths = columns(inner.width);
        let header = row(
            &widths,
            &COLUMNS.map(|c| (c.to_string(), Vec::new())),
            Style::new().bold(),
            theme.palette,
        );
        let now = now_secs();
        let selected = self.pane.selected_item().and_then(|i| self.songs.get(i));
        let marquee_start = selected.and_then(|s| {
            let entry = self.marquee.get();
            if entry.is_none_or(|(id, _)| id != s.id) {
                self.marquee.set(Some((s.id, Instant::now())));
            }
            self.marquee.get().map(|(_, start)| start)
        });
        if selected.is_none() {
            self.marquee.set(None);
        }
        let empty = if self.loading { "" } else { "no songs match" };
        self.pane.draw_with(
            f,
            inner,
            hits,
            ListId::Library,
            focused,
            empty,
            &self.info(),
            Some(header),
            theme,
            |i, marks| {
                let s = &self.songs[i];
                let style = if s.missing {
                    // The error colour, faded the way `dim` fades text.
                    theme
                        .palette
                        .error
                        .add_modifier(theme.palette.dim.add_modifier)
                } else {
                    Style::new()
                };
                let [title, artist, album, tags] = fields(s).map(|(text, start)| {
                    let len = text.chars().count();
                    let local = marks
                        .iter()
                        .filter(|&&m| m >= start && m < start + len)
                        .map(|m| m - start)
                        .collect();
                    (text, local)
                });
                let plain = |t: String| (t, Vec::new());
                let cells = [
                    title,
                    artist,
                    album,
                    plain(s.duration_ms.map(fmt_ms).unwrap_or_default()),
                    plain(plays(s.play_count)),
                    plain(s.last_played.map(|t| fmt_ago(t, now)).unwrap_or_default()),
                    if Some(s.id) == selected.map(|s| s.id) {
                        let width = usize::from(widths[6]);
                        let time = marquee_start
                            .map(|start| start.elapsed())
                            .unwrap_or(Duration::ZERO);
                        let text = anim::marquee(&tags.0, width, true, time);
                        let marks = if text == tags.0 {
                            tags.1
                        } else {
                            Default::default()
                        };
                        (text, marks)
                    } else {
                        tags
                    },
                ];
                row(&widths, &cells, style, theme.palette)
            },
        );
    }

    /// Whether the selected Library Tags cell needs animation at this width.
    pub fn tags_marquee_active(&self, area: Rect) -> bool {
        let Some(i) = self.pane.selected_item() else {
            return false;
        };
        let Some(song) = self.songs.get(i) else {
            return false;
        };
        let inner = if area.width >= SIDE_MIN_WIDTH {
            area.width.saturating_mul(60) / 100
        } else {
            area.width
        }
        .saturating_sub(2);
        let width = usize::from(columns(inner)[6]);
        let tags = song
            .tags
            .iter()
            .map(|t| format!("#{t}"))
            .collect::<Vec<_>>()
            .join(" ");
        ratatui::text::Line::raw(tags).width() > width
    }
}

/// Narrower than this, the queue pane goes under the library pane instead of beside it.
const SIDE_MIN_WIDTH: u16 = 100;

/// The Library section (S2): the mini player on top, then the library pane (left, 60 %)
/// and the queue pane (right), stacked under [`SIDE_MIN_WIDTH`] columns.
pub fn draw_view(f: &mut Frame, area: Rect, app: &App) {
    let split = [Constraint::Percentage(60), Constraint::Percentage(40)];
    let [library, queue] = if area.width >= SIDE_MIN_WIDTH {
        Layout::horizontal(split).areas(area)
    } else {
        Layout::vertical(split).areas(area)
    };
    app.library.draw(
        f,
        library,
        &app.hits,
        app.focused(Pane::Library),
        &app.theme,
    );
    super::queue::draw(f, queue, app);
}

const COLUMNS: [&str; 7] = ["Title", "Artist", "Album", "Time", "Plays", "Last", "Tags"];

/// Column widths for `width` cells (one-cell gaps).
fn columns(width: u16) -> [u16; 7] {
    let areas: [Rect; 7] = Layout::horizontal([
        Constraint::Fill(3),
        Constraint::Fill(2),
        Constraint::Fill(2),
        Constraint::Length(5),
        Constraint::Length(5),
        Constraint::Length(4),
        Constraint::Fill(2),
    ])
    .spacing(1)
    .areas(Rect::new(0, 0, width, 1));
    areas.map(|r| r.width)
}

/// The title, artist, album and tags (`#a #b`) of `s`, each with the `char` index where
/// it starts in [`song_line`] (so filter marks can be split per column).
fn fields(s: &Song) -> [(String, usize); 4] {
    let len = |t: &str| t.chars().count();
    let mut at = len(&s.title);
    let title = (s.title.clone(), 0);
    let mut artist = (String::new(), 0);
    let mut album = (String::new(), 0);
    if s.artist.is_some() || s.album.is_some() {
        at += 3; // " — "
    }
    if let Some(a) = &s.artist {
        artist = (a.clone(), at);
        at += len(a);
        if s.album.is_some() {
            at += 3; // " · "
        }
    }
    if let Some(a) = &s.album {
        album = (a.clone(), at);
        at += len(a);
    }
    let tags: Vec<String> = s.tags.iter().map(|t| format!("#{t}")).collect();
    let tags = (tags.join(" "), at + 2); // "  #a #b"
    [title, artist, album, tags]
}

/// One table row: each cell cut or padded to its width, filter marks highlighted, tags
/// in the accent colour.
fn row(
    widths: &[u16; 7],
    cells: &[(String, Vec<usize>); 7],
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
        // Times and counts are right-aligned.
        let right = (3..=5).contains(&i);
        if right {
            spans.push(Span::styled(" ".repeat(pad), style));
        }
        let base = if i == 6 { style.patch(p.accent) } else { style };
        spans.extend(highlighted(&cut, marks, base, p.highlight));
        if !right {
            spans.push(Span::styled(" ".repeat(pad), style));
        }
    }
    Line::from(spans)
}

/// The `Plays` column: blank for 0.
fn plays(n: u64) -> String {
    match n {
        0 => String::new(),
        n => n.to_string(),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LibraryKey {
    List(ListAction),
    PlayNow,
    AddEnd,
    AddNext,
    NeverPlayed,
    Sort,
    Info,
    Delete,
    Rescan,
}

/// The library pane's table (help section `Library`).
pub const LIBRARY_KEYS: &[Binding<LibraryKey>] = &[
    Binding {
        pats: list_moves!(LibraryKey::List),
        keys: "↑↓  g G  PgUp PgDn",
        help: "move",
        bar: None,
    },
    Binding {
        pats: &[(
            KeyPat::plain(KeyCode::Char('/')),
            LibraryKey::List(ListAction::Filter),
        )],
        keys: "/",
        help: "filter: text  #tag  -#tag  #a|b",
        bar: None,
    },
    Binding {
        pats: &[
            (KeyPat::any(KeyCode::Enter), LibraryKey::PlayNow),
            (KeyPat::any(KeyCode::Char('a')), LibraryKey::AddEnd),
            (KeyPat::any(KeyCode::Char('A')), LibraryKey::AddNext),
        ],
        keys: "⏎  a  A",
        help: "play now / end / next (marked, if any)",
        bar: Some("play/end/next"),
    },
    Binding {
        pats: &[
            (
                KeyPat::plain(KeyCode::Insert),
                LibraryKey::List(ListAction::Mark),
            ),
            (
                KeyPat::plain(KeyCode::Char('*')),
                LibraryKey::List(ListAction::MarkAll),
            ),
        ],
        keys: "Ins  *",
        help: "mark + down / all shown (again: none)",
        bar: None,
    },
    Binding {
        pats: &[(KeyPat::any(KeyCode::Char('u')), LibraryKey::NeverPlayed)],
        keys: "u",
        help: "never played only on / off",
        bar: None,
    },
    Binding {
        pats: &[(KeyPat::any(KeyCode::Char('o')), LibraryKey::Sort)],
        keys: "o",
        help: "sort: artist → recent → most played → title",
        bar: Some("sort"),
    },
    Binding {
        pats: &[(KeyPat::any(KeyCode::Char('i')), LibraryKey::Info)],
        keys: "i",
        help: "song details",
        bar: Some("info"),
    },
    Binding {
        pats: &[(KeyPat::any(KeyCode::Delete), LibraryKey::Delete)],
        keys: "Del",
        help: "move song to trash (asks first)",
        bar: None,
    },
    Binding {
        pats: &[(KeyPat::any(KeyCode::Char('R')), LibraryKey::Rescan)],
        keys: "R",
        help: "rescan the library",
        bar: Some("rescan"),
    },
];

/// The library pane (spec 024 `Pane`); on its filter row the `Filter` layer has the keys.
impl KeyLayer for Library {
    fn on_key(&mut self, key: KeyEvent, phase: Phase, _: &mut Ctx) -> Flow<Action> {
        if phase == Phase::Capture || self.child().is_some() {
            return Flow::Pass;
        }
        Library::on_key(self, key).or_pass()
    }
    fn child(&self) -> Option<LayerId> {
        self.pane
            .on_filter()
            .then_some(LayerId::Filter(Pane::Library))
    }
}

/// The sort's name on the filter row.
fn sort_label(sort: SongSort) -> &'static str {
    match sort {
        SongSort::Default => "artist",
        SongSort::Recent => "recent",
        SongSort::MostPlayed => "most played",
        SongSort::Title => "title",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::KeyModifiers;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn type_str(lib: &mut Library, s: &str) {
        for c in s.chars() {
            lib.on_key(key(KeyCode::Char(c)));
        }
    }

    fn song(id: i64, title: &str) -> Song {
        Song {
            id,
            path: format!("{id}.mp3"),
            title: title.into(),
            artist: None,
            album: None,
            duration_ms: None,
            year: None,
            genre: None,
            missing: false,
            play_count: 0,
            last_played: None,
            tags: vec![],
        }
    }

    fn page(songs: Vec<Song>, total: u64) -> SongPage {
        SongPage { songs, total }
    }

    fn loaded(titles: &[&str]) -> Library {
        let mut lib = Library::default();
        lib.start_load((0, 1));
        let songs = titles
            .iter()
            .enumerate()
            .map(|(i, t)| song(i as i64 + 1, t))
            .collect();
        lib.add_page(0, page(songs, titles.len() as u64));
        lib
    }

    fn shown_titles(lib: &Library) -> Vec<&str> {
        lib.pane
            .shown()
            .iter()
            .map(|&i| lib.songs[i].title.as_str())
            .collect()
    }

    #[test]
    fn loads_in_pages_and_reload_replaces_on_first_page() {
        let mut lib = Library::default();
        let g = lib.start_load((1, 1));
        assert!(lib.loading && g == 1);
        assert_eq!(
            lib.page_method(0),
            Method::Songs {
                q: None,
                tags: None,
                sort: SongSort::Default,
                played: None,
                limit: Some(PAGE),
                offset: Some(0),
            }
        );
        let next = lib.add_page(0, page(vec![song(1, "a"), song(2, "b")], 3));
        assert_eq!(next, Some(2));
        assert!(lib.loading);
        assert_eq!(lib.add_page(2, page(vec![song(3, "c")], 3)), None);
        assert!(!lib.loading);
        assert_eq!(shown_titles(&lib), ["a", "b", "c"]);
        // The cursor stays on its song across a reload.
        lib.pane.select(2);
        lib.start_load((2, 1));
        assert_eq!(lib.songs.len(), 3, "old songs stay until the first page");
        lib.add_page(0, page(vec![song(9, "z"), song(3, "c")], 2));
        assert_eq!(lib.song().map(|s| s.id), Some(3));
        // An empty page ends the load.
        lib.start_load((3, 1));
        assert_eq!(lib.add_page(0, page(vec![], 5)), None);
        assert!(!lib.loading);
    }

    #[test]
    fn filter_row_matches_loaded_songs_and_tags() {
        let mut lib = loaded(&["Alpha", "Beta", "Alphabet"]);
        let mut s = song(2, "Beta");
        s.tags = vec!["rock".into()];
        lib.patch(&s);
        lib.on_key(key(KeyCode::Char('/')));
        type_str(&mut lib, "alph");
        assert_eq!(shown_titles(&lib), ["Alpha", "Alphabet"]);
        // On the filter row, item keys are text.
        assert_eq!(lib.on_key(key(KeyCode::Char('a'))), Action::Redraw);
        lib.on_key(key(KeyCode::Backspace));
        lib.on_key(key(KeyCode::Char('u')));
        assert!(!lib.never_played);
        lib.pane.clear_query();
        type_str(&mut lib, "#rock");
        assert_eq!(shown_titles(&lib), ["Beta"]);
        lib.on_key(key(KeyCode::Enter));
        assert_eq!(lib.song().map(|s| s.id), Some(2));
        // Tag terms match the song's tags, not its title.
        lib.pane.on_key(key(KeyCode::Char('/')));
        lib.pane.clear_query();
        type_str(&mut lib, "-#rock alph");
        assert_eq!(shown_titles(&lib), ["Alpha", "Alphabet"]);
        lib.pane.clear_query();
        type_str(&mut lib, "#beta");
        assert!(shown_titles(&lib).is_empty());
        // The old tag keys are gone.
        lib.pane.clear_query();
        lib.on_key(key(KeyCode::Esc));
        for c in ['t', 'x', 'P'] {
            assert_eq!(lib.on_key(key(KeyCode::Char(c))), Action::Ignored, "{c}");
        }
    }

    #[test]
    fn daemon_filters_reload_and_reset_the_cursor() {
        let mut lib = loaded(&["a", "b", "c"]);
        lib.pane.select(2);
        assert_eq!(
            lib.on_key(key(KeyCode::Char('u'))),
            Action::Fetch(FetchTarget::Library)
        );
        assert!(lib.loaded_for.is_none());
        lib.start_load((0, 1));
        lib.add_page(0, page(vec![song(3, "c"), song(4, "d")], 2));
        assert_eq!(lib.song().map(|s| s.id), Some(3), "back to the top row");
        lib.never_played = false;

        let mut sorts = vec![];
        for _ in 0..4 {
            lib.loaded_for = Some((0, 1));
            assert_eq!(
                lib.on_key(key(KeyCode::Char('o'))),
                Action::Fetch(FetchTarget::Library)
            );
            assert!(lib.loaded_for.is_none());
            sorts.push(lib.sort);
        }
        assert_eq!(
            sorts,
            [
                SongSort::Recent,
                SongSort::MostPlayed,
                SongSort::Title,
                SongSort::Default
            ]
        );
        lib.on_key(key(KeyCode::Char('o')));
        assert_eq!(
            lib.on_key(key(KeyCode::Char('u'))),
            Action::Fetch(FetchTarget::Library)
        );
        let Method::Songs { sort, played, .. } = lib.page_method(0) else {
            unreachable!()
        };
        assert_eq!((sort, played), (SongSort::Recent, Some(false)));
        assert_eq!(lib.info(), "sort: recent · never played");
    }

    #[test]
    fn enqueue_actions_use_the_selected_song() {
        let mut lib = loaded(&["a", "b", "c"]);
        lib.on_key(key(KeyCode::Down));
        let add = |position| {
            Action::Command(Method::QueueAdd {
                songs: Some(vec![2]),
                tags: None,
                position,
            })
        };
        assert_eq!(lib.on_key(key(KeyCode::Enter)), add(EnqueuePosition::Now));
        assert_eq!(
            lib.on_key(key(KeyCode::Char('a'))),
            add(EnqueuePosition::End)
        );
        assert_eq!(
            lib.on_key(key(KeyCode::Char('A'))),
            add(EnqueuePosition::Next)
        );
        assert_eq!(lib.on_key(key(KeyCode::Char('i'))), Action::Open(2));
        // Global keys fall through; no j/k (F3).
        assert_eq!(lib.on_key(key(KeyCode::Char(' '))), Action::Ignored);
        assert_eq!(lib.on_key(key(KeyCode::Char('j'))), Action::Ignored);
        // `/` is the filter row.
        assert_eq!(lib.on_key(key(KeyCode::Char('/'))), Action::Redraw);
        assert!(lib.pane.on_filter());
    }

    fn add(ids: Vec<SongId>, position: EnqueuePosition) -> Action {
        Action::Command(Method::QueueAdd {
            songs: Some(ids),
            tags: None,
            position,
        })
    }

    #[test]
    fn delete_uses_marked_songs_or_cursor() {
        let mut lib = loaded(&["a", "b", "c"]);
        assert_eq!(lib.on_key(key(KeyCode::Delete)), Action::Delete(vec![1]));
        lib.pane.select(0);
        lib.pane.on_key(key(KeyCode::Insert));
        lib.pane.select(2);
        lib.pane.on_key(key(KeyCode::Insert));
        assert_eq!(lib.on_key(key(KeyCode::Delete)), Action::Delete(vec![1, 3]));
    }

    #[test]
    fn marked_songs_are_enqueued_in_list_order_then_cleared() {
        let mut lib = loaded(&["Alpha", "Beta", "Alphabet"]);
        // Mark Alphabet then Alpha under a filter that puts Alpha first.
        lib.pane.select(2);
        lib.on_key(key(KeyCode::Insert));
        lib.pane.select(0);
        assert_eq!(lib.on_key(key(KeyCode::Insert)), Action::Redraw);
        lib.on_key(key(KeyCode::Char('/')));
        type_str(&mut lib, "alphab");
        lib.on_key(key(KeyCode::Enter));
        assert_eq!(shown_titles(&lib), ["Alphabet"]);
        // Hidden marks count (D7): both songs, in list order.
        assert_eq!(
            lib.on_key(key(KeyCode::Char('A'))),
            add(vec![1, 3], EnqueuePosition::Next)
        );
        assert!(lib.pane.marked().is_empty(), "used up");
        assert_eq!(
            lib.on_key(key(KeyCode::Char('a'))),
            add(vec![3], EnqueuePosition::End),
            "then the cursor's song"
        );
    }

    #[test]
    fn marks_follow_song_ids_across_reloads_and_patches() {
        let mut lib = loaded(&["a", "b", "c"]);
        lib.pane.set_marked([0, 2]); // ids 1, 3
        // A reload in two pages with another order: id 3 comes on the second page.
        lib.start_load((1, 1));
        lib.add_page(0, page(vec![song(2, "b"), song(1, "a")], 4));
        assert_eq!(lib.pane.marked(), [1], "id 1 at its new row");
        // Unmarking id 1 during the load sticks.
        lib.pane.set_marked([]);
        lib.add_page(2, page(vec![song(4, "d"), song(3, "c")], 4));
        assert_eq!(lib.pane.marked(), [3], "id 3 marked once loaded");
        let mut c = song(3, "c2");
        c.tags = vec!["x".into()];
        lib.patch(&c);
        assert_eq!(lib.pane.marked(), [3]);
        // Ids missing from a finished load are dropped.
        lib.start_load((2, 1));
        lib.add_page(0, page(vec![song(1, "a")], 1));
        lib.start_load((3, 1));
        lib.add_page(0, page(vec![song(1, "a"), song(3, "c")], 2));
        assert!(lib.pane.marked().is_empty());
        assert_eq!(
            lib.on_key(key(KeyCode::Enter)),
            add(vec![1], EnqueuePosition::Now)
        );
    }

    #[test]
    fn marked_count_shows_in_the_filter_row() {
        let mut lib = loaded(&["a", "b"]);
        lib.on_key(key(KeyCode::Char('*')));
        let mut t = Terminal::new(TestBackend::new(60, 4)).unwrap();
        let hits = Hits::default();
        t.draw(|f| lib.draw(f, f.area(), &hits, true, &Theme::default()))
            .unwrap();
        let buf = t.backend().buffer();
        let r: String = (0..60).map(|x| buf[(x, 1)].symbol()).collect();
        assert!(r.contains("2 selected"), "{r}");
    }

    #[test]
    fn nothing_selected_enqueues_nothing() {
        let mut lib = Library::default();
        assert_eq!(lib.on_key(key(KeyCode::Enter)), Action::Ignored);
    }

    #[test]
    fn fields_split_the_line() {
        let mut s = song(1, "T");
        s.artist = Some("Ar".into());
        s.album = Some("Al".into());
        s.tags = vec!["x".into(), "y".into()];
        let line = song_line(&s);
        for (text, start) in fields(&s) {
            let got: String = line
                .chars()
                .skip(start)
                .take(text.chars().count())
                .collect();
            assert_eq!(got, text, "{line}");
        }
        s.artist = None;
        let line = song_line(&s);
        let [_, _, (album, at), _] = fields(&s);
        assert_eq!(
            line.chars().skip(at).collect::<String>().split(' ').next(),
            Some(album.as_str())
        );
        assert_eq!(plays(0), "");
        assert_eq!(fit("héllo", 3), "hél");
    }

    #[test]
    fn selected_tags_need_a_marquee_only_when_the_cell_overflows() {
        let mut lib = loaded(&["song"]);
        let mut short = song(1, "song");
        short.tags = vec!["rock".into()];
        lib.patch(&short);
        assert!(!lib.tags_marquee_active(Rect::new(0, 0, 80, 20)));

        let mut long = short;
        long.tags = (0..20).map(|i| format!("tag{i}")).collect();
        lib.patch(&long);
        assert!(lib.tags_marquee_active(Rect::new(0, 0, 80, 20)));
        lib.pane.select(0);
        assert!(lib.tags_marquee_active(Rect::new(0, 0, 30, 20)));
    }

    #[test]
    fn draws_header_filter_row_and_columns() {
        let mut lib = loaded(&["Alpha", "Beta"]);
        lib.sort = SongSort::Recent;
        let mut t = Terminal::new(TestBackend::new(80, 6)).unwrap();
        let hits = Hits::default();
        t.draw(|f| lib.draw(f, f.area(), &hits, true, &Theme::default()))
            .unwrap();
        let buf = t.backend().buffer();
        let r: Vec<String> = (0..6)
            .map(|y| (0..80).map(|x| buf[(x, y)].symbol()).collect())
            .collect();
        assert!(r[0].contains(" Library (2) "), "{r:?}");
        assert!(
            r[1].contains(" / filter") && r[1].contains("sort: recent"),
            "{r:?}"
        );
        assert!(r[2].contains("Title") && r[2].contains("Tags"), "{r:?}");
        assert!(r[3].contains("Alpha") && r[4].contains("Beta"), "{r:?}");
    }
}
