//! Now playing (display window, equalizer, LED volume, tape-deck keys) above the queue, with a cursor over the
//! queue for jump / remove / move. A song with timed lyrics adds a rolling lyrics panel
//! beside (or above) the queue.

use std::cell::Cell;

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Flex, Layout, Rect};
use ratatui::style::{Color, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{List, ListItem, ListState, Paragraph};
use yamp_proto::{Method, PlaybackState, Queue, Song, Status};

use super::{Action, anim, fmt_ms};
use crate::app::{App, Pane};
use crate::mouse::{Hit, ListId};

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

    /// Moves the cursor to entry `i` (mouse); false if there is no such entry.
    pub fn select(&mut self, i: usize, queue: &Queue) -> bool {
        let ok = i < queue.songs.len();
        if ok {
            self.cursor = Some(i);
        }
        ok
    }

    pub fn on_key(&mut self, key: KeyEvent, queue: &Queue) -> Action {
        // `C` clears the queue only from the queue pane (F2).
        if key.code == KeyCode::Char('C') {
            return Action::Command(Method::QueueClear {});
        }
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

/// A transport key of the player box.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Button {
    Prev,
    Stop,
    Play,
    Pause,
    Next,
    Loop,
}

impl Button {
    pub const ALL: [Button; 6] = [
        Button::Prev,
        Button::Stop,
        Button::Play,
        Button::Pause,
        Button::Next,
        Button::Loop,
    ];

    fn symbol(self) -> &'static str {
        match self {
            Button::Prev => "⏮",
            Button::Stop => "⏹",
            Button::Play => "▶",
            Button::Pause => "⏸",
            Button::Next => "⏭",
            Button::Loop => "↻",
        }
    }

    /// The keyboard key, shown in the key's bottom border.
    fn key(self) -> &'static str {
        match self {
            Button::Prev => "p",
            Button::Stop => "s",
            Button::Play | Button::Pause => "space",
            Button::Next => "n",
            Button::Loop => "L",
        }
    }

    /// Held down by the player state (▶ playing, ⏸ paused, ↻ loop on).
    pub fn held(self, status: &Status) -> bool {
        match self {
            Button::Play => status.state == PlaybackState::Playing,
            Button::Pause => status.state == PlaybackState::Paused,
            Button::Loop => status.loop_on,
            _ => false,
        }
    }

    /// The colour of the lit face.
    fn color(self) -> Color {
        match self {
            Button::Play => Color::Green,
            Button::Pause => Color::Yellow,
            Button::Loop => Color::Cyan,
            _ => Color::White,
        }
    }
}

/// Height of the full player box (P1b); the compact one is [`COMPACT_HEIGHT`].
const FULL_HEIGHT: u16 = 11;
const COMPACT_HEIGHT: u16 = 6;
/// Below this size the player box is compact (one-line buttons).
const FULL_MIN_HEIGHT: u16 = 20;
const FULL_MIN_WIDTH: u16 = 62;
/// Width of a tape-deck key (fits `space` in the bottom border).
const KEY_WIDTH: u16 = 9;
/// Volume LED segments, 5 % each.
const SEGMENTS: usize = 20;
/// The right panel: `VOL ` + the segments.
const PANEL_WIDTH: u16 = 4 + SEGMENTS as u16;

/// Narrower than this, the lyrics panel goes above the queue instead of beside it.
const LYRICS_SIDE_MIN_WIDTH: u16 = 80;

/// Whether the player box uses the compact layout in a main area of this size.
pub fn compact(area: Rect) -> bool {
    area.height < FULL_MIN_HEIGHT || area.width < FULL_MIN_WIDTH
}

