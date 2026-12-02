//! Rendering. Views only read the [`App`]; all changes go through the app's handlers.

mod anim;
pub mod download;
pub mod finder;
mod help;
mod input;
pub mod library;
pub mod logs;
pub mod meta_form;
pub mod now_playing;
pub mod quit;
pub mod search;
pub mod song;
mod spectrum;

use ratatui::Frame;
use ratatui::buffer::Buffer;
use ratatui::layout::{Constraint, Layout, Margin, Rect};
use ratatui::style::{Color, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Clear, Paragraph};

use yamp_proto::{Method, SongId};

use crate::app::{App, Modal, Pane, View};
use crate::mouse::Hit;
use crate::notice::Level;
use crate::state::Conn;

/// What the app must do after a view handled a key.
#[derive(Debug, PartialEq)]
pub enum Action {
    /// Not a view key: try the global keymap.
    Ignored,
    Redraw,
    /// The view's data must be fetched again (filter or page changed).
    Fetch,
    /// Send a command (errors go to the status bar).
    Command(Method),
    /// Show this song in the song view.
    Open(SongId),
    /// Edit the song view's lyrics in `$EDITOR`.
    EditLyrics,
    /// Send `library.update_song`; the reply says whether the file was written.
    EditSong(Method),
    /// Send `library.fetch_lyrics` for this song; the reply goes to the status bar.
    FetchLyrics(SongId),
    /// Send `library.mark_lyrics_synced` for this song; the reply goes to the status bar.
    MarkLyricsSynced(SongId),
    /// Send `library.reset_plays` for this song; the reply goes to the status bar.
    ResetPlays(SongId),
    /// Show a message in the status bar.
    Notice(Level, String),
    /// Send a command, then show `info` in the status bar; `close` closes the top popup
    /// (the finder's picks).
    Pick {
        method: Method,
        info: Option<String>,
        close: bool,
    },
}

pub fn draw(f: &mut Frame, app: &App) {
    app.hits.clear();
    let [nav, main, bar] = Layout::vertical([
        Constraint::Length(3),
        Constraint::Min(0),
        Constraint::Length(1),
    ])
    .areas(f.area());
    draw_nav(f, nav, app);
    app.main_area.set(main);
    if app.store.status.is_none() {
        f.render_widget(Paragraph::new("waiting for the daemon…").dim(), main);
    } else {
        match app.view {
            View::NowPlaying => now_playing::draw(f, main, app),
            View::Library => {
                app.library
                    .draw(f, main, &app.hits, app.focused(Pane::Library));
            }
            View::Download => {
                let focused = app.focused(Pane::Jobs);
                app.downloads.draw(f, main, &app.store, &app.hits, focused);
            }
            View::Logs => app.logs.draw(f, main, &app.hits, app.focused(Pane::Logs)),
        }
        for (i, modal) in app.modals.iter().enumerate() {
            app.hits.set_layer(i + 1);
            match modal {
                Modal::Song => {
                    let inner = popup(f, main, " Song (Esc closes) ");
                    app.song.draw(f, inner, &app.hits);
                }
                Modal::Search => {
                    let inner = popup(f, main, " Search (Esc closes) ");
                    app.search.draw(f, inner, &app.hits);
                }
                Modal::Finder => {
                    let inner = popup(f, main, " Find (Esc closes) ");
                    app.finder.draw(f, inner, &app.hits);
                }
            }
        }
    }
    draw_status_bar(f, bar, app);
    if app.help {
        help::draw(f, main);
    }
}

/// The body rows of a bordered table with a one-line header drawn in `area`.
pub fn table_rows(area: Rect) -> Rect {
    let inner = block().inner(area);
    Rect {
        y: inner.y + 1,
        height: inner.height.saturating_sub(1),
        ..inner
    }
}

/// A bordered block with rounded corners: the one border style of the TUI.
pub fn block() -> Block<'static> {
    Block::bordered().border_type(BorderType::Rounded)
}

/// A pane's bordered block (F1): bold accent border and title when `focused`, dim when
/// not (popups take the focus, so no pane is focused under one).
pub fn pane_block<'a>(title: impl Into<Line<'a>>, focused: bool) -> Block<'a> {
    let b = block().title(title);
    if focused {
        let accent = Style::new().fg(Color::Cyan).bold();
        b.border_style(accent).title_style(accent)
    } else {
        b.border_style(Style::new().dim())
    }
}

