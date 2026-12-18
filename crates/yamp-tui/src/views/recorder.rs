//! The Recorder view (spec 047 D12): the deck (cassette, counter, L/R meters, disk used,
//! dropped frames, rate, the boombox keys) above the sessions list.

use std::time::Duration;

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::Frame;
use ratatui::layout::{Constraint, Flex, Layout, Rect};
use ratatui::style::{Color, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use yamp_proto::{
    Method, RecorderSource, RecorderSourceKind, RecorderState, RecorderStatus, RecordingSession,
};

use super::cassette::{self, Tape};
use super::input::{Prompt, PromptKey};
use super::list_pane::{ListAction, ListPane, highlighted, list_moves};
use super::now_playing::{KEY_HEIGHT, SEGMENTS, draw_keycap, level_meters};
use super::rec_editor::{self, EditState};
use super::{Action, fit, fmt_ago, fmt_ms, now_secs};
use crate::app::{App, Pane};
use crate::mouse::{Hit, ListId};
use crate::notice::Level;
use crate::route::{Binding, Ctx, Flow, KeyLayer, KeyPat, LayerId, Phase, lookup};

/// The recording length limit when the status has none (idle): 4 h (spec 047 D4).
const DEFAULT_LIMIT_MS: u64 = 4 * 3600 * 1000;
/// Width of the panel right of the cassette.
const PANEL_WIDTH: u16 = 26;
/// Deck heights (block included) with the full and the compact cassette.
const DECK_FULL: u16 = cassette::HEIGHT + KEY_HEIGHT + 2;
const DECK_COMPACT: u16 = cassette::COMPACT_HEIGHT + KEY_HEIGHT + 2;
/// Rows the sessions list keeps before the deck shrinks.
const SESSIONS_MIN: u16 = 5;

/// A boombox key of the deck.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecKey {
    /// `r`: start recording (resume when paused).
    Rec,
    /// `p`: pause / resume.
    Pause,
    /// `s`: stop (the recording becomes a session).
    Stop,
    /// `o`: the source picker.
    Source,
}

impl RecKey {
    pub const ALL: [RecKey; 4] = [RecKey::Rec, RecKey::Pause, RecKey::Stop, RecKey::Source];

    fn symbol(self) -> &'static str {
        match self {
            RecKey::Rec => "●",
            RecKey::Pause => "⏸",
            RecKey::Stop => "■",
            RecKey::Source => "⇄",
        }
    }

    fn name(self) -> &'static str {
        match self {
            RecKey::Rec => "REC",
            RecKey::Pause => "PAUSE",
            RecKey::Stop => "STOP",
            RecKey::Source => "SOURCE",
        }
    }

    fn key(self) -> char {
        match self {
            RecKey::Rec => 'r',
            RecKey::Pause => 'p',
            RecKey::Stop => 's',
            RecKey::Source => 'o',
        }
    }

    /// Held down by the recorder state: REC while recording or paused, PAUSE while paused.
    pub fn held(self, state: RecorderState) -> bool {
        match self {
            RecKey::Rec => state != RecorderState::Idle,
            RecKey::Pause => state == RecorderState::Paused,
            RecKey::Stop | RecKey::Source => false,
        }
    }

    /// The command this key sends in `state` (`source`: what REC records, `None` = the
    /// daemon's choice); `None` when it does nothing there. Not for [`RecKey::Source`].
    pub fn method(self, state: RecorderState, source: Option<&str>) -> Option<Method> {
        use RecorderState::{Idle, Paused, Recording};
        Some(match (self, state) {
            (RecKey::Rec, Idle) => Method::RecorderStart {
                source: source.map(str::to_owned),
            },
            (RecKey::Rec | RecKey::Pause, Paused) => Method::RecorderResume {},
            (RecKey::Pause, Recording) => Method::RecorderPause {},
            (RecKey::Stop, Recording | Paused) => Method::RecorderStop {},
            _ => return None,
        })
    }
}

