//! Library pane (spec 011, S3): every song matching the daemon-side filters (tag
//! expression, never played, sort), loaded in pages of [`PAGE`], on a [`ListPane`] whose
//! filter row matches the loaded songs as you type.

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};
use yamp_proto::{EnqueuePosition, Method, Song, SongId, SongPage, SongSort};

use super::input::{Prompt, PromptKey};
use super::list_pane::{ListKey, ListPane, highlighted};
use super::{Action, fmt_ago, fmt_ms, now_secs};
use crate::app::{App, Pane};
use crate::fuzzy::song_line;
use crate::mouse::{Hit, Hits, ListId};

/// Songs per `library.songs` request while loading (the daemon's maximum page).
pub const PAGE: u32 = 1000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PromptKind {
    Tags,
    PlayTags,
}

#[derive(Debug)]
pub struct Library {
    /// Tag expression (daemon-side).
    pub tags: String,
    pub sort: SongSort,
    /// Show only songs never played (daemon-side).
    pub never_played: bool,
    /// The songs loaded so far, in the daemon's order; the pane's items (same indices).
    pub songs: Vec<Song>,
    /// The matching song count, from the last page.
    pub total: u64,
    pub pane: ListPane,
    pub prompt: Option<Prompt<PromptKind>>,
    /// Load generation; pages of older loads are dropped.
    pub generation: u64,
    pub loading: bool,
    /// What the songs were loaded for (library revision, connection count); `None`
    /// forces a load.
    pub loaded_for: Option<(u64, u64)>,
    /// A daemon-side filter changed: the next first page puts the cursor on the top row.
    reset_cursor: bool,
}

impl Default for Library {
    fn default() -> Self {
        Self {
            tags: String::new(),
            sort: SongSort::Default,
            never_played: false,
            songs: Vec::new(),
            total: 0,
            pane: ListPane::default(),
            prompt: None,
            generation: 0,
            loading: false,
            loaded_for: None,
            reset_cursor: false,
        }
    }
}

impl Library {
    /// The request for the page starting at `offset`.
    pub fn page_method(&self, offset: usize) -> Method {
        let tags = Some(self.tags.trim().to_string()).filter(|s| !s.is_empty());
        Method::Songs {
            q: None,
            tags,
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
            None
        }
    }

    /// Applies a `song_updated` event (its line too, so the filter sees new tags).
    pub fn patch(&mut self, song: &Song) {
        if let Some(s) = self.songs.iter_mut().find(|s| s.id == song.id) {
            *s = song.clone();
            let keep = self.song().map(|s| s.id);
            self.relist(keep);
        }
    }