pub fn draw(f: &mut Frame, area: Rect, app: &App) {
    let height = if compact(area) {
        COMPACT_HEIGHT
    } else {
        FULL_HEIGHT
    };
    let [top, queue] =
        Layout::vertical([Constraint::Length(height), Constraint::Min(0)]).areas(area);
    if let Some(status) = &app.store.status {
        let block = super::block().title(" Now playing ");
        let inner = block.inner(top);
        f.render_widget(block, top);
        if compact(area) {
            draw_compact(f, inner, app, status);
        } else {
            draw_full(f, inner, app, status);
        }
    }
    if app.visualizer && !compact(area) {
        draw_visualizer(f, queue, app);
        return;
    }
    let lyrics = app.store.lyrics.as_ref().filter(|_| !compact(area));
    let Some(lyrics) = lyrics else {
        draw_queue(f, queue, app);
        return;
    };
    let [lyrics_area, queue] = if area.width >= LYRICS_SIDE_MIN_WIDTH {
        Layout::horizontal([Constraint::Percentage(50); 2]).areas(queue)
    } else {
        Layout::vertical([Constraint::Percentage(33), Constraint::Min(0)]).areas(queue)
    };
    app.hits.push(lyrics_area, Hit::Pane(Pane::Lyrics));
    let focused = app.focused(Pane::Lyrics);
    draw_lyrics(
        f,
        lyrics_area,
        lyrics,
        app.store.position_now(app.now),
        focused,
    );
    draw_queue(f, queue, app);
}

/// The big spectrum visualizer (S5) in place of lyrics and queue, with the rate control
/// `◂ N fps ▸` on the top border (S6).
fn draw_visualizer(f: &mut Frame, area: Rect, app: &App) {
    let block = super::block().title(" Spectrum ");
    let inner = block.inner(area);
    f.render_widget(block, area);
    if app.store.spectrum.unsupported {
        let msg = Paragraph::new("spectrum not supported by this daemon")
            .alignment(Alignment::Center)
            .dim();
        let [mid] = Layout::vertical([Constraint::Length(1)])
            .flex(Flex::Center)
            .areas(inner);
        f.render_widget(msg, mid);
        return;
    }
    // ` ◂ 10 fps ▸ `, right-aligned on the top border, before the corner.
    let rate = format!(" ◂ {:>2} fps ▸ ", app.spectrum_fps);
    let w = Span::raw(&rate).width() as u16;
    let x = (area.x + area.width).saturating_sub(w + 1).max(area.x);
    let r = Rect::new(x, area.y, w, 1).intersection(area);
    f.render_widget(Line::from(rate).bold(), r);
    // Each arrow with a cell of slack on both sides.
    app.hits.push(
        Rect::new(x, area.y, 3, 1).intersection(r),
        Hit::SpectrumRate(-1),
    );
    app.hits.push(
        Rect::new(x + w.saturating_sub(3), area.y, 3, 1).intersection(r),
        Hit::SpectrumRate(1),
    );
    let state = app
        .store
        .status
        .as_ref()
        .map_or(PlaybackState::Stopped, |s| s.state);
    let bands = app.store.spectrum.levels(app.now);
    let lines = super::spectrum::visualizer(&bands, inner.width, inner.height, state);
    f.render_widget(Paragraph::new(lines), inner);
}

/// The rolling lyrics (L9): the current line highlighted in the middle row. Before the
/// first stamp the first line sits there, not highlighted.
/// Lyrics that need sync (spec 008, S6) roll the same way, with no line highlighted.
fn draw_lyrics(
    f: &mut Frame,
    area: Rect,
    lyrics: &crate::state::CurrentLyrics,
    position_ms: u64,
    focused: bool,
) {
    let lrc = &lyrics.lrc;
    let title = if lyrics.needs_sync {
        " Lyrics · needs sync "
    } else {
        " Lyrics "
    };
    let block = super::pane_block(title, focused);
    let inner = block.inner(area);
    f.render_widget(block, area);
    let current = lrc.line_at(position_ms);
    let highlighted = current.filter(|_| !lyrics.needs_sync);
    let middle = i64::from(inner.height / 2);
    let first = current.unwrap_or(0) as i64 - middle;
    let lines = (0..i64::from(inner.height)).map(|row| {
        let i = first + row;
        let Some(l) = usize::try_from(i).ok().and_then(|i| lrc.lines().get(i)) else {
            return Line::default();
        };
        if Some(i as usize) == highlighted {
            let text = if l.text.is_empty() { "♪" } else { &l.text };
            Line::styled(text.to_string(), Style::new().fg(Color::Yellow).bold())
        } else {
            Line::from(l.text.clone()).dim()
        }
    });
    let p = Paragraph::new(lines.collect::<Vec<_>>()).alignment(Alignment::Center);
    f.render_widget(p, inner);
}