/// The Recorder view's state.
#[derive(Debug, Default)]
pub struct RecorderView {
    /// The source the next REC records; `None` = the daemon's saved or default one.
    pub source: Option<String>,
    /// `recorder.sources`.
    pub sources: Vec<RecorderSource>,
    /// `recorder.sessions`: unsaved first, then newest first.
    pub sessions: Vec<RecordingSession>,
    /// (`Store::recorder_rev`, connect count) the sessions were fetched for.
    pub sessions_for: Option<(u64, u64)>,
    /// The connect count `sources` were fetched for (the deck title needs them).
    pub sources_for: Option<u64>,
    /// The source picker's row; `None` until the sources arrive after opening it.
    pub picker: Option<usize>,
    /// The sessions list: one line per session (its name, what the filter matches).
    pub pane: ListPane,
    /// The rename prompt and the session it renames.
    pub rename: Option<(String, Prompt)>,
    /// The stopped session open in the editor.
    pub edit: Option<EditState>,
    /// When the editor's pending `recorder.update` is due (see [`super::rec_editor`]).
    pub pending: Option<std::time::Instant>,
    /// The editor's gap detection dialog, when open.
    pub form: Option<super::meta_form::Fields>,
    /// The metadata pane's cursor row (see [`super::rec_meta`]).
    pub meta_row: usize,
    /// The metadata row being edited in place.
    pub meta_edit: Option<super::rec_meta::MetaEdit>,
    /// The gap detection parameters (the dialog starts from the last ones used).
    pub gaps: rec_editor::GapParams,
    /// The session the last `recorder.preview` played.
    pub preview: Option<String>,
    /// The preview's position (`RecorderPreview`); `None` when no preview plays.
    pub playhead: Option<u64>,
    /// The save this client started: (session, done, total).
    pub saving: Option<(String, u32, u32)>,
    /// `recorder.start` was sent and has no reply yet (opening the source can take a
    /// few seconds): the deck shows `STARTING`.
    pub starting: bool,
}

impl RecorderView {
    /// The session name on the cassette: the recording's, while one runs.
    fn label<'a>(&'a self, status: &RecorderStatus) -> Option<&'a str> {
        if status.state == RecorderState::Idle {
            return None;
        }
        let id = status.session_id.as_deref()?;
        self.sessions
            .iter()
            .find(|s| s.id == id)
            .map(|s| s.name.as_str())
    }

    /// A `recorder.sessions` reply; the cursor stays on its session. An open session that
    /// is gone closes.
    pub fn set_sessions(&mut self, sessions: Vec<RecordingSession>) {
        let at = self.selected().map(|s| s.id.clone());
        self.sessions = sessions;
        let keep = at.and_then(|id| self.sessions.iter().position(|s| s.id == id));
        let lines = self.sessions.iter().map(|s| s.name.clone()).collect();
        self.pane.set_lines(lines, keep);
        if let Some(e) = &self.edit
            && !self.sessions.iter().any(|s| s.id == e.id)
        {
            self.edit = None;
            self.pending = None;
            self.form = None;
            self.meta_edit = None;
        }
    }

    /// A session changed (`recorder.update` reply).
    pub fn update_session(&mut self, session: RecordingSession) {
        // The editor's new name is sent with every update until a reply carries it.
        if let Some(e) = self.edit.as_mut().filter(|e| e.id == session.id)
            && e.name.as_deref() == Some(session.name.as_str())
        {
            e.name = None;
        }
        let mut list = self.sessions.clone();
        if let Some(s) = list.iter_mut().find(|s| s.id == session.id) {
            *s = session;
        }
        self.set_sessions(list);
    }

    /// A session was deleted.
    pub fn remove_session(&mut self, id: &str) {
        let list = self
            .sessions
            .iter()
            .filter(|s| s.id != id)
            .cloned()
            .collect();
        self.set_sessions(list);
    }

    /// The session under the cursor.
    pub fn selected(&self) -> Option<&RecordingSession> {
        self.sessions.get(self.pane.selected_item()?)
    }

    /// The editor, when a session is open and nothing records (a recording shows the deck).
    pub fn editing(&self, status: &RecorderStatus) -> Option<&EditState> {
        self.edit
            .as_ref()
            .filter(|_| status.state == RecorderState::Idle)
    }

    /// The open session, if it is still listed.
    pub fn open_session(&self) -> Option<&RecordingSession> {
        let id = &self.edit.as_ref()?.id;
        self.sessions.iter().find(|s| &s.id == id)
    }

    /// A key on the sessions pane ([`SESSION_KEYS`]).
    pub fn session_key(&mut self, key: KeyEvent, status: &RecorderStatus) -> Action {
        let Some(k) = lookup(&[SESSION_KEYS], key, Phase::Bubble) else {
            return Action::Ignored;
        };
        match k {
            SessionKey::List(a) => {
                if self.pane.list(a) {
                    Action::Redraw
                } else {
                    Action::Ignored
                }
            }
            SessionKey::Close if self.edit.is_some() => Action::RecClose,
            SessionKey::Close => Action::Ignored,
            _ => {
                let Some(s) = self.selected() else {
                    return Action::Ignored;
                };
                let busy = s.state == yamp_proto::RecordingState::Recording
                    && status.session_id.as_deref() == Some(s.id.as_str())
                    && status.state != RecorderState::Idle;
                match k {
                    SessionKey::Open | SessionKey::Delete if busy => {
                        Action::Notice(Level::Info, "still recording: stop it first".into())
                    }
                    SessionKey::Open => Action::RecOpen(s.id.clone()),
                    SessionKey::Delete => Action::RecDelete {
                        id: s.id.clone(),
                        name: s.name.clone(),
                    },
                    SessionKey::Rename => {
                        let prompt = Prompt::new("name", s.name.clone());
                        self.rename = Some((s.id.clone(), prompt));
                        Action::Redraw
                    }
                    SessionKey::List(_) | SessionKey::Close => Action::Ignored,
                }
            }
        }
    }

    /// A key in the rename prompt: `⏎` renames (a blank or unchanged name just closes it).
    fn rename_key(&mut self, key: KeyEvent) -> Action {
        let Some((id, prompt)) = &mut self.rename else {
            return Action::Ignored;
        };
        match prompt.on_key(key) {
            PromptKey::Editing => Action::Redraw,
            PromptKey::Cancel => {
                self.rename = None;
                Action::Redraw
            }
            PromptKey::Submit => {
                let name = prompt.text.trim().to_string();
                let id = id.clone();
                self.rename = None;
                let same = self.sessions.iter().any(|s| s.id == id && s.name == name);
                if name.is_empty() || same {
                    Action::Redraw
                } else {
                    Action::RecRename { id, name }
                }
            }
        }
    }

    /// The source a new recording uses: the chosen one, else the daemon's default.
    fn current_source(&self) -> Option<usize> {
        self.sources.iter().position(|s| match &self.source {
            Some(id) => &s.id == id,
            None => s.default,
        })
    }

    /// Opens the source picker; its cursor lands on the current source once
    /// [`RecorderView::set_sources`] has them.
    pub fn open_picker(&mut self) {
        self.picker = None;
    }

    /// A `recorder.sources` reply. A chosen source that is gone falls back to the default.
    pub fn set_sources(&mut self, sources: Vec<RecorderSource>) {
        self.sources = sources;
        if self
            .source
            .as_ref()
            .is_some_and(|id| !self.sources.iter().any(|s| &s.id == id))
        {
            self.source = None;
        }
        self.picker = Some(self.current_source().unwrap_or(0));
    }

    /// Moves the picker to row `i`; false when there is no such row.
    pub fn select_source(&mut self, i: usize) -> bool {
        if i < self.sources.len() {
            self.picker = Some(i);
            true
        } else {
            false
        }
    }

    /// The source shown in the deck title: the one recording, else the chosen one, else
    /// the daemon's default.
    pub fn source_name<'a>(&'a self, status: &'a RecorderStatus) -> Option<&'a str> {
        if status.state != RecorderState::Idle {
            return status.source_name.as_deref().or(status.source.as_deref());
        }
        match self.current_source() {
            Some(i) => Some(self.sources[i].name.as_str()),
            None => self.source.as_deref(),
        }
    }
}

