//! Search modal: one query, run against the library and the current provider at once.
//! Results show in two sections (Library, Remote) that fill in as the replies arrive; a
//! remote hit already in the library is marked and acts like the library song.

use std::collections::HashMap;

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Cell, Paragraph, Row, Table, TableState};
use yamp_proto::{EnqueuePosition, Method, ProviderInfo, RemoteTrack, Song, SongId};

use super::input::{Prompt, PromptKey};
use super::{Action, fmt_ms};
use crate::mouse::{self, Hits, ListId};

/// Results per section.
pub const LIMIT: u32 = 10;

#[derive(Debug, Default)]
pub struct Search {
    pub providers: Vec<ProviderInfo>,
    /// Index into `providers`.
    pub provider: usize,
    /// The connect count `providers` was fetched for; `None` forces a fetch.
    pub providers_for: Option<u64>,
    /// The query field; open (focused) until a query is submitted.
    pub prompt: Option<Prompt<()>>,
    /// The last submitted query.
    pub query: String,
    pub library: Vec<Song>,
    pub remote: Vec<RemoteTrack>,
    /// The provider `remote` came from.
    pub remote_provider: String,
    /// Remote hits already in the library: remote id → song.
    pub in_library: HashMap<String, SongId>,
    /// Cursor over the library hits, then the remote hits.
    pub selected: usize,
    /// Generation of the library search and the in-library lookups; older replies are
    /// dropped.
    pub lib_generation: u64,
    /// Generation of the provider search.
    pub remote_generation: u64,
    pub lib_loading: bool,
    pub remote_loading: bool,
    /// Why there are no remote results (provider missing, search failed).
    pub remote_error: Option<String>,
    /// What the library part was fetched for (library revision, connect count).
    pub loaded_for: Option<(u64, u64)>,
}

/// The hit under the cursor.
#[derive(Debug, PartialEq)]
enum Hit<'a> {
    Library(SongId),
    Remote(&'a RemoteTrack),
}

impl Search {
    /// Opens the query field (keeping the last query).
    pub fn open(&mut self) {
        self.prompt = Some(Prompt::new((), "search", self.query.clone()));
    }

    pub fn has_focus(&self) -> bool {
        self.prompt.is_some()
    }

    pub fn set_providers(&mut self, providers: Vec<ProviderInfo>) {
        let current = self.providers.get(self.provider).map(|p| p.name.clone());
        // Keep the chosen provider if it still exists, else pick the first available one.
        self.provider = current
            .and_then(|name| providers.iter().position(|p| p.name == name))
            .or_else(|| providers.iter().position(|p| p.available))
            .unwrap_or(0);
        self.providers = providers;
    }

    fn current_provider(&self) -> Option<&ProviderInfo> {
        self.providers.get(self.provider)
    }

    /// The library part of the search.
    pub fn library_method(&self) -> Method {
        Method::Songs {
            q: Some(self.query.clone()),
            tags: None,
            sort: yamp_proto::SongSort::Default,
            played: None,
            limit: Some(LIMIT),
            offset: None,
        }
    }

    /// Looks up a remote hit in the library: its id appears in the file name as `[id]`.
    pub fn lookup_method(id: &str) -> Method {
        Method::Songs {
            q: Some(format!("[{id}]")),
            tags: None,
            sort: yamp_proto::SongSort::Default,
            played: None,
            limit: Some(1),
            offset: None,
        }
    }

