//! Mouse support: the areas drawn in the last frame that react to the mouse (recorded
//! during the draw), and the mapping from a mouse event over them to what the app does.

use std::cell::RefCell;

use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::{Position, Rect};
use yamp_proto::{Method, PlaybackState, Status};

use crate::app::View;
use crate::views::now_playing::Button;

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
    /// A header tab.
    Tab(View),
    /// `◂` (negative) / `▸` (positive) on the visualizer border: spectrum rate step.
    SpectrumRate(i8),
}

/// The hit areas of the last frame. Views get `&App`, so this uses a `RefCell`.
#[derive(Debug, Default)]
pub struct Hits(RefCell<Vec<(Rect, Hit)>>);

impl Hits {
    /// Call at the start of each frame.
    pub fn clear(&self) {
        self.0.borrow_mut().clear();
    }

    pub fn push(&self, area: Rect, hit: Hit) {
        if !area.is_empty() {
            self.0.borrow_mut().push((area, hit));
        }
    }

    /// The topmost area at (`x`, `y`) (the last one drawn wins).
    fn at(&self, x: u16, y: u16) -> Option<(Rect, Hit)> {
        self.0
            .borrow()
            .iter()
            .rev()
            .find(|(r, _)| r.contains(Position::new(x, y)))
            .copied()
    }
}

/// What a mouse event asks for.
#[derive(Debug, PartialEq)]
pub enum MouseAction {
    /// Flash the key and send the command.
    Press(Button, Method),
    SetVolume(u8),
    /// Change the volume by this many percent.
    ChangeVolume(i16),
    Seek(u64),
    Switch(View),
    /// Step the spectrum rate down (negative) or up.
    SpectrumRate(i8),
}

/// Volume change per wheel notch or `−`/`+` click.
const STEP: i16 = 5;

/// Maps `ev` over the areas in `hits` to an action; other mouse input gives `None`.
pub fn action(hits: &Hits, status: Option<&Status>, ev: MouseEvent) -> Option<MouseAction> {
    let (area, hit) = hits.at(ev.column, ev.row)?;
    match ev.kind {
        MouseEventKind::Down(MouseButton::Left) => click(area, hit, status, ev.column),
        MouseEventKind::ScrollUp if hit == Hit::Volume => Some(MouseAction::ChangeVolume(STEP)),
        MouseEventKind::ScrollDown if hit == Hit::Volume => Some(MouseAction::ChangeVolume(-STEP)),
        _ => None,
    }
}

fn click(area: Rect, hit: Hit, status: Option<&Status>, x: u16) -> Option<MouseAction> {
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
        Hit::Tab(v) => Some(MouseAction::Switch(v)),
        Hit::SpectrumRate(d) => Some(MouseAction::SpectrumRate(d.signum())),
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
        hits.push(Rect::new(0, 10, 5, 1), Hit::Tab(View::Logs));
        hits.push(Rect::new(0, 12, 3, 1), Hit::SpectrumRate(-1));
        hits.push(Rect::new(9, 12, 3, 1), Hit::SpectrumRate(1));
        let stopped = status(PlaybackState::Stopped);
        let playing = status(PlaybackState::Playing);
        let s = Some(&stopped);
        use MouseAction::*;

        // ▶ toggles when not playing, ⏸ pauses only while playing.
        assert_eq!(
            action(&hits, s, left(2, 1)),
            Some(Press(Button::Play, Method::Toggle {}))
        );
        assert_eq!(action(&hits, Some(&playing), left(2, 1)), None);
        assert_eq!(action(&hits, s, left(12, 1)), None);
        assert_eq!(
            action(&hits, Some(&playing), left(12, 1)),
            Some(Press(Button::Pause, Method::Pause {}))
        );
        assert_eq!(
            action(&hits, s, left(28, 2)),
            Some(Press(Button::Next, Method::Next {}))
        );
        // Volume: segment n = n × 5 %, wheel and −/+ = ±5.
        assert_eq!(action(&hits, s, left(4, 5)), Some(SetVolume(5)));
        assert_eq!(action(&hits, s, left(16, 5)), Some(SetVolume(65)));
        assert_eq!(action(&hits, s, left(23, 5)), Some(SetVolume(100)));
        assert_eq!(
            action(&hits, s, ev(MouseEventKind::ScrollUp, 10, 5)),
            Some(ChangeVolume(5))
        );
        assert_eq!(
            action(&hits, s, ev(MouseEventKind::ScrollDown, 10, 5)),
            Some(ChangeVolume(-5))
        );
        assert_eq!(action(&hits, s, left(4, 6)), Some(ChangeVolume(-5)));
        assert_eq!(action(&hits, s, left(23, 6)), Some(ChangeVolume(5)));
        // Progress: first cell 0, last cell the end.
        assert_eq!(action(&hits, s, left(1, 8)), Some(Seek(0)));
        assert_eq!(action(&hits, s, left(4, 8)), Some(Seek(30_000)));
        assert_eq!(action(&hits, s, left(10, 8)), Some(Seek(90_000)));
        assert_eq!(action(&hits, None, left(4, 8)), None);
        assert_eq!(action(&hits, s, left(3, 10)), Some(Switch(View::Logs)));
        assert_eq!(action(&hits, s, left(1, 12)), Some(SpectrumRate(-1)));
        assert_eq!(action(&hits, s, left(10, 12)), Some(SpectrumRate(1)));
        // Elsewhere, other buttons, or the wheel off the volume bar: nothing.
        assert_eq!(action(&hits, s, left(40, 40)), None);
        assert_eq!(
            action(&hits, s, ev(MouseEventKind::Down(MouseButton::Right), 2, 1)),
            None
        );
        assert_eq!(action(&hits, s, ev(MouseEventKind::ScrollUp, 2, 1)), None);
        // A new frame forgets the old areas.
        hits.clear();
        assert_eq!(action(&hits, s, left(2, 1)), None);
    }
}
