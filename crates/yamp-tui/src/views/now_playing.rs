//! Now playing (song, progress, volume, loop) above the queue, with a cursor over the
//! queue for jump / remove / move.

use std::cell::Cell;

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{List, ListItem, ListState, Paragraph};
use yamp_proto::{Method, PlaybackState, Queue, Song};

use super::{Action, anim, fmt_ms};
use crate::app::App;

/// The queue cursor. It starts on the current entry when the queue fills, then stays on
/// its index (track changes don't move it), clamped when the queue shrinks.
#[derive(Debug, Default)]
pub struct QueueView {
    /// `None` while the queue is empty.
    pub cursor: Option<usize>,
    /// The list's scroll offset at the last draw, so scrolling is stable.
    offset: Cell<usize>,
}

impl QueueView {
    /// Call after every queue change.
    pub fn sync(&mut self, queue: &Queue) {
        let len = queue.songs.len();
        self.cursor = match self.cursor {
            _ if len == 0 => None,
            None => Some(queue.current.unwrap_or(0).min(len - 1)),
            Some(c) => Some(c.min(len - 1)),
        };
    }

    pub fn on_key(&mut self, key: KeyEvent, queue: &Queue) -> Action {
        let Some(c) = self.cursor else {
            return Action::Ignored;
        };
        let last = queue.songs.len().saturating_sub(1);
        match key.code {
            KeyCode::Up | KeyCode::Char('k') => self.cursor = Some(c.saturating_sub(1)),
            KeyCode::Down | KeyCode::Char('j') => self.cursor = Some((c + 1).min(last)),
            KeyCode::Char('g') => self.cursor = Some(0),
            KeyCode::Char('G') => self.cursor = Some(last),
            KeyCode::Enter => return Action::Command(Method::Jump { index: c }),
            KeyCode::Char('d') | KeyCode::Delete => {
                return Action::Command(Method::QueueRemove { index: c });
            }
            // Move the entry; the cursor goes with it (the `queue_changed` event confirms).
            KeyCode::Char('J') if c < last => {
                self.cursor = Some(c + 1);
                return Action::Command(Method::QueueMove { from: c, to: c + 1 });
            }
            KeyCode::Char('K') if c > 0 => {
                self.cursor = Some(c - 1);
                return Action::Command(Method::QueueMove { from: c, to: c - 1 });
            }
            KeyCode::Char('J' | 'K') => {}
            KeyCode::Char('i') => {
                return queue
                    .songs
                    .get(c)
                    .map_or(Action::Ignored, |s| Action::Open(s.id));
            }
            _ => return Action::Ignored,
        }
        Action::Redraw
    }
}

pub fn draw(f: &mut Frame, area: Rect, app: &App) {
    let [top, queue] = Layout::vertical([Constraint::Length(6), Constraint::Min(0)]).areas(area);
    draw_player(f, top, app);
    draw_queue(f, queue, app);
}

fn draw_player(f: &mut Frame, area: Rect, app: &App) {
    let Some(status) = &app.store.status else {
        return;
    };
    let block = super::block().title(" Now playing ");
    let inner = block.inner(area);
    f.render_widget(block, area);
    let [title, sub, gauge, info] = Layout::vertical([Constraint::Length(1); 4]).areas(inner);

    let (icon, color) = match status.state {
        PlaybackState::Playing => ("▶", Color::Green),
        PlaybackState::Paused => ("⏸", Color::Yellow),
        PlaybackState::Stopped => ("■", Color::DarkGray),
    };
    let t = app.anim_time();
    let mut icon_style = Style::new().fg(color).bold();
    if !anim::icon_bright(status.state, t) {
        icon_style = icon_style.dim();
    }
    const EQ_WIDTH: u16 = 12;
    let [title, eq] =
        Layout::horizontal([Constraint::Min(0), Constraint::Length(EQ_WIDTH + 1)]).areas(title);
    let song = app.store.current_song();
    let name = song.map_or("nothing playing", |s| s.title.as_str());
    let room = usize::from(title.width.saturating_sub(4));
    let playing = status.state == PlaybackState::Playing;
    f.render_widget(
        Line::from(vec![
            Span::styled(format!(" {icon} "), icon_style),
            Span::raw(anim::marquee(name, room, playing, t)).bold(),
        ]),
        title,
    );
    if song.is_some() {
        let lines = anim::equalizer(EQ_WIDTH, eq.height, status.state, t);
        f.render_widget(Paragraph::new(lines), eq);
    }
    if let Some(s) = song {
        f.render_widget(Line::from(format!("   {}", artist_album(s))).dim(), sub);
    }

    let position = app.store.position_now(app.now);
    let label = format!(
        " {} / {}",
        fmt_ms(position),
        status.duration_ms.map_or_else(|| "--:--".into(), fmt_ms)
    );
    let ratio = match status.duration_ms {
        Some(d) if d > 0 => (position as f64 / d as f64).clamp(0.0, 1.0),
        _ => 0.0,
    };
    let bar_width = gauge.width.saturating_sub(label.chars().count() as u16 + 1);
    let mut spans = vec![Span::raw(" ")];
    spans.extend(progress_bar(bar_width.saturating_sub(1), ratio, color));
    spans.push(Span::raw(label));
    f.render_widget(Line::from(spans), gauge);

    let loop_span = if status.loop_on {
        Span::styled("loop on", Style::new().fg(Color::Cyan))
    } else {
        Span::raw("loop off").dim()
    };
    f.render_widget(
        Line::from(vec![
            Span::raw(format!(" vol {:>3}%   ", status.volume)),
            loop_span,
        ]),
        info,
    );
}

