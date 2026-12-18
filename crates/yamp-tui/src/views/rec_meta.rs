//! The Recorder editor's metadata (spec 047 D9): the metadata pane (the session name, the
//! shared values and the selected segment's title, overrides and extra tags), edited
//! inline: `↑↓` pick a row, `⏎` edits it in place. An applied value updates the editor
//! state; the change goes out with the next debounced `recorder.update` (see
//! [`super::rec_editor`]). The gap detection dialog (`g`) is a form drawn in the pane's
//! place: its submit sends `recorder.detect_gaps`.

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::Frame;
use ratatui::layout::{Position, Rect};
use ratatui::style::{Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use yamp_proto::{Method, SegmentMeta};

use super::Action;
use super::input::{FORM_TEXT_KEYS, Prompt, PromptKey};
use super::meta_form::{FIELD_KEYS, FieldKey, Fields, FieldsKey};
use super::rec_editor::{EditState, GapParams};
use super::recorder::RecorderView;
use crate::app::{App, Pane};
use crate::mouse::Hit;
use crate::notice::Level;
use crate::route::{Binding, Ctx, Flow, KeyLayer, KeyPat, Phase, lookup};
use crate::theme::Palette;

/// The metadata labels after the first field (the name or the title), in row order.
const META_LABELS: [&str; 6] = ["artist", "album", "album artist", "year", "genre", "tags"];

/// The rows without a segment: the name and the shared values.
const SHARED_ROWS: usize = 7;
/// The rows with a segment: also its title and its own values.
const ALL_ROWS: usize = 14;
/// Width of a row's label column (` label` padded).
const LABEL_W: usize = 14;

/// What a metadata row edits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Field {
    Name,
    /// Shared value `i` (`META_LABELS[i]`).
    Shared(usize),
    Title,
    /// The segment's own value `i`: an override, or extra tags for `tags`.
    Own(usize),
}

impl Field {
    fn of(row: usize) -> Self {
        match row {
            0 => Self::Name,
            1..=6 => Self::Shared(row - 1),
            7 => Self::Title,
            r => Self::Own(r - 8),
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Name => "name",
            Self::Title => "title",
            Self::Shared(i) | Self::Own(i) => META_LABELS[i],
        }
    }
}

/// A metadata row being edited in place.
#[derive(Debug, Clone)]
pub struct MetaEdit {
    pub row: usize,
    /// The segment it edits (the selection can change under the edit).
    seg: usize,
    pub prompt: Prompt,
}

/// Value `i` of `m` as text (`""` = not set).
fn get(m: &SegmentMeta, i: usize) -> String {
    match i {
        0 => m.artist.clone().unwrap_or_default(),
        1 => m.album.clone().unwrap_or_default(),
        2 => m.album_artist.clone().unwrap_or_default(),
        3 => m.year.map(|y| y.to_string()).unwrap_or_default(),
        4 => m.genre.clone().unwrap_or_default(),
        _ => m.tags.join(", "),
    }
}

/// Sets value `i` of `m` from `v` (trimmed): empty = not set, a year in 1..=9999, tags
/// split at commas and deduped.
fn set(m: &mut SegmentMeta, i: usize, v: &str) -> Result<(), String> {
    let opt = Some(v.to_string()).filter(|v| !v.is_empty());
    match i {
        0 => m.artist = opt,
        1 => m.album = opt,
        2 => m.album_artist = opt,
        3 => {
            m.year = match v {
                "" => None,
                y => match y.parse::<u32>() {
                    Ok(n) if (1..=9999).contains(&n) => Some(n),
                    _ => return Err(format!("bad year `{y}`: use 1-9999, or empty")),
                },
            }
        }
        4 => m.genre = opt,
        _ => {
            let mut tags: Vec<String> = Vec::new();
            for t in v.split(',').map(str::trim).filter(|t| !t.is_empty()) {
                if !tags.iter().any(|x| x == t) {
                    tags.push(t.to_string());
                }
            }
            m.tags = tags;
        }
    }
    Ok(())
}