/// Clears a box over `area` (2-cell margin left/right, 1 top/bottom), draws it as a
/// floating box (see [`floating`]) and returns the inside.
fn popup(f: &mut Frame, area: Rect, title: &str) -> Rect {
    floating(f, area.inner(Margin::new(2, 1)), title)
}

/// Draws a box over `r` that floats above the view: a shadow (see [`shadow`]), then the
/// cleared box with an accent title. Returns the inside.
fn floating(f: &mut Frame, r: Rect, title: &str) -> Rect {
    shadow(f.buffer_mut(), r);
    let block = block()
        .title(title.to_string())
        .title_style(Style::new().fg(Color::Cyan).bold());
    let inner = block.inner(r);
    f.render_widget(Clear, r);
    f.render_widget(block, r);
    inner
}

/// Shades the cells a shadow of `r` covers: 2 columns to the right (cells are tall) and
/// 1 row below, offset by one row / two columns, clipped to the buffer. The text behind
/// stays readable.
fn shadow(buf: &mut Buffer, r: Rect) {
    let style = Style::new()
        .fg(Color::Indexed(242))
        .bg(Color::Indexed(234))
        .not_bold();
    let right = Rect::new(r.right(), r.y + 1, 2, r.height.saturating_sub(1));
    let below = Rect::new(r.x + 2, r.bottom(), r.width, 1);
    for area in [right, below] {
        buf.set_style(area.intersection(buf.area), style);
    }
}

/// The nav pane (N1, N2): a box titled `yamp` (green connected, yellow connecting, red
/// disconnected, with the retry text on the right) holding the section buttons.
fn draw_nav(f: &mut Frame, area: Rect, app: &App) {
    let (color, state) = match &app.store.conn {
        Conn::Connected => (Color::Green, None),
        Conn::Connecting => (Color::Yellow, Some("connecting…".to_string())),
        Conn::Disconnected { retry_in, .. } => (
            Color::Red,
            Some(format!(
                "disconnected · retry in {}s",
                retry_in.as_secs_f32().ceil() as u64
            )),
        ),
    };
    let mut block = block().title(Line::from(Span::styled(
        " yamp ",
        Style::new().fg(color).bold(),
    )));
    if let Some(state) = state {
        block = block.title(
            Line::from(Span::styled(format!(" {state} "), Style::new().fg(color))).right_aligned(),
        );
    }
    let inner = block.inner(area);
    f.render_widget(block, area);
    let playing = app
        .store
        .status
        .as_ref()
        .is_some_and(|s| s.state == yamp_proto::PlaybackState::Playing);
    let mut spans = Vec::new();
    let mut x = inner.x;
    for (i, v) in View::ALL.iter().enumerate() {
        if i > 0 {
            spans.push(Span::raw("│").dim());
            x = x.saturating_add(1);
        }
        let label = match v {
            View::NowPlaying if playing => format!(" {} ♪ ", v.title()),
            _ => format!(" {} ", v.title()),
        };
        let w = Span::raw(label.as_str()).width() as u16;
        app.hits.push(
            Rect::new(x, inner.y, w, 1).intersection(inner),
            Hit::Nav(*v),
        );
        x = x.saturating_add(w);
        let style = if *v == app.view {
            Style::new().bold().reversed()
        } else {
            Style::new()
        };
        spans.push(Span::styled(label, style));
    }
    f.render_widget(Paragraph::new(Line::from(spans)), inner);
}

/// The bottom row: the key bar (K1) on the left, the quit prompt or the current message on
/// the right (the message wins; whole key entries are dropped to make room).
fn draw_status_bar(f: &mut Frame, area: Rect, app: &App) {
    let message = if let Some(q) = app.quit_prompt.text() {
        Some(Span::styled(q, Style::new().fg(Color::Yellow).bold()))
    } else {
        app.notice.as_ref().map(|n| {
            let style = match n.level {
                Level::Info => Style::new(),
                Level::Error => Style::new().fg(Color::Red).bold(),
            };
            Span::styled(n.text.clone(), style)
        })
    };
    let message_width = message.as_ref().map_or(0, |m| m.width() + 3);
    let room = (area.width as usize).saturating_sub(message_width + 1);
    draw_key_bar(f, area, app, room);
    if let Some(m) = message {
        let right = Line::from(vec![m, Span::raw(" ")]).right_aligned();
        f.render_widget(Paragraph::new(right), area);
    }
}