/// The Recorder view: the deck on top, the sessions list below; with a session open
/// (and nothing recording), the editor: the waveform on top, the segment list and the
/// metadata below.
pub fn draw_view(f: &mut Frame, area: Rect, app: &App) {
    if let Some(e) = app.recorder.editing(&app.store.recorder) {
        let wave_h = (area.height / 2).clamp(6, 16).min(area.height);
        let [wave, rest] =
            Layout::vertical([Constraint::Length(wave_h), Constraint::Min(0)]).areas(area);
        let [segs, meta] =
            Layout::horizontal([Constraint::Percentage(55), Constraint::Percentage(45)])
                .areas(rest);
        let name = app.recorder.open_session().map_or("", |s| s.name.as_str());
        rec_editor::draw_wave(f, wave, app, e, name);
        rec_editor::draw_segments(f, segs, app, e);
        super::rec_meta::draw_meta(f, meta, app, e, name);
        return;
    }
    let deck_h = if area.height >= DECK_FULL + SESSIONS_MIN {
        DECK_FULL
    } else {
        DECK_COMPACT.min(area.height)
    };
    let [deck, sessions] =
        Layout::vertical([Constraint::Length(deck_h), Constraint::Min(0)]).areas(area);
    draw_deck(f, deck, app);
    draw_sessions(f, sessions, app);
}

/// The audio size of a session: 24-bit samples.
fn session_bytes(s: &RecordingSession) -> u64 {
    s.duration_ms * u64::from(s.sample_rate) * u64::from(s.channels) * 3 / 1000
}

/// Column widths of the sessions table after the name.
const COLS: [(&str, usize); 4] = [("Created", 9), ("Length", 8), ("Size", 9), ("State", 9)];