/// The gap dialog's values: a threshold in -120..=0 dB, a minimum gap in 0.1..=60 s.
fn parse_gaps(f: &Fields) -> Result<GapParams, String> {
    let threshold_db = match f.value(0).parse::<f32>() {
        Ok(t) if (-120.0..=0.0).contains(&t) => t,
        _ => return Err(format!("bad threshold `{}`: use -120 to 0 dB", f.value(0))),
    };
    let min_gap_ms = match f.value(1).replace(',', ".").parse::<f64>() {
        Ok(s) if (0.1..=60.0).contains(&s) => (s * 1000.0).round() as u64,
        _ => return Err(format!("bad minimum gap `{}`: use 0.1 to 60 s", f.value(1))),
    };
    Ok(GapParams {
        threshold_db,
        min_gap_ms,
    })
}

impl RecorderView {
    /// The session name the editor shows: the pending rename, else the session's.
    fn edit_name(&self) -> String {
        let Some(e) = self.edit.as_ref() else {
            return String::new();
        };
        e.name.clone().unwrap_or_else(|| {
            self.sessions
                .iter()
                .find(|s| s.id == e.id)
                .map(|s| s.name.clone())
                .unwrap_or_default()
        })
    }

    /// The metadata pane's row count (the segment rows only with a selected segment).
    fn meta_len(&self) -> usize {
        match &self.edit {
            Some(e) if e.ed.segments.get(e.ed.selected).is_some() => ALL_ROWS,
            _ => SHARED_ROWS,
        }
    }

    /// The metadata pane's cursor row, within the current rows.
    pub fn meta_row(&self) -> usize {
        self.meta_row.min(self.meta_len() - 1)
    }

    /// Starts editing metadata row `row` in place. A segment value starts from its own
    /// value, empty when it inherits the shared one.
    fn begin_meta_edit(&mut self, row: usize) -> Action {
        if self.is_saving() {
            return Action::Notice(Level::Info, "saving: wait until it ends".into());
        }
        let name = self.edit_name();
        let Some(e) = self.edit.as_ref() else {
            return Action::Ignored;
        };
        let seg = e.ed.selected;
        let field = Field::of(row);
        let text = match field {
            Field::Name => name,
            Field::Shared(i) => get(&e.shared, i),
            Field::Title | Field::Own(_) => {
                let Some(s) = e.ed.segments.get(seg) else {
                    return Action::Notice(Level::Info, "No segment selected".into());
                };
                match field {
                    Field::Own(i) => get(&s.overrides, i),
                    _ => s.title.clone().unwrap_or_default(),
                }
            }
        };
        self.meta_row = row;
        self.meta_edit = Some(MetaEdit {
            row,
            seg,
            prompt: Prompt::new(field.label(), text),
        });
        Action::Redraw
    }

    /// Applies the inline edit's value to the editor state (the update follows when it
    /// changed anything). The edit stays open.
    fn apply_meta_edit(&mut self) -> Result<(), String> {
        let current = self.edit.as_ref().and_then(|e| {
            self.sessions
                .iter()
                .find(|s| s.id == e.id)
                .map(|s| s.name.clone())
        });
        let (Some(m), Some(e)) = (self.meta_edit.as_ref(), self.edit.as_mut()) else {
            return Ok(());
        };
        let v = m.prompt.text.trim();
        let before = (e.name.clone(), e.shared.clone(), e.ed.segments.clone());
        match Field::of(m.row) {
            Field::Name => {
                if v.is_empty() {
                    return Err("the name can't be empty".into());
                }
                e.name = (current.as_deref() != Some(v)).then(|| v.to_string());
            }
            Field::Shared(i) => set(&mut e.shared, i, v)?,
            Field::Title => {
                let s = e.ed.segments.get_mut(m.seg).ok_or("the segment is gone")?;
                s.title = Some(v.to_string()).filter(|t| !t.is_empty());
            }
            Field::Own(i) => {
                let s = e.ed.segments.get_mut(m.seg).ok_or("the segment is gone")?;
                set(&mut s.overrides, i, v)?;
            }
        }
        if before != (e.name.clone(), e.shared.clone(), e.ed.segments.clone()) {
            self.touch();
        }
        Ok(())
    }