/// The key bar (K1): the hinted keys of `App::hint_context`'s `KEYMAP` section, then
/// `? help`, in at most `room` cells from the left. Keys are highlighted; a click on a key
/// presses it, on a label the entry's first key (`Hit::Key`).
fn draw_key_bar(f: &mut Frame, area: Rect, app: &App, room: usize) {
    let key_style = Style::new().fg(Color::Black).bg(Color::Cyan);
    let entries = help::fit(help::bar_entries(app.hint_context()), room);
    let mut spans = vec![Span::raw(" ")];
    let mut x = area.x + 1;
    for (i, (keys, label)) in entries.iter().enumerate() {
        if i > 0 {
            spans.push(Span::raw("  "));
            x += 2;
        }
        let first = keys.iter().find_map(|k| help::parse_key(k));
        for (j, k) in keys.iter().enumerate() {
            if j > 0 {
                spans.push(Span::styled(" ", key_style));
                x += 1;
            }
            let w = Span::raw(*k).width() as u16;
            if let Some(ev) = help::parse_key(k) {
                app.hits.push(Rect::new(x, area.y, w, 1), Hit::Key(ev));
            }
            spans.push(Span::styled(*k, key_style));
            x += w;
        }
        let label = format!(" {label}");
        let w = Span::raw(label.as_str()).width() as u16;
        if let Some(ev) = first {
            app.hits.push(Rect::new(x, area.y, w, 1), Hit::Key(ev));
        }
        spans.push(Span::raw(label));
        x += w;
    }
    f.render_widget(Paragraph::new(Line::from(spans)), area);
}

/// `m:ss` (or `h:mm:ss`).
pub fn fmt_ms(ms: u64) -> String {
    let s = ms / 1000;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

/// Seconds since the Unix epoch.
pub fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

/// How long ago `then` was, at `now` (unix seconds): `now`, `5m`, `3h`, `12d`.
pub fn fmt_ago(then: i64, now: i64) -> String {
    let s = (now - then).max(0);
    match s {
        ..60 => "now".into(),
        60..3600 => format!("{}m", s / 60),
        3600..86_400 => format!("{}h", s / 3600),
        _ => format!("{}d", s / 86_400),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_ages() {
        let now = 1_000_000;
        assert_eq!(fmt_ago(now + 5, now), "now", "clock skew");
        assert_eq!(fmt_ago(now - 59, now), "now");
        assert_eq!(fmt_ago(now - 300, now), "5m");
        assert_eq!(fmt_ago(now - 3 * 3600 - 59, now), "3h");
        assert_eq!(fmt_ago(now - 12 * 86_400, now), "12d");
    }

    #[test]
    fn formats_durations() {
        assert_eq!(fmt_ms(0), "0:00");
        assert_eq!(fmt_ms(65_999), "1:05");
        assert_eq!(fmt_ms(3_725_000), "1:02:05");
    }

    #[test]
    fn shadow_shades_right_and_below_clipped() {
        let mut buf = Buffer::empty(Rect::new(0, 0, 10, 6));
        shadow(&mut buf, Rect::new(1, 1, 6, 3));
        let shaded = |x, y| buf[(x, y)].bg == Color::Indexed(234);
        // Right: columns 7-8, rows 2-3 (not row 1, the offset).
        assert!(!shaded(7, 1));
        assert!(shaded(7, 2) && shaded(8, 3));
        // Below: row 4, columns 3-8.
        assert!(!shaded(2, 4));
        assert!(shaded(3, 4) && shaded(8, 4));
        // The box itself and the rest are untouched.
        assert!(!shaded(4, 2) && !shaded(9, 2) && !shaded(3, 5));
        // A box at the edge doesn't panic.
        shadow(&mut buf, Rect::new(5, 3, 5, 3));
    }
}
