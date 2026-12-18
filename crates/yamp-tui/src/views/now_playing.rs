//! Now playing (display window, equalizer, LED volume, tape-deck keys) above the panes its
//! toggle keys show: the spectrum, the lyrics and the queue (`queue.rs`); the compact
//! layout shows the queue only.

use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Flex, Layout, Rect};
use ratatui::style::{Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use yamp_proto::{EqState, EqTarget, Method, PlaybackState, RecorderState, Song, Status};

use crossterm::event::{KeyCode, KeyEvent};

use super::{Action, anim, fmt_ms};
use crate::app::{App, Pane};
use crate::mouse::{Hit, ListId};
use crate::route::{Binding, Ctx, Flow, KeyLayer, KeyPat, Phase, lookup};
use crate::state::{CurrentLyrics, LyricsBody};
use crate::theme::{Palette, Theme};

/// The output-device popup (`o`, spec 024 `Modal(Output)`). It takes every key.
#[derive(Debug, Default)]
pub struct OutputPicker {
    /// Selected row of [`output_choices`].
    pub cursor: usize,
}

/// The popup's rows as device ids: the system default (`None`), then the daemon's devices.
pub fn output_choices(audio: &yamp_proto::AudioStatus) -> Vec<Option<String>> {
    std::iter::once(None)
        .chain(audio.devices.iter().map(|d| Some(d.id.clone())))
        .collect()
}

/// Row of [`output_choices`] for the requested device: matched by id, or by name for a
/// legacy name-valued `output_device`; `0` (default) when none matches.
pub fn requested_choice(audio: &yamp_proto::AudioStatus) -> usize {
    let Some(req) = audio.requested.as_deref() else {
        return 0;
    };
    audio
        .devices
        .iter()
        .position(|d| d.id == req)
        .or_else(|| audio.devices.iter().position(|d| d.name == req))
        .map_or(0, |i| i + 1)
}

/// What the engine really has open, for status lines.
pub fn active_output_text(active: &yamp_proto::AudioOutput) -> String {
    match active {
        yamp_proto::AudioOutput::Device { name, .. } => name.clone(),
        yamp_proto::AudioOutput::Default { name: Some(name) } => format!("default ({name})"),
        yamp_proto::AudioOutput::Default { name: None } => "default".into(),
        yamp_proto::AudioOutput::Null => "none".into(),
    }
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
        if !matches!(lyrics.map(|l| &l.body), Some(LyricsBody::Plain(_))) {
            return Flow::Pass;
        }
        let Some(k) = lookup(&[LYRICS_KEYS], key, phase) else {
            return Flow::Pass;
        };
        let page = self.rows.get().max(1) as isize;
        let by = match k {
            LyricsKey::Up => -1,
            LyricsKey::Down => 1,
            LyricsKey::PageUp => -page,
            LyricsKey::PageDown => page,
            LyricsKey::Top => isize::MIN / 2,
            LyricsKey::Bottom => isize::MAX / 2,
        };
        self.scroll_by(lyrics, by);
        Flow::Handled(Action::Redraw)
    }
}

/// A key of the player box: transport, loop, and the EQ / loudness switches.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Button {
    Prev,
    Stop,
    Play,
    Pause,
    Next,
    Loop,
    Eq,
    Loud,
    /// Pane toggles (spec 046 D4): held while the pane is shown.
    Spectrum,
    Lyrics,
    Queue,
}

/// A pane under the full Now playing box that its toggle key shows or hides (spec 046 D4).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NowPane {
    Spectrum,
    Lyrics,
    Queue,
}

/// One of the two EQ switch keys (`EQ`, `LOUD`): flipped from the stored EQ state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EqSwitch {
    Eq,
    Loud,
}

impl EqSwitch {
    /// The `eq.set` that flips this switch.
    pub fn toggle(self, eq: &EqState) -> Method {
        match self {
            EqSwitch::Eq => Method::EqSet {
                enabled: Some(!eq.enabled),
                loudness: None,
                genre_presets: None,
            },
            EqSwitch::Loud => Method::EqSet {
                enabled: None,
                loudness: Some(!eq.loudness),
                genre_presets: None,
            },
        }
    }
}

impl From<EqSwitch> for Button {
    fn from(s: EqSwitch) -> Self {
        match s {
            EqSwitch::Eq => Button::Eq,
            EqSwitch::Loud => Button::Loud,
        }
    }
}