/// Boombox: display window and equalizer + volume panel side by side, keys below.
fn draw_full(f: &mut Frame, area: Rect, app: &App, status: &Status) {
    let [upper, keys] = Layout::vertical([Constraint::Min(0), Constraint::Length(3)]).areas(area);
    let [display, _, panel, _] = Layout::horizontal([
        Constraint::Min(0),
        Constraint::Length(1),
        Constraint::Length(PANEL_WIDTH),
        Constraint::Length(1),
    ])
    .areas(upper);

    let window = super::block().border_style(Style::new().fg(Color::DarkGray));
    let inner = window.inner(display);
    f.render_widget(window, display);
    let [title, sub, _, gauge] = Layout::vertical([Constraint::Length(1); 4]).areas(inner);
    f.render_widget(title_line(app, status, title.width), title);
    if let Some(s) = app.store.current_song() {
        f.render_widget(Line::from(format!("   {}", artist_album(s))).dim(), sub);
    }
    draw_progress(f, gauge, app, status);

    let [_, eq, _, vol, steps] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(2),
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Length(1),
    ])
    .areas(panel);
    if app.store.current_song().is_some() {
        // The real spectrum (S4); the fake animation for a daemon without one (S9).
        let lines = if app.store.spectrum.unsupported {
            anim::equalizer(eq.width, eq.height, status.state, app.anim_time())
        } else {
            let bands = app.store.spectrum.levels(app.now);
            super::spectrum::equalizer(&bands, eq.width, eq.height, status.state)
        };
        f.render_widget(Paragraph::new(lines), eq);
    }
    f.render_widget(led_volume(status.volume), vol);
    f.render_widget(volume_steps(status.volume), steps);
    // `VOL ` is 4 cells; `−` sits under the first segment, `+` under the last.
    let bar = Rect::new(vol.x + 4, vol.y, SEGMENTS as u16, 1).intersection(vol);
    app.hits.push(bar, Hit::Volume);
    let step = |dx| Rect::new(steps.x + dx, steps.y, 1, 1).intersection(steps);
    app.hits.push(step(4), Hit::VolumeStep(-1));
    app.hits.push(step(3 + SEGMENTS as u16), Hit::VolumeStep(1));

    let row: [Rect; 6] = Layout::horizontal([Constraint::Length(KEY_WIDTH); 6])
        .spacing(1)
        .flex(Flex::Center)
        .areas(keys);
    for (b, r) in Button::ALL.into_iter().zip(row) {
        draw_key(f, r, b, pressed(app, status, b));
        app.hits.push(r, Hit::Button(b));
    }
}

/// Short terminals: title (+ 1-row equalizer), artist, progress, one-line buttons.
fn draw_compact(f: &mut Frame, area: Rect, app: &App, status: &Status) {
    let [title, sub, gauge, buttons] = Layout::vertical([Constraint::Length(1); 4]).areas(area);
    const EQ_WIDTH: u16 = 12;
    let [title, eq] =
        Layout::horizontal([Constraint::Min(0), Constraint::Length(EQ_WIDTH + 1)]).areas(title);
    f.render_widget(title_line(app, status, title.width), title);
    // The compact layout doesn't subscribe to the spectrum (S7): fake animation.
    if app.store.current_song().is_some() {
        let lines = anim::equalizer(EQ_WIDTH, eq.height, status.state, app.anim_time());
        f.render_widget(Paragraph::new(lines), eq);
    }
    if let Some(s) = app.store.current_song() {
        f.render_widget(Line::from(format!("   {}", artist_album(s))).dim(), sub);
    }
    draw_progress(f, gauge, app, status);

    let mut spans = vec![Span::raw(" ")];
    let mut x = buttons.x + 1;
    for b in Button::ALL {
        let key = if b.key() == "space" { "␣" } else { b.key() };
        let style = if pressed(app, status, b) {
            Style::new().bg(b.color()).fg(Color::Black).bold()
        } else {
            Style::new().bg(Color::DarkGray).fg(Color::White)
        };
        let span = Span::styled(format!(" {} {key} ", b.symbol()), style);
        let w = span.width() as u16;
        app.hits.push(
            Rect::new(x, buttons.y, w, 1).intersection(buttons),
            Hit::Button(b),
        );
        x += w + 1;
        spans.push(span);
        spans.push(Span::raw(" "));
    }
    spans.push(Span::raw(format!(" vol {:>3}%", status.volume)));
    f.render_widget(Line::from(spans), buttons);
}

