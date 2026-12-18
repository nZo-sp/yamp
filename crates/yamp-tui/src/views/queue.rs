//! The queue pane (spec 011, L3), shared by every section that shows the queue: a
//! [`ListPane`] over the entries (`title — artist`), playing entry `▶` + green.
//! `Ins`/`*` mark entries by index; the marks are cleared on every queue change (spec 014
//! D13), `Del` removes them (or the cursor's entry) with one `queue.remove`.

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use yamp_proto::{Method, Queue, Song};

use super::list_pane::{ListAction, ListPane, highlighted_parts, list_moves};
use super::playlists::NameTarget;
use super::{Action, fmt_ms};
use crate::app::{App, Pane};
use crate::mouse::{Hit, ListId};
use crate::notice::Level;
use crate::route::{Binding, Ctx, Flow, KeyLayer, KeyPat, LayerId, Phase, lookup};

/// The queue cursor. It starts on the current entry when the queue fills, then stays on
/// its index (track changes don't move it), clamped when the queue shrinks.
#[derive(Debug)]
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

impl Default for QueuePane {
    fn default() -> Self {
        Self {
            pane: ListPane::selectable(),
            len: 0,
        }
    }
}

impl QueuePane {
    /// The queue itself changed (`queue_changed`, a snapshot): indices shift, so the marks
    /// go (D13). Then [`Self::sync`].
    pub fn queue_changed(&mut self, queue: &Queue) {
        self.pane.clear_marked();
        self.sync(queue);
    }

    /// Call after every event (the cursor follows the queue's length and current entry).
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

    /// A key on the queue pane: the filter row's keys while there, else [`QUEUE_KEYS`].
    pub fn on_key(&mut self, key: KeyEvent, queue: &Queue) -> Action {
        if self.pane.on_filter() {
            return self.pane.filter_action(key);
        }
        match lookup(&[QUEUE_KEYS], key, Phase::Bubble) {
            Some(k) => self.on_action(k, queue),
            None => Action::Ignored,
        }
    }

    fn on_action(&mut self, k: QueueKey, queue: &Queue) -> Action {
        // `Del` (D10): every marked entry, hidden ones too, else the cursor's entry.
        if k == QueueKey::Remove {
            let marked = self.pane.marked();
            if !marked.is_empty() {
                return Action::Command(Method::QueueRemove {
                    index: None,
                    indices: Some(marked),
                });
            }
        }
        if let QueueKey::List(a) = k {
            return if self.pane.list(a) {
                Action::Redraw
            } else {
                Action::Ignored
            };
        }
        // `w` / `W` (spec 050): save to the linked playlist (the name modal when
        // unlinked) / save as a new one.
        if matches!(k, QueueKey::Save | QueueKey::SaveAs) {
            return if queue.songs.is_empty() {
                Action::Notice(Level::Info, "nothing to save: the queue is empty".into())
            } else if k == QueueKey::Save && queue.playlist.is_some() {
                Action::Playlist(Method::PlaylistsSave { name: None })
            } else {
                Action::PlaylistName(NameTarget::SaveAs)
            };
        }
        let Some(c) = self.cursor() else {
            return Action::Ignored;
        };
        let last = queue.songs.len().saturating_sub(1);
        match k {
            QueueKey::List(_) | QueueKey::Save | QueueKey::SaveAs => Action::Ignored,
            QueueKey::Play => Action::Command(Method::Jump { index: c }),
            QueueKey::Remove => Action::Command(Method::QueueRemove {
                index: Some(c),
                indices: None,
            }),
            // `Alt+↑/↓` move the cursor's entry (D12), marks or not. Moving inside a
            // filtered list is ambiguous (L3).
            QueueKey::MoveUp | QueueKey::MoveDown if self.pane.is_filtered() => {
                Action::Notice(Level::Info, "clear the filter to move queue entries".into())
            }
            // The cursor goes with the entry (the `queue_changed` event confirms).
            QueueKey::MoveDown if c < last => {
                self.pane.select_item(c + 1);
                Action::Command(Method::QueueMove { from: c, to: c + 1 })
            }
            QueueKey::MoveUp if c > 0 => {
                self.pane.select_item(c - 1);
                Action::Command(Method::QueueMove { from: c, to: c - 1 })
            }
            QueueKey::MoveUp | QueueKey::MoveDown => Action::Redraw,
            QueueKey::Shuffle => Action::Command(Method::QueueShuffle {}),
            QueueKey::Info => queue
                .songs
                .get(c)
                .map_or(Action::Ignored, |s| Action::Open(s.id)),
        }
    }
}

