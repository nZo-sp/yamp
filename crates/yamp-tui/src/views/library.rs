//! Library view: one page of songs, filtered by a text search, a tag expression and
//! "never played", in one of three orders, with enqueue and play-tags actions.

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Cell, Paragraph, Row, Table, TableState};
use yamp_proto::{EnqueuePosition, Method, Song, SongPage, SongSort};

use super::input::{Prompt, PromptKey};
use super::{Action, fmt_ago, fmt_ms, now_secs, table_rows};
use crate::app::Pane;
use crate::mouse::{Hit, Hits, ListId};

pub const PAGE_SIZE: u32 = 100;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PromptKind {
    Search,
    Tags,
    PlayTags,
}

#[derive(Debug)]
pub struct Library {
    pub query: String,
    pub tags: String,
    pub sort: SongSort,
    /// Show only songs never played.
    pub never_played: bool,
    pub offset: u32,
    pub page: SongPage,
    pub selected: usize,
    pub prompt: Option<Prompt<PromptKind>>,
    /// Request generation; replies for older generations are dropped.
    pub generation: u64,
    pub loading: bool,
    /// What the shown page was fetched for (library revision, connection count); `None`
    /// forces a fetch.
    pub loaded_for: Option<(u64, u64)>,
}

impl Default for Library {
    fn default() -> Self {
        Self {
            query: String::new(),
            tags: String::new(),
            sort: SongSort::Default,
            never_played: false,
            offset: 0,
            page: SongPage {
                songs: Vec::new(),
                total: 0,
            },
            selected: 0,
            prompt: None,
            generation: 0,
            loading: false,
            loaded_for: None,
        }
    }
}

impl Library {
    /// The request for the current filter and page.
    pub fn page_method(&self) -> Method {
        let opt = |s: &str| Some(s.trim().to_string()).filter(|s| !s.is_empty());
        Method::Songs {
            q: opt(&self.query),
            tags: opt(&self.tags),
            sort: self.sort,
            played: self.never_played.then_some(false),
            limit: Some(PAGE_SIZE),
            offset: Some(self.offset),
        }
    }

    /// Applies a `song_updated` event to the shown page.
    pub fn patch(&mut self, song: &Song) {
        if let Some(s) = self.page.songs.iter_mut().find(|s| s.id == song.id) {
            *s = song.clone();
        }
    }

    pub fn set_page(&mut self, page: SongPage) {
        // A shrinking library can leave us past the end: go back to the last page.
        if page.songs.is_empty() && self.offset > 0 && page.total > 0 {
            self.offset = (page.total.saturating_sub(1) as u32 / PAGE_SIZE) * PAGE_SIZE;
            self.loaded_for = None;
        }
        self.page = page;
        self.selected = self.selected.min(self.page.songs.len().saturating_sub(1));
    }

    fn selected_song(&self) -> Option<&Song> {
        self.page.songs.get(self.selected)
    }

    /// Moves the cursor to row `i` of the page (mouse); false if there is no such row.
    pub fn select(&mut self, i: usize) -> bool {
        let ok = i < self.page.songs.len();
        if ok {
            self.selected = i;
        }
        ok
    }

    /// The prompt has focus and takes every key.
    pub fn has_focus(&self) -> bool {
        self.prompt.is_some()
    }

    pub fn open_filter(&mut self) {
        self.prompt = Some(Prompt::new(
            PromptKind::Search,
            "filter",
            self.query.clone(),
        ));
    }

