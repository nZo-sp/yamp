//! The Recorder editor (spec 047 D12): the waveform pane and the segment list of an open
//! session. The model (zoom, cursor, segment operations) is [`crate::recorder_edit`];
//! this is its state in the view, the keys, the mouse and the drawing.
//!
//! Edits are sent with `recorder.update` [`DEBOUNCE`] after the last one (and before the
//! editor closes or another session opens). The waveform is fetched for the visible range
//! after each draw that changed it ([`EditState::wave_request`]).
//!
//! Gap detection (`g`, spec 047 D8) opens a small form; its reply is a proposal drawn on
//! the waveform until it is applied (`a`) or discarded (`Esc`). Preview (D10): `space`
//! plays from the cursor (or stops), `⏎` plays the selected segment; the playhead follows
//! the `RecorderPreview` events.
//!
//! Save (`S`, D11) asks first; the app then sends the current segments
//! ([`RecorderView::begin_save`]) and, once that update is in, `recorder.save`. Edits are
//! refused while the save runs; its progress shows in the waveform's info line.

use std::cell::Cell;
use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use yamp_proto::{Method, RecordingSession, Segment, SegmentMeta, Waveform};

use super::recorder::RecorderView;
use super::waveform::{self, Wave};
use super::{Action, fit, fmt_ms};
use crate::app::{App, Pane};
use crate::mouse::{Hit, ListId};
use crate::notice::Level;
use crate::recorder_edit::{COARSE, Edge, Editor, MIN_SEGMENT_MS};
use crate::route::{Binding, Ctx, Flow, KeyLayer, KeyPat, Phase, lookup};

/// Time from the last edit to its `recorder.update`.
pub const DEBOUNCE: Duration = Duration::from_millis(400);

/// The open session's editor state.
#[derive(Debug)]
pub struct EditState {
    pub id: String,
    pub ed: Editor,
    /// The last `recorder.waveform` reply (may cover another range than the view).
    pub wave: Waveform,
    /// The last waveform request; only its reply is used (replies may come out of order).
    wave_asked: Option<WaveKey>,
    /// The waveform's width in cells at the last draw (0 before the first one).
    pub width: Cell<u16>,
    /// The segment list's first shown row at the last draw.
    seg_top: Cell<usize>,
    /// The boundary a mouse drag moves.
    drag: Option<(usize, Edge)>,
    /// The shared metadata (sent with every update).
    pub shared: SegmentMeta,
    /// A new session name, sent with the next update.
    pub name: Option<String>,
    /// A gap detection proposal (empty = none).
    pub proposal: Vec<Segment>,
}

/// `(from_ms, to_ms, buckets)` of a `recorder.waveform` request.
pub type WaveKey = (u64, u64, u32);

/// The gap detection parameters (spec 047 D8 defaults).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GapParams {
    pub threshold_db: f32,
    pub min_gap_ms: u64,
}

impl Default for GapParams {
    fn default() -> Self {
        Self {
            threshold_db: -50.0,
            min_gap_ms: 1500,
        }
    }
}

impl EditState {
    pub fn new(s: &RecordingSession) -> Self {
        Self {
            id: s.id.clone(),
            ed: Editor::new(s.duration_ms, s.segments.clone()),
            wave: Waveform::default(),
            wave_asked: None,
            width: Cell::new(0),
            seg_top: Cell::new(0),
            drag: None,
            shared: s.shared.clone(),
            name: None,
            proposal: Vec::new(),
        }
    }

    fn w(&self) -> u16 {
        self.width.get().max(1)
    }

    /// The last waveform request (sent with its tag).
    pub fn wave_asked(&self) -> Option<WaveKey> {
        self.wave_asked
    }

    /// The `recorder.waveform` the visible range needs, if not asked yet (two buckets per
    /// cell, one per braille dot column).
    pub fn wave_request(&mut self) -> Option<Method> {
        let width = self.width.get();
        if width == 0 {
            return None;
        }
        let (from, to) = self.ed.view(width);
        let buckets = (u32::from(width) * 2).min(4096);
        let key = (from, to, buckets);
        if self.wave_asked == Some(key) {
            return None;
        }
        self.wave_asked = Some(key);
        Some(Method::RecorderWaveform {
            id: self.id.clone(),
            from_ms: from,
            to_ms: Some(to),
            buckets,
        })
    }

    /// The `recorder.update` with the current segments and shared values (and the new
    /// name, until a reply carries it: [`RecorderView::update_session`]).
    fn take_update(&mut self) -> Method {
        Method::RecorderUpdate {
            id: self.id.clone(),
            name: self.name.clone(),
            segments: Some(self.ed.segments.clone()),
            shared: Some(self.shared.clone()),
        }
    }
}

impl RecorderView {
    /// Closes the editor (the caller flushed the pending update). Its segments, shared
    /// values and name go into the sessions list at once, so reopening before the update's
    /// reply shows them, not the old ones.
    pub fn close_editor(&mut self) -> Option<EditState> {
        let e = self.edit.take()?;
        self.form = None;
        self.meta_edit = None;
        if let Some(s) = self.sessions.iter().find(|s| s.id == e.id) {
            let mut s = s.clone();
            s.segments = e.ed.segments.clone();
            s.shared = e.shared.clone();
            if let Some(name) = &e.name {
                s.name = name.clone();
            }
            self.update_session(s);
        }
        Some(e)
    }