/// Draws the queue pane in `area` (any section).
pub fn draw(f: &mut Frame, area: Rect, app: &App) {
    let queue = &app.store.queue;
    app.hits.push(area, Hit::Pane(Pane::Queue));
    let focused = app.focused(Pane::Queue);
    let title = title(queue);
    let inner = app.theme.pane(f, area, title, focused);
    let width = queue.songs.len().to_string().len();
    let p = app.theme.palette;
    let accent = p.active.bold();
    app.queue_view.pane.draw(
        f,
        inner,
        &app.hits,
        ListId::Queue,
        focused,
        "empty: space plays the whole library shuffled",
        &app.theme,
        |i, marks| {
            let s = &queue.songs[i];
            let playing = queue.current == Some(i);
            let marker = if playing {
                Span::styled("▶", accent)
            } else {
                Span::raw(" ")
            };
            let number = Span::styled(format!(" {:>width$}  ", i + 1), p.dim);
            let mut spans = vec![marker, number];
            let title_style = if playing { accent } else { Style::new() };
            let artist = s.artist.as_ref().map(|a| format!(" — {a}"));
            let mut parts = vec![(s.title.as_str(), title_style)];
            if let Some(a) = &artist {
                parts.push((a.as_str(), p.dim));
            }
            spans.extend(highlighted_parts(&parts, marks, p.highlight));
            if let Some(d) = s.duration_ms {
                spans.push(Span::styled(format!("  {}", fmt_ms(d)), p.dim));
            }
            if s.missing {
                spans.push(Span::styled("  (missing)", p.error));
            }
            Line::from(spans)
        },
    );
}