impl Button {
    /// The keys of the full player box.
    pub const ALL: [Button; 11] = [
        Button::Prev,
        Button::Stop,
        Button::Play,
        Button::Pause,
        Button::Next,
        Button::Loop,
        Button::Eq,
        Button::Loud,
        Button::Spectrum,
        Button::Lyrics,
        Button::Queue,
    ];
    /// The keys of the compact player box (no pane toggles).
    pub const COMPACT: [Button; 8] = [
        Button::Prev,
        Button::Stop,
        Button::Play,
        Button::Pause,
        Button::Next,
        Button::Loop,
        Button::Eq,
        Button::Loud,
    ];
    /// The keys of the one-row mini player (no EQ switches).
    pub const TRANSPORT: [Button; 6] = [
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
            Button::Eq => "EQ",
            Button::Loud => "LOUD",
            Button::Spectrum => "SPEC",
            Button::Lyrics => "LYRC",
            Button::Queue => "QUEU",
        }
    }

    /// The pane this key shows or hides, if it is a pane toggle.
    pub fn pane(self) -> Option<NowPane> {
        match self {
            Button::Spectrum => Some(NowPane::Spectrum),
            Button::Lyrics => Some(NowPane::Lyrics),
            Button::Queue => Some(NowPane::Queue),
            _ => None,
        }
    }

    /// The keyboard key (shown in the full layout's key face as `␣` for `space`).
    fn key(self) -> &'static str {
        match self {
            Button::Prev => "p",
            Button::Stop => "s",
            Button::Play | Button::Pause => "space",
            Button::Next => "n",
            Button::Loop => "L",
            Button::Eq => "E",
            Button::Loud => "O",
            Button::Spectrum => "1",
            Button::Lyrics => "2",
            Button::Queue => "3",
        }
    }

    /// Held down by the player or EQ state (▶ playing, ⏸ paused, ↻ loop on, EQ on,
    /// LOUD on). Pane toggles are held by the TUI settings instead (see `pressed`).
    pub fn held(self, status: &Status, eq: &EqState) -> bool {
        match self {
            Button::Play => status.state == PlaybackState::Playing,
            Button::Pause => status.state == PlaybackState::Paused,
            Button::Loop => status.loop_on,
            Button::Eq => eq.enabled,
            Button::Loud => eq.loudness,
            _ => false,
        }
    }
}

/// Height of the full player box (P1b); the compact one is [`COMPACT_HEIGHT`].
const FULL_HEIGHT: u16 = 11;
const COMPACT_HEIGHT: u16 = 6;
/// Below this size the player box is compact (one-line buttons).
const FULL_MIN_HEIGHT: u16 = 20;
const FULL_MIN_WIDTH: u16 = 62;
/// Widths of a tape-deck key (spec 046 D5): the widest with a 1-cell gap, then a key that
/// still fits `LOUD O` in its face, then one that fits only `LOUD`.
const KEY_WIDTH: u16 = 8;
const MID_KEY_WIDTH: u16 = 7;
const MIN_KEY_WIDTH: u16 = 5;
/// Rows of a tape-deck key: top edge, face, bottom edge.
pub(crate) const KEY_HEIGHT: u16 = 3;
/// Minimum useful width for the one-row mini-player spectrum.
const MINI_SPECTRUM_MIN_WIDTH: u16 = 8;
const MINI_TITLE_MIN_WIDTH: u16 = 18;
const MINI_PROGRESS_MIN_WIDTH: u16 = 15;
const MINI_BUTTONS_WIDTH: u16 = 19;
/// Volume LED segments, 5 % each.
pub(crate) const SEGMENTS: usize = 20;
/// The right panel: `VOL ` + the segments.
const PANEL_WIDTH: u16 = 4 + SEGMENTS as u16;

/// Narrower than this, the lyrics panel goes above the queue instead of beside it.
const LYRICS_SIDE_MIN_WIDTH: u16 = 80;
/// Minimum height of the Spectrum pane (border, bars and label row) when it shares the room.
const SPECTRUM_MIN_HEIGHT: u16 = 5;

/// Whether the player box uses the compact layout in a main area of this size.
pub fn compact(area: Rect) -> bool {
    area.height < FULL_MIN_HEIGHT || area.width < FULL_MIN_WIDTH
}

/// Width of the optional mini-player spectrum slot, or zero when the row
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
        let inner = app.theme.boxed(f, top, " Now playing ");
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
    let shows = |p| app.settings.shows(p);
    let [spectrum, lyrics, queue] = pane_areas(
        queue,
        shows(NowPane::Spectrum),
        shows(NowPane::Lyrics),
        shows(NowPane::Queue),
    );
    if let Some(a) = spectrum {
        draw_spectrum(f, a, app);
    }
    if let Some(a) = lyrics {
        draw_lyrics(f, a, app);
    }
    if let Some(a) = queue {
        super::queue::draw(f, a, app);
    }
}

/// The areas of the shown panes under the full box (spec 046 D4), `[spectrum, lyrics,
/// queue]`: the spectrum on top, full width, 40 % of `area` (at least
/// [`SPECTRUM_MIN_HEIGHT`] rows), all of it when alone; then lyrics | queue 50/50, stacked
/// (lyrics 33 % on top) under [`LYRICS_SIDE_MIN_WIDTH`] columns, or one of them alone.
fn pane_areas(area: Rect, spectrum: bool, lyrics: bool, queue: bool) -> [Option<Rect>; 3] {
    let (spectrum, rest) = match (spectrum, lyrics || queue) {
        (false, _) => (None, area),
        (true, false) => (Some(area), Rect::default()),
        (true, true) => {
            let h = (area.height * 2 / 5)
                .max(SPECTRUM_MIN_HEIGHT)
                .min(area.height);
            let [top, rest] =
                Layout::vertical([Constraint::Length(h), Constraint::Min(0)]).areas(area);
            (Some(top), rest)
        }
    };
    let (lyrics, queue) = match (lyrics, queue) {
        (true, true) => {
            let [l, q] = if area.width >= LYRICS_SIDE_MIN_WIDTH {
                Layout::horizontal([Constraint::Percentage(50); 2]).areas(rest)
            } else {
                Layout::vertical([Constraint::Percentage(33), Constraint::Min(0)]).areas(rest)
            };
            (Some(l), Some(q))
        }
        (true, false) => (Some(rest), None),
        (false, true) => (None, Some(rest)),
        (false, false) => (None, None),
    };
    [spectrum, lyrics, queue]
}