/// `name  created  length  size  state` in `width` cells.
fn session_row(
    s: &RecordingSession,
    status: &RecorderStatus,
    width: usize,
    marks: &[usize],
    now: i64,
    mark: Style,
) -> Line<'static> {
    let live =
        status.state != RecorderState::Idle && status.session_id.as_deref() == Some(s.id.as_str());
    let (duration, bytes) = if live {
        (status.elapsed_ms, status.bytes)
    } else {
        (s.duration_ms, session_bytes(s))
    };
    let rest: usize = COLS.iter().map(|(_, w)| w + 1).sum();
    let name_w = width.saturating_sub(rest).max(8);
    let name = fit(&s.name, name_w);
    let pad = name_w.saturating_sub(Span::raw(name.as_str()).width());
    let mut spans = vec![Span::raw(" ")];
    spans.extend(highlighted(&name, marks, Style::new(), mark));
    spans.push(Span::raw(" ".repeat(pad)));
    let created = i64::try_from(s.created_ms / 1000).unwrap_or(0);
    let cell = |text: String, w: usize| format!(" {text:>w$}");
    spans.push(Span::raw(cell(fmt_ago(created, now), COLS[0].1)).dim());
    spans.push(Span::raw(cell(fmt_ms(duration), COLS[1].1)));
    spans.push(Span::raw(cell(fmt_bytes(bytes), COLS[2].1)));
    let (state, style) = if live {
        ("● rec", Style::new().fg(Color::Red).bold())
    } else if s.saved {
        ("saved", Style::new().fg(Color::Green))
    } else {
        ("unsaved", Style::new().fg(Color::Yellow))
    };
    spans.push(Span::styled(cell(state.into(), COLS[3].1), style));
    Line::from(spans)
}

fn sessions_header(width: usize) -> Line<'static> {
    let rest: usize = COLS.iter().map(|(_, w)| w + 1).sum();
    let name_w = width.saturating_sub(rest).max(8);
    let mut text = format!(" {:<name_w$}", "Name");
    for (name, w) in COLS {
        text.push_str(&format!(" {name:>w$}"));
    }
    Line::styled(text, Style::new().bold().dim())
}

fn draw_sessions(f: &mut Frame, area: Rect, app: &App) {
    if area.is_empty() {
        return;
    }
    app.hits.push(area, Hit::Pane(Pane::RecSessions));
    let focused = app.focused(Pane::RecSessions);
    let v = &app.recorder;
    let mut inner = app.theme.pane(f, area, " Sessions ", focused);
    if let Some((_, prompt)) = &v.rename {
        let row = Rect { height: 1, ..inner };
        prompt.draw(f, row);
        inner.y += 1;
        inner.height = inner.height.saturating_sub(1);
    }
    // One cell of margin on each side, like the filter row.
    let width = usize::from(inner.width).saturating_sub(2);
    let now = now_secs();
    let status = &app.store.recorder;
    v.pane.draw_with(
        f,
        inner,
        &app.hits,
        ListId::RecSessions,
        focused,
        "no recordings yet: press r to record",
        "",
        Some(sessions_header(width)),
        &app.theme,
        |i, marks| {
            session_row(
                &v.sessions[i],
                status,
                width,
                marks,
                now,
                app.theme.palette.highlight,
            )
        },
    );
}

fn draw_deck(f: &mut Frame, area: Rect, app: &App) {
    let status = &app.store.recorder;
    let source = app.recorder.source_name(status).unwrap_or("default source");
    let title = Line::from(vec![
        Span::raw(" Recorder · ").bold(),
        Span::raw(source.to_string()),
        Span::raw(" ⇄ ").dim(),
    ]);
    // The title (the source line) opens the picker too.
    let title_area = Rect::new(area.x + 1, area.y, title.width() as u16, 1).intersection(area);
    app.hits.push(title_area, Hit::Rec(RecKey::Source));
    let inner = app.theme.boxed(f, area, title);
    let keys_h = if inner.height > KEY_HEIGHT {
        KEY_HEIGHT
    } else {
        0
    };
    let [top, keys] =
        Layout::vertical([Constraint::Min(0), Constraint::Length(keys_h)]).areas(inner);
    let panel_fits = top.width >= cassette::COMPACT_MIN_WIDTH + 2 + PANEL_WIDTH;
    let (tape_area, panel) = if panel_fits {
        let tape_w = (top.width - 2 - PANEL_WIDTH).min(cassette::WIDTH);
        let [a, _, b] = Layout::horizontal([
            Constraint::Length(tape_w + 1),
            Constraint::Length(1),
            Constraint::Length(PANEL_WIDTH),
        ])
        .areas(top);
        (a, Some(b))
    } else {
        (top, None)
    };
    let tape_area = Rect {
        x: tape_area.x + 1,
        width: tape_area.width.saturating_sub(1),
        ..tape_area
    };
    let t = app.anim_time();
    let limit = if status.limit_ms > 0 {
        status.limit_ms
    } else {
        DEFAULT_LIMIT_MS
    };
    let idle = status.state == RecorderState::Idle;
    let elapsed = if idle { 0 } else { status.elapsed_ms };
    let tape = Tape {
        state: status.state,
        elapsed_ms: elapsed,
        fraction: elapsed as f32 / limit as f32,
        label: app.recorder.label(status),
    };
    let lines = cassette::draw(tape_area.width, tape_area.height, &tape, t);
    f.render_widget(Paragraph::new(lines), tape_area);
    if let Some(panel) = panel {
        let roomy = panel.height >= 10;
        let mut lines = panel_lines(
            status,
            app.store.rec_levels.get(app.now),
            t,
            roomy,
            app.theme.palette,
        );
        if app.recorder.starting && idle {
            lines[0] = starting_line(t);
        }
        f.render_widget(Paragraph::new(lines), panel);
    }
    if keys_h > 0 {
        draw_keys(f, keys, app);
    }
}

