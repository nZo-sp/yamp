//! The EQ view's controller (spec 038): owns the editor state ([`EqView`]) and the
//! `eq.preview` throttle, turns the view's [`EqAction`]s into requests and applies the
//! `eq.save` / `tags` replies. It never holds the client: methods return an [`EqEffect`]
//! and `App` executes it.

use std::time::{Duration, Instant};

use yamp_proto::{EqCurve, EqState, EqTarget, Method};

use crate::app::Tag;
use crate::views::eq::{EqAction, EqView, PreviewThrottle};

/// What `App` must do after an EQ controller call.
#[derive(Debug, PartialEq)]
pub enum EqEffect {
    None,
    /// Send as is (`eq.preview`, `tags`).
    Request(Method, Tag),
    /// A user command: `App::command` (clears an info toast, logs it).
    Command(Method),
    /// `eq.save`: clear an info toast, then send with its tag.
    Save(Method, Tag),
    /// Ask before deleting this profile (the delete overlay).
    ConfirmDelete(EqTarget, String),
}

#[derive(Debug, Default)]
pub struct EqController {
    /// The EQ view's state (profiles list, editor, tag prompt).
    pub view: EqView,
    /// The editor's `eq.preview` throttle.
    preview: PreviewThrottle,
}

/// The `eq.preview` request for `curve` (`None` ends it).
fn preview_request(curve: Option<EqCurve>) -> EqEffect {
    EqEffect::Request(Method::EqPreview { curve }, Tag::Command("eq.preview"))
}

impl EqController {
    /// When a throttled preview must go out (a `select!` branch in `App::run`).
    pub fn due(&self) -> Option<Instant> {
        self.preview.due
    }

    /// The throttle's timer fired at `now`.
    pub fn on_due(&mut self, now: Instant) -> EqEffect {
        if self.preview.fire(now) {
            preview_request(Some(self.view.curve))
        } else {
            EqEffect::None
        }
    }

    /// Carries out an EQ view request. `eq` is the store's EQ state (a reorder applies at
    /// once); `fps` the spectrum rate, the preview's pace.
    pub fn action(&mut self, a: EqAction, eq: &mut EqState, now: Instant, fps: u32) -> EqEffect {
        match a {
            EqAction::Preview => self.preview(now, fps),
            EqAction::Discard => self.listen(now, fps),
            EqAction::Save(target) => {
                // The daemon ends the preview on a save (D12).
                self.preview.ended();
                EqEffect::Save(
                    Method::EqSave {
                        target: target.clone(),
                        curve: self.view.curve,
                    },
                    Tag::EqSave(target),
                )
            }
            EqAction::FetchTags => EqEffect::Request(Method::Tags {}, Tag::EqTags),
            EqAction::Delete(target, name) => EqEffect::ConfirmDelete(target, name),
            EqAction::Reorder(tags) => {
                // At once, so repeated keys add up; `eq_changed` confirms.
                crate::views::eq::reorder_tags(&mut eq.profiles, &tags);
                EqEffect::Command(Method::EqReorder { tags })
            }
            EqAction::TogglePresets => EqEffect::Command(Method::EqSet {
                enabled: None,
                loudness: None,
                genre_presets: Some(!eq.genre_presets),
            }),
        }
    }

    /// Previews the editor's curve, at most once per spectrum frame (the rest waits for
    /// [`Self::due`]).
    fn preview(&mut self, now: Instant, fps: u32) -> EqEffect {
        let interval = Duration::from_secs(1) / fps.max(1);
        if self.preview.change(now, interval) {
            preview_request(Some(self.view.curve))
        } else {
            EqEffect::None
        }
    }

    /// Makes the editor's curve heard: previewed, unless it is the active profile
    /// unedited (then our preview ends).
    fn listen(&mut self, now: Instant, fps: u32) -> EqEffect {
        if self.view.plays_as_active() {
            self.end_preview()
        } else {
            self.preview(now, fps)
        }
    }

    /// After an input on the EQ view: a Profiles cursor move loads that profile and
    /// previews it. `None` when the cursor didn't move to another profile.
    pub fn follow(&mut self, now: Instant, fps: u32) -> Option<EqEffect> {
        self.view.follow_cursor().then(|| self.listen(now, fps))
    }

    /// Ends this TUI's preview, if one may be playing.
    fn end_preview(&mut self) -> EqEffect {
        if self.preview.end() {
            preview_request(None)
        } else {
            EqEffect::None
        }
    }

    /// A view switch: unsaved edits are only heard on the EQ page, so leaving it ends the
    /// preview (and closes the tag prompt; the edits stay). Coming back selects the
    /// active profile ([`EqView::land`]) and previews its edits, if any.
    pub fn switch_view(
        &mut self,
        leaving: bool,
        entering: bool,
        now: Instant,
        fps: u32,
    ) -> EqEffect {
        if leaving {
            self.view.prompt = None;
            self.end_preview()
        } else if entering && self.view.land() {
            self.listen(now, fps)
        } else {
            EqEffect::None
        }
    }

    /// The daemon drops a connection's preview with it (D12).
    pub fn on_disconnected(&mut self) {
        self.preview.ended();
    }

    /// Follows the store's EQ state; returns whether the view changed.
    pub fn sync(&mut self, eq: &EqState) -> bool {
        self.view.sync(eq)
    }

    /// The `eq.save` reply's state for `target`: it goes to `store_eq` and the editor then
    /// edits `target`. Returns the info toast.
    pub fn on_saved(&mut self, target: EqTarget, reply: EqState, store_eq: &mut EqState) -> String {
        // A reply's headroom may predate the change (the engine applies it later); only
        // `eq_changed` carries the right one, so the store's is kept.
        let headroom_db = store_eq.headroom_db;
        *store_eq = EqState {
            headroom_db,
            ..reply
        };
        self.view.edited = Some(target);
        self.view.sync(store_eq);
        format!("EQ saved to {}", self.view.edited_name())
    }