/// The Spectrum pane (spec 046 D4): braille bars and frequency labels, no response curve;
/// no bars (with the reason in the title) when there are no real bars.
fn draw_spectrum(f: &mut Frame, area: Rect, app: &App) {
    let state = app
        .store
        .status
        .as_ref()
        .map_or(PlaybackState::Stopped, |s| s.state);
    let note = super::eq::spectrum_note(app.store.spectrum.unsupported, state);
    let title = note.map_or_else(|| " Spectrum ".to_owned(), |n| format!(" Spectrum · {n} "));
    // Not focusable: always the unfocused border.
    let inner = app.theme.pane(f, area, title, false);
    if inner.height < 2 {
        return;
    }
    let [bars, labels] = super::eq::bar_areas(inner);
    let shown = note.map_or(state, |_| PlaybackState::Stopped);
    super::eq::draw_bars(f, bars, app, shown);
    super::eq::draw_labels(f, labels, app);
}

/// Output picker shared by the Now playing shortcut and the Settings output choice.
pub fn draw_output_popup(f: &mut Frame, area: Rect, app: &App) {
    let rows = app.store.audio.devices.len() + 1;
    let width = app
        .store
        .audio
        .devices
        .iter()
        .map(|d| d.name.chars().count())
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
    let inner = app
        .theme
        .floating(f, area, popup, " Output device (Esc cancels) ");
    let requested = requested_choice(&app.store.audio);
    let lines = std::iter::once("default".to_string())
        .chain(app.store.audio.devices.iter().map(|d| d.name.clone()))
        .enumerate()
        .map(|(i, name)| {
            let marker = if i == requested { " · requested" } else { "" };
            let line = Line::from(format!("{}{}", name, marker));
            if i == app.output.cursor {
                line.patch_style(app.theme.cursor(true))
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
    let inner = app.theme.pane(f, area, title, app.focused(Pane::Lyrics));
    app.lyrics_pane.rows.set(usize::from(inner.height));
    let p = app.theme.palette;
    let lines: Vec<Line> = match lyrics.map(|l| (&l.body, l.needs_sync)) {
        None => {
            let [mid] = Layout::vertical([Constraint::Length(1)])
                .flex(Flex::Center)
                .areas(inner);
            let none = Paragraph::new("no lyrics").centered().style(p.dim);
            f.render_widget(none, mid);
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
                        Line::styled(text.to_string(), p.highlight.bold())
                    } else {
                        Line::styled(l.text.clone(), p.dim)
                    }
                })
                .collect()
        }
    };
    f.render_widget(Paragraph::new(lines).alignment(Alignment::Center), inner);
}

/// Boombox: display window and equalizer + volume panel side by side, keys below.
fn draw_full(f: &mut Frame, area: Rect, app: &App, status: &Status) {
    let [upper, keys] =
        Layout::vertical([Constraint::Min(0), Constraint::Length(KEY_HEIGHT)]).areas(area);
    let [display, _, panel, _] = Layout::horizontal([
        Constraint::Min(0),
        Constraint::Length(1),
        Constraint::Length(PANEL_WIDTH),
        Constraint::Length(1),
    ])
    .areas(upper);

    let p = app.theme.palette;
    // The display window: a dark border (classic) or the `screen` surface (filled).
    let window = super::block().border_style(p.disabled);
    let inner = window.inner(display);
    if app.theme.is_filled() {
        app.theme.screen(f.buffer_mut(), display);
    } else {
        f.render_widget(window, display);
    }
    let [title, sub, modes, gauge] = Layout::vertical([Constraint::Length(1); 4]).areas(inner);
    f.render_widget(title_line(app, status, title.width, p.display), title);
    if let Some(s) = app.store.current_song() {
        let line = Line::styled(format!("   {}", artist_album(s)), p.display_dim);
        f.render_widget(line, sub);
    }
    f.render_widget(modes_line(status, &app.store.eq, p), modes);
    draw_progress(f, gauge, app, status);

    let [_, eq, _, vol, steps] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(2),
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Length(1),
    ])
    .areas(panel);
    // The small equalizer gives way to the big Spectrum pane when that is shown; level
    // meters take its place.
    if app.settings.shows(NowPane::Spectrum) {
        let (levels, peaks) = app.store.spectrum.channels(app.now);
        f.render_widget(Paragraph::new(level_meters(levels, peaks, p)), eq);
    } else if app.store.current_song().is_some() {
        // The real spectrum (S4); the fake animation for a daemon without one (S9).
        let theme = &app.theme;
        let lines = if app.store.spectrum.unsupported {
            anim::equalizer(eq.width, eq.height, status.state, app.anim_time(), theme)
        } else {
            let bands = app.store.spectrum.levels(app.now);
            let peaks = app.store.spectrum.peaks(app.now);
            let (w, h) = (eq.width, eq.height);
            super::spectrum::equalizer(&bands, &peaks, w, h, status.state, theme)
        };
        theme.screen(f.buffer_mut(), eq);
        f.render_widget(Paragraph::new(lines), eq);
    }
    f.render_widget(led_volume(status.volume, p), vol);
    f.render_widget(volume_steps(status.volume), steps);
    // `VOL ` is 4 cells; `−` sits under the first segment, `+` under the last.
    let bar = Rect::new(vol.x + 4, vol.y, SEGMENTS as u16, 1).intersection(vol);
    app.hits.push(bar, Hit::Volume);
    let step = |dx| Rect::new(steps.x + dx, steps.y, 1, 1).intersection(steps);
    app.hits.push(step(4), Hit::VolumeStep(-1));
    app.hits.push(step(3 + SEGMENTS as u16), Hit::VolumeStep(1));

    let row: [Rect; Button::ALL.len()] = key_row(keys);
    for (b, r) in Button::ALL.into_iter().zip(row) {
        draw_key(f, r, b, pressed(app, status, b), &app.theme);
        app.hits.push(r, Hit::Button(b));
    }
}

