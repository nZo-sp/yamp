//! The queue pane (spec 011, L3), shared by every section that shows the queue: a
//! [`ListPane`] over the entries (`title — artist`), playing entry `▶` + green.

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Color, Style, Stylize};
use ratatui::text::{Line, Span};
use yamp_proto::{Method, Queue, Song};

use super::list_pane::{ListKey, ListPane, highlighted_parts};
use super::{Action, fmt_ms};
use crate::app::{App, Pane};
use crate::mouse::{Hit, ListId};
use crate::notice::Level;

/// The queue cursor. It starts on the current entry when the queue fills, then stays on
/// its index (track changes don't move it), clamped when the queue shrinks.
#[derive(Debug, Default)]
pub struct QueuePane {
    pub pane: ListPane,
    /// Entries at the last sync.
    len: usize,
}

/// The line the pane shows and filters: `title — artist`.
fn line(s: &Song) -> String {
    match &s.artist {
        Some(a) => format!("{} — {a}", s.title),
        None => s.title.clone(),
    }
}

impl QueuePane {
    /// Call after every queue change.
    pub fn sync(&mut self, queue: &Queue) {
        let keep = if self.len == 0 {
            queue.current.or(Some(0))
        } else {
            self.pane.selected_item()
        };
        self.len = queue.songs.len();
        self.pane
            .set_lines(queue.songs.iter().map(line).collect(), keep);
    }

    /// The entry under the cursor.
    pub fn cursor(&self) -> Option<usize> {
        self.pane.selected_item()
    }

    pub fn on_key(&mut self, key: KeyEvent, queue: &Queue) -> Action {
        // On the filter row every printable key is text.
        if self.pane.on_filter() {
            return self.pane.on_key_action(key);
        }
        // `C` clears the queue only from the queue pane (F2), also with no cursor.
        if key.code == KeyCode::Char('C') {
            return Action::Command(Method::QueueClear {});
        }
        if self.pane.on_key(key) == ListKey::Moved {
            return Action::Redraw;
        }
        let Some(c) = self.cursor() else {
            return Action::Ignored;
        };
        let last = queue.songs.len().saturating_sub(1);
        match key.code {
            KeyCode::Enter => Action::Command(Method::Jump { index: c }),
            KeyCode::Char('d') | KeyCode::Delete => Action::Command(Method::QueueRemove {
                index: Some(c),
                indices: None,
            }),
            // Moving inside a filtered list is ambiguous (L3).
            KeyCode::Char('J' | 'K') if self.pane.is_filtered() => {
                Action::Notice(Level::Info, "clear the filter to move queue entries".into())
            }
            // Move the entry; the cursor goes with it (the `queue_changed` event confirms).
            KeyCode::Char('J') if c < last => {
                self.pane.select_item(c + 1);
                Action::Command(Method::QueueMove { from: c, to: c + 1 })
            }
            KeyCode::Char('K') if c > 0 => {
                self.pane.select_item(c - 1);
                Action::Command(Method::QueueMove { from: c, to: c - 1 })
            }
            KeyCode::Char('J' | 'K') => Action::Redraw,
            KeyCode::Char('i') => queue
                .songs
                .get(c)
                .map_or(Action::Ignored, |s| Action::Open(s.id)),
            _ => Action::Ignored,
        }
    }
}