    /// Opens the gap detection dialog with the last parameters used.
    pub fn open_gaps(&mut self) -> Action {
        if self.edit.is_none() {
            return Action::Ignored;
        }
        let g = self.gaps;
        let secs = format!("{}", g.min_gap_ms as f64 / 1000.0);
        self.meta_edit = None;
        self.form = Some(Fields::new([
            ("threshold dB", format!("{}", g.threshold_db)),
            ("min gap (s)", secs),
        ]));
        Action::Redraw
    }

    /// The submitted gap dialog: keeps its values and sends `recorder.detect_gaps`.
    fn submit_gaps(&mut self) -> Action {
        let (Some(form), Some(e)) = (self.form.as_ref(), self.edit.as_ref()) else {
            return Action::Ignored;
        };
        match parse_gaps(form) {
            Ok(g) => {
                let m = Method::RecorderDetectGaps {
                    id: e.id.clone(),
                    threshold_db: Some(g.threshold_db),
                    min_gap_ms: Some(g.min_gap_ms),
                };
                self.gaps = g;
                self.form = None;
                Action::RecGaps(m)
            }
            Err(m) => Action::Notice(Level::Error, m),
        }
    }

    /// A key in the gap dialog or the inline metadata edit (whichever is open).
    pub fn form_key(&mut self, key: KeyEvent) -> Action {
        if let Some(form) = self.form.as_mut() {
            return match form.on_key(key) {
                FieldsKey::Editing => Action::Redraw,
                FieldsKey::Cancel => {
                    self.form = None;
                    Action::Redraw
                }
                FieldsKey::Submit => self.submit_gaps(),
            };
        }
        self.meta_edit_key(key)
    }

    /// A key in the inline edit: `⏎` applies it, `Esc` cancels; `↑↓`/`Tab`/`S-Tab`
    /// apply it and edit the previous / next row. A bad value keeps the edit open.
    fn meta_edit_key(&mut self, key: KeyEvent) -> Action {
        let Some(m) = self.meta_edit.as_mut() else {
            return Action::Ignored;
        };
        let step = match lookup(&[FIELD_KEYS], key, Phase::Bubble) {
            Some(FieldKey::Next) => 1,
            Some(FieldKey::Prev) => -1,
            None => {
                let Some(k) = lookup(&[FORM_TEXT_KEYS], key, Phase::Bubble) else {
                    return Action::Redraw;
                };
                match m.prompt.on_text(k, key) {
                    PromptKey::Editing => return Action::Redraw,
                    PromptKey::Cancel => {
                        self.meta_edit = None;
                        return Action::Redraw;
                    }
                    PromptKey::Submit => 0,
                }
            }
        };
        if let Err(e) = self.apply_meta_edit() {
            return Action::Notice(Level::Error, e);
        }
        let row = self.meta_edit.take().map_or(0, |m| m.row);
        if step == 0 {
            return Action::Redraw;
        }
        let n = self.meta_len() as isize;
        let next = (row as isize + step).rem_euclid(n) as usize;
        self.begin_meta_edit(next)
    }

    /// A key of the metadata pane ([`META_KEYS`], then the segment keys).
    pub fn meta_key(&mut self, key: KeyEvent) -> Action {
        match lookup(&[META_KEYS], key, Phase::Bubble) {
            Some(MetaKey::Row(d)) => {
                let last = self.meta_len() - 1;
                let row = self.meta_row().saturating_add_signed(d).min(last);
                self.meta_row = row;
                Action::Redraw
            }
            Some(MetaKey::Edit) => self.begin_meta_edit(self.meta_row()),
            None => self.segments_key(key),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MetaKey {
    Row(isize),
    Edit,
}

/// The metadata pane's own keys (help section `Metadata`, before the segment keys, whose
/// `↑↓` and `⏎` they shadow).
pub const META_KEYS: &[Binding<MetaKey>] = &[
    Binding {
        pats: &[
            (KeyPat::any(KeyCode::Up), MetaKey::Row(-1)),
            (KeyPat::any(KeyCode::Down), MetaKey::Row(1)),
        ],
        keys: "↑↓",
        help: "previous / next field",
        bar: Some("field"),
    },
    Binding {
        pats: &[(KeyPat::any(KeyCode::Enter), MetaKey::Edit)],
        keys: "⏎",
        help: "edit the field in place (⏎ apply, Esc cancel, ↑↓ Tab apply and move)",
        bar: Some("edit"),
    },
];

/// The metadata pane (`Pane(RecMeta)`).
pub struct MetaPane<'a>(pub &'a mut RecorderView);

impl KeyLayer for MetaPane<'_> {
    fn on_key(&mut self, key: KeyEvent, phase: Phase, _: &mut Ctx) -> Flow<Action> {
        if phase == Phase::Capture {
            return Flow::Pass;
        }
        self.0.meta_key(key).or_pass()
    }
}

/// The gap dialog or the inline metadata edit: it takes every key.
pub struct FormLayer<'a>(pub &'a mut RecorderView);