/// Short terminals: title (+ 1-row equalizer), artist, progress, one-line buttons.
fn draw_compact(f: &mut Frame, area: Rect, app: &App, status: &Status) {
    let [title, sub, gauge, buttons] = Layout::vertical([Constraint::Length(1); 4]).areas(area);
    const EQ_WIDTH: u16 = 12;
    let [title, eq] =
        Layout::horizontal([Constraint::Min(0), Constraint::Length(EQ_WIDTH + 1)]).areas(title);
    let p = app.theme.palette;
    f.render_widget(title_line(app, status, title.width, Style::new()), title);
    // The compact layout doesn't subscribe to the spectrum (S7): fake animation.
    if app.store.current_song().is_some() {
        let t = app.anim_time();
        let lines = anim::equalizer(EQ_WIDTH, eq.height, status.state, t, &app.theme);
        let bars = Rect {
            width: EQ_WIDTH.min(eq.width),
            ..eq
        };
        app.theme.screen(f.buffer_mut(), bars);
        f.render_widget(Paragraph::new(lines), eq);
    }
    if let Some(s) = app.store.current_song() {
        f.render_widget(Line::styled(format!("   {}", artist_album(s)), p.dim), sub);
    }
    draw_progress(f, gauge, app, status);

    let mut spans = vec![Span::raw(" ")];
    let mut x = buttons.x + 1;
    for b in Button::COMPACT {
        let key = if b.key() == "space" { "␣" } else { b.key() };
        let style = if pressed(app, status, b) {
            pressed_face(p, p.active)
        } else {
            p.key_flat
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
    let buttons_width = BUTTON * Button::TRANSPORT.len() as u16 + 1;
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
    for (i, b) in Button::TRANSPORT.into_iter().enumerate() {
        let cell =
            Rect::new(buttons.x + 1 + BUTTON * i as u16, area.y, BUTTON, 1).intersection(buttons);
        let p = app.theme.palette;
        let style = if pressed(app, status, b) {
            p.active.bold()
        } else {
            p.dim
        };
        f.render_widget(Line::styled(format!(" {}", b.symbol()), style), cell);
        app.hits.push(cell, Hit::Button(b));
    }
    f.render_widget(Line::styled(volume, app.theme.palette.dim), vol);
    let rest = match rec_badge(app) {
        Some(badge) => {
            let w = badge.width() as u16;
            let [rest, cell] =
                Layout::horizontal([Constraint::Min(0), Constraint::Length(w)]).areas(rest);
            f.render_widget(badge, cell);
            app.hits.push(cell, Hit::Nav(crate::app::View::Recorder));
            rest
        }
        None => rest,
    };
    let [title, progress] =
        Layout::horizontal([Constraint::Percentage(50), Constraint::Percentage(50)]).areas(rest);
    let name = app.store.current_song().map_or_else(
        || "nothing playing".to_string(),
        |s| match &s.artist {
            Some(a) => format!("{} — {a}", s.title),
            None => s.title.clone(),
        },
    );
    let room = usize::from(title.width.saturating_sub(1));
    let playing = status.state == PlaybackState::Playing;
    f.render_widget(
        Line::from(vec![
            Span::raw(" "),
            Span::raw(anim::marquee(&name, room, playing, app.anim_time())).bold(),
        ]),
        title,
    );
    if let Some(spectrum) = spectrum
        && app.store.current_song().is_some()
    {
        let theme = &app.theme;
        let lines = if app.store.spectrum.unsupported {
            anim::equalizer(spectrum.width, 1, status.state, app.anim_time(), theme)
        } else {
            let bands = app.store.spectrum.levels(app.now);
            // One row (4 dots) is too coarse for peak dots: none here.
            super::spectrum::equalizer(&bands, &[], spectrum.width, 1, status.state, theme)
        };
        theme.screen(f.buffer_mut(), spectrum);
        f.render_widget(Paragraph::new(lines), spectrum);
    }
    draw_progress(f, progress, app, status);
}

/// The mini player's recorder badge while a recording runs (spec 047 D12): red
/// `● REC m:ss`, the counter blinking while paused; `None` when the recorder is idle.
fn rec_badge(app: &App) -> Option<Line<'static>> {
    let r = &app.store.recorder;
    if r.state == RecorderState::Idle {
        return None;
    }
    let blink_off =
        r.state == RecorderState::Paused && (app.anim_time().as_millis() / 500) % 2 == 1;
    let p = app.theme.palette;
    let counter = if blink_off { p.disabled } else { p.record };
    Some(Line::from(vec![
        Span::styled(" ● REC ", p.record.bold()),
        Span::styled(fmt_ms(r.elapsed_ms), counter.bold()),
        Span::raw(" "),
    ]))
}

/// Pressed: held by the player or EQ state (a pane toggle: its pane shown), or flashing
/// after its key was used.
fn pressed(app: &App, status: &Status, b: Button) -> bool {
    let shown = b.pane().is_some_and(|p| app.settings.shows(p));
    shown || b.held(status, &app.store.eq) || app.flashing(b)
}

/// The full layout's key row (spec 046 D5), the first that fits: [`KEY_WIDTH`] keys one
/// cell apart, [`MID_KEY_WIDTH`] keys one cell apart, then without gaps, else
/// [`MIN_KEY_WIDTH`] keys without gaps (their faces drop the keyboard key).
fn key_row(area: Rect) -> [Rect; Button::ALL.len()] {
    let n = Button::ALL.len() as u16;
    let (width, gap) = [(KEY_WIDTH, 1), (MID_KEY_WIDTH, 1), (MID_KEY_WIDTH, 0)]
        .into_iter()
        .find(|&(w, g)| area.width >= n * w + (n - 1) * g)
        .unwrap_or((MIN_KEY_WIDTH, 0));
    Layout::horizontal([Constraint::Length(width); Button::ALL.len()])
        .spacing(gap)
        .flex(Flex::Center)
        .areas(area)
}

/// A boombox key over [`KEY_HEIGHT`] rows. The face shows `<symbol> <key>` (just the
/// symbol on keys narrower than [`MID_KEY_WIDTH`]). Raised = light face between a top and
/// a bottom edge; pressed = same rows, the face lit in `active`, the dark edge moved
/// from the bottom to the top.
fn draw_key(f: &mut Frame, area: Rect, b: Button, pressed: bool, theme: &Theme) {
    let key = if b.key() == "space" { "␣" } else { b.key() };
    let label = if area.width >= MID_KEY_WIDTH {
        format!("{} {key}", b.symbol())
    } else {
        b.symbol().to_string()
    };
    let lit = pressed.then_some(theme.palette.active);
    draw_keycap(f, area, &label, lit, theme);
}

/// A pressed key's face: the `key_face` text on the fill colour of `lit` (its `fg`).
fn pressed_face(p: &Palette, lit: Style) -> Style {
    let face = p.key_face.bold();
    match lit.fg {
        Some(c) => face.bg(c),
        None => face.patch(lit),
    }
}

/// A boombox keycap over [`KEY_HEIGHT`] rows with `label` on its face; `lit` = pressed,
/// its face filled with that role's colour (see [`draw_key`]). Classic: thin edges
/// (`▁`, `▔`); filled: half blocks over the panel.
pub(crate) fn draw_keycap(
    f: &mut Frame,
    area: Rect,
    label: &str,
    lit: Option<Style>,
    theme: &Theme,
) {
    let p = theme.palette;
    let w = usize::from(area.width);
    let row = |dy: u16| Rect::new(area.x, area.y + dy, area.width, 1).intersection(area);
    let (top, bottom) = if theme.is_filled() {
        ("▄", "▀")
    } else {
        ("▁", "▔")
    };
    let face = match lit {
        Some(lit) => pressed_face(p, lit),
        None => p.key_face.bold(),
    };
    let face = Paragraph::new(label.to_string()).centered().style(face);
    if lit.is_some() {
        f.render_widget(Line::styled(top.repeat(w), p.key_shadow), row(0));
    } else {
        f.render_widget(Line::styled(top.repeat(w), p.key_edge), row(0));
        f.render_widget(Line::styled(bottom.repeat(w), p.key_shadow), row(2));
    }
    f.render_widget(face, row(1));
}

/// The display window's mode row: `EQ ON · <matched profile>` (or `EQ off`), `LOUD`
/// on/off and `REPEAT` on/off, each `active` when on, `disabled` when off.
fn modes_line(status: &Status, eq: &EqState, p: &Palette) -> Line<'static> {
    let lit = |on: bool| if on { p.active.bold() } else { p.disabled };
    let on_off = |on: bool| if on { "on" } else { "off" };
    let mut spans = vec![Span::raw("   ")];
    if eq.enabled {
        spans.push(Span::styled("EQ ON", lit(true)));
        spans.push(Span::styled(
            format!(" · {}", eq_profile_label(eq)),
            p.active,
        ));
    } else {
        spans.push(Span::styled("EQ off", lit(false)));
    }
    spans.push(Span::raw("   "));
    spans.push(Span::styled(
        format!("LOUD {}", on_off(eq.loudness)),
        lit(eq.loudness),
    ));
    spans.push(Span::raw("   "));
    spans.push(Span::styled(
        format!("↻ REPEAT {}", on_off(status.loop_on)),
        lit(status.loop_on),
    ));
    Line::from(spans)
}

