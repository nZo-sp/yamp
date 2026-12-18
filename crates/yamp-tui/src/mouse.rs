//! Mouse support: the areas drawn in the last frame that react to the mouse (recorded
//! during the draw), and the mapping from a mouse event over them to what the app does.

use std::cell::{Cell, RefCell};
use std::time::{Duration, Instant};

use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::{Position, Rect};
use yamp_proto::{Method, PlaybackState, Status};

use crate::app::{Pane, View};
use crate::views::now_playing::{Button, EqSwitch, NowPane};
use crate::views::recorder::RecKey;

/// What a clickable area is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hit {
    /// A transport key.
    Button(Button),
    /// The volume LED bar, one cell per 5 % segment.
    Volume,
    /// `−` (negative) / `+` (positive) under the volume bar.
    VolumeStep(i16),
    /// The progress bar; the knob is at 0 on the first cell, at the end on the last.
    Progress,
    /// A whole pane: a click inside it focuses it (F1). Not an action of its own: list rows
    /// and buttons in it still get the click.
    Pane(Pane),
    /// A key of the key bar: a click presses it.
    Key(crossterm::event::KeyEvent),
    /// A section button of the nav pane.
    Nav(View),
    /// The rows of a list (spec 009, M5): one item per row, `first` = the index of the item
    /// on the area's top row. Text panes (logs, lyrics) use it for the wheel only.
    List { list: ListId, first: usize },
    /// An EQ slider's column (0 = preamp): a click or a drag sets the gain of its row.
    EqSlider(usize),
    /// A Recorder deck key.
    Rec(RecKey),
    /// The Recorder editor's waveform: a click moves the cursor or grabs a boundary, a
    /// drag moves it.
    Wave,
}

/// The lists and scrollable panes the mouse works on (spec 009, M3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListId {
    Queue,
    Library,
    /// The Playlists view's list.
    Playlists,
    Downloads,
    Logs,
    /// The Download section's search hits.
    Search,
    SongTags,
    SongLyrics,
    /// Now playing's lyrics pane (plain lyrics: wheel only).
    Lyrics,
    /// The Settings section's rows.
    Settings,
    /// The output-device picker.
    AudioDevices,
    /// The EQ view's profiles.
    EqProfiles,
    /// The Recorder's source picker.
    RecSources,
    /// The Recorder's sessions.
    RecSessions,
    /// The Recorder editor's segments.
    RecSegments,
}

/// The hit areas of the last frame, each with the popup layer it was drawn in (0 = the
/// view, n = the n-th open popup). Views get `&App`, so this uses interior mutability.
#[derive(Debug, Default)]
pub struct Hits {
    areas: RefCell<Vec<(Rect, Hit, usize)>>,
    layer: Cell<usize>,
}

impl Hits {
    /// Call at the start of each frame (back to layer 0).
    pub fn clear(&self) {
        self.areas.borrow_mut().clear();
        self.layer.set(0);
    }

    /// Areas pushed from now on belong to popup `layer`.
    pub fn set_layer(&self, layer: usize) {
        self.layer.set(layer);
    }

    pub fn push(&self, area: Rect, hit: Hit) {
        if !area.is_empty() {
            self.areas.borrow_mut().push((area, hit, self.layer.get()));
        }
    }

    /// Every area of the last frame, in drawing order.
    #[cfg(test)]
    pub fn snapshot(&self) -> Vec<(Rect, Hit, usize)> {
        self.areas.borrow().clone()
    }

    /// The topmost area of `layer` at (`x`, `y`) (the last one drawn wins), panes aside.
    fn at(&self, layer: usize, x: u16, y: u16) -> Option<(Rect, Hit)> {
        self.areas
            .borrow()
            .iter()
            .rev()
            .find(|(r, h, l)| {
                *l == layer && !matches!(h, Hit::Pane(_)) && r.contains(Position::new(x, y))
            })
            .map(|&(r, h, _)| (r, h))
    }

    /// The pane of `layer` at (`x`, `y`), if any.
    pub fn pane_at(&self, layer: usize, x: u16, y: u16) -> Option<Pane> {
        self.areas
            .borrow()
            .iter()
            .rev()
            .find_map(|&(r, h, l)| match h {
                Hit::Pane(p) if l == layer && r.contains(Position::new(x, y)) => Some(p),
                _ => None,
            })
    }
}