    /// The connection dropped: no reply or event will end a preview or a save it
    /// started. Returns whether a save was running.
    pub fn on_disconnected(&mut self) -> bool {
        self.starting = false;
        self.playhead = None;
        self.preview = None;
        self.saving.take().is_some()
    }

    /// Opens session `id` in the editor (the caller flushed the pending update).
    pub fn open_editor(&mut self, id: &str) -> bool {
        let Some(s) = self.sessions.iter().find(|s| s.id == id) else {
            return false;
        };
        self.edit = Some(EditState::new(s));
        self.form = None;
        self.meta_edit = None;
        self.meta_row = 0;
        true
    }

    /// When the pending `recorder.update` is due.
    pub fn due(&self) -> Option<Instant> {
        self.pending
    }

    /// The pending `recorder.update`, now (it is no longer pending).
    pub fn take_update(&mut self) -> Option<Method> {
        self.pending.take()?;
        self.edit.as_mut().map(EditState::take_update)
    }

    /// An edit happened: (re)starts the update timer.
    pub(super) fn touch(&mut self) {
        self.pending = Some(Instant::now() + DEBOUNCE);
    }

    /// A `recorder.waveform` reply for session `id` and request `asked`; a reply to an
    /// older request is dropped.
    pub fn set_wave(&mut self, id: &str, asked: WaveKey, wave: Waveform) {
        if let Some(e) = self
            .edit
            .as_mut()
            .filter(|e| e.id == id && e.wave_asked == Some(asked))
        {
            e.wave = wave;
        }
    }

    /// A `recorder.detect_gaps` reply for session `id`: the proposal to show. An empty
    /// one is a toast.
    pub fn set_proposal(&mut self, id: &str, segments: Vec<Segment>) -> Option<String> {
        let e = self.edit.as_mut().filter(|e| e.id == id)?;
        if segments.is_empty() {
            e.proposal.clear();
            return Some("no audio above the threshold".into());
        }
        // Clicks between short gaps can make tiny segments; edits need MIN_SEGMENT_MS.
        let all = segments.len();
        let segments: Vec<Segment> = segments
            .into_iter()
            .filter(|s| s.end_ms >= s.start_ms + MIN_SEGMENT_MS)
            .collect();
        let n = segments.len();
        e.proposal = segments;
        let dropped = match all - n {
            0 => String::new(),
            d => format!(" ({d} under 0.5 s left out)"),
        };
        if n == 0 {
            return Some(format!("no segment of at least 0.5 s{dropped}"));
        }
        Some(format!(
            "{n} segments proposed{dropped}: a applies, Esc discards"
        ))
    }

    /// A `RecorderPreview` event: the playhead (`None`: the preview ended). A playhead
    /// that leaves the open session's view scrolls it (a page that starts there).
    pub fn set_playhead(&mut self, position_ms: Option<u64>) {
        self.playhead = position_ms;
        let Some(p) = position_ms else {
            self.preview = None;
            return;
        };
        if let Some(e) = self.edit.as_mut()
            && self.preview.as_deref() == Some(e.id.as_str())
        {
            let w = e.w();
            let (from, to) = e.ed.view(w);
            if p < from || p >= to {
                let per = e.ed.ms_per_col(w).max(1) as i64;
                e.ed.scroll((p as i64 - from as i64) / per, w);
            }
        }
    }

    /// The playhead of the open session's preview.
    pub fn playhead_of(&self, id: &str) -> Option<u64> {
        self.playhead
            .filter(|_| self.preview.as_deref() == Some(id))
    }

    /// `recorder.preview` of the open session from `from_ms` (to `to_ms`).
    fn preview(&mut self, from_ms: u64, to_ms: Option<u64>) -> Action {
        let Some(e) = self.edit.as_ref() else {
            return Action::Ignored;
        };
        let id = e.id.clone();
        self.preview = Some(id.clone());
        Action::Command(Method::RecorderPreview { id, from_ms, to_ms })
    }

    /// Whether this client's save of the open session runs.
    pub fn is_saving(&self) -> bool {
        let (Some(e), Some((id, ..))) = (&self.edit, &self.saving) else {
            return false;
        };
        &e.id == id
    }

    /// The confirmed save of session `id`: the `recorder.update` to send first (the
    /// current segments and metadata, so the save uses them). Marks the save as running.
    pub fn begin_save(&mut self, id: &str) -> Option<Method> {
        let e = self.edit.as_mut().filter(|e| e.id == id)?;
        let total = e.ed.segments.len() as u32;
        self.pending = None;
        let m = e.take_update();
        self.saving = Some((id.to_string(), 0, total));
        Some(m)
    }

    /// The top bar's note while this client's save runs (seen from every view):
    /// `saving "name" done/total`.
    pub fn save_note(&self) -> Option<String> {
        let (id, done, total) = self.saving.as_ref()?;
        let name = self
            .sessions
            .iter()
            .find(|s| &s.id == id)
            .map_or(id.as_str(), |s| s.name.as_str());
        let mut short = super::fit(name, 30);
        if short.len() < name.len() {
            short.pop();
            short.push('…');
        }
        Some(format!("saving \"{short}\" {done}/{total}"))
    }