impl KeyLayer for FormLayer<'_> {
    fn on_key(&mut self, key: KeyEvent, phase: Phase, _: &mut Ctx) -> Flow<Action> {
        if phase == Phase::Capture {
            return Flow::Pass;
        }
        self.0.form_key(key).or_block()
    }
}

/// A label + value row; `inherited` values (from the shared ones) are dim.
fn row(p: &Palette, label: &str, value: String, inherited: bool) -> Line<'static> {
    let style = if inherited { p.dim } else { Style::new() };
    Line::from(vec![
        Span::styled(format!(" {label:<13}"), p.dim),
        Span::styled(value, style),
    ])
}

/// The metadata rows of `m` (the segment's overrides over `shared` when given).
fn meta_rows(p: &Palette, m: &SegmentMeta, shared: Option<&SegmentMeta>) -> Vec<Line<'static>> {
    let mut lines: Vec<Line<'static>> = (0..5)
        .map(|i| {
            let own = get(m, i);
            let sh = shared.map(|s| get(s, i)).unwrap_or_default();
            if own.is_empty() && !sh.is_empty() {
                row(p, META_LABELS[i], sh, true)
            } else {
                row(p, META_LABELS[i], own, false)
            }
        })
        .collect();
    let tags = match shared {
        Some(s) if !s.tags.is_empty() && !m.tags.is_empty() => {
            format!("{} + {}", s.tags.join(", "), m.tags.join(", "))
        }
        Some(s) if m.tags.is_empty() => s.tags.join(", "),
        _ => m.tags.join(", "),
    };
    let inherited = shared.is_some() && m.tags.is_empty();
    lines.push(row(p, "tags", tags, inherited));
    lines
}

/// The dim hint after an empty inline edit: what the row shows when left empty.
fn hint(e: &EditState, field: Field, seg: usize) -> String {
    match field {
        Field::Title => format!("Track {}", seg + 1),
        Field::Own(5) => "extra tags, besides the shared ones".into(),
        Field::Own(i) => get(&e.shared, i),
        Field::Name | Field::Shared(_) => String::new(),
    }
}