/// The profile the EQ matched for the loaded song, as the EQ view names it.
fn eq_profile_label(eq: &EqState) -> String {
    let label = match &eq.active {
        EqTarget::Default => "default".to_string(),
        EqTarget::Tag { tag } => format!("#{tag}"),
        EqTarget::Genre { genre } => format!("◇ {genre}"),
        EqTarget::Song { .. } => "♪ this song".to_string(),
    };
    if eq.preview {
        format!("{label} (preview)")
    } else {
        label
    }
}

/// Icon (pulsing / blinking) and the title (in `text`), scrolling while playing.
fn title_line(app: &App, status: &Status, width: u16, text: Style) -> Line<'static> {
    let p = app.theme.palette;
    let t = app.anim_time();
    let mut icon_style = state_style(status.state, p).bold();
    if !anim::icon_bright(status.state, t) {
        icon_style = icon_style.patch(p.dim);
    }
    let icon = state_icon(status.state);
    let name = app
        .store
        .current_song()
        .map_or("nothing playing", |s| s.title.as_str());
    let room = usize::from(width.saturating_sub(4));
    let playing = status.state == PlaybackState::Playing;
    Line::from(vec![
        Span::styled(format!(" {icon} "), icon_style),
        Span::styled(anim::marquee(name, room, playing, t), text.bold()),
    ])
}