    /// A `RecorderSaveProgress` of this client's save.
    pub fn save_progress(&mut self, id: &str, done: u32, total: u32) {
        if let Some(s) = self.saving.as_mut().filter(|s| s.0 == id) {
            s.1 = done;
            s.2 = total;
        }
    }

    /// This client's save of `id` ended (`RecorderSaved` or a failed request): whether
    /// it was ours.
    pub fn end_save(&mut self, id: &str) -> bool {
        if self.saving.as_ref().is_some_and(|s| s.0 == id) {
            self.saving = None;
            true
        } else {
            false
        }
    }

    /// A segment edit's result: marks the change, or the error as a toast.
    fn edited(&mut self, r: Result<(), &'static str>) -> Action {
        match r {
            Ok(()) => {
                self.touch();
                Action::Redraw
            }
            Err(m) => Action::Notice(Level::Info, m.into()),
        }
    }

    /// A key of the waveform pane ([`WAVE_KEYS`], [`SEGMENT_KEYS`]).
    pub fn wave_key(&mut self, key: KeyEvent) -> Action {
        let Some(k) = lookup(&[WAVE_KEYS, SEGMENT_KEYS], key, Phase::Bubble) else {
            return Action::Ignored;
        };
        self.edit_key(k)
    }

    /// A key of the segment list ([`SEGMENT_KEYS`]).
    pub fn segments_key(&mut self, key: KeyEvent) -> Action {
        let Some(k) = lookup(&[SEGMENT_KEYS], key, Phase::Bubble) else {
            return Action::Ignored;
        };
        self.edit_key(k)
    }

    fn edit_key(&mut self, k: EditKey) -> Action {
        let Some(e) = self.edit.as_mut() else {
            return Action::Ignored;
        };
        let w = e.w();
        let edits = !matches!(
            k,
            EditKey::Cursor(_)
                | EditKey::Home
                | EditKey::End
                | EditKey::Page(_)
                | EditKey::ZoomIn
                | EditKey::ZoomOut
                | EditKey::Fit
                | EditKey::Select(_)
                | EditKey::Preview
                | EditKey::PreviewSegment
                | EditKey::Close
        );
        if edits && self.saving.as_ref().is_some_and(|s| s.0 == e.id) {
            return Action::Notice(Level::Info, "saving: wait until it ends".into());
        }
        match k {
            EditKey::Save if e.ed.segments.is_empty() => {
                return Action::Notice(Level::Info, "no segments to save".into());
            }
            EditKey::Save => return Action::RecSave(e.id.clone()),
            EditKey::Close if !e.proposal.is_empty() => {
                e.proposal.clear();
                return Action::Redraw;
            }
            EditKey::Apply if e.proposal.is_empty() => {
                return Action::Notice(Level::Info, "no proposal: g detects gaps".into());
            }
            EditKey::Apply => {
                let p = std::mem::take(&mut e.proposal);
                e.ed.set_segments(p);
                e.ed.select(0, w);
                self.touch();
                return Action::Redraw;
            }
            EditKey::Gaps => return self.open_gaps(),
            EditKey::Preview
                if self.playhead.is_some() && self.preview.as_deref() == Some(e.id.as_str()) =>
            {
                return Action::Command(Method::RecorderPreviewStop {});
            }
            EditKey::Preview => {
                let from = e.ed.cursor_ms;
                return self.preview(from, None);
            }
            EditKey::PreviewSegment => {
                let Some(s) = e.ed.segments.get(e.ed.selected) else {
                    return Action::Notice(Level::Info, "No segment selected".into());
                };
                let (from, to) = (s.start_ms, s.end_ms);
                return self.preview(from, Some(to));
            }
            _ => {}
        }
        let ed = &mut e.ed;
        let r = match k {
            EditKey::Close => return Action::RecClose,
            EditKey::Apply
            | EditKey::Gaps
            | EditKey::Preview
            | EditKey::PreviewSegment
            | EditKey::Save => {
                return Action::Ignored;
            }
            EditKey::Cursor(cols) => {
                ed.nudge_cursor(cols, w);
                return Action::Redraw;
            }
            EditKey::Home => {
                ed.set_cursor(0, w);
                return Action::Redraw;
            }
            EditKey::End => {
                ed.set_cursor(ed.duration_ms, w);
                return Action::Redraw;
            }
            EditKey::Page(dir) => {
                ed.scroll(dir * i64::from(w), w);
                return Action::Redraw;
            }
            EditKey::ZoomIn => {
                ed.zoom_in(w);
                return Action::Redraw;
            }
            EditKey::ZoomOut => {
                ed.zoom_out(w);
                return Action::Redraw;
            }
            EditKey::Fit => {
                while ed.zoom_out(w) {}
                return Action::Redraw;
            }
            EditKey::Select(step) => {
                let i = ed.selected.saturating_add_signed(step as isize);
                ed.select(i, w);
                return Action::Redraw;
            }
            EditKey::CropStart => ed.crop_start(),
            EditKey::CropEnd => ed.crop_end(),
            EditKey::Split => ed.split(),
            EditKey::Delete => ed.delete(),
            EditKey::Merge => ed.merge_next(),
            EditKey::NudgeStart(cols) => ed.nudge_boundary(Edge::Start, cols, w),
            EditKey::NudgeEnd(cols) => ed.nudge_boundary(Edge::End, cols, w),
        };
        self.edited(r)
    }