/// The REC / PAUSE / STOP / SOURCE keys, centred; labels shrink to `<symbol> <key>` when
/// the full ones don't fit.
fn draw_keys(f: &mut Frame, area: Rect, app: &App) {
    let n = RecKey::ALL.len() as u16;
    let (width, long) = if area.width >= n * 12 + (n - 1) {
        (12, true)
    } else {
        (6, false)
    };
    let gap = u16::from(area.width >= n * width + (n - 1));
    let cells: [Rect; 4] = Layout::horizontal([Constraint::Length(width); 4])
        .spacing(gap)
        .flex(Flex::Center)
        .areas(area);
    let state = app.store.recorder.state;
    for (k, cell) in RecKey::ALL.into_iter().zip(cells) {
        let label = if long {
            format!("{} {} {}", k.symbol(), k.name(), k.key())
        } else {
            format!("{} {}", k.symbol(), k.key())
        };
        // While starting, REC blinks.
        let starting = k == RecKey::Rec
            && app.recorder.starting
            && state == RecorderState::Idle
            && (app.anim_time().as_millis() / 250).is_multiple_of(2);
        let lit = if k.held(state) || starting || app.rec_flashing(k) {
            let p = app.theme.palette;
            Some(if k == RecKey::Rec { p.record } else { p.active })
        } else {
            None
        };
        draw_keycap(f, cell, &label, lit, &app.theme);
        app.hits.push(cell, Hit::Rec(k));
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionKey {
    List(ListAction),
    Open,
    Rename,
    Delete,
    /// `Esc`: close the open session.
    Close,
}

/// The sessions pane's table (help section `Recorder`, after the deck keys).
pub const SESSION_KEYS: &[Binding<SessionKey>] = &[
    Binding {
        pats: list_moves!(SessionKey::List),
        keys: "↑↓  g G  PgUp PgDn",
        help: "move",
        bar: None,
    },
    Binding {
        pats: &[(
            KeyPat::plain(KeyCode::Char('/')),
            SessionKey::List(ListAction::Filter),
        )],
        keys: "/",
        help: "filter the sessions by name",
        bar: None,
    },
    Binding {
        pats: &[(KeyPat::any(KeyCode::Enter), SessionKey::Open)],
        keys: "⏎",
        help: "open the session",
        bar: Some("open"),
    },
    Binding {
        pats: &[(KeyPat::any(KeyCode::Char('e')), SessionKey::Rename)],
        keys: "e",
        help: "rename the session",
        bar: Some("rename"),
    },
    Binding {
        pats: &[
            (KeyPat::any(KeyCode::Delete), SessionKey::Delete),
            (KeyPat::any(KeyCode::Char('d')), SessionKey::Delete),
        ],
        keys: "Del  d",
        help: "delete the session and its files (asks first)",
        bar: Some("delete"),
    },
    Binding {
        pats: &[(KeyPat::any(KeyCode::Esc), SessionKey::Close)],
        keys: "Esc",
        help: "close the open session (back to the deck)",
        bar: None,
    },
];

/// The sessions pane (`Pane(RecSessions)`); its children are the filter row and the
/// rename prompt.
impl KeyLayer for RecorderView {
    fn on_key(&mut self, key: KeyEvent, phase: Phase, ctx: &mut Ctx) -> Flow<Action> {
        if phase == Phase::Capture || self.child().is_some() {
            return Flow::Pass;
        }
        self.session_key(key, &ctx.store.recorder).or_pass()
    }

    fn child(&self) -> Option<LayerId> {
        if self.rename.is_some() {
            Some(LayerId::RecRename)
        } else {
            self.pane
                .on_filter()
                .then_some(LayerId::Filter(Pane::RecSessions))
        }
    }
}

/// The rename prompt's layer: takes every key.
pub struct RenamePrompt<'a>(pub &'a mut RecorderView);

impl KeyLayer for RenamePrompt<'_> {
    fn on_key(&mut self, key: KeyEvent, phase: Phase, _: &mut Ctx) -> Flow<Action> {
        if phase == Phase::Capture {
            return Flow::Pass;
        }
        self.0.rename_key(key).or_block()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceKey {
    Up,
    Down,
    Apply,
    Cancel,
}

/// The source picker's table (help section `Source`).
pub const SOURCE_KEYS: &[Binding<SourceKey>] = &[
    Binding {
        pats: &[
            (KeyPat::any(KeyCode::Up), SourceKey::Up),
            (KeyPat::any(KeyCode::Down), SourceKey::Down),
        ],
        keys: "↑↓",
        help: "select a source",
        bar: None,
    },
    Binding {
        pats: &[(KeyPat::any(KeyCode::Enter), SourceKey::Apply)],
        keys: "⏎",
        help: "record from it (from the next recording)",
        bar: Some("choose"),
    },
    Binding {
        pats: &[(KeyPat::any(KeyCode::Esc), SourceKey::Cancel)],
        keys: "Esc",
        help: "cancel",
        bar: Some("cancel"),
    },
];

/// The source picker popup (`Modal(Source)`): it takes every key.
pub struct SourcePicker<'a>(pub &'a mut RecorderView);

impl KeyLayer for SourcePicker<'_> {
    fn on_key(&mut self, key: KeyEvent, phase: Phase, _: &mut Ctx) -> Flow<Action> {
        if phase == Phase::Capture {
            return Flow::Pass;
        }
        let Some(k) = lookup(&[SOURCE_KEYS], key, phase) else {
            return Flow::Block;
        };
        let v = &mut *self.0;
        let last = v.sources.len().saturating_sub(1);
        Flow::Handled(match (k, v.picker) {
            (SourceKey::Cancel, _) => Action::CloseModal,
            (SourceKey::Up, Some(i)) => {
                v.picker = Some(i.saturating_sub(1));
                Action::Redraw
            }
            (SourceKey::Down, Some(i)) => {
                v.picker = Some((i + 1).min(last));
                Action::Redraw
            }
            (SourceKey::Apply, Some(i)) if i < v.sources.len() => {
                v.source = Some(v.sources[i].id.clone());
                Action::CloseModal
            }
            _ => return Flow::Block,
        })
    }
}