/// What a mouse event asks for.
#[derive(Debug, PartialEq)]
pub enum MouseAction {
    /// Flash the key and send the command.
    Press(Button, Method),
    /// Flash an EQ switch key and flip that switch (the app knows its state).
    Toggle(EqSwitch),
    /// Flash a pane toggle key and show / hide its Now playing pane.
    TogglePane(NowPane),
    SetVolume(u8),
    /// Change the volume by this many percent.
    ChangeVolume(i16),
    Seek(u64),
    Switch(View),
    /// Press this key (key bar).
    Key(crossterm::event::KeyEvent),
    /// A click on item `index` of a list (the app turns a second one into a double-click).
    Click(ListId, usize),
    /// Wheel over a list: move the cursor (or scroll the text) by this many rows.
    Scroll(ListId, i16),
    /// Select EQ slider `.0` and set its gain (dB).
    EqGain(usize, f32),
    /// Press a Recorder deck key.
    Rec(RecKey),
    /// A press (`drag` false) or drag on the waveform at this column of it.
    Wave {
        col: u16,
        drag: bool,
    },
}

/// Volume change per wheel notch or `−`/`+` click.
const STEP: i16 = 5;
/// Rows per wheel notch over a list (M2).
pub const WHEEL_ROWS: i16 = 3;
/// Two clicks on the same row within this time are a double-click (M1).
pub const DOUBLE_CLICK: Duration = Duration::from_millis(400);

/// Maps `ev` over the areas of popup layer `layer` (0 = no popup) to an action; other
/// mouse input gives `None`.
pub fn action(
    hits: &Hits,
    layer: usize,
    status: Option<&Status>,
    ev: MouseEvent,
) -> Option<MouseAction> {
    let (area, hit) = hits.at(layer, ev.column, ev.row)?;
    let wheel = match ev.kind {
        MouseEventKind::ScrollUp => 1,
        MouseEventKind::ScrollDown => -1,
        MouseEventKind::Down(MouseButton::Left) => {
            return click(area, hit, status, ev.column, ev.row);
        }
        MouseEventKind::Drag(MouseButton::Left) if matches!(hit, Hit::EqSlider(_)) => {
            return click(area, hit, status, ev.column, ev.row);
        }
        MouseEventKind::Drag(MouseButton::Left) if hit == Hit::Wave => {
            return Some(MouseAction::Wave {
                col: ev.column - area.x,
                drag: true,
            });
        }
        _ => return None,
    };
    match hit {
        Hit::Volume => Some(MouseAction::ChangeVolume(wheel * STEP)),
        // Wheel up = towards the top of the list.
        Hit::List { list, .. } => Some(MouseAction::Scroll(list, -wheel * WHEEL_ROWS)),
        _ => None,
    }
}

/// The last list click, to spot a double-click (M1).
#[derive(Debug, Default)]
pub struct Clicks(Option<(Instant, ListId, usize)>);

impl Clicks {
    /// Records a click at `now`; true if it completes a double-click (same row of the
    /// same list within [`DOUBLE_CLICK`]). A double-click is not the start of another.
    pub fn register(&mut self, now: Instant, list: ListId, index: usize) -> bool {
        let double = self.0.is_some_and(|(at, l, i)| {
            l == list && i == index && now.saturating_duration_since(at) <= DOUBLE_CLICK
        });
        self.0 = (!double).then_some((now, list, index));
        double
    }
}