    /// A mouse press (`drag` false) or drag over the waveform at column `col`: a press
    /// near a boundary grabs it (and selects its segment), else moves the cursor; a drag
    /// moves the grabbed boundary, else the cursor.
    pub fn wave_mouse(&mut self, col: u16, drag: bool) -> bool {
        let Some(e) = self.edit.as_mut() else {
            return false;
        };
        let w = e.w();
        let (from, to) = e.ed.view(w);
        let ms = waveform::ms_of(col.min(w), from, to, w);
        let saving = self.saving.as_ref().is_some_and(|s| s.0 == e.id);
        if !drag {
            // Within one column of a boundary (not while saving: no edits then).
            e.drag = e.ed.boundary_at(ms, e.ed.ms_per_col(w)).filter(|_| !saving);
            if let Some((i, _)) = e.drag {
                e.ed.selected = i;
            } else if let Some(i) = e.ed.segment_at(ms) {
                e.ed.selected = i;
            }
            e.ed.set_cursor(ms, w);
            return true;
        }
        match e.drag {
            Some((i, edge)) => {
                let at = e.ed.move_boundary(i, edge, ms);
                e.ed.set_cursor(at, w);
                self.touch();
            }
            None => e.ed.set_cursor(ms, w),
        }
        true
    }

    /// A click on row `i` of the segment list.
    pub fn select_segment(&mut self, i: usize) -> bool {
        let Some(e) = self.edit.as_mut() else {
            return false;
        };
        if i >= e.ed.segments.len() {
            return false;
        }
        let w = e.w();
        e.ed.select(i, w);
        true
    }
}

/// What a waveform or segment list key does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditKey {
    Cursor(i64),
    Home,
    End,
    Page(i64),
    ZoomIn,
    ZoomOut,
    Fit,
    Select(i64),
    CropStart,
    CropEnd,
    Split,
    Delete,
    Merge,
    NudgeStart(i64),
    NudgeEnd(i64),
    Gaps,
    Apply,
    Preview,
    PreviewSegment,
    Save,
    Close,
}

const SHIFT: KeyModifiers = KeyModifiers::SHIFT;

/// The segment operations, shared by both panes.
const SEGMENT_OPS: &[Binding<EditKey>] = &[
    Binding {
        pats: &[
            (KeyPat::any(KeyCode::Up), EditKey::Select(-1)),
            (KeyPat::any(KeyCode::Down), EditKey::Select(1)),
        ],
        keys: "↑↓",
        help: "previous / next segment (the cursor goes to its start)",
        bar: None,
    },
    Binding {
        pats: &[
            (KeyPat::plain(KeyCode::Char('[')), EditKey::CropStart),
            (KeyPat::plain(KeyCode::Char(']')), EditKey::CropEnd),
        ],
        keys: "[  ]",
        help: "set the segment's start / end at the cursor",
        bar: Some("crop"),
    },
    Binding {
        pats: &[(KeyPat::plain(KeyCode::Char('x')), EditKey::Split)],
        keys: "x",
        help: "split the segment at the cursor",
        bar: Some("split"),
    },
    Binding {
        pats: &[
            (KeyPat::plain(KeyCode::Char('d')), EditKey::Delete),
            (KeyPat::any(KeyCode::Delete), EditKey::Delete),
        ],
        keys: "d  Del",
        help: "delete the segment (its range is not saved)",
        bar: Some("delete"),
    },
    Binding {
        pats: &[(KeyPat::plain(KeyCode::Char('m')), EditKey::Merge)],
        keys: "m",
        help: "merge the segment with the next one",
        bar: Some("merge"),
    },
    Binding {
        pats: &[
            (KeyPat::plain(KeyCode::Char(',')), EditKey::NudgeStart(-1)),
            (KeyPat::plain(KeyCode::Char('.')), EditKey::NudgeStart(1)),
            (KeyPat::plain(KeyCode::Char('<')), EditKey::NudgeEnd(-1)),
            (KeyPat::plain(KeyCode::Char('>')), EditKey::NudgeEnd(1)),
        ],
        keys: ",  .  <  >",
        help: "move the segment's start (, .) / end (< >) by one column",
        bar: None,
    },
    Binding {
        pats: &[(KeyPat::plain(KeyCode::Char(' ')), EditKey::Preview)],
        keys: "space",
        help: "preview from the cursor / stop the preview",
        bar: Some("play"),
    },
    Binding {
        pats: &[(KeyPat::any(KeyCode::Enter), EditKey::PreviewSegment)],
        keys: "⏎",
        help: "preview the segment",
        bar: None,
    },
    Binding {
        pats: &[
            (KeyPat::plain(KeyCode::Char('g')), EditKey::Gaps),
            (KeyPat::plain(KeyCode::Char('a')), EditKey::Apply),
        ],
        keys: "g  a",
        help: "detect gaps (proposes segments) / apply the proposal",
        bar: Some("gaps"),
    },
    Binding {
        pats: &[(KeyPat::plain(KeyCode::Char('S')), EditKey::Save)],
        keys: "S",
        help: "save the segments to the library as FLAC (asks first)",
        bar: Some("save"),
    },
    Binding {
        pats: &[(KeyPat::any(KeyCode::Esc), EditKey::Close)],
        keys: "Esc",
        help: "discard the proposal, else close the editor (back to the deck)",
        bar: None,
    },
];