/// The source picker: one row per source, `✓` on the current one, its kind on the right.
pub fn draw_source_popup(f: &mut Frame, area: Rect, app: &App) {
    let v = &app.recorder;
    let kind = |k| match k {
        RecorderSourceKind::Loopback => "loopback",
        RecorderSourceKind::Input => "input",
    };
    let name_w = v
        .sources
        .iter()
        .map(|s| s.name.chars().count())
        .max()
        .unwrap_or(0)
        .max(20);
    let width = (name_w as u16 + 2 + 2 + 8 + 2).min(area.width);
    let rows = v.sources.len().max(1) as u16;
    let height = (rows + 2).min(area.height);
    let [popup] = Layout::horizontal([Constraint::Length(width)])
        .flex(Flex::Center)
        .areas(area);
    let [popup] = Layout::vertical([Constraint::Length(height)])
        .flex(Flex::Center)
        .areas(popup);
    let inner = app
        .theme
        .floating(f, area, popup, " Record from (Esc cancels) ");
    let Some(cursor) = v.picker else {
        f.render_widget(Paragraph::new("loading…").dim(), inner);
        return;
    };
    if v.sources.is_empty() {
        f.render_widget(Paragraph::new("no sources").dim(), inner);
        return;
    }
    let current = v.current_source();
    let room = usize::from(inner.width).saturating_sub(2 + 1 + 8);
    let lines: Vec<Line> = v
        .sources
        .iter()
        .enumerate()
        .map(|(i, s)| {
            let tick = if Some(i) == current { "✓ " } else { "  " };
            let name = fit(&s.name, room);
            let pad = room.saturating_sub(Span::raw(name.as_str()).width()) + 1;
            let line = Line::from(vec![
                Span::styled(tick, app.theme.palette.active.bold()),
                Span::raw(name),
                Span::raw(" ".repeat(pad)),
                Span::raw(format!("{:>8}", kind(s.kind))).dim(),
            ]);
            if i == cursor { line.reversed() } else { line }
        })
        .collect();
    app.hits.push(
        Rect {
            height: inner.height.min(rows),
            ..inner
        },
        Hit::List {
            list: ListId::RecSources,
            first: 0,
        },
    );
    f.render_widget(Paragraph::new(lines), inner);
}

/// `142.3 MB`, `512 kB`.
fn fmt_bytes(bytes: u64) -> String {
    if bytes >= 1_000_000_000 {
        format!("{:.2} GB", bytes as f64 / 1e9)
    } else if bytes >= 1_000_000 {
        format!("{:.1} MB", bytes as f64 / 1e6)
    } else {
        format!("{} kB", bytes / 1000)
    }
}

/// `48 kHz · stereo`.
fn fmt_format(rate: u32, channels: u16) -> String {
    let khz = if rate.is_multiple_of(1000) {
        format!("{}", rate / 1000)
    } else {
        format!("{:.1}", f64::from(rate) / 1000.0)
    };
    let ch = match channels {
        1 => "mono".to_string(),
        2 => "stereo".to_string(),
        n => format!("{n} ch"),
    };
    format!("{khz} kHz · {ch}")
}