    fn refilter(&mut self) -> Action {
        self.offset = 0;
        self.selected = 0;
        self.loaded_for = None;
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
                        PromptKind::Search => {
                            self.query = text;
                            self.refilter()
                        }
                        PromptKind::Tags => {
                            self.tags = text;
                            self.refilter()
                        }
                        PromptKind::PlayTags if text.trim().is_empty() => Action::Redraw,
                        PromptKind::PlayTags => Action::Command(Method::Play {
                            tags: Some(text.trim().to_string()),
                        }),
                    }
                }
            };
        }
        let len = self.page.songs.len();
        let enqueue = |song: &Song, position| {
            Action::Command(Method::QueueAdd {
                songs: Some(vec![song.id]),
                tags: None,
                position,
            })
        };
        match key.code {
            KeyCode::Down | KeyCode::Char('j') if self.selected + 1 < len => self.selected += 1,
            KeyCode::Up | KeyCode::Char('k') => self.selected = self.selected.saturating_sub(1),
            KeyCode::Home | KeyCode::Char('g') => self.selected = 0,
            KeyCode::End | KeyCode::Char('G') => self.selected = len.saturating_sub(1),
            KeyCode::PageDown | KeyCode::Char(']')
                if u64::from(self.offset + PAGE_SIZE) < self.page.total =>
            {
                self.offset += PAGE_SIZE;
                self.selected = 0;
                self.loaded_for = None;
                return Action::Fetch;
            }
            KeyCode::PageUp | KeyCode::Char('[') if self.offset > 0 => {
                self.offset = self.offset.saturating_sub(PAGE_SIZE);
                self.selected = 0;
                self.loaded_for = None;
                return Action::Fetch;
            }
            KeyCode::Char('f') => self.open_filter(),
            KeyCode::Char('t') => {
                self.prompt = Some(Prompt::new(PromptKind::Tags, "tags", self.tags.clone()));
            }
            KeyCode::Char('x')
                if !self.query.is_empty() || !self.tags.is_empty() || self.never_played =>
            {
                self.query.clear();
                self.tags.clear();
                self.never_played = false;
                return self.refilter();
            }
            KeyCode::Char('o') => {
                self.sort = match self.sort {
                    SongSort::Default => SongSort::Recent,
                    SongSort::Recent => SongSort::MostPlayed,
                    SongSort::MostPlayed => SongSort::Default,
                };
                return self.refilter();
            }
            KeyCode::Char('u') => {
                self.never_played = !self.never_played;
                return self.refilter();
            }
            KeyCode::Char('P') => {
                self.prompt = Some(Prompt::new(
                    PromptKind::PlayTags,
                    "play tags",
                    self.tags.clone(),
                ));
            }
            KeyCode::Char('R') => return Action::Command(Method::Rescan {}),
            KeyCode::Char('i') => {
                return self
                    .selected_song()
                    .map_or(Action::Ignored, |s| Action::Open(s.id));
            }
            KeyCode::Enter => {
                return self
                    .selected_song()
                    .map_or(Action::Ignored, |s| enqueue(s, EnqueuePosition::Now));
            }
            KeyCode::Char('a') => {
                return self
                    .selected_song()
                    .map_or(Action::Ignored, |s| enqueue(s, EnqueuePosition::End));
            }
            KeyCode::Char('A') => {
                return self
                    .selected_song()
                    .map_or(Action::Ignored, |s| enqueue(s, EnqueuePosition::Next));
            }
            _ => return Action::Ignored,
        }
        Action::Redraw
    }

    pub fn draw(&self, f: &mut Frame, area: Rect, hits: &Hits, focused: bool) {
        hits.push(area, Hit::Pane(Pane::Library));
        let [filters, list, footer] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Min(0),
            Constraint::Length(1),
        ])
        .areas(area);
        self.draw_filters(f, filters);
        self.draw_list(f, list, hits, focused);
        match &self.prompt {
            Some(p) => p.draw(f, footer),
            None => f.render_widget(
                Line::from(
                    " ⏎ play now · a add · A add next · i details · f filter · t tags · \
                     u never played · o sort · x clear · P play tags · [ ] page · R rescan",
                )
                .dim(),
                footer,
            ),
        }
    }

    fn draw_filters(&self, f: &mut Frame, area: Rect) {
        let value = |s: &str| {
            if s.is_empty() {
                Span::raw("—").dim()
            } else {
                Span::styled(s.to_string(), Style::new().fg(Color::Cyan))
            }
        };
        let total = self.page.total;
        let pages = total.div_ceil(u64::from(PAGE_SIZE)).max(1);
        let page = u64::from(self.offset / PAGE_SIZE) + 1;
        let mut spans = vec![
            Span::raw(" filter: "),
            value(&self.query),
            Span::raw("   tags: "),
            value(&self.tags),
        ];
        let accent = Style::new().fg(Color::Cyan);
        match self.sort {
            SongSort::Default => {}
            SongSort::Recent => spans.push(Span::styled("   sort: recent", accent)),
            SongSort::MostPlayed => spans.push(Span::styled("   sort: most played", accent)),
        }
        if self.never_played {
            spans.push(Span::styled("   never played", accent));
        }
        spans.push(Span::raw(format!("   {total} songs · page {page}/{pages}")));
        if self.loading {
            spans.push(Span::raw("  loading…").dim());
        }
        f.render_widget(Line::from(spans), area);
    }

    fn draw_list(&self, f: &mut Frame, area: Rect, hits: &Hits, focused: bool) {
        let block = super::pane_block(" Library ", focused);
        if self.page.songs.is_empty() {
            let msg = if self.loading { "" } else { " no songs match" };
            f.render_widget(Paragraph::new(msg).dim().block(block), area);
            return;
        }
        let now = now_secs();
        let rows = self.page.songs.iter().map(|s| {
            let style = if s.missing {
                Style::new().fg(Color::Red).dim()
            } else {
                Style::new()
            };
            Row::new([
                Cell::from(s.title.clone()),
                Cell::from(s.artist.clone().unwrap_or_default()),
                Cell::from(s.album.clone().unwrap_or_default()),
                Cell::from(s.duration_ms.map(fmt_ms).unwrap_or_default()),
                Cell::from(plays_cell(s.play_count)),
                Cell::from(s.last_played.map(|t| fmt_ago(t, now)).unwrap_or_default()),
                Cell::from(Span::styled(
                    s.tags.join(", "),
                    Style::new().fg(Color::Cyan),
                )),
            ])
            .style(style)
        });
        let table = Table::new(
            rows,
            [
                Constraint::Fill(3),
                Constraint::Fill(2),
                Constraint::Fill(2),
                Constraint::Length(7),
                Constraint::Length(5),
                Constraint::Length(4),
                Constraint::Fill(2),
            ],
        )
        .header(Row::new(["Title", "Artist", "Album", "Time", "Plays", "Last", "Tags"]).bold())
        .block(block)
        .row_highlight_style(Style::new().reversed());
        let mut state = TableState::default().with_selected(Some(self.selected));
        f.render_stateful_widget(table, area, &mut state);
        let first = state.offset();
        hits.push(
            table_rows(area),
            Hit::List {
                list: ListId::Library,
                first,
            },
        );
    }
}