fn state_icon(state: PlaybackState) -> &'static str {
    match state {
        PlaybackState::Playing => "▶",
        PlaybackState::Paused => "⏸",
        PlaybackState::Stopped => "■",
    }
}

/// The play state's colour (icon, played part of the progress bar).
fn state_style(state: PlaybackState, p: &Palette) -> Style {
    match state {
        PlaybackState::Playing => p.active,
        PlaybackState::Paused => p.warning,
        PlaybackState::Stopped => p.disabled,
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
    let p = app.theme.palette;
    spans.extend(progress_bar(
        bar_width,
        ratio,
        state_style(status.state, p),
        p.disabled,
    ));
    spans.push(Span::raw(label));
    (Line::from(spans), bar_width)
}

/// `VOL ■■■■■■■■■■■■■□□□□□□□`: one segment per 5 %, green → yellow → red.
fn led_volume(volume: u8, p: &Palette) -> Line<'static> {
    let lit = usize::from(volume.min(100)).div_ceil(5);
    let mut spans = vec![Span::raw("VOL ").bold()];
    spans.extend((0..SEGMENTS).map(|i| {
        if i < lit {
            Span::styled("■", led_style(i, p))
        } else {
            Span::styled("□", p.disabled)
        }
    }));
    Line::from(spans)
}

/// Bottom of the level meters, in spectrum levels (0..=255 over -70..0 dBFS): -40 dBFS,
/// so each of the [`SEGMENTS`] is 2 dB.
const METER_FLOOR: f32 = 255.0 * 30.0 / 70.0;

/// Lit segments for a spectrum level (0..=255) on the -40..0 dBFS meter scale.
fn meter_segments(level: u8) -> usize {
    let t = (f32::from(level) - METER_FLOOR) / (255.0 - METER_FLOOR);
    (t.clamp(0.0, 1.0) * SEGMENTS as f32).round() as usize
}

/// `  L ■■■■■□□□■□…` / `  R …`: left/right level meters (`levels`, `peaks` in channel
/// order) in the volume LED style, the peak segment lit while it holds.
pub(crate) fn level_meters(levels: [u8; 2], peaks: [u8; 2], p: &Palette) -> Vec<Line<'static>> {
    ["  L ", "  R "]
        .into_iter()
        .zip(levels.into_iter().zip(peaks))
        .map(|(label, (level, peak))| {
            let lit = meter_segments(level);
            let peak = meter_segments(peak).max(lit);
            let mut spans = vec![Span::raw(label).bold()];
            spans.extend((0..SEGMENTS).map(|i| {
                if i < lit || (peak > 0 && i == peak - 1) {
                    Span::styled("■", led_style(i, p))
                } else {
                    Span::styled("□", p.disabled)
                }
            }));
            Line::from(spans)
        })
        .collect()
}