/// `    -40       -20    -6 0`: the meters' dB marks under their segments (2 dB each).
fn meter_scale() -> Line<'static> {
    let mut cells = vec![' '; 4 + SEGMENTS + 1];
    for (db, text) in [(-40, "-40"), (-20, "-20"), (-6, "-6"), (0, "0")] {
        let at = 4 + usize::try_from((db + 40) / 2).unwrap_or(0);
        for (i, c) in text.chars().enumerate() {
            if let Some(cell) = cells.get_mut(at + i) {
                *cell = c;
            }
        }
    }
    Line::styled(cells.into_iter().collect::<String>(), Style::new().dim())
}

/// The panel right of the cassette: state + counter, limit, L/R meters with their scale,
/// size, dropped frames, rate and channels. `roomy` (10 rows): with the limit and blank
/// rows between the groups; else 7 rows.
/// Spinner frames of the `STARTING` badge.
const SPINNER: [char; 4] = ['◐', '◓', '◑', '◒'];

/// The panel's first line while `recorder.start` runs.
fn starting_line(t: Duration) -> Line<'static> {
    let c = SPINNER[(t.as_millis() / 150 % 4) as usize];
    Line::from(vec![
        Span::styled(
            format!("{c} STARTING"),
            Style::new().fg(Color::Yellow).bold(),
        ),
        Span::raw("  opening the source…").dim(),
    ])
}