/// The pane title: ` Queue (N) `, plus ` · <playlist> ` when linked and ` • modified `
/// when the queue differs from it.
fn title(queue: &Queue) -> String {
    let mut t = format!(" Queue ({}) ", queue.songs.len());
    if let Some(l) = &queue.playlist {
        t.push_str(&format!("· {} ", l.name));
        if l.dirty {
            t.push_str("• modified ");
        }
    }
    t
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QueueKey {
    List(ListAction),
    Play,
    Remove,
    MoveUp,
    MoveDown,
    Shuffle,
    Info,
    Save,
    SaveAs,
}

/// The queue pane's table (help section `Queue`).
pub const QUEUE_KEYS: &[Binding<QueueKey>] = &[
    Binding {
        pats: list_moves!(QueueKey::List),
        keys: "↑↓  g G  PgUp PgDn",
        help: "select a queue entry",
        bar: None,
    },
    Binding {
        pats: &[(KeyPat::any(KeyCode::Enter), QueueKey::Play)],
        keys: "⏎",
        help: "play the selected entry",
        bar: Some("play"),
    },
    Binding {
        pats: &[(KeyPat::any(KeyCode::Delete), QueueKey::Remove)],
        keys: "Del",
        help: "remove the marked entries, or the selected one",
        bar: Some("remove"),
    },
    Binding {
        pats: &[
            (KeyPat::alt(KeyCode::Up), QueueKey::MoveUp),
            (KeyPat::alt(KeyCode::Down), QueueKey::MoveDown),
        ],
        keys: "A-↑  A-↓",
        help: "move it up / down (not while filtered)",
        bar: Some("move"),
    },
    Binding {
        pats: &[(KeyPat::any(KeyCode::Char('S')), QueueKey::Shuffle)],
        keys: "S",
        help: "shuffle the queue (current song stays put)",
        bar: Some("shuffle"),
    },
    Binding {
        pats: &[
            (
                KeyPat::plain(KeyCode::Insert),
                QueueKey::List(ListAction::Mark),
            ),
            (
                KeyPat::plain(KeyCode::Char('*')),
                QueueKey::List(ListAction::MarkAll),
            ),
        ],
        keys: "Ins  *",
        help: "mark + down / all shown (again: none)",
        bar: Some("mark"),
    },
    Binding {
        pats: &[(
            KeyPat::plain(KeyCode::Char('/')),
            QueueKey::List(ListAction::Filter),
        )],
        keys: "/",
        help: "filter the queue",
        bar: None,
    },
    Binding {
        pats: &[(KeyPat::any(KeyCode::Char('i')), QueueKey::Info)],
        keys: "i",
        help: "its song details",
        bar: Some("info"),
    },
    Binding {
        pats: &[
            (KeyPat::any(KeyCode::Char('w')), QueueKey::Save),
            (KeyPat::any(KeyCode::Char('W')), QueueKey::SaveAs),
        ],
        keys: "w  W",
        help: "save to its playlist / as a new playlist",
        bar: Some("save"),
    },
];

/// The queue pane (spec 024 `Pane`); on its filter row the `Filter` layer has the keys.
impl KeyLayer for QueuePane {
    fn on_key(&mut self, key: KeyEvent, phase: Phase, ctx: &mut Ctx) -> Flow<Action> {
        if phase == Phase::Capture || self.child().is_some() {
            return Flow::Pass;
        }
        QueuePane::on_key(self, key, &ctx.store.queue).or_pass()
    }
    fn child(&self) -> Option<LayerId> {
        self.pane
            .on_filter()
            .then_some(LayerId::Filter(Pane::Queue))
    }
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
            playlist: None,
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

    fn alt(c: KeyCode) -> KeyEvent {
        KeyEvent::new(c, KeyModifiers::ALT)
    }

    fn remove(index: Option<usize>, indices: Option<Vec<usize>>) -> Action {
        Action::Command(Method::QueueRemove { index, indices })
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
        assert_eq!(v.on_key(key(KeyCode::Delete), &q), remove(Some(1), None));
        assert_eq!(v.on_key(key(KeyCode::Char('i')), &q), Action::Open(2));
        assert_eq!(
            v.on_key(key(KeyCode::Char('S')), &q),
            Action::Command(Method::QueueShuffle {})
        );
        assert_eq!(
            v.on_key(alt(KeyCode::Down), &q),
            Action::Command(Method::QueueMove { from: 1, to: 2 })
        );
        assert_eq!(v.cursor(), Some(2));
        // Already last: nothing to send.
        assert_eq!(v.on_key(alt(KeyCode::Down), &q), Action::Redraw);
        assert_eq!(
            v.on_key(alt(KeyCode::Up), &q),
            Action::Command(Method::QueueMove { from: 2, to: 1 })
        );
        assert_eq!(v.cursor(), Some(1));
        v.on_key(key(KeyCode::Char('G')), &q);
        assert_eq!(v.cursor(), Some(2));
        v.on_key(key(KeyCode::Char('g')), &q);
        assert_eq!(v.cursor(), Some(0));
        // No j/k (F3), no d/C/J/K (spec 014); global keys fall through.
        for c in ['j', 'n', 'd', 'C', 'J', 'K'] {
            assert_eq!(v.on_key(key(KeyCode::Char(c)), &q), Action::Ignored, "{c}");
        }
        // `↑` from the first entry reaches the filter row.
        v.on_key(key(KeyCode::Up), &q);
        assert!(v.pane.on_filter() && v.cursor().is_none());
    }

    #[test]
    fn del_removes_the_marked_entries_in_one_request() {
        let q = queue(4, Some(0));
        let mut v = QueuePane::default();
        v.sync(&q);
        v.on_key(key(KeyCode::Down), &q);
        v.on_key(key(KeyCode::Insert), &q); // entry 1, cursor to 2
        v.on_key(key(KeyCode::Down), &q);
        v.on_key(key(KeyCode::Insert), &q); // entry 3
        assert_eq!(v.pane.marked(), [1, 3]);
        // A move ignores the marks.
        assert_eq!(
            v.on_key(alt(KeyCode::Up), &q),
            Action::Command(Method::QueueMove { from: 3, to: 2 })
        );
        // Hidden marks count (D7).
        v.on_key(key(KeyCode::Char('/')), &q);
        for c in "song 4".chars() {
            v.on_key(key(KeyCode::Char(c)), &q);
        }
        v.on_key(key(KeyCode::Enter), &q);
        assert_eq!(
            v.on_key(key(KeyCode::Delete), &q),
            remove(None, Some(vec![1, 3]))
        );
        // Track changes keep the marks; a queue change clears them (D13).
        v.sync(&queue(4, Some(1)));
        assert_eq!(v.pane.marked(), [1, 3]);
        v.queue_changed(&queue(4, Some(1)));
        assert!(v.pane.marked().is_empty());
        assert_eq!(v.on_key(key(KeyCode::Delete), &q), remove(Some(3), None));
    }

    #[test]
    fn filtered_queue_keeps_entry_indices_and_disables_moves() {
        let q = queue(5, Some(0));
        let mut v = QueuePane::default();
        v.sync(&q);
        v.on_key(key(KeyCode::Char('/')), &q);
        // On the filter row `*` and letters are text.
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
            v.on_key(alt(KeyCode::Down), &q),
            Action::Notice(Level::Info, _)
        ));
        assert_eq!(v.cursor(), Some(3));
        assert_eq!(v.on_key(key(KeyCode::Delete), &q), remove(Some(3), None));
    }
}