/// The waveform pane's own keys (help section `Waveform`, before [`SEGMENT_KEYS`]).
pub const WAVE_KEYS: &[Binding<EditKey>] = &[
    Binding {
        pats: &[
            (
                KeyPat::any(KeyCode::Left).need(SHIFT),
                EditKey::Cursor(-COARSE),
            ),
            (
                KeyPat::any(KeyCode::Right).need(SHIFT),
                EditKey::Cursor(COARSE),
            ),
            (KeyPat::plain(KeyCode::Left), EditKey::Cursor(-1)),
            (KeyPat::plain(KeyCode::Right), EditKey::Cursor(1)),
        ],
        keys: "←→  S-←→",
        help: "move the cursor by one / ten columns",
        bar: Some("cursor"),
    },
    Binding {
        pats: &[
            (KeyPat::any(KeyCode::Home), EditKey::Home),
            (KeyPat::any(KeyCode::End), EditKey::End),
        ],
        keys: "Home  End",
        help: "cursor to the start / end of the recording",
        bar: None,
    },
    Binding {
        pats: &[
            (KeyPat::any(KeyCode::PageUp), EditKey::Page(-1)),
            (KeyPat::any(KeyCode::PageDown), EditKey::Page(1)),
        ],
        keys: "PgUp  PgDn",
        help: "scroll by a screen",
        bar: None,
    },
    Binding {
        pats: &[
            (KeyPat::plain(KeyCode::Char('z')), EditKey::ZoomIn),
            (KeyPat::plain(KeyCode::Char('Z')), EditKey::ZoomOut),
            (KeyPat::plain(KeyCode::Char('f')), EditKey::Fit),
        ],
        keys: "z  Z  f",
        help: "zoom in / out around the cursor, fit the whole recording",
        bar: Some("zoom"),
    },
];

/// The segment list's table (help section `Segments`; the waveform pane has these too).
pub const SEGMENT_KEYS: &[Binding<EditKey>] = SEGMENT_OPS;

/// The waveform pane (`Pane(RecWave)`).
pub struct WavePane<'a>(pub &'a mut RecorderView);

impl KeyLayer for WavePane<'_> {
    fn on_key(&mut self, key: KeyEvent, phase: Phase, _: &mut Ctx) -> Flow<Action> {
        if phase == Phase::Capture {
            return Flow::Pass;
        }
        self.0.wave_key(key).or_pass()
    }
}

/// The segment list (`Pane(RecSegments)`).
pub struct SegmentsPane<'a>(pub &'a mut RecorderView);

impl KeyLayer for SegmentsPane<'_> {
    fn on_key(&mut self, key: KeyEvent, phase: Phase, _: &mut Ctx) -> Flow<Action> {
        if phase == Phase::Capture {
            return Flow::Pass;
        }
        self.0.segments_key(key).or_pass()
    }
}

/// `m:ss.t`
fn fmt_tenths(ms: u64) -> String {
    format!("{}.{}", fmt_ms(ms), ms % 1000 / 100)
}

/// The zoom as shown in the title.
fn zoom_label(ed: &Editor, width: u16) -> String {
    if ed.is_fit() {
        return "fit".into();
    }
    match ed.ms_per_col(width) {
        ms if ms >= 1000 => format!("{} s/col", ms / 1000),
        ms => format!("{ms} ms/col"),
    }
}