/// Pressed: held by the player state, or flashing after its key was used.
fn pressed(app: &App, status: &Status, b: Button) -> bool {
    b.held(status) || app.flashing(b)
}

/// A tape-deck key: rounded, the key letter in the bottom border. Raised = bold border;
/// pressed = lit face, dim border.
fn draw_key(f: &mut Frame, area: Rect, b: Button, pressed: bool) {
    let (border, face) = if pressed {
        (
            Style::new().fg(Color::DarkGray),
            Style::new().bg(b.color()).fg(Color::Black).bold(),
        )
    } else {
        (Style::new().bold(), Style::new().bold())
    };
    // Pad short labels; `space` goes unpadded so a bit of border shows on each side.
    let label = match b.key() {
        k if k.len() < 5 => format!(" {k} "),
        k => k.to_string(),
    };
    let block = super::block()
        .border_style(border)
        .title_bottom(Line::from(label).centered())
        .title_style(Style::new().dim());
    let inner = block.inner(area);
    f.render_widget(block, area);
    f.render_widget(Paragraph::new(b.symbol()).centered().style(face), inner);
}

/// Icon (pulsing / blinking) and the title, scrolling while playing.
fn title_line(app: &App, status: &Status, width: u16) -> Line<'static> {
    let (icon, color) = state_icon(status.state);
    let t = app.anim_time();
    let mut icon_style = Style::new().fg(color).bold();
    if !anim::icon_bright(status.state, t) {
        icon_style = icon_style.dim();
    }
    let name = app
        .store
        .current_song()
        .map_or("nothing playing", |s| s.title.as_str());
    let room = usize::from(width.saturating_sub(4));
    let playing = status.state == PlaybackState::Playing;
    Line::from(vec![
        Span::styled(format!(" {icon} "), icon_style),
        Span::raw(anim::marquee(name, room, playing, t)).bold(),
    ])
}

fn state_icon(state: PlaybackState) -> (&'static str, Color) {
    match state {
        PlaybackState::Playing => ("▶", Color::Green),
        PlaybackState::Paused => ("⏸", Color::Yellow),
        PlaybackState::Stopped => ("■", Color::DarkGray),
    }
}

/// ` ━━━●──── 1:23 / 4:56` over `area` (one row); the bar is a click target.
fn draw_progress(f: &mut Frame, area: Rect, app: &App, status: &Status) {
    let (line, bar) = progress_line(app, status, area.width);
    f.render_widget(line, area);
    app.hits.push(
        Rect::new(area.x + 1, area.y, bar, 1).intersection(area),
        Hit::Progress,
    );
}

/// The progress line, `width` cells, and the bar's width (it starts after one space).
fn progress_line(app: &App, status: &Status, width: u16) -> (Line<'static>, u16) {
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
    let bar_width = width
        .saturating_sub(label.chars().count() as u16 + 1)
        .saturating_sub(1);
    let mut spans = vec![Span::raw(" ")];
    spans.extend(progress_bar(bar_width, ratio, state_icon(status.state).1));
    spans.push(Span::raw(label));
    (Line::from(spans), bar_width)
}