/// A `width`-cell progress bar: `━` played (in `color`), a `●` knob, `─` to go (dim).
fn progress_bar(width: u16, ratio: f64, color: Color) -> Vec<Span<'static>> {
    if width == 0 {
        return vec![];
    }
    let w = usize::from(width);
    // The knob takes one cell; it sits at the start at 0 and at the end at 1.
    let played = ((w - 1) as f64 * ratio).round() as usize;
    vec![
        Span::styled("━".repeat(played), Style::new().fg(color)),
        Span::styled("●", Style::new().fg(color).bold()),
        Span::styled("─".repeat(w - 1 - played), Style::new().fg(Color::DarkGray)),
    ]
}

fn artist_album(s: &Song) -> String {
    match (&s.artist, &s.album) {
        (Some(a), Some(b)) => format!("{a} — {b}"),
        (Some(a), None) => a.clone(),
        (None, Some(b)) => b.clone(),
        (None, None) => s.path.clone(),
    }
}

fn draw_queue(f: &mut Frame, area: Rect, app: &App) {
    let queue = &app.store.queue;
    let block = super::block().title(format!(" Queue ({}) ", queue.songs.len()));
    if queue.songs.is_empty() {
        let hint = Paragraph::new(" empty: space plays the whole library shuffled").dim();
        f.render_widget(hint.block(block), area);
        return;
    }
    let width = queue.songs.len().to_string().len();
    let accent = Style::new().fg(Color::Green).bold();
    let items = queue.songs.iter().enumerate().map(|(i, s)| {
        let playing = queue.current == Some(i);
        let marker = if playing {
            Span::styled("▶", accent)
        } else {
            Span::raw(" ")
        };
        let title = if playing {
            Span::styled(s.title.clone(), accent)
        } else {
            Span::raw(s.title.clone())
        };
        let mut spans = vec![
            marker,
            Span::raw(format!(" {:>width$}  ", i + 1)).dim(),
            title,
        ];
        if let Some(a) = &s.artist {
            spans.push(Span::raw(format!(" — {a}")).dim());
        }
        if let Some(d) = s.duration_ms {
            spans.push(Span::raw(format!("  {}", fmt_ms(d))).dim());
        }
        if s.missing {
            spans.push(Span::styled("  (missing)", Style::new().fg(Color::Red)));
        }
        ListItem::new(Line::from(spans))
    });
    // Selected = reversed, on top of the playing style when it is the same row.
    let list = List::new(items)
        .block(block)
        .highlight_style(Style::new().reversed());
    let qv = &app.queue_view;
    let mut state = ListState::default()
        .with_offset(qv.offset.get())
        .with_selected(qv.cursor);
    f.render_stateful_widget(list, area, &mut state);
    qv.offset.set(state.offset());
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
                    tags: vec![],
                })
                .collect(),
        }
    }

    #[test]
    fn progress_bar_places_the_knob() {
        let text = |w, r| -> String {
            progress_bar(w, r, Color::Green)
                .iter()
                .map(|s| s.content.as_ref())
                .collect()
        };
        assert_eq!(text(0, 0.5), "");
        assert_eq!(text(5, 0.0), "●────");
        assert_eq!(text(5, 0.5), "━━●──");
        assert_eq!(text(5, 1.0), "━━━━●");
    }

    #[test]
    fn cursor_starts_on_current_stays_put_and_clamps() {
        let mut v = QueueView::default();
        v.sync(&queue(0, None));
        assert_eq!(v.cursor, None);
        v.sync(&queue(5, Some(3)));
        assert_eq!(v.cursor, Some(3));
        // Track change: the cursor stays.
        v.sync(&queue(5, Some(4)));
        assert_eq!(v.cursor, Some(3));
        // Shrink: clamped.
        v.sync(&queue(2, Some(0)));
        assert_eq!(v.cursor, Some(1));
        // Emptied, then refilled: back on the current entry.
        v.sync(&queue(0, None));
        v.sync(&queue(3, None));
        assert_eq!(v.cursor, Some(0));
    }

    #[test]
    fn keys_move_the_cursor_and_send_queue_methods() {
        let q = queue(3, Some(0));
        let mut v = QueueView::default();
        v.sync(&q);
        assert_eq!(v.on_key(key(KeyCode::Up), &q), Action::Redraw);
        assert_eq!(v.cursor, Some(0));
        v.on_key(key(KeyCode::Char('j')), &q);
        assert_eq!(
            v.on_key(key(KeyCode::Enter), &q),
            Action::Command(Method::Jump { index: 1 })
        );
        assert_eq!(
            v.on_key(key(KeyCode::Delete), &q),
            Action::Command(Method::QueueRemove { index: 1 })
        );
        assert_eq!(v.on_key(key(KeyCode::Char('i')), &q), Action::Open(2));
        assert_eq!(
            v.on_key(key(KeyCode::Char('J')), &q),
            Action::Command(Method::QueueMove { from: 1, to: 2 })
        );
        assert_eq!(v.cursor, Some(2));
        // Already last: nothing to send.
        assert_eq!(v.on_key(key(KeyCode::Char('J')), &q), Action::Redraw);
        assert_eq!(
            v.on_key(key(KeyCode::Char('K')), &q),
            Action::Command(Method::QueueMove { from: 2, to: 1 })
        );
        assert_eq!(v.cursor, Some(1));
        v.on_key(key(KeyCode::Char('G')), &q);
        assert_eq!(v.cursor, Some(2));
        v.on_key(key(KeyCode::Char('g')), &q);
        assert_eq!(v.cursor, Some(0));
        // Global keys fall through.
        assert_eq!(v.on_key(key(KeyCode::Char('n')), &q), Action::Ignored);
    }
}