fn click(area: Rect, hit: Hit, status: Option<&Status>, x: u16, y: u16) -> Option<MouseAction> {
    let offset = x - area.x;
    match hit {
        Hit::Button(b) => {
            let playing = status.is_some_and(|s| s.state == PlaybackState::Playing);
            let method = match b {
                Button::Prev => Method::Prev {},
                Button::Stop => Method::Stop {},
                Button::Play if !playing => Method::Toggle {},
                Button::Pause if playing => Method::Pause {},
                Button::Play | Button::Pause => return None,
                Button::Next => Method::Next {},
                Button::Loop => Method::Loop { enabled: None },
                Button::Eq => return Some(MouseAction::Toggle(EqSwitch::Eq)),
                Button::Loud => return Some(MouseAction::Toggle(EqSwitch::Loud)),
                Button::Spectrum => return Some(MouseAction::TogglePane(NowPane::Spectrum)),
                Button::Lyrics => return Some(MouseAction::TogglePane(NowPane::Lyrics)),
                Button::Queue => return Some(MouseAction::TogglePane(NowPane::Queue)),
            };
            Some(MouseAction::Press(b, method))
        }
        Hit::Volume => Some(MouseAction::SetVolume(((offset + 1) * 5).min(100) as u8)),
        Hit::VolumeStep(sign) => Some(MouseAction::ChangeVolume(sign.signum() * STEP)),
        Hit::Progress => {
            let duration = status?.duration_ms?;
            let last = u64::from(area.width.saturating_sub(1)).max(1);
            Some(MouseAction::Seek(
                duration * u64::from(offset).min(last) / last,
            ))
        }
        Hit::Nav(v) => Some(MouseAction::Switch(v)),
        Hit::Pane(_) => None,
        Hit::Key(k) => Some(MouseAction::Key(k)),
        Hit::List { list, first } => {
            Some(MouseAction::Click(list, first + usize::from(y - area.y)))
        }
        Hit::Rec(k) => Some(MouseAction::Rec(k)),
        Hit::Wave => Some(MouseAction::Wave {
            col: offset,
            drag: false,
        }),
        Hit::EqSlider(slider) => Some(MouseAction::EqGain(
            slider,
            crate::views::eq::row_gain(y - area.y, area.height),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::KeyModifiers;

    fn ev(kind: MouseEventKind, x: u16, y: u16) -> MouseEvent {
        MouseEvent {
            kind,
            column: x,
            row: y,
            modifiers: KeyModifiers::NONE,
        }
    }

    fn left(x: u16, y: u16) -> MouseEvent {
        ev(MouseEventKind::Down(MouseButton::Left), x, y)
    }

    fn status(state: PlaybackState) -> Status {
        Status {
            state,
            current: None,
            song: None,
            position_ms: 0,
            duration_ms: Some(90_000),
            volume: 50,
            loop_on: false,
        }
    }

    #[test]
    fn maps_clicks_and_wheel_to_actions() {
        let hits = Hits::default();
        hits.push(Rect::new(0, 0, 9, 3), Hit::Button(Button::Play));
        hits.push(Rect::new(10, 0, 9, 3), Hit::Button(Button::Pause));
        hits.push(Rect::new(20, 0, 9, 3), Hit::Button(Button::Next));
        hits.push(Rect::new(4, 5, 20, 1), Hit::Volume);
        hits.push(Rect::new(4, 6, 1, 1), Hit::VolumeStep(-1));
        hits.push(Rect::new(23, 6, 1, 1), Hit::VolumeStep(1));
        hits.push(Rect::new(1, 8, 10, 1), Hit::Progress);
        hits.push(Rect::new(0, 10, 5, 1), Hit::Nav(View::Logs));
        let stopped = status(PlaybackState::Stopped);
        let playing = status(PlaybackState::Playing);
        let s = Some(&stopped);
        use MouseAction::*;

        // ▶ toggles when not playing, ⏸ pauses only while playing.
        assert_eq!(
            action(&hits, 0, s, left(2, 1)),
            Some(Press(Button::Play, Method::Toggle {}))
        );
        assert_eq!(action(&hits, 0, Some(&playing), left(2, 1)), None);
        assert_eq!(action(&hits, 0, s, left(12, 1)), None);
        assert_eq!(
            action(&hits, 0, Some(&playing), left(12, 1)),
            Some(Press(Button::Pause, Method::Pause {}))
        );
        assert_eq!(
            action(&hits, 0, s, left(28, 2)),
            Some(Press(Button::Next, Method::Next {}))
        );
        // Volume: segment n = n × 5 %, wheel and −/+ = ±5.
        assert_eq!(action(&hits, 0, s, left(4, 5)), Some(SetVolume(5)));
        assert_eq!(action(&hits, 0, s, left(16, 5)), Some(SetVolume(65)));
        assert_eq!(action(&hits, 0, s, left(23, 5)), Some(SetVolume(100)));
        assert_eq!(
            action(&hits, 0, s, ev(MouseEventKind::ScrollUp, 10, 5)),
            Some(ChangeVolume(5))
        );
        assert_eq!(
            action(&hits, 0, s, ev(MouseEventKind::ScrollDown, 10, 5)),
            Some(ChangeVolume(-5))
        );
        assert_eq!(action(&hits, 0, s, left(4, 6)), Some(ChangeVolume(-5)));
        assert_eq!(action(&hits, 0, s, left(23, 6)), Some(ChangeVolume(5)));
        // Progress: first cell 0, last cell the end.
        assert_eq!(action(&hits, 0, s, left(1, 8)), Some(Seek(0)));
        assert_eq!(action(&hits, 0, s, left(4, 8)), Some(Seek(30_000)));
        assert_eq!(action(&hits, 0, s, left(10, 8)), Some(Seek(90_000)));
        assert_eq!(action(&hits, 0, None, left(4, 8)), None);
        assert_eq!(action(&hits, 0, s, left(3, 10)), Some(Switch(View::Logs)));
        // Elsewhere, other buttons, or the wheel off the volume bar: nothing.
        assert_eq!(action(&hits, 0, s, left(40, 40)), None);
        assert_eq!(
            action(
                &hits,
                0,
                s,
                ev(MouseEventKind::Down(MouseButton::Right), 2, 1)
            ),
            None
        );
        assert_eq!(
            action(&hits, 0, s, ev(MouseEventKind::ScrollUp, 2, 1)),
            None
        );
        // A popup layer hides the view's areas.
        assert_eq!(action(&hits, 1, s, left(2, 1)), None);
        // A new frame forgets the old areas.
        hits.clear();
        assert_eq!(action(&hits, 0, s, left(2, 1)), None);
    }

    #[test]
    fn list_rows_wheel_and_layers() {
        use MouseAction::*;
        let hits = Hits::default();
        hits.push(
            Rect::new(0, 2, 30, 10),
            Hit::List {
                list: ListId::Queue,
                first: 4,
            },
        );
        hits.set_layer(1);
        hits.push(
            Rect::new(5, 5, 10, 3),
            Hit::List {
                list: ListId::SongTags,
                first: 0,
            },
        );
        // Layer 0: the queue; row 3 of the area = item 4 + 3.
        assert_eq!(
            action(&hits, 0, None, left(1, 5)),
            Some(Click(ListId::Queue, 7))
        );
        assert_eq!(
            action(&hits, 0, None, ev(MouseEventKind::ScrollDown, 1, 2)),
            Some(Scroll(ListId::Queue, 3))
        );
        assert_eq!(
            action(&hits, 0, None, ev(MouseEventKind::ScrollUp, 1, 2)),
            Some(Scroll(ListId::Queue, -3))
        );
        // Layer 1: only the popup's areas; outside them nothing.
        assert_eq!(
            action(&hits, 1, None, left(6, 6)),
            Some(Click(ListId::SongTags, 1))
        );
        assert_eq!(action(&hits, 1, None, left(1, 5)), None);
        // A frame starts on layer 0 again.
        hits.clear();
        hits.push(
            Rect::new(0, 0, 5, 5),
            Hit::List {
                list: ListId::Logs,
                first: 0,
            },
        );
        assert_eq!(
            action(&hits, 0, None, left(0, 0)),
            Some(Click(ListId::Logs, 0))
        );
    }

    #[test]
    fn double_clicks() {
        let t = Instant::now();
        let ms = |n| t + Duration::from_millis(n);
        let mut c = Clicks::default();
        assert!(!c.register(t, ListId::Library, 2));
        assert!(c.register(ms(400), ListId::Library, 2));
        // a third click starts over
        assert!(!c.register(ms(500), ListId::Library, 2));
        // too slow, another row, another list
        assert!(!c.register(ms(901), ListId::Library, 2));
        assert!(!c.register(ms(950), ListId::Library, 3));
        assert!(!c.register(ms(1000), ListId::Queue, 3));
        assert!(c.register(ms(1100), ListId::Queue, 3));
    }
}