/// The metadata pane (with the row cursor and the inline edit), or the gap dialog in its
/// place.
pub fn draw_meta(f: &mut Frame, area: Rect, app: &App, e: &EditState, name: &str) {
    if area.is_empty() {
        return;
    }
    app.hits.push(area, Hit::Pane(Pane::RecMeta));
    let v = &app.recorder;
    if let Some(form) = &v.form {
        form.draw(f, area, "Detect gaps", &app.theme);
        return;
    }
    let focused = app.focused(Pane::RecMeta);
    let inner = app.theme.pane(f, area, " Metadata ", focused);
    let p = app.theme.palette;
    // The lines, and the metadata row each one shows (headers show none).
    let mut lines = vec![row(
        p,
        "name",
        e.name.clone().unwrap_or(name.to_string()),
        false,
    )];
    lines.push(Line::raw(" Shared").bold());
    lines.extend(meta_rows(p, &e.shared, None));
    let mut rows: Vec<Option<usize>> = vec![Some(0), None];
    rows.extend((1..SHARED_ROWS).map(Some));
    if let Some(s) = e.ed.segments.get(e.ed.selected) {
        let i = e.ed.selected;
        lines.push(Line::raw(format!(" Segment {}", i + 1)).bold());
        let (title, inherited) = match &s.title {
            Some(t) => (t.clone(), false),
            None => (format!("Track {}", i + 1), true),
        };
        lines.push(row(p, "title", title, inherited));
        lines.extend(meta_rows(p, &s.overrides, Some(&e.shared)));
        rows.push(None);
        rows.extend((SHARED_ROWS..ALL_ROWS).map(Some));
    }
    let cursor = v.meta_edit.as_ref().map_or(v.meta_row(), |m| m.row);
    let at = rows.iter().position(|r| *r == Some(cursor)).unwrap_or(0);
    if let Some(m) = &v.meta_edit {
        let field = Field::of(m.row);
        let mut spans = vec![
            Span::raw(format!(" {:<13}", field.label())).bold(),
            Span::raw(m.prompt.text.clone()),
        ];
        if m.prompt.text.is_empty() {
            spans.push(Span::styled(hint(e, field, m.seg), p.dim.italic()));
        }
        lines[at] = Line::from(spans);
    } else if focused {
        lines[at] = std::mem::take(&mut lines[at]).patch_style(p.cursor);
    }
    let top = (at + 1).saturating_sub(usize::from(inner.height).max(1));
    f.render_widget(Paragraph::new(lines).scroll((top as u16, 0)), inner);
    if let Some(m) = &v.meta_edit {
        let x = inner.x + (LABEL_W + m.prompt.cursor()) as u16;
        let y = inner.y + (at - top) as u16;
        if y < inner.bottom() {
            f.set_cursor_position(Position::new(x.min(inner.right().saturating_sub(1)), y));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::KeyModifiers;
    use yamp_proto::{RecordingSession, Segment};

    fn key(c: KeyCode) -> KeyEvent {
        KeyEvent::new(c, KeyModifiers::NONE)
    }

    fn typing(v: &mut RecorderView, text: &str) {
        v.form_key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
        for c in text.chars() {
            v.form_key(key(KeyCode::Char(c)));
        }
    }

    fn view() -> RecorderView {
        let s = RecordingSession {
            id: "a".into(),
            name: "Show".into(),
            source: "mon".into(),
            source_name: "Monitor".into(),
            created_ms: 0,
            duration_ms: 100_000,
            sample_rate: 48_000,
            channels: 2,
            state: yamp_proto::RecordingState::Stopped,
            saved: false,
            segments: vec![
                Segment {
                    start_ms: 0,
                    end_ms: 50_000,
                    ..Segment::default()
                },
                Segment {
                    start_ms: 50_000,
                    end_ms: 100_000,
                    ..Segment::default()
                },
            ],
            shared: SegmentMeta {
                artist: Some("DJ".into()),
                ..SegmentMeta::default()
            },
        };
        let mut v = RecorderView {
            sessions: vec![s],
            ..RecorderView::default()
        };
        v.open_editor("a");
        v
    }

    /// Moves the metadata cursor to `row` (from the top).
    fn to_row(v: &mut RecorderView, row: usize) {
        for _ in 0..20 {
            v.meta_key(key(KeyCode::Up));
        }
        for _ in 0..row {
            v.meta_key(key(KeyCode::Down));
        }
        assert_eq!(v.meta_row(), row);
    }

    #[test]
    fn inline_edits_rename_and_set_the_shared_values() {
        let mut v = view();
        // ⏎ edits the name in place, starting from the current one.
        assert_eq!(v.meta_key(key(KeyCode::Enter)), Action::Redraw);
        let m = v.meta_edit.as_ref().unwrap();
        assert_eq!((m.row, m.prompt.text.as_str()), (0, "Show"));
        typing(&mut v, "Deejay Time 2004");
        // ↓ applies and edits the next row: the shared artist.
        v.form_key(key(KeyCode::Down));
        assert_eq!(v.meta_edit.as_ref().unwrap().prompt.text, "DJ");
        v.form_key(key(KeyCode::Tab));
        typing(&mut v, "Compilation");
        for _ in 0..2 {
            v.form_key(key(KeyCode::Tab));
        }
        typing(&mut v, "2004");
        for _ in 0..2 {
            v.form_key(key(KeyCode::Tab));
        }
        typing(&mut v, "dance, italo ,dance,");
        assert_eq!(v.form_key(key(KeyCode::Enter)), Action::Redraw);
        assert!(v.meta_edit.is_none());
        assert_eq!(v.meta_row(), 6);
        let m = v.take_update().unwrap();
        let yamp_proto::Method::RecorderUpdate { name, shared, .. } = m else {
            panic!("{m:?}");
        };
        assert_eq!(name.as_deref(), Some("Deejay Time 2004"));
        assert_eq!(
            shared,
            Some(SegmentMeta {
                artist: Some("DJ".into()),
                album: Some("Compilation".into()),
                year: Some(2004),
                tags: vec!["dance".into(), "italo".into()],
                ..SegmentMeta::default()
            })
        );
        // The rename goes with every update until a reply carries it (a failed update
        // must not lose it), then no more.
        v.touch();
        let yamp_proto::Method::RecorderUpdate { name, .. } = v.take_update().unwrap() else {
            panic!();
        };
        assert_eq!(name.as_deref(), Some("Deejay Time 2004"));
        let mut s = v.sessions[0].clone();
        s.name = "Deejay Time 2004".into();
        v.update_session(s);
        v.touch();
        let yamp_proto::Method::RecorderUpdate { name, .. } = v.take_update().unwrap() else {
            panic!();
        };
        assert_eq!(name, None);
    }

    #[test]
    fn inline_edits_set_the_segment_title_and_overrides() {
        let mut v = view();
        v.segments_key(key(KeyCode::Down));
        // Segment 2's artist: inherited from the shared one, so the edit starts empty.
        to_row(&mut v, 8);
        v.meta_key(key(KeyCode::Enter));
        assert_eq!(v.meta_edit.as_ref().unwrap().prompt.text, "");
        typing(&mut v, "Eiffel 65");
        // ↑ applies and edits the title.
        v.form_key(key(KeyCode::Up));
        assert_eq!(v.meta_edit.as_ref().unwrap().row, 7);
        typing(&mut v, "Blue");
        v.form_key(key(KeyCode::Enter));
        // Up from the first row wraps to the last, the extra tags.
        to_row(&mut v, 0);
        v.meta_key(key(KeyCode::Enter));
        v.form_key(key(KeyCode::Up));
        assert_eq!(v.meta_edit.as_ref().unwrap().row, 13);
        typing(&mut v, "italo");
        v.form_key(key(KeyCode::Enter));
        let ed = &v.edit.as_ref().unwrap().ed;
        assert_eq!(ed.segments[1].title.as_deref(), Some("Blue"));
        assert_eq!(
            ed.segments[1].overrides.artist.as_deref(),
            Some("Eiffel 65")
        );
        assert_eq!(ed.segments[1].overrides.tags, ["italo"]);
        assert_eq!(ed.segments[0].title, None);
        assert!(v.due().is_some());
    }

    #[test]
    fn bad_values_keep_the_edit_open_and_esc_cancels() {
        let mut v = view();
        v.meta_key(key(KeyCode::Enter));
        typing(&mut v, "  ");
        assert!(matches!(
            v.form_key(key(KeyCode::Enter)),
            Action::Notice(Level::Error, _)
        ));
        assert!(v.meta_edit.is_some());
        // Moving away doesn't apply a bad value either.
        assert!(matches!(
            v.form_key(key(KeyCode::Down)),
            Action::Notice(Level::Error, _)
        ));
        assert_eq!(v.meta_edit.as_ref().unwrap().row, 0);
        v.form_key(key(KeyCode::Esc));
        to_row(&mut v, 4);
        v.meta_key(key(KeyCode::Enter));
        typing(&mut v, "19x9");
        assert!(matches!(
            v.form_key(key(KeyCode::Enter)),
            Action::Notice(..)
        ));
        v.form_key(key(KeyCode::Esc));
        assert!(v.meta_edit.is_none());
        assert_eq!(v.due(), None);
        // An unchanged value sends nothing.
        to_row(&mut v, 0);
        v.meta_key(key(KeyCode::Enter));
        v.form_key(key(KeyCode::Enter));
        assert_eq!(v.edit.as_ref().unwrap().name, None);
        assert_eq!(v.due(), None);
        // Without a segment there are only the name and shared rows.
        v.edit.as_mut().unwrap().ed.segments.clear();
        to_row(&mut v, 6);
        v.meta_key(key(KeyCode::Down));
        assert_eq!(v.meta_row(), 6);
    }
}