/// Draws the queue pane in `area` (any section).
pub fn draw(f: &mut Frame, area: Rect, app: &App) {
    let queue = &app.store.queue;
    app.hits.push(area, Hit::Pane(Pane::Queue));
    let focused = app.focused(Pane::Queue);
    let title = format!(" Queue ({}) ", queue.songs.len());
    let block = super::pane_block(title, focused);
    let inner = block.inner(area);
    f.render_widget(block, area);
    let width = queue.songs.len().to_string().len();
    let accent = Style::new().fg(Color::Green).bold();
    app.queue_view.pane.draw(
        f,
        inner,
        &app.hits,
        ListId::Queue,
        focused,
        "empty: space plays the whole library shuffled",
        |i, marks| {
            let s = &queue.songs[i];
            let playing = queue.current == Some(i);
            let marker = if playing {
                Span::styled("▶", accent)
            } else {
                Span::raw(" ")
            };
            let mut spans = vec![marker, Span::raw(format!(" {:>width$}  ", i + 1)).dim()];
            let title_style = if playing { accent } else { Style::new() };
            let artist = s.artist.as_ref().map(|a| format!(" — {a}"));
            let mut parts = vec![(s.title.as_str(), title_style)];
            if let Some(a) = &artist {
                parts.push((a.as_str(), Style::new().dim()));
            }
            spans.extend(highlighted_parts(&parts, marks));
            if let Some(d) = s.duration_ms {
                spans.push(Span::raw(format!("  {}", fmt_ms(d))).dim());
            }
            if s.missing {
                spans.push(Span::styled("  (missing)", Style::new().fg(Color::Red)));
            }
            Line::from(spans)
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::KeyModifiers;

    fn key(c: KeyCode) -> KeyEvent {
        KeyEvent::new(c, KeyModifiers::NONE)
    }

    fn queue(n: i64, current: Option<usize>) -> Queue {
        Queue {
            current,
            songs: (1..=n)
                .map(|id| Song {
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
                })
                .collect(),
        }
    }

    #[test]
    fn cursor_starts_on_current_stays_put_and_clamps() {
        let mut v = QueuePane::default();
        v.sync(&queue(0, None));
        assert_eq!(v.cursor(), None);
        v.sync(&queue(5, Some(3)));
        assert_eq!(v.cursor(), Some(3));
        // Track change: the cursor stays.
        v.sync(&queue(5, Some(4)));
        assert_eq!(v.cursor(), Some(3));
        // Shrink: clamped.
        v.sync(&queue(2, Some(0)));
        assert_eq!(v.cursor(), Some(1));
        // Emptied, then refilled: back on the current entry.
        v.sync(&queue(0, None));
        v.sync(&queue(3, None));
        assert_eq!(v.cursor(), Some(0));
    }

    #[test]
    fn keys_move_the_cursor_and_send_queue_methods() {
        let q = queue(3, Some(0));
        let mut v = QueuePane::default();
        v.sync(&q);
        v.on_key(key(KeyCode::Down), &q);
        assert_eq!(
            v.on_key(key(KeyCode::Enter), &q),
            Action::Command(Method::Jump { index: 1 })
        );
        assert_eq!(
            v.on_key(key(KeyCode::Delete), &q),
            Action::Command(Method::QueueRemove {
                index: Some(1),
                indices: None,
            })
        );
        assert_eq!(v.on_key(key(KeyCode::Char('i')), &q), Action::Open(2));
        assert_eq!(
            v.on_key(key(KeyCode::Char('J')), &q),
            Action::Command(Method::QueueMove { from: 1, to: 2 })
        );
        assert_eq!(v.cursor(), Some(2));
        // Already last: nothing to send.
        assert_eq!(v.on_key(key(KeyCode::Char('J')), &q), Action::Redraw);
        assert_eq!(
            v.on_key(key(KeyCode::Char('K')), &q),
            Action::Command(Method::QueueMove { from: 2, to: 1 })
        );
        assert_eq!(v.cursor(), Some(1));
        v.on_key(key(KeyCode::Char('G')), &q);
        assert_eq!(v.cursor(), Some(2));
        v.on_key(key(KeyCode::Char('g')), &q);
        assert_eq!(v.cursor(), Some(0));
        assert_eq!(
            v.on_key(key(KeyCode::Char('C')), &q),
            Action::Command(Method::QueueClear {})
        );
        // No j/k (F3); global keys fall through.
        assert_eq!(v.on_key(key(KeyCode::Char('j')), &q), Action::Ignored);
        assert_eq!(v.on_key(key(KeyCode::Char('n')), &q), Action::Ignored);
        // `↑` from the first entry reaches the filter row.
        v.on_key(key(KeyCode::Up), &q);
        assert!(v.pane.on_filter() && v.cursor().is_none());
    }

    #[test]
    fn filtered_queue_keeps_entry_indices_and_disables_moves() {
        let q = queue(5, Some(0));
        let mut v = QueuePane::default();
        v.sync(&q);
        v.on_key(key(KeyCode::Char('/')), &q);
        // On the filter row `C`, `d`, `J` are text.
        for c in "song 4".chars() {
            assert_eq!(v.on_key(key(KeyCode::Char(c)), &q), Action::Redraw);
        }
        v.on_key(key(KeyCode::Enter), &q);
        assert_eq!(v.cursor(), Some(3), "entry index, not the filtered row");
        assert_eq!(
            v.on_key(key(KeyCode::Enter), &q),
            Action::Command(Method::Jump { index: 3 })
        );
        assert!(matches!(
            v.on_key(key(KeyCode::Char('J')), &q),
            Action::Notice(Level::Info, _)
        ));
        assert_eq!(v.cursor(), Some(3));
        assert_eq!(
            v.on_key(key(KeyCode::Char('d')), &q),
            Action::Command(Method::QueueRemove {
                index: Some(3),
                indices: None,
            })
        );
    }
}