    /// Gives the pane the songs' lines, the cursor on song `keep` if still there.
    fn relist(&mut self, keep: Option<SongId>) {
        let keep = keep.and_then(|id| self.songs.iter().position(|s| s.id == id));
        self.pane
            .set_lines(self.songs.iter().map(song_line).collect(), keep);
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

    /// The prompt has focus and takes every key.
    pub fn has_focus(&self) -> bool {
        self.prompt.is_some()
    }

    /// A daemon-side filter or the sort changed: load again.
    fn reload(&mut self) -> Action {
        self.loaded_for = None;
        self.reset_cursor = true;
        Action::Fetch
    }

    pub fn on_key(&mut self, key: KeyEvent) -> Action {
        if let Some(prompt) = &mut self.prompt {
            return match prompt.on_key(key) {
                PromptKey::Editing => Action::Redraw,
                PromptKey::Cancel => {
                    self.prompt = None;
                    Action::Redraw
                }
                PromptKey::Submit => {
                    let Prompt { kind, text, .. } = self.prompt.take().expect("checked above");
                    match kind {
                        PromptKind::Tags => {
                            self.tags = text;
                            self.reload()
                        }
                        PromptKind::PlayTags if text.trim().is_empty() => Action::Redraw,
                        PromptKind::PlayTags => Action::Command(Method::Play {
                            tags: Some(text.trim().to_string()),
                        }),
                    }
                }
            };
        }
        if self.pane.on_filter() {
            return self.pane.on_key_action(key);
        }
        if self.pane.on_key(key) == ListKey::Moved {
            return Action::Redraw;
        }
        let enqueue = |song: Option<&Song>, position| {
            song.map_or(Action::Ignored, |s| {
                Action::Command(Method::QueueAdd {
                    songs: Some(vec![s.id]),
                    tags: None,
                    position,
                })
            })
        };
        match key.code {
            KeyCode::Enter => enqueue(self.song(), EnqueuePosition::Now),
            KeyCode::Char('a') => enqueue(self.song(), EnqueuePosition::End),
            KeyCode::Char('A') => enqueue(self.song(), EnqueuePosition::Next),
            KeyCode::Char('i') => self.song().map_or(Action::Ignored, |s| Action::Open(s.id)),
            KeyCode::Char('t') => {
                self.prompt = Some(Prompt::new(PromptKind::Tags, "tags", self.tags.clone()));
                Action::Redraw
            }
            KeyCode::Char('x') if !self.tags.is_empty() || self.never_played => {
                self.pane.clear_query();
                self.tags.clear();
                self.never_played = false;
                self.reload()
            }
            KeyCode::Char('x') if self.pane.is_filtered() => {
                self.pane.clear_query();
                Action::Redraw
            }
            KeyCode::Char('o') => {
                self.sort = match self.sort {
                    SongSort::Default => SongSort::Recent,
                    SongSort::Recent => SongSort::MostPlayed,
                    SongSort::MostPlayed => SongSort::Default,
                };
                self.reload()
            }
            KeyCode::Char('u') => {
                self.never_played = !self.never_played;
                self.reload()
            }
            KeyCode::Char('P') => {
                self.prompt = Some(Prompt::new(
                    PromptKind::PlayTags,
                    "play tags",
                    self.tags.clone(),
                ));
                Action::Redraw
            }
            KeyCode::Char('R') => Action::Command(Method::Rescan {}),
            _ => Action::Ignored,
        }
    }

    /// What the filter row shows on the right: sort, never played, tag expression,
    /// loading progress.
    fn info(&self) -> String {
        let mut parts = Vec::new();
        match self.sort {
            SongSort::Default => {}
            SongSort::Recent => parts.push("sort: recent".to_string()),
            SongSort::MostPlayed => parts.push("sort: most played".to_string()),
        }
        if self.never_played {
            parts.push("never played".into());
        }
        if !self.tags.trim().is_empty() {
            parts.push(format!("tags: {}", self.tags.trim()));
        }
        if self.loading {
            parts.push(format!("loading {}/{}…", self.songs.len(), self.total));
        }
        parts.join(" · ")
    }

    pub fn draw(&self, f: &mut Frame, area: Rect, hits: &Hits, focused: bool) {
        hits.push(area, Hit::Pane(Pane::Library));
        let [list, footer] = if self.prompt.is_some() {
            Layout::vertical([Constraint::Min(0), Constraint::Length(1)]).areas(area)
        } else {
            [area, Rect::default()]
        };
        let title = format!(" Library ({}) ", self.total);
        let block = super::pane_block(title, focused);
        let inner = block.inner(list);
        f.render_widget(block, list);
        let widths = columns(inner.width);
        let header = row(
            &widths,
            &COLUMNS.map(|c| (c.to_string(), Vec::new())),
            Style::new().bold(),
        );
        let now = now_secs();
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
            |i, marks| {
                let s = &self.songs[i];
                let style = if s.missing {
                    Style::new().fg(Color::Red).dim()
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
                    tags,
                ];
                row(&widths, &cells, style)
            },
        );
        if let Some(p) = &self.prompt {
            p.draw(f, footer);
        }
    }
}

/// Narrower than this, the queue pane goes under the library pane instead of beside it.
const SIDE_MIN_WIDTH: u16 = 100;

/// The Library section (S2): the mini player on top, then the library pane (left, 60 %)
/// and the queue pane (right), stacked under [`SIDE_MIN_WIDTH`] columns.
pub fn draw_view(f: &mut Frame, area: Rect, app: &App) {
    let [mini, panes] = Layout::vertical([Constraint::Length(1), Constraint::Min(0)]).areas(area);
    super::now_playing::draw_mini(f, mini, app);
    let split = [Constraint::Percentage(60), Constraint::Percentage(40)];
    let [library, queue] = if area.width >= SIDE_MIN_WIDTH {
        Layout::horizontal(split).areas(panes)
    } else {
        Layout::vertical(split).areas(panes)
    };
    app.library
        .draw(f, library, &app.hits, app.focused(Pane::Library));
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

/// One table row: each cell cut or padded to its width, filter marks highlighted.
fn row(widths: &[u16; 7], cells: &[(String, Vec<usize>); 7], style: Style) -> Line<'static> {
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
        let base = if i == 6 { style.fg(Color::Cyan) } else { style };
        spans.extend(highlighted(&cut, marks, base));
        if !right {
            spans.push(Span::styled(" ".repeat(pad), style));
        }
    }
    Line::from(spans)
}