/// The waveform pane.
pub fn draw_wave(f: &mut Frame, area: Rect, app: &App, e: &EditState, name: &str) {
    app.hits.push(area, Hit::Pane(Pane::RecWave));
    let focused = app.focused(Pane::RecWave);
    let inner = app.theme.pane(
        f,
        area,
        Line::from(vec![
            Span::raw(" Editor · ").bold(),
            Span::raw(name.to_string()),
            Span::raw(" "),
        ]),
        focused,
    );
    if inner.is_empty() {
        return;
    }
    e.width.set(inner.width);
    let ed = &e.ed;
    let (from, to) = ed.view(inner.width);
    let playhead = app.recorder.playhead_of(&e.id);
    let pal = app.theme.palette;
    let mut info = Vec::new();
    if !e.proposal.is_empty() {
        let n = e.proposal.len();
        info.push(Span::styled(
            format!(" proposal: {n} segments (a / Esc) "),
            pal.highlight,
        ));
    }
    if let Some((_, done, total)) = app.recorder.saving.as_ref().filter(|s| s.0 == e.id) {
        info.push(Span::styled(
            format!(" saving {done}/{total} "),
            pal.warning.bold(),
        ));
    }
    if let Some(p) = playhead {
        info.push(Span::styled(format!(" ▶ {}", fmt_tenths(p)), pal.active));
    }
    info.extend([
        Span::raw(format!(" cursor {}", fmt_tenths(ed.cursor_ms))),
        Span::styled(
            format!(" · {} / {}", fmt_ms(from), fmt_ms(ed.duration_ms)),
            pal.dim,
        ),
        Span::styled(format!(" · {} ", zoom_label(ed, inner.width)), pal.dim),
    ]);
    let info = Line::from(info);
    let wave_area = Rect {
        height: inner.height.saturating_sub(1),
        ..inner
    };
    let lines = waveform::draw(
        &Wave {
            data: &e.wave,
            from_ms: from,
            to_ms: to,
            cursor_ms: ed.cursor_ms,
            playhead_ms: playhead,
            segments: &ed.segments,
            selected: Some(ed.selected),
            proposal: &e.proposal,
        },
        wave_area.width,
        wave_area.height,
        pal,
    );
    app.theme.screen(f.buffer_mut(), wave_area);
    f.render_widget(Paragraph::new(lines), wave_area);
    app.hits.push(wave_area, Hit::Wave);
    let info_row = Rect {
        y: inner.y + inner.height - 1,
        height: 1,
        ..inner
    };
    f.render_widget(Paragraph::new(info).right_aligned(), info_row);
}

/// One segment row: number, start → end, length, title.
fn segment_row(i: usize, s: &Segment, width: usize) -> String {
    let title = s
        .title
        .clone()
        .unwrap_or_else(|| format!("Track {}", i + 1));
    let text = format!(
        " {:>2}  {:>9} → {:<9} {:>7}  {}",
        i + 1,
        fmt_tenths(s.start_ms),
        fmt_tenths(s.end_ms),
        fmt_ms(s.end_ms.saturating_sub(s.start_ms)),
        title
    );
    fit(&text, width)
}