/// The `Plays` column: blank for 0, right-aligned.
fn plays_cell(n: u64) -> Line<'static> {
    match n {
        0 => Line::default(),
        n => Line::from(n.to_string()).right_aligned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::KeyModifiers;

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn type_str(lib: &mut Library, s: &str) {
        for c in s.chars() {
            lib.on_key(key(KeyCode::Char(c)));
        }
    }

    fn song(id: i64) -> Song {
        Song {
            id,
            path: format!("{id}.mp3"),
            title: format!("song {id}"),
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

    fn with_page(total: u64, n: i64) -> Library {
        let mut lib = Library::default();
        lib.set_page(SongPage {
            songs: (1..=n).map(song).collect(),
            total,
        });
        lib
    }

    #[test]
    fn search_and_tag_prompts_refilter() {
        let mut lib = with_page(300, 3);
        lib.offset = PAGE_SIZE;
        lib.loaded_for = Some((0, 1));
        lib.on_key(key(KeyCode::Char('f')));
        assert!(lib.has_focus());
        // Keys go to the prompt, not the list.
        type_str(&mut lib, "jazz");
        assert_eq!(lib.on_key(key(KeyCode::Enter)), Action::Fetch);
        assert!(!lib.has_focus());
        assert_eq!(
            (lib.query.as_str(), lib.offset, lib.loaded_for),
            ("jazz", 0, None)
        );

        lib.on_key(key(KeyCode::Char('t')));
        type_str(&mut lib, " rock|metal ");
        lib.on_key(key(KeyCode::Enter));
        assert_eq!(
            lib.page_method(),
            Method::Songs {
                q: Some("jazz".into()),
                tags: Some("rock|metal".into()),
                sort: SongSort::Default,
                played: None,
                limit: Some(PAGE_SIZE),
                offset: Some(0),
            }
        );

        lib.on_key(key(KeyCode::Char('f')));
        type_str(&mut lib, "zzz");
        assert_eq!(lib.on_key(key(KeyCode::Esc)), Action::Redraw);
        assert_eq!(lib.query, "jazz");

        assert_eq!(lib.on_key(key(KeyCode::Char('x'))), Action::Fetch);
        assert!(lib.query.is_empty() && lib.tags.is_empty());
    }

    #[test]
    fn sort_cycle_and_never_played() {
        let mut lib = with_page(300, 3);
        lib.query = "jazz".into();
        let reset = |lib: &mut Library| {
            lib.offset = PAGE_SIZE;
            lib.selected = 2;
            lib.loaded_for = Some((0, 1));
        };
        let refetched = |lib: &Library| (lib.offset, lib.selected, lib.loaded_for) == (0, 0, None);
        let mut sorts = vec![];
        for _ in 0..3 {
            reset(&mut lib);
            assert_eq!(lib.on_key(key(KeyCode::Char('o'))), Action::Fetch);
            assert!(refetched(&lib));
            sorts.push(lib.sort);
        }
        assert_eq!(
            sorts,
            [SongSort::Recent, SongSort::MostPlayed, SongSort::Default]
        );

        lib.on_key(key(KeyCode::Char('o')));
        reset(&mut lib);
        assert_eq!(lib.on_key(key(KeyCode::Char('u'))), Action::Fetch);
        assert!(refetched(&lib));
        let Method::Songs { sort, played, .. } = lib.page_method() else {
            unreachable!()
        };
        assert_eq!((sort, played), (SongSort::Recent, Some(false)));
        lib.on_key(key(KeyCode::Char('u')));
        lib.on_key(key(KeyCode::Char('u')));

        // `x` clears text, tags and never-played, not the sort.
        assert_eq!(lib.on_key(key(KeyCode::Char('x'))), Action::Fetch);
        assert!(lib.query.is_empty() && !lib.never_played);
        assert_eq!(lib.sort, SongSort::Recent);
        // Only never-played set: `x` still clears it.
        lib.on_key(key(KeyCode::Char('u')));
        assert_eq!(lib.on_key(key(KeyCode::Char('x'))), Action::Fetch);
        assert!(!lib.never_played);
        assert_eq!(lib.on_key(key(KeyCode::Char('x'))), Action::Ignored);
    }

    #[test]
    fn plays_column() {
        assert_eq!(plays_cell(0), Line::default());
        assert_eq!(plays_cell(12).to_string(), "12");
    }

    #[test]
    fn enqueue_actions_use_the_selected_song() {
        let mut lib = with_page(3, 3);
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
        lib.on_key(key(KeyCode::End));
        lib.on_key(key(KeyCode::Down));
        assert_eq!(lib.selected, 2);
        // Unknown keys fall through to the global keymap.
        assert_eq!(lib.on_key(key(KeyCode::Char(' '))), Action::Ignored);
        // `/` is the global search modal.
        assert_eq!(lib.on_key(key(KeyCode::Char('/'))), Action::Ignored);
    }

    #[test]
    fn play_tags_prompt() {
        let mut lib = with_page(0, 0);
        lib.tags = "chill".into();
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
    fn paging_stays_in_range() {
        let mut lib = with_page(150, 100);
        assert_eq!(lib.on_key(key(KeyCode::PageUp)), Action::Ignored);
        assert_eq!(lib.on_key(key(KeyCode::PageDown)), Action::Fetch);
        assert_eq!(lib.offset, PAGE_SIZE);
        assert_eq!(lib.on_key(key(KeyCode::PageDown)), Action::Ignored);
        // The library shrank under us: jump back to the last page and refetch.
        lib.set_page(SongPage {
            songs: vec![],
            total: 40,
        });
        assert_eq!((lib.offset, lib.loaded_for), (0, None));
    }
}