    /// The provider search for the current provider (remembered for the hit actions), or
    /// why there is none.
    pub fn remote_method(&mut self) -> Result<Method, &'static str> {
        let p = self.current_provider().ok_or("no download provider")?;
        if !p.available {
            return Err("provider not available (is yt-dlp installed?)");
        }
        let name = p.name.clone();
        self.remote_provider = name.clone();
        Ok(Method::ProviderSearch {
            name,
            q: self.query.clone(),
            limit: Some(LIMIT),
        })
    }

    fn len(&self) -> usize {
        self.library.len() + self.remote.len()
    }

    fn clamp(&mut self) {
        self.selected = self.selected.min(self.len().saturating_sub(1));
    }

    /// Library hits arrived. A cursor moved onto a remote hit stays on it; one on the top
    /// row stays there.
    pub fn set_library(&mut self, songs: Vec<Song>) {
        if self.selected > 0 && self.selected >= self.library.len() && !self.remote.is_empty() {
            self.selected = self.selected - self.library.len() + songs.len();
        }
        self.library = songs;
        self.clamp();
    }

    pub fn set_remote(&mut self, tracks: Vec<RemoteTrack>) {
        self.remote = tracks;
        self.in_library
            .retain(|id, _| self.remote.iter().any(|t| &t.id == id));
        self.clamp();
    }

    /// The result of a lookup for remote hit `id`.
    pub fn mark(&mut self, id: String, song: Option<SongId>) {
        match song {
            Some(s) => self.in_library.insert(id, s),
            None => self.in_library.remove(&id),
        };
    }

    /// Applies a `song_updated` event to the library hits.
    pub fn patch(&mut self, song: &Song) {
        if let Some(s) = self.library.iter_mut().find(|s| s.id == song.id) {
            *s = song.clone();
        }
    }

    fn hit(&self) -> Option<Hit<'_>> {
        match self.library.get(self.selected) {
            Some(s) => Some(Hit::Library(s.id)),
            None => {
                let t = self.remote.get(self.selected - self.library.len())?;
                Some(match self.in_library.get(&t.id) {
                    Some(id) => Hit::Library(*id),
                    None => Hit::Remote(t),
                })
            }
        }
    }

    /// Moves the cursor to hit `i` of the library (`remote` false) or remote section
    /// (mouse); false if there is no such hit.
    pub fn select(&mut self, remote: bool, i: usize) -> bool {
        let (len, base) = if remote {
            (self.remote.len(), self.library.len())
        } else {
            (self.library.len(), 0)
        };
        let ok = i < len;
        if ok {
            self.selected = base + i;
        }
        ok
    }

    pub fn on_key(&mut self, key: KeyEvent) -> Action {
        if let Some(prompt) = &mut self.prompt {
            return match prompt.on_key(key) {
                PromptKey::Editing => Action::Redraw,
                // Nothing searched yet: the modal has nothing to show, so let the `Esc`
                // through (the app closes the modal).
                PromptKey::Cancel if self.query.is_empty() => {
                    self.prompt = None;
                    Action::Ignored
                }
                PromptKey::Cancel => {
                    self.prompt = None;
                    Action::Redraw
                }
                PromptKey::Submit => {
                    let text = self.prompt.take().expect("checked above").text;
                    let text = text.trim();
                    if text.is_empty() {
                        self.open();
                        return Action::Redraw;
                    }
                    self.query = text.to_string();
                    self.library.clear();
                    self.remote.clear();
                    self.in_library.clear();
                    self.selected = 0;
                    Action::Fetch
                }
            };
        }
        let len = self.len();
        match key.code {
            KeyCode::Down | KeyCode::Char('j') if self.selected + 1 < len => self.selected += 1,
            KeyCode::Up | KeyCode::Char('k') => self.selected = self.selected.saturating_sub(1),
            KeyCode::Char('g') => self.selected = 0,
            KeyCode::Char('G') => self.selected = len.saturating_sub(1),
            KeyCode::Char('/') => self.open(),
            KeyCode::Char('o') if !self.providers.is_empty() => {
                self.provider = (self.provider + 1) % self.providers.len();
                if !self.query.is_empty() {
                    return Action::Fetch;
                }
            }
            _ => return self.hit_key(key),
        }
        Action::Redraw
    }

    fn hit_key(&self, key: KeyEvent) -> Action {
        let Some(hit) = self.hit() else {
            return Action::Ignored;
        };
        let position = match key.code {
            KeyCode::Enter => Some(EnqueuePosition::Now),
            KeyCode::Char('a') => Some(EnqueuePosition::End),
            KeyCode::Char('A') => Some(EnqueuePosition::Next),
            KeyCode::Char('d') => None,
            KeyCode::Char('i') => {
                return match hit {
                    Hit::Library(id) => Action::Open(id),
                    Hit::Remote(_) => Action::Ignored,
                };
            }
            _ => return Action::Ignored,
        };
        match (hit, position) {
            (Hit::Library(id), Some(position)) => Action::Command(Method::QueueAdd {
                songs: Some(vec![id]),
                tags: None,
                position,
            }),
            (Hit::Library(_), None) => Action::Ignored,
            (Hit::Remote(t), enqueue) => Action::Command(Method::DownloadAdd {
                provider: self.remote_provider.clone(),
                id: t.id.clone(),
                enqueue,
            }),
        }
    }

    pub fn draw(&self, f: &mut Frame, area: Rect, hits: &Hits) {
        let [top, lib_area, remote_area] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Fill(1),
            Constraint::Fill(1),
        ])
        .areas(area);
        match &self.prompt {
            Some(p) => p.draw(f, top),
            None => f.render_widget(self.head(), top),
        }
        self.draw_library(f, lib_area, hits);
        self.draw_remote(f, remote_area, hits);
    }

    fn head(&self) -> Line<'static> {
        let provider = match self.current_provider() {
            None => Span::raw("none").dim(),
            Some(p) if p.available => Span::styled(p.name.clone(), Style::new().fg(Color::Cyan)),
            Some(p) => Span::styled(
                format!("{} (unavailable)", p.name),
                Style::new().fg(Color::Red),
            ),
        };
        let query = if self.query.is_empty() {
            Span::raw("—").dim()
        } else {
            Span::styled(self.query.clone(), Style::new().fg(Color::Cyan))
        };
        Line::from(vec![
            Span::raw(" search: "),
            query,
            Span::raw("   provider: "),
            provider,
        ])
    }

    fn block(&self, title: String, active: bool) -> Block<'static> {
        let block = super::block().title(title);
        if active {
            block.border_style(Style::new().fg(Color::Cyan))
        } else {
            block
        }
    }

    /// The placeholder for an empty section.
    fn empty_text(&self, loading: bool) -> &'static str {
        if self.query.is_empty() {
            " type a query and press ⏎"
        } else if loading {
            " searching…"
        } else {
            " no results"
        }
    }

    fn draw_library(&self, f: &mut Frame, area: Rect, hits: &Hits) {
        let active = self.selected < self.library.len();
        let block = self.block(" Library ".into(), active);
        if self.library.is_empty() {
            let msg = self.empty_text(self.lib_loading);
            f.render_widget(Paragraph::new(msg).dim().block(block), area);
            return;
        }
        let rows = self.library.iter().map(|s| {
            Row::new([
                Cell::from(s.title.clone()),
                Cell::from(s.artist.clone().unwrap_or_default()),
                Cell::from(s.duration_ms.map(fmt_ms).unwrap_or_default()),
            ])
        });
        let widths = [
            Constraint::Fill(3),
            Constraint::Fill(2),
            Constraint::Length(8),
        ];
        let table = Table::new(rows, widths)
            .block(block)
            .row_highlight_style(Style::new().reversed());
        let mut state = TableState::default().with_selected(active.then_some(self.selected));
        f.render_stateful_widget(table, area, &mut state);
        let first = state.offset();
        let list = ListId::SearchLibrary;
        hits.push(super::block().inner(area), mouse::Hit::List { list, first });
    }

    fn draw_remote(&self, f: &mut Frame, area: Rect, hits: &Hits) {
        let active = self.selected >= self.library.len() && !self.remote.is_empty();
        let title = match self.remote_provider.as_str() {
            "" => " Remote ".to_string(),
            p => format!(" Remote ({p}) "),
        };
        let block = self.block(title, active);
        if self.remote.is_empty() {
            let text = match &self.remote_error {
                Some(e) => Paragraph::new(format!(" {e}")).fg(Color::Red),
                None => Paragraph::new(self.empty_text(self.remote_loading)).dim(),
            };
            f.render_widget(text.block(block), area);
            return;
        }
        let rows = self.remote.iter().map(|t| {
            let mark = if self.in_library.contains_key(&t.id) {
                Span::styled("✓", Style::new().fg(Color::Green))
            } else {
                Span::raw("")
            };
            Row::new([
                Cell::from(mark),
                Cell::from(t.title.clone()),
                Cell::from(t.uploader.clone().unwrap_or_default()),
                Cell::from(t.duration_ms.map(fmt_ms).unwrap_or_default()),
            ])
        });
        let widths = [
            Constraint::Length(1),
            Constraint::Fill(3),
            Constraint::Fill(2),
            Constraint::Length(8),
        ];
        let table = Table::new(rows, widths)
            .block(block)
            .row_highlight_style(Style::new().reversed());
        let selected = active.then(|| self.selected - self.library.len());
        let mut state = TableState::default().with_selected(selected);
        f.render_stateful_widget(table, area, &mut state);
        let first = state.offset();
        let list = ListId::SearchRemote;
        hits.push(super::block().inner(area), mouse::Hit::List { list, first });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::KeyModifiers;

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn song(id: SongId) -> Song {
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

    fn track(id: &str) -> RemoteTrack {
        RemoteTrack {
            id: id.into(),
            title: format!("title {id}"),
            uploader: None,
            duration_ms: None,
            url: None,
        }
    }

    fn submitted(q: &str) -> Search {
        let mut s = Search::default();
        s.set_providers(vec![ProviderInfo {
            name: "ytdlp".into(),
            available: true,
        }]);
        s.open();
        for c in q.chars() {
            s.on_key(key(KeyCode::Char(c)));
        }
        assert_eq!(s.on_key(key(KeyCode::Enter)), Action::Fetch);
        s.remote_method().unwrap();
        s
    }

    #[test]
    fn submit_builds_both_searches() {
        let mut s = submitted(" lofi ");
        assert!(!s.has_focus());
        assert_eq!(
            s.library_method(),
            Method::Songs {
                q: Some("lofi".into()),
                tags: None,
                sort: yamp_proto::SongSort::Default,
                played: None,
                limit: Some(LIMIT),
                offset: None
            }
        );
        assert_eq!(
            s.remote_method(),
            Ok(Method::ProviderSearch {
                name: "ytdlp".into(),
                q: "lofi".into(),
                limit: Some(LIMIT)
            })
        );
        assert_eq!(
            Search::lookup_method("abc"),
            Method::Songs {
                q: Some("[abc]".into()),
                tags: None,
                sort: yamp_proto::SongSort::Default,
                played: None,
                limit: Some(1),
                offset: None
            }
        );
    }

    #[test]
    fn esc_in_an_empty_prompt_falls_through() {
        let mut s = Search::default();
        s.open();
        assert_eq!(s.on_key(key(KeyCode::Esc)), Action::Ignored);
        let mut s = submitted("x");
        s.open();
        assert_eq!(s.on_key(key(KeyCode::Esc)), Action::Redraw);
        assert_eq!(s.on_key(key(KeyCode::Esc)), Action::Ignored);
    }

    #[test]
    fn actions_for_library_and_remote_hits() {
        let mut s = submitted("x");
        s.set_remote(vec![track("r1"), track("r2")]);
        s.set_library(vec![song(7)]);
        let add = |id, position| {
            Action::Command(Method::QueueAdd {
                songs: Some(vec![id]),
                tags: None,
                position,
            })
        };
        assert_eq!(s.on_key(key(KeyCode::Enter)), add(7, EnqueuePosition::Now));
        assert_eq!(s.on_key(key(KeyCode::Char('i'))), Action::Open(7));
        assert_eq!(s.on_key(key(KeyCode::Char('d'))), Action::Ignored);

        s.on_key(key(KeyCode::Char('j')));
        let download = |id: &str, enqueue| {
            Action::Command(Method::DownloadAdd {
                provider: "ytdlp".into(),
                id: id.into(),
                enqueue,
            })
        };
        assert_eq!(
            s.on_key(key(KeyCode::Enter)),
            download("r1", Some(EnqueuePosition::Now))
        );
        assert_eq!(
            s.on_key(key(KeyCode::Char('a'))),
            download("r1", Some(EnqueuePosition::End))
        );
        assert_eq!(
            s.on_key(key(KeyCode::Char('A'))),
            download("r1", Some(EnqueuePosition::Next))
        );
        assert_eq!(s.on_key(key(KeyCode::Char('d'))), download("r1", None));
        assert_eq!(s.on_key(key(KeyCode::Char('i'))), Action::Ignored);

        // A marked hit acts like the library song.
        s.mark("r1".into(), Some(9));
        assert_eq!(
            s.on_key(key(KeyCode::Char('A'))),
            add(9, EnqueuePosition::Next)
        );
        assert_eq!(s.on_key(key(KeyCode::Char('i'))), Action::Open(9));
        s.mark("r1".into(), None);
        assert_eq!(s.on_key(key(KeyCode::Char('i'))), Action::Ignored);
    }

    #[test]
    fn cursor_stays_on_its_remote_hit_when_library_hits_arrive() {
        let mut s = submitted("x");
        s.set_remote(vec![track("r1"), track("r2")]);
        s.on_key(key(KeyCode::Char('j')));
        assert_eq!(s.hit(), Some(Hit::Remote(&track("r2"))));
        s.set_library(vec![song(1), song(2), song(3)]);
        assert_eq!(s.hit(), Some(Hit::Remote(&track("r2"))));
        s.set_library(vec![]);
        assert_eq!(s.hit(), Some(Hit::Remote(&track("r2"))));
        // The top row stays the top row.
        s.on_key(key(KeyCode::Char('g')));
        s.set_library(vec![song(1)]);
        assert_eq!(s.hit(), Some(Hit::Library(1)));
    }

    #[test]
    fn marker_is_drawn_for_hits_in_the_library() {
        let mut s = submitted("x");
        s.set_remote(vec![track("r1"), track("r2")]);
        s.mark("r2".into(), Some(3));
        let mut t = ratatui::Terminal::new(ratatui::backend::TestBackend::new(40, 12)).unwrap();
        t.draw(|f| s.draw(f, f.area(), &Hits::default())).unwrap();
        let buf = t.backend().buffer();
        let rows: Vec<String> = (0..12)
            .map(|y| (0..40).map(|x| buf[(x, y)].symbol()).collect())
            .collect();
        let r1 = rows.iter().find(|r| r.contains("title r1")).unwrap();
        let r2 = rows.iter().find(|r| r.contains("title r2")).unwrap();
        assert!(!r1.contains('✓') && r2.contains('✓'), "{rows:#?}");
    }
}