/// The segment list pane.
pub fn draw_segments(f: &mut Frame, area: Rect, app: &App, e: &EditState) {
    if area.is_empty() {
        return;
    }
    app.hits.push(area, Hit::Pane(Pane::RecSegments));
    let focused = app.focused(Pane::RecSegments);
    let n = e.ed.segments.len();
    let inner = app
        .theme
        .pane(f, area, format!(" Segments ({n}) "), focused);
    if inner.is_empty() {
        return;
    }
    if n == 0 {
        f.render_widget(
            Paragraph::new(Line::styled(
                " no segments: [ or ] at the cursor adds one",
                app.theme.palette.dim,
            )),
            inner,
        );
        return;
    }
    let rows = usize::from(inner.height);
    let sel = e.ed.selected.min(n - 1);
    let mut top = e.seg_top.get().min(n.saturating_sub(rows));
    if sel < top {
        top = sel;
    } else if sel >= top + rows {
        top = sel + 1 - rows;
    }
    e.seg_top.set(top);
    let width = usize::from(inner.width);
    let lines: Vec<Line> = (top..n.min(top + rows))
        .map(|i| {
            let text = format!("{:<width$}", segment_row(i, &e.ed.segments[i], width));
            let style = match (i == sel, focused) {
                (true, true) => app.theme.cursor(true),
                (true, false) => Style::new().add_modifier(Modifier::BOLD),
                _ => Style::new(),
            };
            Line::styled(text, style)
        })
        .collect();
    f.render_widget(Paragraph::new(lines), inner);
    app.hits.push(
        inner,
        Hit::List {
            list: ListId::RecSegments,
            first: top,
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session() -> RecordingSession {
        RecordingSession {
            id: "a".into(),
            name: "A".into(),
            source: "mon".into(),
            source_name: "Monitor".into(),
            created_ms: 0,
            duration_ms: 100_000,
            sample_rate: 48_000,
            channels: 2,
            state: yamp_proto::RecordingState::Stopped,
            saved: false,
            segments: vec![Segment {
                start_ms: 0,
                end_ms: 100_000,
                ..Segment::default()
            }],
            shared: Default::default(),
        }
    }

    fn key(c: KeyCode) -> KeyEvent {
        KeyEvent::new(c, KeyModifiers::NONE)
    }

    fn view() -> RecorderView {
        let mut v = RecorderView {
            sessions: vec![session()],
            ..RecorderView::default()
        };
        assert!(v.open_editor("a"));
        v.edit.as_ref().unwrap().width.set(100); // 1 s per column
        v
    }

    #[test]
    fn keys_edit_and_mark_an_update() {
        let mut v = view();
        assert_eq!(v.wave_key(key(KeyCode::Right)), Action::Redraw);
        assert_eq!(v.due(), None, "cursor moves are not edits");
        v.wave_key(KeyEvent::new(KeyCode::Right, KeyModifiers::SHIFT));
        assert_eq!(v.edit.as_ref().unwrap().ed.cursor_ms, 11_000);
        assert_eq!(v.wave_key(key(KeyCode::Char('x'))), Action::Redraw);
        assert!(v.due().is_some());
        let m = v.take_update().unwrap();
        assert_eq!(
            m,
            Method::RecorderUpdate {
                id: "a".into(),
                name: None,
                segments: Some(vec![
                    Segment {
                        start_ms: 0,
                        end_ms: 11_000,
                        ..Segment::default()
                    },
                    Segment {
                        start_ms: 11_000,
                        end_ms: 100_000,
                        ..Segment::default()
                    },
                ]),
                shared: Some(SegmentMeta::default()),
            }
        );
        assert_eq!(v.take_update(), None);
        // A failing edit is a toast, not an update.
        v.wave_key(key(KeyCode::Char('m')));
        v.wave_key(key(KeyCode::Char('m')));
        assert!(matches!(
            v.segments_key(key(KeyCode::Char('m'))),
            Action::Notice(..)
        ));
        assert_eq!(v.segments_key(key(KeyCode::Esc)), Action::RecClose);
        // Zoom and cursor keys are waveform-only.
        assert_eq!(v.segments_key(key(KeyCode::Char('z'))), Action::Ignored);
        assert_eq!(v.wave_key(key(KeyCode::Char('z'))), Action::Redraw);
        assert!(!v.edit.as_ref().unwrap().ed.is_fit());
        v.wave_key(key(KeyCode::Char('f')));
        assert!(v.edit.as_ref().unwrap().ed.is_fit());
    }

    #[test]
    fn waveform_requests_follow_the_view() {
        let mut v = view();
        let e = v.edit.as_mut().unwrap();
        assert_eq!(
            e.wave_request(),
            Some(Method::RecorderWaveform {
                id: "a".into(),
                from_ms: 0,
                to_ms: Some(100_000),
                buckets: 200,
            })
        );
        assert_eq!(e.wave_request(), None);
        e.ed.zoom_in(100);
        assert!(e.wave_request().is_some());
        let asked = e.wave_asked().unwrap();
        e.width.set(0);
        assert_eq!(e.wave_request(), None, "not drawn yet");
        v.set_wave(
            "other",
            asked,
            Waveform {
                duration_ms: 1,
                ..Waveform::default()
            },
        );
        assert_eq!(v.edit.as_ref().unwrap().wave.duration_ms, 0);
        // A late reply to the fit request (replies may come out of order) is dropped.
        v.set_wave(
            "a",
            (0, 100_000, 200),
            Waveform {
                duration_ms: 2,
                ..Waveform::default()
            },
        );
        assert_eq!(v.edit.as_ref().unwrap().wave.duration_ms, 0);
        v.set_wave(
            "a",
            asked,
            Waveform {
                duration_ms: 1,
                ..Waveform::default()
            },
        );
        assert_eq!(v.edit.as_ref().unwrap().wave.duration_ms, 1);
    }

    #[test]
    fn mouse_moves_the_cursor_and_drags_boundaries() {
        let mut v = view();
        v.wave_key(key(KeyCode::Char('x'))); // can't split at 0: a toast
        v.wave_mouse(40, false);
        assert_eq!(v.edit.as_ref().unwrap().ed.cursor_ms, 40_000);
        v.wave_key(key(KeyCode::Char('x')));
        v.take_update();
        // Press on the boundary at 40 s, drag it to 45 s.
        v.wave_mouse(40, false);
        v.wave_mouse(45, true);
        let ed = &v.edit.as_ref().unwrap().ed;
        assert_eq!((ed.segments[0].end_ms, ed.cursor_ms), (45_000, 45_000));
        assert!(v.due().is_some());
        // Away from boundaries: the drag moves the cursor only.
        v.take_update();
        v.wave_mouse(70, false);
        v.wave_mouse(80, true);
        let ed = &v.edit.as_ref().unwrap().ed;
        assert_eq!(ed.cursor_ms, 80_000);
        assert_eq!(v.due(), None);
        assert!(v.select_segment(0));
        assert!(!v.select_segment(5));
        assert_eq!(v.edit.as_ref().unwrap().ed.cursor_ms, 0);
    }

    fn seg(start_ms: u64, end_ms: u64) -> Segment {
        Segment {
            start_ms,
            end_ms,
            ..Segment::default()
        }
    }

    #[test]
    fn gap_dialog_sends_detection_and_the_proposal_applies_or_discards() {
        let mut v = view();
        assert!(matches!(
            v.wave_key(key(KeyCode::Char('a'))),
            Action::Notice(..)
        ));
        assert_eq!(v.wave_key(key(KeyCode::Char('g'))), Action::Redraw);
        let form = v.form.as_ref().unwrap();
        assert_eq!((form.value(0), form.value(1)), ("-50", "1.5"));
        // Threshold -40, min gap 2.5 s.
        v.form_key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
        for c in "-40".chars() {
            v.form_key(key(KeyCode::Char(c)));
        }
        v.form_key(key(KeyCode::Tab));
        v.form_key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
        for c in "2,5".chars() {
            v.form_key(key(KeyCode::Char(c)));
        }
        assert_eq!(
            v.form_key(key(KeyCode::Enter)),
            Action::RecGaps(Method::RecorderDetectGaps {
                id: "a".into(),
                threshold_db: Some(-40.0),
                min_gap_ms: Some(2_500),
            })
        );
        assert!(v.form.is_none());
        // The next dialog starts from these values; a bad one keeps it open.
        v.segments_key(key(KeyCode::Char('g')));
        assert_eq!(v.form.as_ref().unwrap().value(0), "-40");
        v.form_key(key(KeyCode::Char('x')));
        assert!(matches!(
            v.form_key(key(KeyCode::Enter)),
            Action::Notice(Level::Error, _)
        ));
        v.form_key(key(KeyCode::Esc));
        assert!(v.form.is_none());

        // Replies: another session's is ignored, an empty one is a toast.
        assert_eq!(v.set_proposal("b", vec![seg(0, 1_000)]), None);
        assert!(v.set_proposal("a", vec![]).is_some());
        assert!(v.edit.as_ref().unwrap().proposal.is_empty());
        let p = vec![seg(1_000, 40_000), seg(42_000, 90_000)];
        assert!(v.set_proposal("a", p.clone()).is_some());
        // Esc discards it (the editor stays open), then closes.
        assert_eq!(v.wave_key(key(KeyCode::Esc)), Action::Redraw);
        assert!(v.edit.as_ref().unwrap().proposal.is_empty());
        assert_eq!(v.wave_key(key(KeyCode::Esc)), Action::RecClose);
        // `a` replaces the segments and marks an update.
        v.set_proposal("a", p.clone());
        assert_eq!(v.segments_key(key(KeyCode::Char('a'))), Action::Redraw);
        let e = v.edit.as_ref().unwrap();
        assert_eq!((e.ed.segments.clone(), e.proposal.len()), (p, 0));
        assert!(v.due().is_some());
    }

    #[test]
    fn proposal_leaves_out_short_segments() {
        let mut v = view();
        let text = v
            .set_proposal("a", vec![seg(1_000, 1_210), seg(2_000, 9_000)])
            .unwrap();
        assert!(text.contains("1 under 0.5 s"), "{text}");
        assert_eq!(v.edit.as_ref().unwrap().proposal, vec![seg(2_000, 9_000)]);
        assert!(v.set_proposal("a", vec![seg(0, 100)]).is_some());
        assert!(v.edit.as_ref().unwrap().proposal.is_empty());
    }

    #[test]
    fn disconnect_ends_preview_and_save() {
        let mut v = view();
        v.wave_key(key(KeyCode::Char(' ')));
        v.set_playhead(Some(1_000));
        v.saving = Some(("a".into(), 0, 2));
        assert!(v.on_disconnected());
        assert_eq!((v.playhead, v.preview.as_deref()), (None, None));
        assert!(!v.is_saving());
        assert!(!v.on_disconnected(), "only once");
        // Space previews again instead of sending a stop.
        assert!(matches!(
            v.wave_key(key(KeyCode::Char(' '))),
            Action::Command(Method::RecorderPreview { .. })
        ));
    }

    #[test]
    fn another_clients_preview_is_not_stopped() {
        let mut v = view();
        v.set_playhead(Some(1_000));
        assert!(matches!(
            v.wave_key(key(KeyCode::Char(' '))),
            Action::Command(Method::RecorderPreview { .. })
        ));
    }

    #[test]
    fn closing_keeps_the_edits_in_the_list() {
        let mut v = view();
        v.wave_mouse(30, false);
        v.segments_key(key(KeyCode::Char('x')));
        v.edit.as_mut().unwrap().name = Some("New".into());
        let segs = v.edit.as_ref().unwrap().ed.segments.clone();
        assert!(v.close_editor().is_some());
        assert!(v.open_editor("a"));
        assert_eq!(v.edit.as_ref().unwrap().ed.segments, segs);
        assert_eq!(v.sessions[0].name, "New");
    }

    #[test]
    fn preview_keys_and_playhead() {
        let mut v = view();
        v.wave_mouse(30, false);
        assert_eq!(
            v.wave_key(key(KeyCode::Char(' '))),
            Action::Command(Method::RecorderPreview {
                id: "a".into(),
                from_ms: 30_000,
                to_ms: None,
            })
        );
        assert_eq!(v.playhead_of("a"), None, "no position yet");
        v.set_playhead(Some(31_000));
        assert_eq!(v.playhead_of("a"), Some(31_000));
        assert_eq!(v.playhead_of("b"), None);
        // Zoomed in, a playhead past the view scrolls it.
        v.wave_key(key(KeyCode::Char('z')));
        let (_, to) = v.edit.as_ref().unwrap().ed.view(100);
        v.set_playhead(Some(to + 1_000));
        let (from, to2) = v.edit.as_ref().unwrap().ed.view(100);
        assert!(from <= to + 1_000 && to + 1_000 < to2, "{from}..{to2}");
        // Space again stops it.
        assert_eq!(
            v.segments_key(key(KeyCode::Char(' '))),
            Action::Command(Method::RecorderPreviewStop {})
        );
        v.set_playhead(None);
        assert_eq!((v.playhead, v.preview.as_deref()), (None, None));
        // ⏎ plays the selected segment.
        v.wave_key(key(KeyCode::Char('x')));
        v.wave_key(key(KeyCode::Down));
        assert_eq!(
            v.segments_key(key(KeyCode::Enter)),
            Action::Command(Method::RecorderPreview {
                id: "a".into(),
                from_ms: 30_000,
                to_ms: Some(100_000),
            })
        );
    }
}
