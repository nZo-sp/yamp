//! The `Ctrl-P` finder (spec 009, F1–F3): every song of the library, loaded in pages,
//! filtered locally as you type with [`Fuzzy`]. Letters go to the query; actions use
//! `Enter`, `Tab` and Ctrl keys.

use std::cell::{Cell as StdCell, RefCell};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Position, Rect};
use ratatui::style::{Color, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use yamp_proto::{EnqueuePosition, Method, Song, SongPage};

use super::Action;
use crate::fuzzy::{Fuzzy, song_line};
use crate::mouse::{Hit, Hits, ListId};

/// Songs per `library.songs` request while loading (the daemon's maximum page).
pub const PAGE: u32 = 1000;

#[derive(Debug, Default)]
pub struct Finder {
    /// The songs loaded so far, in library order, and their lines (same indices).
    pub songs: Vec<Song>,
    lines: Vec<String>,
    /// The library's song count, from the last page.
    pub total: u64,
    pub loading: bool,
    /// Load generation; pages of older loads are dropped.
    pub generation: u64,
    /// What the songs were loaded for (library revision, connect count); `None` forces a
    /// load.
    pub loaded_for: Option<(u64, u64)>,
    pub query: String,
    /// Indices into `songs` matching the query, best first.
    hits: Vec<usize>,
    /// Cursor into `hits`.
    pub selected: usize,
    /// The first hit shown, kept across frames so the list scrolls like a `List`.
    offset: StdCell<usize>,
    fuzzy: RefCell<Fuzzy>,
}

impl Finder {
    /// The request for the page starting at `offset` (library order).
    pub fn page_method(offset: usize) -> Method {
        Method::Songs {
            q: None,
            tags: None,
            sort: yamp_proto::SongSort::Default,
            played: None,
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
            self.lines.clear();
        }
        let got = page.songs.len();
        self.lines.extend(page.songs.iter().map(song_line));
        self.songs.extend(page.songs);
        self.total = page.total;
        let next = self.songs.len();
        self.refilter(keep);
        if got > 0 && (next as u64) < self.total {
            Some(next)
        } else {
            self.loading = false;
            None
        }
    }

    /// Applies a `song_updated` event.
    pub fn patch(&mut self, song: &Song) {
        if let Some(i) = self.songs.iter().position(|s| s.id == song.id) {
            let keep = self.song().map(|s| s.id);
            self.lines[i] = song_line(song);
            self.songs[i] = song.clone();
            self.refilter(keep);
        }
    }

    /// Recomputes the hits, with the cursor on song `keep` if it still matches, else on
    /// the same row (clamped). A new query passes `None` and resets the row to the best
    /// hit.
    fn refilter(&mut self, keep: Option<yamp_proto::SongId>) {
        self.hits = self.fuzzy.get_mut().filter(&self.query, &self.lines);
        self.selected = keep
            .and_then(|id| self.hits.iter().position(|&i| self.songs[i].id == id))
            .unwrap_or(self.selected)
            .min(self.hits.len().saturating_sub(1));
    }

    /// The song under the cursor.
    pub fn song(&self) -> Option<&Song> {
        self.hits.get(self.selected).map(|&i| &self.songs[i])
    }

    /// The matching songs, best first.
    #[cfg(test)]
    pub fn hit_songs(&self) -> impl Iterator<Item = &Song> {
        self.hits.iter().map(|&i| &self.songs[i])
    }

    /// Moves the cursor to hit `i` (mouse); false if there is no such hit.
    pub fn select(&mut self, i: usize) -> bool {
        let ok = i < self.hits.len();
        if ok {
            self.selected = i;
        }
        ok
    }

    fn edit_query(&mut self, f: impl FnOnce(&mut String)) {
        let before = self.query.clone();
        f(&mut self.query);
        if self.query != before {
            self.selected = 0;
            self.refilter(None);
        }
    }

    /// Every key but `Esc` is the finder's (F3); `Esc` is left to the app, which closes
    /// the popup.
    pub fn on_key(&mut self, key: KeyEvent) -> Action {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let last = self.hits.len().saturating_sub(1);
        match key.code {
            KeyCode::Esc => return Action::Ignored,
            KeyCode::Up => self.selected = self.selected.saturating_sub(1),
            KeyCode::Char('k') if ctrl => self.selected = self.selected.saturating_sub(1),
            KeyCode::Down => self.selected = (self.selected + 1).min(last),
            KeyCode::Char('j') if ctrl => self.selected = (self.selected + 1).min(last),
            KeyCode::Enter => return self.pick(EnqueuePosition::Now),
            KeyCode::Tab => return self.pick(EnqueuePosition::Next),
            KeyCode::Char('e') if ctrl => return self.pick(EnqueuePosition::End),
            KeyCode::Char('o') if ctrl => {
                if let Some(s) = self.song() {
                    return Action::Open(s.id);
                }
            }
            KeyCode::Backspace => self.edit_query(|q| {
                q.pop();
            }),
            KeyCode::Char('u') if ctrl => self.edit_query(String::clear),
            KeyCode::Char('w') if ctrl => self.edit_query(|q| {
                let keep = q.trim_end().rfind(' ').map_or(0, |i| i + 1);
                q.truncate(keep);
            }),
            KeyCode::Char(c) if !ctrl => self.edit_query(|q| q.push(c)),
            _ => {}
        }
        Action::Redraw
    }

    /// Queues the selected song: `Now` plays it and closes the finder, the others keep
    /// it open and say what was added.
    fn pick(&self, position: EnqueuePosition) -> Action {
        let Some(s) = self.song() else {
            return Action::Redraw;
        };
        let info = match position {
            EnqueuePosition::Now => None,
            EnqueuePosition::Next => Some(format!("added \"{}\" next", s.title)),
            EnqueuePosition::End => Some(format!("added \"{}\" at the end", s.title)),
        };
        Action::Pick {
            method: Method::QueueAdd {
                songs: Some(vec![s.id]),
                tags: None,
                position,
            },
            info,
            close: position == EnqueuePosition::Now,
        }
    }

    pub fn draw(&self, f: &mut Frame, area: Rect, hits: &Hits) {
        let [top, list] =
            Layout::vertical([Constraint::Length(1), Constraint::Fill(1)]).areas(area);
        self.draw_query(f, top);
        self.draw_list(f, list, hits);
    }

    fn draw_query(&self, f: &mut Frame, area: Rect) {
        let label = " find: ";
        let count = if self.loading {
            format!("loading {}/{}… ", self.songs.len(), self.total)
        } else {
            format!("{}/{} ", self.hits.len(), self.songs.len())
        };
        f.render_widget(
            Line::from(vec![
                Span::raw(label).bold(),
                Span::raw(self.query.as_str()),
            ]),
            area,
        );
        f.render_widget(Line::from(count).dim().right_aligned(), area);
        let x = area.x + (label.chars().count() + self.query.chars().count()) as u16;
        f.set_cursor_position(Position::new(x.min(area.right().saturating_sub(1)), area.y));
    }

    fn draw_list(&self, f: &mut Frame, area: Rect, hits: &Hits) {
        if self.hits.is_empty() {
            let msg = if self.loading {
                " loading…"
            } else if self.songs.is_empty() {
                " the library is empty"
            } else {
                " no match"
            };
            f.render_widget(Paragraph::new(msg).dim(), area);
            return;
        }
        let height = usize::from(area.height).max(1);
        // Keep the cursor in view, moving the window as little as possible.
        let mut offset = self.offset.get().min(self.selected);
        if self.selected >= offset + height {
            offset = self.selected + 1 - height;
        }
        offset = offset.min(self.hits.len().saturating_sub(height));
        self.offset.set(offset);
        let mut fuzzy = self.fuzzy.borrow_mut();
        let lines: Vec<Line> = self.hits[offset..]
            .iter()
            .take(height)
            .map(|&i| {
                let song = &self.songs[i];
                let text = &self.lines[i];
                let marks = fuzzy.highlights(&self.query, text);
                let mut line = highlighted(text, &marks);
                if song.missing {
                    line = line.style(Style::new().fg(Color::Red).dim());
                }
                line
            })
            .collect();
        f.render_widget(Paragraph::new(lines), area);
        // The cursor row is reversed across the whole popup.
        let row = Rect {
            y: area.y + (self.selected - offset) as u16,
            height: 1,
            ..area
        };
        f.buffer_mut().set_style(row, Style::new().reversed());
        let list = ListId::Finder;
        hits.push(
            area,
            Hit::List {
                list,
                first: offset,
            },
        );
    }
}

/// `text` as spans, the chars at `marks` (sorted `char` indices) in yellow bold.
fn highlighted(text: &str, marks: &[usize]) -> Line<'static> {
    let mark = Style::new().fg(Color::Yellow).bold();
    let mut spans = Vec::new();
    let mut run = String::new();
    let mut run_marked = false;
    let mut next = marks.iter().peekable();
    for (i, c) in text.chars().enumerate() {
        let marked = next.next_if_eq(&&i).is_some();
        if marked != run_marked && !run.is_empty() {
            let style = if run_marked { mark } else { Style::new() };
            spans.push(Span::styled(std::mem::take(&mut run), style));
        }
        run_marked = marked;
        run.push(c);
    }
    if !run.is_empty() {
        let style = if run_marked { mark } else { Style::new() };
        spans.push(Span::styled(run, style));
    }
    Line::from(spans)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn song(id: i64, title: &str) -> Song {
        Song {
            id,
            path: "x".into(),
            title: title.into(),
            artist: None,
            album: None,
            duration_ms: None,
            year: None,
            genre: None,
            missing: false,
            play_count: 0,
            last_played: None,
            tags: Vec::new(),
        }
    }

    fn page(songs: Vec<Song>, total: u64) -> SongPage {
        SongPage { songs, total }
    }

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn ctrl(c: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL)
    }

    fn typed(f: &mut Finder, s: &str) {
        for c in s.chars() {
            f.on_key(key(KeyCode::Char(c)));
        }
    }

    fn titles(f: &Finder) -> Vec<&str> {
        f.hit_songs().map(|s| s.title.as_str()).collect()
    }

    #[test]
    fn loads_in_pages_and_reload_replaces_on_first_page() {
        let mut f = Finder::default();
        f.start_load((1, 1));
        assert!(f.loading);
        let next = f.add_page(0, page(vec![song(1, "a"), song(2, "b")], 3));
        assert_eq!(next, Some(2));
        assert!(f.loading);
        assert_eq!(titles(&f), ["a", "b"], "matches what has loaded");
        assert_eq!(f.add_page(2, page(vec![song(3, "c")], 3)), None);
        assert!(!f.loading);
        assert_eq!(f.songs.len(), 3);
        // A reload keeps the old songs until its first page.
        f.start_load((2, 1));
        assert_eq!(f.songs.len(), 3);
        assert_eq!(f.add_page(0, page(vec![song(4, "d")], 1)), None);
        assert_eq!(titles(&f), ["d"]);
        // A short library (empty page) ends the load.
        f.start_load((3, 1));
        assert_eq!(f.add_page(0, page(vec![], 5)), None);
        assert!(!f.loading);
    }

    #[test]
    fn query_filters_and_keys_move_and_edit() {
        let mut f = Finder::default();
        f.add_page(
            0,
            page(
                vec![song(1, "Alpha"), song(2, "Beta"), song(3, "Alphabet")],
                3,
            ),
        );
        f.on_key(key(KeyCode::Down));
        f.on_key(ctrl('j'));
        f.on_key(ctrl('j'));
        assert_eq!(f.selected, 2, "stops at the last hit");
        f.on_key(ctrl('k'));
        assert_eq!(f.selected, 1);
        typed(&mut f, "alph");
        assert_eq!(titles(&f), ["Alpha", "Alphabet"]);
        assert_eq!(f.selected, 0, "a new query goes to the best hit");
        typed(&mut f, " bet");
        assert_eq!(titles(&f), ["Alphabet"]);
        f.on_key(ctrl('w'));
        assert_eq!(f.query, "alph ");
        f.on_key(key(KeyCode::Backspace));
        assert_eq!(f.query, "alph");
        f.on_key(ctrl('u'));
        assert_eq!(titles(&f), ["Alpha", "Beta", "Alphabet"]);
        assert_eq!(f.on_key(key(KeyCode::Esc)), Action::Ignored);
    }

    #[test]
    fn new_data_keeps_the_cursor_on_its_song() {
        let mut f = Finder::default();
        f.add_page(0, page(vec![song(1, "a"), song(2, "b"), song(3, "c")], 3));
        f.select(2);
        f.add_page(0, page(vec![song(9, "z"), song(3, "c")], 2));
        assert_eq!(f.song().unwrap().id, 3);
        let mut s = song(3, "renamed");
        s.missing = true;
        f.patch(&s);
        assert_eq!(f.song().unwrap().title, "renamed");
        assert!(!f.select(5));
    }

    #[test]
    fn actions_queue_the_selected_song() {
        let mut f = Finder::default();
        assert_eq!(f.on_key(key(KeyCode::Enter)), Action::Redraw, "no hit");
        f.add_page(0, page(vec![song(1, "a"), song(2, "b")], 2));
        f.on_key(key(KeyCode::Down));
        let add = |position| Method::QueueAdd {
            songs: Some(vec![2]),
            tags: None,
            position,
        };
        assert_eq!(
            f.on_key(key(KeyCode::Enter)),
            Action::Pick {
                method: add(EnqueuePosition::Now),
                info: None,
                close: true
            }
        );
        assert_eq!(
            f.on_key(key(KeyCode::Tab)),
            Action::Pick {
                method: add(EnqueuePosition::Next),
                info: Some("added \"b\" next".into()),
                close: false
            }
        );
        assert_eq!(
            f.on_key(ctrl('e')),
            Action::Pick {
                method: add(EnqueuePosition::End),
                info: Some("added \"b\" at the end".into()),
                close: false
            }
        );
        assert_eq!(f.on_key(ctrl('o')), Action::Open(2));
    }

    #[test]
    fn highlights_split_spans() {
        let line = highlighted("Café", &[0, 3]);
        let parts: Vec<(&str, bool)> = line
            .spans
            .iter()
            .map(|s| (s.content.as_ref(), s.style.fg == Some(Color::Yellow)))
            .collect();
        assert_eq!(parts, [("C", true), ("af", false), ("é", true)]);
    }
}