fn led_style(segment: usize, p: &Palette) -> Style {
    match segment {
        0..12 => p.level_low,
        12..16 => p.level_mid,
        _ => p.level_high,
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

/// A `width`-cell progress bar: `━` played (in `played`), a `●` knob, `─` to go (`rest`).
fn progress_bar(width: u16, ratio: f64, played_style: Style, rest: Style) -> Vec<Span<'static>> {
    if width == 0 {
        return vec![];
    }
    let w = usize::from(width);
    // The knob takes one cell; it sits at the start at 0 and at the end at 1.
    let played = ((w - 1) as f64 * ratio).round() as usize;
    vec![
        Span::styled("━".repeat(played), played_style),
        Span::styled("●", played_style.bold()),
        Span::styled("─".repeat(w - 1 - played), rest),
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
    use crate::theme::TERMINAL;
    use ratatui::style::Color;

    #[test]
    fn progress_bar_places_the_knob() {
        let text = |w, r| -> String {
            progress_bar(w, r, Style::new(), Style::new())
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
        let text = |v| led_volume(v, &TERMINAL).to_string();
        assert_eq!(text(0), format!("VOL {}", "□".repeat(20)));
        assert_eq!(text(65), format!("VOL {}{}", "■".repeat(13), "□".repeat(7)));
        assert_eq!(text(100), format!("VOL {}", "■".repeat(20)));
        // Any volume above a step lights its segment.
        assert_eq!(text(1).matches('■').count(), 1);
        let line = led_volume(100, &TERMINAL);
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
    fn level_meters_light_up_to_the_level_and_mark_the_peak() {
        let text = |l, p| -> Vec<String> {
            level_meters([l, l], [p, p], &TERMINAL)
                .iter()
                .map(|l| l.to_string())
                .collect()
        };
        let empty = format!("  L {}", "□".repeat(20));
        assert_eq!(text(0, 0)[0], empty);
        // At or below -40 dBFS nothing is lit.
        assert_eq!(text(METER_FLOOR as u8, 0)[0], empty);
        assert_eq!(text(255, 255)[1], format!("  R {}", "■".repeat(20)));
        // Half way: 10 lit, the peak segment alone further up.
        let half = (METER_FLOOR + (255.0 - METER_FLOOR) / 2.0).round() as u8;
        let rows = text(half, 255);
        assert_eq!(rows[0], format!("  L {}{}■", "■".repeat(10), "□".repeat(9)));
        assert_eq!(rows[0].replace('L', "R"), rows[1]);
        // Each row follows its own channel.
        let rows: Vec<String> = level_meters([255, 0], [255, 0], &TERMINAL)
            .iter()
            .map(|l| l.to_string())
            .collect();
        assert_eq!(
            rows,
            [
                format!("  L {}", "■".repeat(20)),
                format!("  R {}", "□".repeat(20))
            ]
        );
    }

    #[test]
    fn keys_draw_raised_or_pressed() {
        let theme = Theme::default();
        let mut t = ratatui::Terminal::new(ratatui::backend::TestBackend::new(22, 3)).unwrap();
        t.draw(|f| {
            draw_key(f, Rect::new(0, 0, 7, 3), Button::Play, false, &theme);
            draw_key(f, Rect::new(8, 0, 7, 3), Button::Loop, true, &theme);
            draw_key(f, Rect::new(16, 0, 5, 3), Button::Loud, false, &theme);
        })
        .unwrap();
        let buf = t.backend().buffer();
        let row = |y| (0..22).map(|x| buf[(x, y)].symbol()).collect::<String>();
        // Raised: edges on rows 0 and 2, light face with the keyboard key on row 1.
        assert_eq!(row(0).chars().take(7).collect::<String>(), "▁".repeat(7));
        assert_eq!(row(1), "  ▶ ␣     ↻ L   LOUD  ");
        assert_eq!(buf[(2, 1)].bg, Color::Gray);
        assert_eq!(row(2).chars().take(7).collect::<String>(), "▔".repeat(7));
        // Pressed: same rows, accent face, a dark top edge and no bottom edge.
        assert_eq!(buf[(8, 0)].symbol(), "▁");
        assert_eq!(buf[(8, 0)].fg, Color::DarkGray);
        assert_eq!(buf[(0, 0)].fg, Color::Gray);
        assert_eq!(buf[(8, 1)].bg, Color::Green);
        assert_eq!(buf[(8, 2)].symbol(), " ");
    }

    #[test]
    fn key_row_widths_fall_back_by_room() {
        let widths = |w: u16| {
            let row = key_row(Rect::new(0, 0, w, 3));
            (row[0].width, row[1].x - row[0].right())
        };
        let n = Button::ALL.len() as u16;
        assert_eq!(widths(n * 8 + n - 1), (8, 1));
        assert_eq!(widths(n * 8 + n - 2), (7, 1));
        assert_eq!(widths(n * 7 + n - 2), (7, 0));
        assert_eq!(widths(n * 7 - 1), (5, 0));
    }

    #[test]
    fn modes_line_shows_eq_profile_loud_and_repeat() {
        let mut status = Status {
            state: PlaybackState::Playing,
            current: None,
            song: None,
            position_ms: 0,
            duration_ms: None,
            volume: 50,
            loop_on: false,
        };
        let mut eq = EqState {
            active: EqTarget::Tag {
                tag: "italodance".into(),
            },
            ..EqState::default()
        };
        assert_eq!(
            modes_line(&status, &eq, &TERMINAL).to_string(),
            "   EQ ON · #italodance   LOUD off   ↻ REPEAT off"
        );
        eq.enabled = false;
        eq.loudness = true;
        status.loop_on = true;
        let line = modes_line(&status, &eq, &TERMINAL);
        assert_eq!(line.to_string(), "   EQ off   LOUD on   ↻ REPEAT on");
        assert_eq!(line.spans[1].style.fg, Some(Color::DarkGray));
        assert_eq!(line.spans[3].style.fg, Some(Color::Green));
        eq.active = EqTarget::Genre {
            genre: "dance".into(),
        };
        eq.preview = true;
        assert_eq!(eq_profile_label(&eq), "◇ dance (preview)");
    }

    #[test]
    fn pane_areas_follow_the_toggles() {
        let wide = Rect::new(0, 11, 100, 30);
        let r = |x, y, w, h| Some(Rect::new(x, y, w, h));
        // Default: lyrics | queue.
        assert_eq!(
            pane_areas(wide, false, true, true),
            [None, r(0, 11, 50, 30), r(50, 11, 50, 30)]
        );
        // Spectrum on top, 40 % (12 of 30), the rest split.
        assert_eq!(
            pane_areas(wide, true, true, true),
            [r(0, 11, 100, 12), r(0, 23, 50, 18), r(50, 23, 50, 18)]
        );
        // At least 5 rows.
        let short = Rect::new(0, 11, 100, 9);
        assert_eq!(pane_areas(short, true, false, true)[0], r(0, 11, 100, 5));
        // Alone: all of it; one of lyrics/queue: the whole width.
        assert_eq!(
            pane_areas(wide, true, false, false),
            [r(0, 11, 100, 30), None, None]
        );
        assert_eq!(
            pane_areas(wide, true, false, true),
            [r(0, 11, 100, 12), None, r(0, 23, 100, 18)]
        );
        assert_eq!(
            pane_areas(wide, false, true, false),
            [None, r(0, 11, 100, 30), None]
        );
        assert_eq!(pane_areas(wide, false, false, false), [None, None, None]);
        // Narrow: stacked, lyrics 33 % on top.
        let narrow = Rect::new(0, 11, 70, 30);
        assert_eq!(
            pane_areas(narrow, false, true, true),
            [None, r(0, 11, 70, 10), r(0, 21, 70, 20)]
        );
    }

    #[test]
    fn compact_on_short_or_narrow_areas() {
        assert!(!compact(Rect::new(0, 0, 80, 20)));
        assert!(compact(Rect::new(0, 0, 80, 19)));
        assert!(compact(Rect::new(0, 0, 61, 40)));
    }

    fn audio(requested: Option<&str>) -> yamp_proto::AudioStatus {
        let dev = |id: &str, name: &str| yamp_proto::AudioDevice {
            id: id.into(),
            name: name.into(),
        };
        yamp_proto::AudioStatus {
            devices: vec![dev("alsa:hw:0", "Speakers"), dev("alsa:hw:1", "USB DAC")],
            requested: requested.map(str::to_string),
            active: yamp_proto::AudioOutput::Null,
        }
    }

    #[test]
    fn output_choices_are_default_then_device_ids() {
        assert_eq!(
            output_choices(&audio(None)),
            [None, Some("alsa:hw:0".into()), Some("alsa:hw:1".into())]
        );
    }

    #[test]
    fn requested_choice_matches_id_then_legacy_name() {
        assert_eq!(requested_choice(&audio(None)), 0, "nothing requested");
        assert_eq!(requested_choice(&audio(Some("alsa:hw:1"))), 2, "by id");
        assert_eq!(requested_choice(&audio(Some("USB DAC"))), 2, "legacy name");
        assert_eq!(
            requested_choice(&audio(Some("gone"))),
            0,
            "unknown → default"
        );
    }

    #[test]
    fn active_output_text_names_the_open_device() {
        use yamp_proto::AudioOutput;
        let device = AudioOutput::Device {
            id: "alsa:hw:1".into(),
            name: "USB DAC".into(),
        };
        assert_eq!(active_output_text(&device), "USB DAC");
        let default = AudioOutput::Default {
            name: Some("Speakers".into()),
        };
        assert_eq!(active_output_text(&default), "default (Speakers)");
        assert_eq!(
            active_output_text(&AudioOutput::Default { name: None }),
            "default"
        );
        assert_eq!(active_output_text(&AudioOutput::Null), "none");
    }

    #[test]
    fn mini_spectrum_only_uses_extra_room() {
        assert_eq!(mini_spectrum_width(69), 0);
        assert_eq!(mini_spectrum_width(70), 8);
        assert_eq!(mini_spectrum_width(120), 16);
    }
}