    /// The `tags` reply: the tag prompt's hints.
    pub fn on_tags(&mut self, tags: Vec<yamp_proto::TagCount>) {
        self.view.known_tags = tags.into_iter().map(|t| t.tag).collect();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dirty(c: &mut EqController) {
        c.view.curve.bands[0].gain_db = 1.0;
    }

    fn sent_curve(e: &EqEffect) -> Option<Option<EqCurve>> {
        match e {
            EqEffect::Request(Method::EqPreview { curve }, Tag::Command("eq.preview")) => {
                Some(*curve)
            }
            _ => None,
        }
    }

    #[test]
    fn preview_is_throttled_to_the_spectrum_rate() {
        let mut c = EqController::default();
        let mut eq = EqState::default();
        let t0 = Instant::now();
        let first = c.action(EqAction::Preview, &mut eq, t0, 10);
        assert_eq!(sent_curve(&first), Some(Some(c.view.curve)));
        // 50 ms later at 10 fps: waits until 100 ms.
        let held = c.action(
            EqAction::Preview,
            &mut eq,
            t0 + Duration::from_millis(50),
            10,
        );
        assert_eq!(held, EqEffect::None);
        assert_eq!(c.due(), Some(t0 + Duration::from_millis(100)));
        let fired = c.on_due(t0 + Duration::from_millis(100));
        assert!(sent_curve(&fired).is_some());
        assert_eq!(c.due(), None);
        // Nothing waiting: the timer sends nothing.
        assert_eq!(c.on_due(t0 + Duration::from_secs(1)), EqEffect::None);
    }

    #[test]
    fn view_switch_ends_and_resumes_the_preview() {
        let mut c = EqController::default();
        let mut eq = EqState::default();
        let t0 = Instant::now();
        // Before the first sync there is nothing to land on.
        assert_eq!(c.switch_view(false, true, t0, 10), EqEffect::None);
        c.sync(&eq);
        // Clean editor: entering previews nothing, leaving ends nothing.
        assert_eq!(c.switch_view(false, true, t0, 10), EqEffect::None);
        assert_eq!(c.switch_view(true, false, t0, 10), EqEffect::None);
        // Edits: entering previews them, leaving ends it and closes the prompt.
        dirty(&mut c);
        let e = c.switch_view(false, true, t0, 10);
        assert_eq!(sent_curve(&e), Some(Some(c.view.curve)));
        c.view.prompt = Some(crate::views::input::Prompt::new("save to tag", ""));
        let e = c.switch_view(true, false, t0, 10);
        assert_eq!(sent_curve(&e), Some(None));
        assert!(c.view.prompt.is_none());
        assert_eq!(c.view.curve.bands[0].gain_db, 1.0, "edits stay");
        // A disconnect ended it: nothing to end.
        c.action(EqAction::Preview, &mut eq, t0 + Duration::from_secs(1), 10);
        c.on_disconnected();
        assert_eq!(c.switch_view(true, false, t0, 10), EqEffect::None);
    }

    #[test]
    fn save_ends_the_preview_and_keeps_the_store_headroom() {
        let mut c = EqController::default();
        let mut eq = EqState::default();
        let t0 = Instant::now();
        dirty(&mut c);
        c.action(EqAction::Preview, &mut eq, t0, 10);
        c.action(EqAction::Preview, &mut eq, t0, 10);
        assert!(c.due().is_some());
        let e = c.action(EqAction::Save(EqTarget::Default), &mut eq, t0, 10);
        assert_eq!(
            e,
            EqEffect::Save(
                Method::EqSave {
                    target: EqTarget::Default,
                    curve: c.view.curve
                },
                Tag::EqSave(EqTarget::Default)
            )
        );
        assert_eq!(c.due(), None);
        // The daemon ended the preview: leaving sends nothing.
        assert_eq!(c.switch_view(true, false, t0, 10), EqEffect::None);

        let mut store = EqState {
            headroom_db: -1.0,
            ..EqState::default()
        };
        let mut reply = store.clone();
        reply.headroom_db = -4.0;
        reply.profiles[0].curve = c.view.curve;
        let notice = c.on_saved(EqTarget::Default, reply, &mut store);
        assert_eq!(store.headroom_db, -1.0);
        assert_eq!(store.profiles[0].curve, c.view.curve);
        assert!(!c.view.dirty());
        assert!(notice.starts_with("EQ saved to "), "{notice}");
    }

    #[test]
    fn profile_actions() {
        let mut c = EqController::default();
        let mut eq = EqState::default();
        let t0 = Instant::now();
        assert_eq!(
            c.action(EqAction::FetchTags, &mut eq, t0, 10),
            EqEffect::Request(Method::Tags {}, Tag::EqTags)
        );
        assert_eq!(
            c.action(EqAction::TogglePresets, &mut eq, t0, 10),
            EqEffect::Command(Method::EqSet {
                enabled: None,
                loudness: None,
                genre_presets: Some(!eq.genre_presets)
            })
        );
        let target = EqTarget::Tag { tag: "a".into() };
        assert_eq!(
            c.action(
                EqAction::Delete(target.clone(), "#a".into()),
                &mut eq,
                t0,
                10
            ),
            EqEffect::ConfirmDelete(target, "#a".into())
        );
        c.on_tags(vec![yamp_proto::TagCount {
            tag: "dance".into(),
            count: 3,
        }]);
        assert_eq!(c.view.known_tags, ["dance"]);
    }
}