/// `VOL ■■■■■■■■■■■■■□□□□□□□`: one segment per 5 %, green → yellow → red.
fn led_volume(volume: u8) -> Line<'static> {
    let lit = usize::from(volume.min(100)).div_ceil(5);
    let mut spans = vec![Span::raw("VOL ").bold()];
    spans.extend((0..SEGMENTS).map(|i| {
        if i < lit {
            Span::styled("■", Style::new().fg(led_color(i)))
        } else {
            Span::styled("□", Style::new().fg(Color::DarkGray))
        }
    }));
    Line::from(spans)
}

fn led_color(segment: usize) -> Color {
    match segment {
        0..12 => Color::Green,
        12..16 => Color::Yellow,
        _ => Color::Red,
    }
}

/// `−` under the first segment, `+` under the last, the percentage between.
fn volume_steps(volume: u8) -> Line<'static> {
    let pct = format!("{volume}%");
    Line::from(vec![
        Span::raw("    "),
        Span::raw("−").bold(),
        Span::raw(format!("{pct:^w$}", w = SEGMENTS - 2)),
        Span::raw("+").bold(),
    ])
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
    app.hits.push(area, Hit::Pane(Pane::Queue));
    let title = format!(" Queue ({}) ", queue.songs.len());
    let block = super::pane_block(title, app.focused(Pane::Queue));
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
    let rows = super::block().inner(area);
    f.render_stateful_widget(list, area, &mut state);
    qv.offset.set(state.offset());
    let first = state.offset();
    app.hits.push(
        rows,
        Hit::List {
            list: ListId::Queue,
            first,
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::KeyModifiers;
    use ratatui::style::Modifier;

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
    fn led_volume_lights_segments_by_5_percent() {
        let text = |v| led_volume(v).to_string();
        assert_eq!(text(0), format!("VOL {}", "□".repeat(20)));
        assert_eq!(text(65), format!("VOL {}{}", "■".repeat(13), "□".repeat(7)));
        assert_eq!(text(100), format!("VOL {}", "■".repeat(20)));
        // Any volume above a step lights its segment.
        assert_eq!(text(1).matches('■').count(), 1);
        let line = led_volume(100);
        assert_eq!(line.spans[1].style.fg, Some(Color::Green));
        assert_eq!(line.spans[13].style.fg, Some(Color::Yellow));
        assert_eq!(line.spans[20].style.fg, Some(Color::Red));
        // `−` and `+` line up with the first and last segment.
        let steps = volume_steps(65).to_string();
        assert_eq!(steps.chars().position(|c| c == '−'), Some(4));
        assert_eq!(steps.chars().position(|c| c == '+'), Some(23));
        assert!(steps.contains("65%"));
    }

    #[test]
    fn keys_draw_raised_or_pressed() {
        let mut t = ratatui::Terminal::new(ratatui::backend::TestBackend::new(20, 3)).unwrap();
        t.draw(|f| {
            draw_key(f, Rect::new(0, 0, 9, 3), Button::Play, false);
            draw_key(f, Rect::new(10, 0, 9, 3), Button::Pause, true);
        })
        .unwrap();
        let buf = t.backend().buffer();
        let row = |y| (0..20).map(|x| buf[(x, y)].symbol()).collect::<String>();
        assert_eq!(row(0), "╭───────╮ ╭───────╮ ");
        assert_eq!(row(2), "╰─space─╯ ╰─space─╯ ");
        // Raised: bold border, plain face.
        assert!(buf[(0, 0)].modifier.contains(Modifier::BOLD));
        assert_eq!(buf[(4, 1)].symbol(), "▶");
        assert_eq!(buf[(4, 1)].bg, Color::Reset);
        // Pressed: lit face, dim border.
        assert!(!buf[(10, 0)].modifier.contains(Modifier::BOLD));
        assert_eq!(buf[(10, 0)].fg, Color::DarkGray);
        assert_eq!(buf[(14, 1)].symbol(), "⏸");
        assert_eq!(buf[(11, 1)].bg, Color::Yellow);
    }

    #[test]
    fn compact_on_short_or_narrow_areas() {
        assert!(!compact(Rect::new(0, 0, 80, 20)));
        assert!(compact(Rect::new(0, 0, 80, 19)));
        assert!(compact(Rect::new(0, 0, 61, 40)));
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