pub fn panel_lines(
    status: &RecorderStatus,
    (levels, peaks): ([u8; 2], [u8; 2]),
    t: Duration,
    roomy: bool,
    p: &crate::theme::Palette,
) -> Vec<Line<'static>> {
    let idle = status.state == RecorderState::Idle;
    let (badge, style) = match status.state {
        RecorderState::Recording => ("● REC", Style::new().fg(Color::Red).bold()),
        RecorderState::Paused => ("⏸ PAUSE", Style::new().fg(Color::Yellow).bold()),
        RecorderState::Idle => ("■ STOP", Style::new().fg(Color::DarkGray).bold()),
    };
    let blink_off = status.state == RecorderState::Paused && (t.as_millis() / 500) % 2 == 1;
    let elapsed = if idle { 0 } else { status.elapsed_ms };
    let counter = Span::styled(
        format!("  {}", fmt_ms(elapsed)),
        if blink_off {
            Style::new().fg(Color::DarkGray).bold()
        } else {
            Style::new().bold()
        },
    );
    let mut lines = vec![Line::from(vec![Span::styled(badge, style), counter])];
    let limit = if status.limit_ms > 0 {
        status.limit_ms
    } else {
        DEFAULT_LIMIT_MS
    };
    if roomy {
        lines.push(Line::styled(
            format!("of {}", fmt_ms(limit)),
            Style::new().dim(),
        ));
        lines.push(Line::raw(""));
    }
    lines.extend(level_meters(levels, peaks, p));
    lines.push(meter_scale());
    if roomy {
        lines.push(Line::raw(""));
    }
    let value = |label: &str, v: String, style: Style| {
        Line::from(vec![
            Span::styled(format!("{label:<8}"), Style::new().dim()),
            Span::styled(v, style),
        ])
    };
    if idle {
        lines.push(value("size", "—".into(), Style::new().dim()));
        lines.push(value("dropped", "—".into(), Style::new().dim()));
        lines.push(value("format", "—".into(), Style::new().dim()));
    } else {
        lines.push(value("size", fmt_bytes(status.bytes), Style::new()));
        let dropped = if status.dropped_frames > 0 {
            Style::new().fg(Color::Red).bold()
        } else {
            Style::new()
        };
        lines.push(value("dropped", status.dropped_frames.to_string(), dropped));
        lines.push(value(
            "format",
            fmt_format(status.sample_rate, status.channels),
            Style::new(),
        ));
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(l: &Line) -> String {
        l.spans.iter().map(|s| s.content.as_ref()).collect()
    }

    fn status(state: RecorderState) -> RecorderStatus {
        RecorderStatus {
            state,
            session_id: Some("s1".into()),
            source: Some("mon".into()),
            source_name: Some("Monitor of Speakers".into()),
            sample_rate: 48_000,
            channels: 2,
            elapsed_ms: 61_000,
            limit_ms: DEFAULT_LIMIT_MS,
            bytes: 142_300_000,
            dropped_frames: 0,
            message: None,
        }
    }

    #[test]
    fn keys_send_what_the_state_allows() {
        use RecorderState::{Idle, Paused, Recording};
        assert_eq!(
            RecKey::Rec.method(Idle, Some("mon")),
            Some(Method::RecorderStart {
                source: Some("mon".into())
            })
        );
        assert_eq!(
            RecKey::Rec.method(Idle, None),
            Some(Method::RecorderStart { source: None })
        );
        assert_eq!(RecKey::Rec.method(Recording, None), None);
        assert_eq!(
            RecKey::Rec.method(Paused, None),
            Some(Method::RecorderResume {})
        );
        assert_eq!(
            RecKey::Pause.method(Recording, None),
            Some(Method::RecorderPause {})
        );
        assert_eq!(
            RecKey::Pause.method(Paused, None),
            Some(Method::RecorderResume {})
        );
        assert_eq!(RecKey::Pause.method(Idle, None), None);
        assert_eq!(
            RecKey::Stop.method(Paused, None),
            Some(Method::RecorderStop {})
        );
        assert_eq!(RecKey::Stop.method(Idle, None), None);
        assert!(RecKey::Rec.held(Paused) && RecKey::Pause.held(Paused));
        assert!(!RecKey::Rec.held(Idle) && !RecKey::Pause.held(Recording));
    }

    #[test]
    fn panel_shows_state_meters_and_numbers() {
        let lines = panel_lines(
            &status(RecorderState::Recording),
            ([255, 0], [255, 0]),
            Duration::ZERO,
            true,
            &crate::theme::TERMINAL,
        );
        let rows: Vec<String> = lines.iter().map(text).collect();
        assert_eq!(rows[0], "● REC  1:01");
        assert_eq!(rows[1], "of 4:00:00");
        assert_eq!(rows[3], format!("  L {}", "■".repeat(20)));
        assert_eq!(rows[4], format!("  R {}", "□".repeat(20)));
        assert_eq!(rows[5], "    -40       -20    -6 0");
        assert_eq!(rows[7], "size    142.3 MB");
        assert_eq!(rows[8], "dropped 0");
        assert_eq!(rows[9], "format  48 kHz · stereo");
        assert!(
            rows.iter()
                .all(|r| r.chars().count() <= usize::from(PANEL_WIDTH))
        );
        // Compact: no blank rows.
        let lines = panel_lines(
            &status(RecorderState::Recording),
            ([0; 2], [0; 2]),
            Duration::ZERO,
            false,
            &crate::theme::TERMINAL,
        );
        assert_eq!(lines.len(), 7);
        // Idle: a stopped deck at 0:00, no numbers.
        let rows: Vec<String> = panel_lines(
            &status(RecorderState::Idle),
            ([0; 2], [0; 2]),
            Duration::ZERO,
            true,
            &crate::theme::TERMINAL,
        )
        .iter()
        .map(text)
        .collect();
        assert_eq!(rows[0], "■ STOP  0:00");
        assert_eq!(rows[7], "size    —");
    }

    #[test]
    fn dropped_frames_are_red_and_formats_read_well() {
        let mut s = status(RecorderState::Recording);
        s.dropped_frames = 12;
        let lines = panel_lines(
            &s,
            ([0; 2], [0; 2]),
            Duration::ZERO,
            false,
            &crate::theme::TERMINAL,
        );
        let dropped = &lines[5].spans[1];
        assert_eq!(
            (dropped.content.as_ref(), dropped.style.fg),
            ("12", Some(Color::Red))
        );
        assert_eq!(fmt_format(44_100, 1), "44.1 kHz · mono");
        assert_eq!(fmt_format(96_000, 6), "96 kHz · 6 ch");
        assert_eq!(fmt_bytes(512_000), "512 kB");
        assert_eq!(fmt_bytes(3_210_000_000), "3.21 GB");
    }

    #[test]
    fn title_source_and_label_follow_the_state() {
        let mut v = RecorderView::default();
        let mut s = status(RecorderState::Recording);
        assert_eq!(v.source_name(&s), Some("Monitor of Speakers"));
        assert_eq!(v.label(&s), None, "sessions not fetched yet");
        v.sessions = vec![RecordingSession {
            id: "s1".into(),
            name: "Radio".into(),
            source: "mon".into(),
            source_name: "Monitor of Speakers".into(),
            created_ms: 0,
            duration_ms: 0,
            sample_rate: 48_000,
            channels: 2,
            state: yamp_proto::RecordingState::Recording,
            saved: false,
            segments: vec![],
            shared: Default::default(),
        }];
        assert_eq!(v.label(&s), Some("Radio"));
        s.state = RecorderState::Idle;
        assert_eq!(v.label(&s), None, "idle: a blank tape");
        assert_eq!(v.source_name(&s), None, "no sources fetched, none chosen");
        v.sources = vec![
            RecorderSource {
                id: "mic".into(),
                name: "Mic".into(),
                kind: yamp_proto::RecorderSourceKind::Input,
                default: false,
            },
            RecorderSource {
                id: "mon".into(),
                name: "Monitor".into(),
                kind: yamp_proto::RecorderSourceKind::Loopback,
                default: true,
            },
        ];
        assert_eq!(v.source_name(&s), Some("Monitor"));
        v.source = Some("mic".into());
        assert_eq!(v.source_name(&s), Some("Mic"));
    }
}