/// The longest prefix of `text` at most `width` cells wide.
fn fit(text: &str, width: usize) -> String {
    let mut out = String::new();
    let mut used = 0;
    for c in text.chars() {
        let w = Span::raw(c.to_string()).width();
        if used + w > width {
            break;
        }
        used += w;
        out.push(c);
    }
    out
}

/// The `Plays` column: blank for 0.
fn plays(n: u64) -> String {
    match n {
        0 => String::new(),
        n => n.to_string(),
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
        // `x` clears the text filter (no reload when only the text is set).
        assert_eq!(lib.on_key(key(KeyCode::Char('x'))), Action::Redraw);
        assert_eq!(shown_titles(&lib), ["Alpha", "Beta", "Alphabet"]);
    }

    #[test]
    fn daemon_filters_reload_and_reset_the_cursor() {
        let mut lib = loaded(&["a", "b", "c"]);
        lib.pane.select(2);
        lib.on_key(key(KeyCode::Char('t')));
        assert!(lib.has_focus());
        type_str(&mut lib, " rock|metal ");
        assert_eq!(lib.on_key(key(KeyCode::Enter)), Action::Fetch);
        assert!(!lib.has_focus() && lib.loaded_for.is_none());
        let Method::Songs { tags, .. } = lib.page_method(0) else {
            unreachable!()
        };
        assert_eq!(tags.as_deref(), Some("rock|metal"));
        lib.start_load((0, 1));
        lib.add_page(0, page(vec![song(3, "c"), song(4, "d")], 2));
        assert_eq!(lib.song().map(|s| s.id), Some(3), "back to the top row");

        let mut sorts = vec![];
        for _ in 0..3 {
            lib.loaded_for = Some((0, 1));
            assert_eq!(lib.on_key(key(KeyCode::Char('o'))), Action::Fetch);
            assert!(lib.loaded_for.is_none());
            sorts.push(lib.sort);
        }
        assert_eq!(
            sorts,
            [SongSort::Recent, SongSort::MostPlayed, SongSort::Default]
        );
        lib.on_key(key(KeyCode::Char('o')));
        assert_eq!(lib.on_key(key(KeyCode::Char('u'))), Action::Fetch);
        let Method::Songs { sort, played, .. } = lib.page_method(0) else {
            unreachable!()
        };
        assert_eq!((sort, played), (SongSort::Recent, Some(false)));
        assert_eq!(lib.info(), "sort: recent · never played · tags: rock|metal");
        // `x` clears tags and never-played, not the sort.
        assert_eq!(lib.on_key(key(KeyCode::Char('x'))), Action::Fetch);
        assert!(lib.tags.is_empty() && !lib.never_played);
        assert_eq!(lib.sort, SongSort::Recent);
        assert_eq!(lib.on_key(key(KeyCode::Char('x'))), Action::Ignored);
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

    #[test]
    fn play_tags_prompt() {
        let mut lib = Library {
            tags: "chill".into(),
            ..Library::default()
        };
        lib.on_key(key(KeyCode::Char('P')));
        assert_eq!(lib.prompt.as_ref().unwrap().text, "chill");
        type_str(&mut lib, ",live");
        assert_eq!(
            lib.on_key(key(KeyCode::Enter)),
            Action::Command(Method::Play {
                tags: Some("chill,live".into())
            })
        );
        // Nothing selected: enqueue does nothing.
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
    fn draws_header_filter_row_and_columns() {
        let mut lib = loaded(&["Alpha", "Beta"]);
        lib.sort = SongSort::Recent;
        let mut t = Terminal::new(TestBackend::new(80, 6)).unwrap();
        let hits = Hits::default();
        t.draw(|f| lib.draw(f, f.area(), &hits, true)).unwrap();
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
