//! Now playing (display window, equalizer, LED volume, tape-deck keys) above the lyrics
//! pane and the queue pane (`queue.rs`), side by side (or stacked when narrow); the
//! compact layout shows the queue only.

use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Flex, Layout, Rect};
use ratatui::style::{Color, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use yamp_proto::{PlaybackState, Song, Status};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use super::{Action, anim, fmt_ms};
use crate::app::{App, Pane};
use crate::mouse::{Hit, ListId};
use crate::route::{Binding, Ctx, Flow, KeyLayer, KeyPat, Phase, lookup};
use crate::state::{CurrentLyrics, LyricsBody};

/// The output-device popup (`o`, spec 024 `Modal(Output)`). It takes every key.
#[derive(Debug, Default)]
pub struct OutputPicker {
    /// Selected row of [`output_choices`].
    pub cursor: usize,
}

/// The popup's rows: the system default (`None`), then the daemon's devices.
pub fn output_choices(audio: &yamp_proto::AudioStatus) -> Vec<Option<String>> {
    std::iter::once(None)
        .chain(audio.devices.iter().cloned().map(Some))
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutputKey {
    Up,
    Down,
    Apply,
    Cancel,
}

/// The output popup's table (help section `Output`).
pub const OUTPUT_KEYS: &[Binding<OutputKey>] = &[
    Binding {
        pats: &[
            (KeyPat::any(KeyCode::Up), OutputKey::Up),
            (KeyPat::any(KeyCode::Down), OutputKey::Down),
        ],
        keys: "↑↓",
        help: "select an output",
        bar: None,
    },
    Binding {
        pats: &[(KeyPat::any(KeyCode::Enter), OutputKey::Apply)],
        keys: "⏎",
        help: "apply the selection",
        bar: Some("apply"),
    },
    Binding {
        pats: &[(KeyPat::any(KeyCode::Esc), OutputKey::Cancel)],
        keys: "Esc",
        help: "cancel",
        bar: Some("cancel"),
    },
];

impl KeyLayer for OutputPicker {
    fn on_key(&mut self, key: KeyEvent, phase: Phase, ctx: &mut Ctx) -> Flow<Action> {
        if phase == Phase::Capture {
            return Flow::Pass;
        }
        let choices = output_choices(&ctx.store.audio);
        let Some(k) = lookup(&[OUTPUT_KEYS], key, phase) else {
            return Flow::Block;
        };
        Flow::Handled(match k {
            OutputKey::Cancel => Action::CloseModal,
            OutputKey::Up => {
                self.cursor = self.cursor.saturating_sub(1);
                Action::Redraw
            }
            OutputKey::Down => {
                self.cursor = (self.cursor + 1).min(choices.len() - 1);
                Action::Redraw
            }
            OutputKey::Apply => match choices.get(self.cursor) {
                Some(name) => Action::SetOutput(name.clone()),
                None => return Flow::Block,
            },
        })
    }
}

/// The lyrics pane's scroll state (plain lyrics only; timed lyrics roll by themselves).
#[derive(Debug, Default)]
pub struct LyricsPane {
    /// First shown line of plain lyrics (reset when lyrics arrive).
    pub scroll: usize,
    /// Text rows at the last draw (scroll limit and page size).
    pub rows: std::cell::Cell<usize>,
}

impl LyricsPane {
    /// Scrolls plain lyrics by `by` lines, clamped so the last line stays at the bottom.
    /// False when `lyrics` aren't plain.
    pub fn scroll_by(&mut self, lyrics: Option<&CurrentLyrics>, by: isize) -> bool {
        let Some(LyricsBody::Plain(lines)) = lyrics.map(|l| &l.body) else {
            return false;
        };
        let max = lines.len().saturating_sub(self.rows.get());
        self.scroll = self.scroll.saturating_add_signed(by).min(max);
        true
    }
}

/// The lyrics pane's keys (plain lyrics only).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LyricsKey {
    Up,
    Down,
    PageUp,
    PageDown,
    Top,
    Bottom,
}

/// The lyrics pane's table (help section `Now playing`, before Main's `o`).
pub const LYRICS_KEYS: &[Binding<LyricsKey>] = &[
    Binding {
        pats: &[
            (KeyPat::plain(KeyCode::Up), LyricsKey::Up),
            (KeyPat::plain(KeyCode::Down), LyricsKey::Down),
            (KeyPat::plain(KeyCode::PageUp), LyricsKey::PageUp),
            (KeyPat::plain(KeyCode::PageDown), LyricsKey::PageDown),
        ],
        keys: "↑↓  PgUp PgDn",
        help: "plain lyrics: scroll",
        bar: Some("scroll"),
    },
    Binding {
        pats: &[
            (KeyPat::plain(KeyCode::Char('g')), LyricsKey::Top),
            (KeyPat::plain(KeyCode::Home), LyricsKey::Top),
            (KeyPat::plain(KeyCode::Char('G')), LyricsKey::Bottom),
            (KeyPat::plain(KeyCode::End), LyricsKey::Bottom),
        ],
        keys: "g G",
        help: "plain lyrics: top / bottom",
        bar: None,
    },
];

/// The lyrics pane (spec 024 `Pane(Lyrics)`): plain lyrics scroll (`↑↓`, `PgUp`/`PgDn`,
/// `g`/`G`, `Home`/`End`).
impl KeyLayer for LyricsPane {
    fn on_key(&mut self, key: KeyEvent, phase: Phase, ctx: &mut Ctx) -> Flow<Action> {
        let lyrics = ctx.store.lyrics.as_ref();
        if phase == Phase::Capture
            || !matches!(lyrics.map(|l| &l.body), Some(LyricsBody::Plain(_)))
            || key
                .modifiers
                .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
        {
            return Flow::Pass;
        }
        let page = self.rows.get().max(1) as isize;
        let by = match key.code {
            KeyCode::Up => -1,
            KeyCode::Down => 1,
            KeyCode::PageUp => -page,
            KeyCode::PageDown => page,
            KeyCode::Char('g') | KeyCode::Home => isize::MIN / 2,
            KeyCode::Char('G') | KeyCode::End => isize::MAX / 2,
            _ => return Flow::Pass,
        };
        self.scroll_by(lyrics, by);
        Flow::Handled(Action::Redraw)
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
/// Minimum useful width for the one-row Library mini-player spectrum.
const MINI_SPECTRUM_MIN_WIDTH: u16 = 8;
const MINI_TITLE_MIN_WIDTH: u16 = 18;
const MINI_PROGRESS_MIN_WIDTH: u16 = 15;
const MINI_BUTTONS_WIDTH: u16 = 19;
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

/// Width of the optional Library mini-player spectrum slot, or zero when the row
/// cannot keep the title, progress/time and volume useful.
pub fn mini_spectrum_width(area_width: u16) -> u16 {
    let available = area_width.saturating_sub(MINI_BUTTONS_WIDTH + 10);
    let extra = available.saturating_sub(MINI_TITLE_MIN_WIDTH + MINI_PROGRESS_MIN_WIDTH);
    if extra < MINI_SPECTRUM_MIN_WIDTH {
        0
    } else {
        extra.min(16)
    }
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
    if compact(area) {
        super::queue::draw(f, queue, app);
        return;
    }
    let [lyrics_area, queue] = if area.width >= LYRICS_SIDE_MIN_WIDTH {
        Layout::horizontal([Constraint::Percentage(50); 2]).areas(queue)
    } else {
        Layout::vertical([Constraint::Percentage(33), Constraint::Min(0)]).areas(queue)
    };
    draw_lyrics(f, lyrics_area, app);
    super::queue::draw(f, queue, app);
}

/// Output picker shared by the Now playing shortcut and the Settings output choice.
pub fn draw_output_popup(f: &mut Frame, area: Rect, app: &App) {
    let rows = app.store.audio.devices.len() + 1;
    let width = app
        .store
        .audio
        .devices
        .iter()
        .map(|d| d.len())
        .max()
        .unwrap_or(7)
        .max(7) as u16
        + 8;
    let height = rows as u16 + 2;
    let [popup] = Layout::horizontal([Constraint::Length(width)])
        .flex(Flex::Center)
        .areas(area);
    let [popup] = Layout::vertical([Constraint::Length(height)])
        .flex(Flex::Center)
        .areas(popup);
    let inner = super::floating(f, area, popup, " Output device (Esc cancels) ");
    let requested = app.store.audio.requested.as_deref();
    let lines = std::iter::once(("default".to_string(), requested.is_none()))
        .chain(
            app.store
                .audio
                .devices
                .iter()
                .map(|d| (d.clone(), requested == Some(d.as_str()))),
        )
        .enumerate()
        .map(|(i, (name, selected))| {
            let marker = if selected { " · requested" } else { "" };
            let line = Line::from(format!("{}{}", name, marker));
            if i == app.output.cursor {
                line.reversed()
            } else {
                line
            }
        })
        .collect::<Vec<_>>();
    let list = Rect {
        height: inner.height.min(rows as u16),
        ..inner
    };
    app.hits.push(
        list,
        crate::mouse::Hit::List {
            list: crate::mouse::ListId::AudioDevices,
            first: 0,
        },
    );
    f.render_widget(Paragraph::new(lines), inner);
}

/// The lyrics pane (S1): timed lyrics roll (L9: the current line highlighted in the middle
/// row; before the first stamp the first line sits there, not highlighted; lyrics that need
/// sync roll with no line highlighted), plain lyrics are static text scrolled from
/// `LyricsPane::scroll`, none → `no lyrics`.
fn draw_lyrics(f: &mut Frame, area: Rect, app: &App) {
    app.hits.push(area, Hit::Pane(Pane::Lyrics));
    let lyrics = app.store.lyrics.as_ref();
    let title = if lyrics.is_some_and(|l| l.needs_sync) {
        " Lyrics · needs sync "
    } else {
        " Lyrics "
    };
    let block = super::pane_block(title, app.focused(Pane::Lyrics));
    let inner = block.inner(area);
    f.render_widget(block, area);
    app.lyrics_pane.rows.set(usize::from(inner.height));
    let lines: Vec<Line> = match lyrics.map(|l| (&l.body, l.needs_sync)) {
        None => {
            let [mid] = Layout::vertical([Constraint::Length(1)])
                .flex(Flex::Center)
                .areas(inner);
            f.render_widget(Paragraph::new("no lyrics").centered().dim(), mid);
            return;
        }
        Some((LyricsBody::Plain(text), _)) => {
            app.hits.push(
                inner,
                Hit::List {
                    list: ListId::Lyrics,
                    first: 0,
                },
            );
            let max = text.len().saturating_sub(usize::from(inner.height));
            text.iter()
                .skip(app.lyrics_pane.scroll.min(max))
                .take(usize::from(inner.height))
                .map(|l| Line::raw(l.clone()))
                .collect()
        }
        Some((LyricsBody::Timed(lrc), needs_sync)) => {
            let current = lrc.line_at(app.store.position_now(app.now));
            let highlighted = current.filter(|_| !needs_sync);
            let middle = i64::from(inner.height / 2);
            let first = current.unwrap_or(0) as i64 - middle;
            (0..i64::from(inner.height))
                .map(|row| {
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
                })
                .collect()
        }
    };
    f.render_widget(Paragraph::new(lines).alignment(Alignment::Center), inner);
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

/// The mini player (spec 011 S2), one row: transport symbols (each a `Hit::Button`), state
/// icon, `title — artist` (scrolling while playing), progress bar (a `Hit::Progress`) with
/// the time, volume.
pub fn draw_mini(f: &mut Frame, area: Rect, app: &App) {
    let Some(status) = &app.store.status else {
        return;
    };
    if area.is_empty() {
        return;
    }
    // ` ⏮  ⏹  ▶  ⏸  ⏭  ↻ ` : 3 cells per symbol, room for symbols drawn wide.
    const BUTTON: u16 = 3;
    let buttons_width = BUTTON * Button::ALL.len() as u16 + 1;
    let volume = format!(" vol {:>3}% ", status.volume);
    let spectrum_width = mini_spectrum_width(area.width);
    let (buttons, rest, spectrum, vol) = if spectrum_width > 0 {
        let [buttons, rest, spectrum, vol] = Layout::horizontal([
            Constraint::Length(buttons_width),
            Constraint::Min(0),
            Constraint::Length(spectrum_width),
            Constraint::Length(volume.chars().count() as u16),
        ])
        .areas(area);
        (buttons, rest, Some(spectrum), vol)
    } else {
        let [buttons, rest, vol] = Layout::horizontal([
            Constraint::Length(buttons_width),
            Constraint::Min(0),
            Constraint::Length(volume.chars().count() as u16),
        ])
        .areas(area);
        (buttons, rest, None, vol)
    };
    for (i, b) in Button::ALL.into_iter().enumerate() {
        let cell =
            Rect::new(buttons.x + 1 + BUTTON * i as u16, area.y, BUTTON, 1).intersection(buttons);
        let style = if pressed(app, status, b) {
            Style::new().fg(b.color()).bold()
        } else {
            Style::new().dim()
        };
        f.render_widget(Line::styled(format!(" {}", b.symbol()), style), cell);
        app.hits.push(cell, Hit::Button(b));
    }
    f.render_widget(Line::raw(volume).dim(), vol);
    let [title, progress] =
        Layout::horizontal([Constraint::Percentage(50), Constraint::Percentage(50)]).areas(rest);
    let (icon, color) = state_icon(status.state);
    let name = app.store.current_song().map_or_else(
        || "nothing playing".to_string(),
        |s| match &s.artist {
            Some(a) => format!("{} — {a}", s.title),
            None => s.title.clone(),
        },
    );
    let room = usize::from(title.width.saturating_sub(3));
    let playing = status.state == PlaybackState::Playing;
    f.render_widget(
        Line::from(vec![
            Span::styled(format!(" {icon} "), Style::new().fg(color).bold()),
            Span::raw(anim::marquee(&name, room, playing, app.anim_time())).bold(),
        ]),
        title,
    );
    if let Some(spectrum) = spectrum
        && app.store.current_song().is_some()
    {
        let lines = if app.store.spectrum.unsupported {
            anim::equalizer(spectrum.width, 1, status.state, app.anim_time())
        } else {
            let bands = app.store.spectrum.levels(app.now);
            super::spectrum::equalizer(&bands, spectrum.width, 1, status.state)
        };
        f.render_widget(Paragraph::new(lines), spectrum);
    }
    draw_progress(f, progress, app, status);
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

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::style::Modifier;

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
    fn mini_spectrum_only_uses_extra_room() {
        assert_eq!(mini_spectrum_width(69), 0);
        assert_eq!(mini_spectrum_width(70), 8);
        assert_eq!(mini_spectrum_width(120), 16);
    }
}
