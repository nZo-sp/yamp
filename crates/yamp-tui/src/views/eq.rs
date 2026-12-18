//! The EQ view (spec 038): the profiles list, the curve editor (preamp + 10 sliders) and
//! the full-width spectrum, which is post-EQ (D13). Under [`WIDE`] columns the profiles
//! list collapses to a one-line picker above the editor.

use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use yamp_proto::{
    EQ_BAND_COUNT, EQ_BAND_FREQS, EqBand, EqBandType, EqCurve, EqProfile, EqState, EqTarget,
    PlaybackState, SPECTRUM_BANDS,
};

use super::Action;
use super::eq_response::{self, AXIS_MIN_HZ, AXIS_SPAN};
use super::input::{Prompt, PromptKey};
use super::list_pane::{ListAction, ListPane, highlighted, list_moves};
use crate::app::{App, Pane};
use crate::mouse::{Hit, ListId};
use crate::notice::Level;
use crate::route::{Binding, Ctx, Flow, KeyLayer, KeyPat, LayerId, Phase, lookup};
use crate::state::Store;
use crate::theme::Palette;

/// From this width the profiles list is a pane left of the editor.
pub const WIDE: u16 = 80;
/// Width of the profiles pane.
const PROFILES_WIDTH: u16 = 26;
/// Slider columns: the preamp, then the bands.
pub const SLIDERS: usize = EQ_BAND_COUNT + 1;
/// Gain range of a slider, dB.
const MAX_DB: f32 = 12.0;
/// Gain step of `↑`/`↓` (`PgUp`/`PgDn` are 6 steps).
const GAIN_STEP: f32 = 0.5;
/// Q range and its step factor (`[`/`]`): four steps per octave of Q.
const Q_MIN: f32 = 0.3;
const Q_MAX: f32 = 8.0;
const Q_STEP: f32 = 1.189_207_1;

/// What an EQ key asks the app to do (the curve itself is the view's).
#[derive(Debug, Clone, PartialEq)]
pub enum EqAction {
    /// The editor's curve changed: preview it (throttled).
    Preview,
    /// The editor went back to a stored curve (edits discarded, another profile
    /// selected): preview it, or end the preview on the active profile.
    Discard,
    /// Save the editor's curve to this profile.
    Save(EqTarget),
    /// The tag prompt opened: fetch the known tags for its hints.
    FetchTags,
    /// Ask before deleting this profile (shown by this name).
    Delete(EqTarget, String),
    /// New tag priority order: apply it to `Store.eq` at once, then `eq.reorder`.
    Reorder(Vec<String>),
    /// Flip the genre presets switch (spec 039).
    TogglePresets,
}

/// The Profiles pane's keys.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProfilesKey {
    List(ListAction),
    Edit,
    Delete,
    MoveUp,
    MoveDown,
    TogglePresets,
}

/// The Profiles pane's table (help section `EQ profiles`).
pub const EQ_PROFILES_KEYS: &[Binding<ProfilesKey>] = &[
    Binding {
        pats: list_moves!(ProfilesKey::List),
        keys: "↑↓  g G  PgUp PgDn",
        help: "select a profile (loads and previews it)",
        bar: None,
    },
    Binding {
        pats: &[(KeyPat::plain(KeyCode::Enter), ProfilesKey::Edit)],
        keys: "⏎",
        help: "edit it (focus the editor)",
        bar: Some("edit"),
    },
    Binding {
        pats: &[(KeyPat::plain(KeyCode::Delete), ProfilesKey::Delete)],
        keys: "Del",
        help: "delete it (asks first; not the default)",
        bar: Some("delete"),
    },
    Binding {
        pats: &[
            (KeyPat::alt(KeyCode::Up), ProfilesKey::MoveUp),
            (KeyPat::alt(KeyCode::Down), ProfilesKey::MoveDown),
        ],
        keys: "A-↑  A-↓",
        help: "move a tag profile up / down (tag priority)",
        bar: Some("move"),
    },
    Binding {
        pats: &[(
            KeyPat::plain(KeyCode::Char('P')),
            ProfilesKey::TogglePresets,
        )],
        keys: "P",
        help: "built-in genre presets on/off",
        bar: Some("presets"),
    },
    Binding {
        pats: &[(
            KeyPat::plain(KeyCode::Char('/')),
            ProfilesKey::List(ListAction::Filter),
        )],
        keys: "/",
        help: "filter the profiles",
        bar: None,
    },
];

/// The EQ pane's keys.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EqKey {
    Prev,
    Next,
    Gain(i8),
    QDown,
    QUp,
    Type,
    Reset,
    Save,
    SaveSong,
    SaveTag,
    Discard,
}

/// The EQ pane's table (help section `EQ`).
pub const EQ_EDITOR_KEYS: &[Binding<EqKey>] = &[
    Binding {
        pats: &[
            (KeyPat::plain(KeyCode::Left), EqKey::Prev),
            (KeyPat::plain(KeyCode::Right), EqKey::Next),
        ],
        keys: "← →",
        help: "select the preamp / a band",
        bar: Some("band"),
    },
    Binding {
        pats: &[
            (KeyPat::plain(KeyCode::Up), EqKey::Gain(1)),
            (KeyPat::plain(KeyCode::Down), EqKey::Gain(-1)),
            (KeyPat::plain(KeyCode::PageUp), EqKey::Gain(6)),
            (KeyPat::plain(KeyCode::PageDown), EqKey::Gain(-6)),
        ],
        keys: "↑↓  PgUp PgDn",
        help: "gain ±0.5 dB / ±3 dB",
        bar: Some("gain"),
    },
    Binding {
        pats: &[
            (KeyPat::plain(KeyCode::Char('[')), EqKey::QDown),
            (KeyPat::plain(KeyCode::Char(']')), EqKey::QUp),
        ],
        keys: "[ ]",
        help: "Q down / up (wider / narrower band)",
        bar: Some("Q"),
    },
    Binding {
        pats: &[(KeyPat::plain(KeyCode::Char('t')), EqKey::Type)],
        keys: "t",
        help: "band type: peaking → low shelf → high shelf",
        bar: Some("type"),
    },
    Binding {
        pats: &[(KeyPat::plain(KeyCode::Char('0')), EqKey::Reset)],
        keys: "0",
        help: "reset the band (0 dB, peaking, Q 1.41)",
        bar: Some("reset"),
    },
    Binding {
        pats: &[(KeyPat::plain(KeyCode::Enter), EqKey::Save)],
        keys: "⏎",
        help: "save over the edited profile",
        bar: Some("save"),
    },
    Binding {
        pats: &[(KeyPat::plain(KeyCode::Char('S')), EqKey::SaveSong)],
        keys: "S",
        help: "save as the playing song's profile",
        bar: Some("song"),
    },
    Binding {
        pats: &[(KeyPat::plain(KeyCode::Char('T')), EqKey::SaveTag)],
        keys: "T",
        help: "save as a tag's profile (asks for the tag)",
        bar: Some("tag"),
    },
    Binding {
        pats: &[(KeyPat::plain(KeyCode::Esc), EqKey::Discard)],
        keys: "Esc",
        help: "discard the edits (ends the preview)",
        bar: Some("discard"),
    },
];

/// The EQ view's state: the profiles list and the curve in the editor.
#[derive(Debug, Default)]
pub struct EqView {
    /// One line per profile: default, tags, built-in genre presets not overridden by a
    /// tag profile, songs ([`listed`]).
    pub profiles: ListPane,
    /// The profiles as last synced; item `i` of `profiles` is `synced[i]`.
    synced: Vec<EqProfile>,
    /// The profile being edited (`▶`); `None` until the first sync, which picks the
    /// active one. It follows the Profiles cursor ([`Self::follow_cursor`]).
    pub edited: Option<EqTarget>,
    /// The profile the daemon matches now (`EqState.active`), as last synced.
    active: EqTarget,
    /// The profile under the cursor when last followed, to see the cursor move.
    cursor: Option<EqTarget>,
    /// The curve in the editor.
    pub curve: EqCurve,
    /// The selected slider: 0 = preamp, 1..=10 = bands.
    pub slider: usize,
    /// The `T` prompt (the tag to save to), while open.
    pub prompt: Option<Prompt>,
    /// The library's tags, for the prompt's hints (fetched when it opens).
    pub known_tags: Vec<String>,
}

impl EqView {
    /// Follows the daemon's EQ state: rebuilds the list when the profiles changed and
    /// loads the edited profile's curve, unless the editor has unsaved edits for it.
    /// Returns whether anything changed.
    pub fn sync(&mut self, eq: &EqState) -> bool {
        let list = listed(eq);
        let has = |t: &EqTarget| list.iter().any(|p| &p.target == t);
        let edited = match &self.edited {
            Some(t) if has(t) => t.clone(),
            // A preset saved as its tag profile, or that tag profile deleted: follow it.
            Some(EqTarget::Genre { genre: g } | EqTarget::Tag { tag: g })
                if has(&EqTarget::Tag { tag: g.clone() }) =>
            {
                EqTarget::Tag { tag: g.clone() }
            }
            Some(EqTarget::Tag { tag: g }) if has(&EqTarget::Genre { genre: g.clone() }) => {
                EqTarget::Genre { genre: g.clone() }
            }
            Some(_) => EqTarget::Default,
            None if has(&eq.active) => eq.active.clone(),
            None => EqTarget::Default,
        };
        let keep_edits = self.edited.as_ref() == Some(&edited) && self.dirty();
        let curve = if keep_edits {
            self.curve
        } else {
            saved_curve(&list, &edited)
        };
        let changed =
            self.synced != list || self.edited.as_ref() != Some(&edited) || self.curve != curve;
        if self.synced != list {
            let keep = self
                .profiles
                .selected_item()
                .and_then(|i| self.synced.get(i))
                .and_then(|old| list.iter().position(|p| p.target == old.target));
            self.synced = list;
            self.profiles
                .set_lines(self.synced.iter().map(profile_name).collect(), keep);
        }
        self.active = eq.active.clone();
        if self.cursor.as_ref() != Some(&edited) {
            self.select_target(&edited);
        }
        self.edited = Some(edited);
        self.curve = curve;
        changed
    }

    /// Moves the Profiles cursor to `target` (when it is shown) and takes it as followed.
    fn select_target(&mut self, target: &EqTarget) {
        if let Some(i) = self.synced.iter().position(|p| &p.target == target) {
            self.profiles.select_item(i);
        }
        self.cursor = self.selected().map(|p| p.target.clone());
    }

    /// The Profiles cursor moved to another profile: it becomes the edited one, with its
    /// stored curve (unsaved edits are dropped). Returns whether the editor changed.
    pub fn follow_cursor(&mut self) -> bool {
        let Some(target) = self.selected().map(|p| p.target.clone()) else {
            return false;
        };
        if self.cursor.as_ref() == Some(&target) {
            return false;
        }
        self.cursor = Some(target.clone());
        if self.edited.as_ref() == Some(&target) {
            return false;
        }
        self.curve = saved_curve(&self.synced, &target);
        self.edited = Some(target);
        true
    }

    /// The view is shown: the cursor and the editor go to the active profile (edits of
    /// that profile stay; edits of another one are dropped). False before the first sync.
    pub fn land(&mut self) -> bool {
        if self.edited.is_none() {
            return false;
        }
        let active = self.active.clone();
        if self.edited.as_ref() != Some(&active) {
            self.curve = saved_curve(&self.synced, &active);
            self.edited = Some(active.clone());
        }
        self.select_target(&active);
        true
    }

    /// Whether the editor plays as is without a preview: the active profile, unedited.
    pub fn plays_as_active(&self) -> bool {
        self.edited.as_ref() == Some(&self.active) && !self.dirty()
    }

    /// The edited profile's stored curve.
    pub fn saved(&self) -> EqCurve {
        saved_curve(&self.synced, &self.edited.clone().unwrap_or_default())
    }

    /// The editor's curve differs from the edited profile's.
    pub fn dirty(&self) -> bool {
        self.curve != self.saved()
    }

    /// A key on the EQ pane ([`EQ_EDITOR_KEYS`]); `store` gives the playing song for `S`.
    pub fn editor_key(&mut self, key: KeyEvent, store: &Store) -> Action {
        let Some(k) = lookup(&[EQ_EDITOR_KEYS], key, Phase::Bubble) else {
            return Action::Ignored;
        };
        match k {
            EqKey::Prev => {
                self.slider = self.slider.saturating_sub(1);
                Action::Redraw
            }
            EqKey::Next => {
                self.slider = (self.slider + 1).min(SLIDERS - 1);
                Action::Redraw
            }
            EqKey::Gain(steps) => {
                let gain = slider_gain(&self.curve, self.slider) + f32::from(steps) * GAIN_STEP;
                self.set_gain(self.slider, gain)
            }
            EqKey::QDown | EqKey::QUp => {
                let Some(b) = self.slider.checked_sub(1) else {
                    return Action::Redraw;
                };
                let band = &mut self.curve.bands[b];
                let q = if k == EqKey::QUp {
                    band.q * Q_STEP
                } else {
                    band.q / Q_STEP
                };
                band.q = ((q * 100.0).round() / 100.0).clamp(Q_MIN, Q_MAX);
                Action::Eq(EqAction::Preview)
            }
            EqKey::Type => {
                let Some(b) = self.slider.checked_sub(1) else {
                    return Action::Redraw;
                };
                let band = &mut self.curve.bands[b];
                band.kind = match band.kind {
                    EqBandType::Peaking => EqBandType::LowShelf,
                    EqBandType::LowShelf => EqBandType::HighShelf,
                    EqBandType::HighShelf => EqBandType::Peaking,
                };
                Action::Eq(EqAction::Preview)
            }
            EqKey::Reset => {
                match self.slider.checked_sub(1) {
                    None => self.curve.preamp_db = 0.0,
                    Some(b) => self.curve.bands[b] = EqBand::default(),
                }
                Action::Eq(EqAction::Preview)
            }
            EqKey::Save => Action::Eq(EqAction::Save(match self.edited.clone() {
                // A preset is read-only: its custom version is the same-named tag profile.
                Some(EqTarget::Genre { genre }) => EqTarget::Tag { tag: genre },
                t => t.unwrap_or_default(),
            })),
            EqKey::SaveSong => match store.current_song() {
                Some(s) => Action::Eq(EqAction::Save(EqTarget::Song { id: s.id })),
                None => Action::Notice(Level::Info, "no song is playing".into()),
            },
            EqKey::SaveTag => {
                self.prompt = Some(Prompt::new("save to tag", ""));
                Action::Eq(EqAction::FetchTags)
            }
            EqKey::Discard if self.dirty() => {
                self.curve = self.saved();
                Action::Eq(EqAction::Discard)
            }
            EqKey::Discard => Action::Ignored,
        }
    }

    /// Sets slider `slider`'s gain (rounded to the 0.5 dB step, clamped); a preview when
    /// it changed. Also the mouse's way to move a slider.
    pub fn set_gain(&mut self, slider: usize, gain_db: f32) -> Action {
        let gain = ((gain_db / GAIN_STEP).round() * GAIN_STEP).clamp(-MAX_DB, MAX_DB);
        let slot = match slider.checked_sub(1) {
            None => &mut self.curve.preamp_db,
            Some(b) => &mut self.curve.bands[b].gain_db,
        };
        if *slot == gain {
            return Action::Redraw;
        }
        *slot = gain;
        Action::Eq(EqAction::Preview)
    }

    /// A key on the tag prompt: `Enter` saves to the typed tag (a leading `#` is
    /// dropped), `Esc` closes it.
    fn prompt_key(&mut self, key: KeyEvent) -> Action {
        let Some(prompt) = &mut self.prompt else {
            return Action::Ignored;
        };
        match prompt.on_key(key) {
            PromptKey::Editing => Action::Redraw,
            PromptKey::Cancel => {
                self.prompt = None;
                Action::Redraw
            }
            PromptKey::Submit => {
                let tag = prompt_tag(&prompt.text);
                if tag.is_empty() {
                    return Action::Redraw;
                }
                self.prompt = None;
                Action::Eq(EqAction::Save(EqTarget::Tag { tag }))
            }
        }
    }

    /// The profile under the Profiles cursor.
    fn selected(&self) -> Option<&EqProfile> {
        self.profiles
            .selected_item()
            .and_then(|i| self.synced.get(i))
    }

    /// A key on the Profiles pane: the filter row's keys while there, else
    /// [`EQ_PROFILES_KEYS`].
    pub fn profiles_key(&mut self, key: KeyEvent) -> Action {
        if self.profiles.on_filter() {
            return self.profiles.filter_action(key);
        }
        let Some(k) = lookup(&[EQ_PROFILES_KEYS], key, Phase::Bubble) else {
            return Action::Ignored;
        };
        if let ProfilesKey::List(a) = k {
            return if self.profiles.list(a) {
                Action::Redraw
            } else {
                Action::Ignored
            };
        }
        if k == ProfilesKey::TogglePresets {
            return Action::Eq(EqAction::TogglePresets);
        }
        let Some(p) = self.selected() else {
            return Action::Ignored;
        };
        let target = p.target.clone();
        match k {
            ProfilesKey::List(_) => Action::Ignored,
            ProfilesKey::TogglePresets => Action::Eq(EqAction::TogglePresets),
            // The cursor already loaded it: go edit it.
            ProfilesKey::Edit => Action::CycleFocus(1),
            ProfilesKey::Delete if target == EqTarget::Default => {
                Action::Notice(Level::Info, "the default profile can't be deleted".into())
            }
            ProfilesKey::Delete if matches!(target, EqTarget::Genre { .. }) => Action::Notice(
                Level::Info,
                "built-in presets can't be deleted (⏎ edit, then save as their tag)".into(),
            ),
            ProfilesKey::Delete => Action::Eq(EqAction::Delete(target, profile_name(p))),
            ProfilesKey::MoveUp | ProfilesKey::MoveDown => {
                self.move_tag(&target, k == ProfilesKey::MoveUp)
            }
        }
    }

    /// `Alt+↑/↓` on a tag profile: the tag order with it one place up/down.
    fn move_tag(&self, target: &EqTarget, up: bool) -> Action {
        let EqTarget::Tag { tag } = target else {
            return Action::Notice(Level::Info, "only tag profiles have an order".into());
        };
        if self.profiles.is_filtered() {
            return Action::Notice(Level::Info, "clear the filter to move profiles".into());
        }
        let mut tags: Vec<String> = self
            .synced
            .iter()
            .filter_map(|p| match &p.target {
                EqTarget::Tag { tag } => Some(tag.clone()),
                _ => None,
            })
            .collect();
        let Some(i) = tags.iter().position(|t| t == tag) else {
            return Action::Ignored;
        };
        let j = if up { i.checked_sub(1) } else { Some(i + 1) };
        match j {
            Some(j) if j < tags.len() => {
                tags.swap(i, j);
                Action::Eq(EqAction::Reorder(tags))
            }
            _ => Action::Redraw,
        }
    }

    /// Known tags completing the prompt's text.
    pub fn tag_hints(&self) -> Vec<String> {
        let Some(p) = &self.prompt else {
            return Vec::new();
        };
        let text = p.text.trim_start().trim_start_matches('#');
        if text.is_empty() {
            return Vec::new();
        }
        crate::tag_filter::hint(&format!("#{text}"), &self.known_tags)
    }

    /// The edited profile's name.
    pub fn edited_name(&self) -> String {
        let edited = self.edited.clone().unwrap_or_default();
        self.synced
            .iter()
            .find(|p| p.target == edited)
            .map_or_else(|| target_name(&edited), profile_name)
    }
}

/// The EQ pane is a layer; its child is the tag prompt while open.
impl KeyLayer for EqView {
    fn on_key(&mut self, key: KeyEvent, phase: Phase, ctx: &mut Ctx) -> Flow<Action> {
        if phase == Phase::Capture || self.prompt.is_some() {
            return Flow::Pass;
        }
        self.editor_key(key, ctx.store).or_pass()
    }

    fn child(&self) -> Option<LayerId> {
        self.prompt.as_ref().map(|_| LayerId::EqPrompt)
    }
}

/// The Profiles pane's layer; on its filter row the `Filter` layer has the keys.
pub struct EqProfilesPane<'a>(pub &'a mut EqView);

impl KeyLayer for EqProfilesPane<'_> {
    fn on_key(&mut self, key: KeyEvent, phase: Phase, _: &mut Ctx) -> Flow<Action> {
        if phase == Phase::Capture || self.0.profiles.on_filter() {
            return Flow::Pass;
        }
        self.0.profiles_key(key).or_pass()
    }
}

/// `profiles` with the tag profiles in `tags`' order (others keep their places; tags
/// not listed keep theirs after the listed ones).
pub fn reorder_tags(profiles: &mut [EqProfile], tags: &[String]) {
    let rank = |p: &EqProfile| match &p.target {
        EqTarget::Default => (0, 0),
        EqTarget::Tag { tag } => (1, tags.iter().position(|t| t == tag).unwrap_or(usize::MAX)),
        EqTarget::Genre { .. } => (2, 0),
        EqTarget::Song { .. } => (3, 0),
    };
    profiles.sort_by_key(rank);
}

/// The `T` prompt's layer: takes every key.
pub struct EqPrompt<'a>(pub &'a mut EqView);

impl KeyLayer for EqPrompt<'_> {
    fn on_key(&mut self, key: KeyEvent, phase: Phase, _: &mut Ctx) -> Flow<Action> {
        if phase == Phase::Capture {
            return Flow::Pass;
        }
        self.0.prompt_key(key).or_block()
    }
}

/// The tag typed in the prompt, normalized like the daemon's tags (`#` dropped).
fn prompt_tag(text: &str) -> String {
    text.trim().trim_start_matches('#').trim().to_lowercase()
}

/// `target`'s curve in `profiles` (flat when it has none).
fn saved_curve(profiles: &[EqProfile], target: &EqTarget) -> EqCurve {
    profiles
        .iter()
        .find(|p| &p.target == target)
        .map_or_else(EqCurve::default, |p| p.curve)
}

/// `eq.preview` throttling (spec 038: at most one per spectrum frame). Pure, so the
/// app's timer and the tests drive it with their clock.
#[derive(Debug, Default)]
pub struct PreviewThrottle {
    /// A curve we sent may still be playing on the daemon.
    pub on: bool,
    last: Option<Instant>,
    /// A change waits for the throttle until then.
    pub due: Option<Instant>,
}

impl PreviewThrottle {
    /// A change at `now`: `true` = send it now; else it is sent at [`Self::due`].
    pub fn change(&mut self, now: Instant, interval: Duration) -> bool {
        match self.last {
            Some(last) if now < last + interval => {
                self.due = Some(last + interval);
                false
            }
            _ => {
                self.sent(now);
                true
            }
        }
    }

    /// The timer fired: whether a waiting change must be sent now.
    pub fn fire(&mut self, now: Instant) -> bool {
        let due = self.due.is_some();
        if due {
            self.sent(now);
        }
        due
    }

    fn sent(&mut self, now: Instant) {
        self.last = Some(now);
        self.due = None;
        self.on = true;
    }

    /// We end the preview: whether `eq.preview {curve: null}` must be sent.
    pub fn end(&mut self) -> bool {
        self.due = None;
        std::mem::take(&mut self.on)
    }

    /// The daemon ended it (a save, a disconnect).
    pub fn ended(&mut self) {
        self.due = None;
        self.on = false;
    }
}

/// The Profiles list (spec 039 G7): the daemon's profiles with the built-in genre presets
/// that no tag profile overrides after the tag profiles.
pub fn listed(eq: &EqState) -> Vec<EqProfile> {
    let songs = eq
        .profiles
        .iter()
        .position(|p| matches!(p.target, EqTarget::Song { .. }))
        .unwrap_or(eq.profiles.len());
    let presets = eq
        .presets
        .iter()
        .filter(|p| !p.overridden)
        .map(|p| EqProfile {
            target: EqTarget::Genre {
                genre: p.genre.clone(),
            },
            curve: p.curve,
            song: None,
        });
    let mut list = eq.profiles[..songs].to_vec();
    list.extend(presets);
    list.extend_from_slice(&eq.profiles[songs..]);
    list
}

/// `default`, `#tag`, `◇ genre` (a built-in preset), or `♪ title — artist` (the song's id while its details are unknown).
pub fn profile_name(p: &EqProfile) -> String {
    match (&p.target, &p.song) {
        (EqTarget::Song { .. }, Some(s)) => match &s.artist {
            Some(a) => format!("♪ {} — {a}", s.title),
            None => format!("♪ {}", s.title),
        },
        (t, _) => target_name(t),
    }
}

fn target_name(t: &EqTarget) -> String {
    match t {
        EqTarget::Default => "default".into(),
        EqTarget::Tag { tag } => format!("#{tag}"),
        EqTarget::Song { id } => format!("♪ song {id}"),
        EqTarget::Genre { genre } => format!("◇ {genre}"),
    }
}

/// `pre`, `31`, …, `1k`, …, `16k`.
pub fn slider_label(slider: usize) -> String {
    match slider.checked_sub(1).map(|b| EQ_BAND_FREQS[b]) {
        None => "pre".into(),
        Some(f) => fmt_hz(f),
    }
}

fn fmt_hz(f: f32) -> String {
    if f >= 1000.0 {
        format!("{}k", (f / 1000.0).round())
    } else {
        format!("{}", f.round())
    }
}

/// The slider's gain in `curve` (the preamp for slider 0).
pub fn slider_gain(curve: &EqCurve, slider: usize) -> f32 {
    slider
        .checked_sub(1)
        .map_or(curve.preamp_db, |b| curve.bands[b].gain_db)
}

/// The row of a gain on a slider `height` rows tall: +12 dB on row 0, −12 dB on the last.
pub fn gain_row(gain_db: f32, height: u16) -> u16 {
    let last = f32::from(height.saturating_sub(1));
    let t = (MAX_DB - gain_db.clamp(-MAX_DB, MAX_DB)) / (2.0 * MAX_DB);
    (t * last).round() as u16
}

/// The gain of row `row` on a slider `height` rows tall (the inverse of [`gain_row`]),
/// on the 0.5 dB step.
pub fn row_gain(row: u16, height: u16) -> f32 {
    let last = f32::from(height.saturating_sub(1)).max(1.0);
    let gain = MAX_DB - f32::from(row.min(height.saturating_sub(1))) / last * 2.0 * MAX_DB;
    (gain / GAIN_STEP).round() * GAIN_STEP
}

pub fn draw_view(f: &mut Frame, area: Rect, app: &App) {
    let view = &app.eq.view;
    // 60 % for the editor (the spectrum at least 5 rows), but never so little that the
    // editor drops its sliders: on short screens the spectrum gives way first.
    let [top, _] = Layout::vertical([Constraint::Percentage(60), Constraint::Min(5)]).areas(area);
    let top_min = EDITOR_MIN_HEIGHT + u16::from(area.width < WIDE);
    let top_height = top.height.max(top_min).min(area.height);
    let [top, spectrum] =
        Layout::vertical([Constraint::Length(top_height), Constraint::Min(0)]).areas(area);
    if area.width >= WIDE {
        let [profiles, editor] =
            Layout::horizontal([Constraint::Length(PROFILES_WIDTH), Constraint::Min(0)]).areas(top);
        draw_profiles(f, profiles, app);
        draw_editor(f, editor, app);
    } else {
        let [picker, editor] =
            Layout::vertical([Constraint::Length(1), Constraint::Min(0)]).areas(top);
        let active = app
            .store
            .eq
            .profiles
            .iter()
            .find(|p| p.target == app.store.eq.active)
            .map_or_else(|| target_name(&app.store.eq.active), profile_name);
        let pal = app.theme.palette;
        let line = if app.focused(Pane::EqProfiles) {
            // The cursor's profile; ↑↓ pick, ⏎ edits.
            let name = view.selected().map_or_else(String::new, profile_name);
            Line::from(vec![
                Span::raw(" profile: ").bold(),
                Span::styled(format!(" {name} "), pal.cursor),
                Span::styled("  ↑↓ ⏎", pal.dim),
            ])
        } else {
            Line::from(vec![
                Span::raw(" ▶ ").bold(),
                Span::raw(view.edited_name()).bold(),
                Span::styled(format!("   ✓ {active}"), pal.dim),
            ])
        };
        f.render_widget(line, picker);
        app.hits.push(picker, Hit::Pane(Pane::EqProfiles));
        draw_editor(f, editor, app);
    }
    draw_spectrum(f, spectrum, app);
}

fn draw_profiles(f: &mut Frame, area: Rect, app: &App) {
    let view = &app.eq.view;
    let focused = app.focused(Pane::EqProfiles);
    app.hits.push(area, Hit::Pane(Pane::EqProfiles));
    let inner = app.theme.pane(f, area, " Profiles ", focused);
    let edited = view.edited.clone().unwrap_or_default();
    let p = app.theme.palette;
    view.profiles.draw(
        f,
        inner,
        &app.hits,
        ListId::EqProfiles,
        focused,
        "no profiles",
        &app.theme,
        |i, marks| {
            let target = &view.synced[i].target;
            let preset = matches!(target, EqTarget::Genre { .. });
            let edit = if *target == edited { "▶" } else { " " };
            let active = if *target == app.store.eq.active {
                "✓"
            } else {
                " "
            };
            let mut spans = vec![Span::styled(format!("{edit}{active} "), p.active.bold())];
            // Presets are disabled while the switch is off.
            let style = if preset && !app.store.eq.genre_presets {
                p.disabled
            } else {
                Style::new()
            };
            spans.extend(highlighted(
                &profile_name(&view.synced[i]),
                marks,
                style,
                p.highlight,
            ));
            if preset {
                spans.push(Span::styled(" built-in", p.dim));
            }
            Line::from(spans)
        },
    );
}

/// The editor title: ` EQ · name `, then `EQ off`, `LOUD`, `GENRE` (presets on) and
/// `preview` when they apply.
fn editor_title(view: &EqView, eq: &EqState) -> String {
    let mut title = format!(" EQ · {} ", view.edited_name());
    for (on, tag) in [
        (!eq.enabled, "EQ off"),
        (eq.loudness, "LOUD"),
        (eq.genre_presets, "GENRE"),
        (eq.preview, "preview"),
    ] {
        if on {
            title.push_str(&format!("· {tag} "));
        }
    }
    title
}

/// The editor pane's least height that still draws its sliders (border + 4 rows).
const EDITOR_MIN_HEIGHT: u16 = 6;

fn draw_editor(f: &mut Frame, area: Rect, app: &App) {
    let view = &app.eq.view;
    let focused = app.focused(Pane::EqEditor);
    app.hits.push(area, Hit::Pane(Pane::EqEditor));
    let inner = app
        .theme
        .pane(f, area, editor_title(view, &app.store.eq), focused);
    if inner.height < EDITOR_MIN_HEIGHT - 2 || inner.width < 20 {
        return;
    }
    let [sliders, labels, detail] = Layout::vertical([
        Constraint::Min(1),
        Constraint::Length(1),
        Constraint::Length(1),
    ])
    .areas(inner);
    // A dB scale on the left, then one column per slider.
    const SCALE: u16 = 4;
    let col = ((inner.width - SCALE) / SLIDERS as u16).clamp(3, 7);
    let x0 = inner.x + SCALE;
    let zero = gain_row(0.0, sliders.height);
    let p = app.theme.palette;
    // The scale and sliders form the graph: filled, on the `screen`.
    app.theme.screen(f.buffer_mut(), sliders);
    for (row, text) in [(0, "+12"), (zero, "  0"), (sliders.height - 1, "-12")] {
        let r = Rect::new(inner.x, sliders.y + row, SCALE, 1).intersection(sliders);
        f.render_widget(Line::styled(text, p.display_dim), r);
    }
    for s in 0..SLIDERS {
        let x = x0 + col * s as u16;
        let cell = Rect::new(x, sliders.y, col, sliders.height).intersection(sliders);
        if cell.is_empty() {
            break;
        }
        let selected = s == view.slider;
        let gain = slider_gain(&view.curve, s);
        let lines = slider_lines(gain, sliders.height, col, selected, p);
        f.render_widget(Paragraph::new(lines), cell);
        app.hits.push(cell, Hit::EqSlider(s));
        let label = Rect::new(x, labels.y, col, 1).intersection(labels);
        let style = if selected { p.highlight.bold() } else { p.dim };
        f.render_widget(
            Paragraph::new(slider_label(s)).centered().style(style),
            label,
        );
    }
    if let Some(prompt) = &view.prompt {
        let hints = view.tag_hints();
        let hint = fit_hints(&hints, detail.width / 2);
        let [left, right] = Layout::horizontal([
            Constraint::Min(0),
            Constraint::Length(hint.chars().count() as u16),
        ])
        .areas(detail);
        prompt.draw(f, left);
        f.render_widget(Line::styled(hint, p.dim), right);
        return;
    }
    let [left, right] =
        Layout::horizontal([Constraint::Min(0), Constraint::Length(20)]).areas(detail);
    let mut line = detail_line(&view.curve, view.slider);
    if view.dirty() {
        line.push_str("  · edited");
    }
    f.render_widget(Line::raw(line), left);
    f.render_widget(
        Line::raw(format!("headroom {:+.1} dB ", app.store.eq.headroom_db))
            .right_aligned()
            .style(p.dim),
        right,
    );
}

/// `#a #b …` from the hints, as many whole ones as fit in `width` cells.
fn fit_hints(hints: &[String], width: u16) -> String {
    let mut out = String::new();
    for h in hints {
        let next = format!("#{h} ");
        if out.chars().count() + next.chars().count() > usize::from(width) {
            break;
        }
        out.push_str(&next);
    }
    out
}

/// The selected slider's settings: `preamp +1.5 dB` or `1k · peaking · +3.0 dB · Q 1.41`.
pub fn detail_line(curve: &EqCurve, slider: usize) -> String {
    match slider.checked_sub(1) {
        None => format!(" preamp {:+.1} dB", curve.preamp_db),
        Some(b) => {
            let band = curve.bands[b];
            let kind = match band.kind {
                EqBandType::Peaking => "peaking",
                EqBandType::LowShelf => "low shelf",
                EqBandType::HighShelf => "high shelf",
            };
            format!(
                " {} Hz · {kind} · {:+.1} dB · Q {:.2}",
                fmt_hz(EQ_BAND_FREQS[b]),
                band.gain_db,
                band.q
            )
        }
    }
}

/// One slider, `height` rows of `width` cells: a `display_dim` track, a bar from 0 dB to
/// the gain (`level_low` for a boost, `cut` for a cut) and the knob (`peak`, `highlight`
/// when selected).
fn slider_lines(
    gain_db: f32,
    height: u16,
    width: u16,
    selected: bool,
    p: &Palette,
) -> Vec<Line<'static>> {
    let (zero, knob) = (gain_row(0.0, height), gain_row(gain_db, height));
    let pad = usize::from(width.saturating_sub(1) / 2);
    let fill = if gain_db > 0.0 { p.level_low } else { p.cut };
    (0..height)
        .map(|row| {
            let (glyph, style) = if row == knob {
                let knob = if selected { p.highlight } else { p.peak };
                ("━", knob.bold())
            } else if (row > knob && row < zero) || (row < knob && row > zero) {
                ("┃", fill)
            } else if row == zero {
                ("┼", p.display_dim)
            } else {
                ("│", p.display_dim)
            };
            Line::from(vec![Span::raw(" ".repeat(pad)), Span::styled(glyph, style)])
        })
        .collect()
}

/// Frequencies labelled under the spectrum.
const SPECTRUM_LABELS: [f32; 9] = [
    50.0, 100.0, 200.0, 500.0, 1000.0, 2000.0, 5000.0, 10000.0, 15000.0,
];

/// The column (of `width`) where frequency `hz` sits on the spectrum's log axis (band *i*
/// starts at `40 · 400^(i/64)` Hz).
pub fn spectrum_x(hz: f32, width: u16) -> u16 {
    let t = (hz / AXIS_MIN_HZ).ln() / AXIS_SPAN.ln();
    (t.clamp(0.0, 1.0) * f32::from(width)) as u16
}

/// Why the spectrum pane has no bars (shown in its title), `None` when it has them.
pub(super) fn spectrum_note(unsupported: bool, state: PlaybackState) -> Option<&'static str> {
    if unsupported {
        Some("this daemon has no spectrum")
    } else if state == PlaybackState::Stopped {
        Some("nothing playing")
    } else {
        None
    }
}

/// The spectrum pane: the post-EQ spectrum bars with the editor curve's response line
/// over them (spec 040; the line is drawn even without bars).
fn draw_spectrum(f: &mut Frame, area: Rect, app: &App) {
    let state = app
        .store
        .status
        .as_ref()
        .map_or(PlaybackState::Stopped, |s| s.state);
    let note = spectrum_note(app.store.spectrum.unsupported, state);
    let title = note.map_or_else(
        || " Spectrum (after EQ) ".to_owned(),
        |n| format!(" Spectrum (after EQ) · {n} "),
    );
    let inner = app.theme.pane(f, area, title, false);
    if inner.height < 2 {
        return;
    }
    let [bars, labels] = bar_areas(inner);
    // Without real bars (see the title): no bars.
    let shown = note.map_or(state, |_| PlaybackState::Stopped);
    draw_bars(f, bars, app, shown);
    // The response line: its cells show only its dots, in its colour.
    let line_style = app.theme.palette.curve.bold();
    let buf = f.buffer_mut();
    for (dy, row) in eq_response::line(&app.eq.view.curve, bars.width, bars.height)
        .into_iter()
        .enumerate()
    {
        for (dx, bits) in row.into_iter().enumerate() {
            if bits == 0 {
                continue;
            }
            let pos = (bars.x + dx as u16, bars.y + dy as u16);
            if let Some(cell) = buf.cell_mut(pos) {
                cell.set_char(char::from_u32(0x2800 + u32::from(bits)).unwrap_or(' '))
                    .set_style(line_style);
            }
        }
    }
    draw_labels(f, labels, app);
}

/// A big spectrum's inside split into the bars and the frequency label row under them.
/// Needs `inner.height >= 2`.
pub(super) fn bar_areas(inner: Rect) -> [Rect; 2] {
    Layout::vertical([Constraint::Min(1), Constraint::Length(1)]).areas(inner)
}

/// The live spectrum as braille bars with peak dots in `area` (filled: on the `screen`),
/// in playback `state` (nothing when stopped).
pub(super) fn draw_bars(f: &mut Frame, area: Rect, app: &App, state: PlaybackState) {
    let bands: [u8; SPECTRUM_BANDS] = app.store.spectrum.levels(app.now);
    let peaks = app.store.spectrum.peaks(app.now);
    let (w, h) = (area.width, area.height);
    let lines = super::spectrum::equalizer(&bands, &peaks, w, h, state, &app.theme);
    app.theme.screen(f.buffer_mut(), area);
    f.render_widget(Paragraph::new(lines), area);
}

/// The frequency labels on the spectrum's log axis, across `labels`, in `dim`.
pub(super) fn draw_labels(f: &mut Frame, labels: Rect, app: &App) {
    let mut row = vec![' '; usize::from(labels.width)];
    for hz in SPECTRUM_LABELS {
        let text = fmt_hz(hz);
        let x = usize::from(spectrum_x(hz, labels.width));
        let start = x.saturating_sub(text.len() / 2);
        if start + text.len() <= row.len()
            && row[start..start + text.len()].iter().all(|c| *c == ' ')
        {
            for (i, c) in text.chars().enumerate() {
                row[start + i] = c;
            }
        }
    }
    let text = row.into_iter().collect::<String>();
    f.render_widget(Line::styled(text, app.theme.palette.dim), labels);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn profile(target: EqTarget, gain: f32) -> EqProfile {
        let mut curve = EqCurve::default();
        curve.bands[0].gain_db = gain;
        EqProfile {
            target,
            curve,
            song: None,
        }
    }

    fn state(profiles: Vec<EqProfile>, active: EqTarget) -> EqState {
        EqState {
            profiles,
            active,
            ..EqState::default()
        }
    }

    fn tag(t: &str) -> EqTarget {
        EqTarget::Tag { tag: t.into() }
    }

    #[test]
    fn first_sync_edits_the_active_profile_and_keeps_it() {
        let mut v = EqView::default();
        let profiles = vec![profile(EqTarget::Default, 0.0), profile(tag("dance"), 6.0)];
        assert!(v.sync(&state(profiles.clone(), tag("dance"))));
        assert_eq!(v.edited, Some(tag("dance")));
        assert_eq!(v.curve.bands[0].gain_db, 6.0);
        // The active profile changes (track change): the editor stays.
        assert!(!v.sync(&state(profiles.clone(), EqTarget::Default)));
        assert_eq!(v.edited, Some(tag("dance")));
        // The edited profile is deleted: back to the default.
        assert!(v.sync(&state(
            vec![profile(EqTarget::Default, 0.0)],
            EqTarget::Default
        )));
        assert_eq!(v.edited, Some(EqTarget::Default));
        assert_eq!(v.curve.bands[0].gain_db, 0.0);
    }

    #[test]
    fn names_and_labels() {
        let mut p = profile(EqTarget::Song { id: 4 }, 0.0);
        assert_eq!(profile_name(&p), "♪ song 4");
        p.song = Some(yamp_proto::Song {
            id: 4,
            path: "a.mp3".into(),
            title: "Blue".into(),
            artist: Some("Eiffel 65".into()),
            album: None,
            duration_ms: None,
            year: None,
            genre: None,
            missing: false,
            play_count: 0,
            last_played: None,
            tags: vec![],
        });
        assert_eq!(profile_name(&p), "♪ Blue — Eiffel 65");
        assert_eq!(profile_name(&profile(tag("dance"), 0.0)), "#dance");
        let labels: Vec<String> = (0..SLIDERS).map(slider_label).collect();
        assert_eq!(
            labels,
            [
                "pre", "31", "63", "125", "250", "500", "1k", "2k", "4k", "8k", "16k"
            ]
        );
    }

    #[test]
    fn gain_rows_span_the_slider() {
        assert_eq!(gain_row(12.0, 13), 0);
        assert_eq!(gain_row(0.0, 13), 6);
        assert_eq!(gain_row(-12.0, 13), 12);
        assert_eq!(gain_row(6.0, 13), 3);
        assert_eq!(gain_row(99.0, 13), 0, "clamped");
        for row in 0..13 {
            assert_eq!(gain_row(row_gain(row, 13), 13), row, "row {row}");
        }
        assert_eq!(row_gain(0, 13), 12.0);
        assert_eq!(row_gain(6, 13), 0.0);
        assert_eq!(row_gain(1, 13), 10.0);
        assert_eq!(row_gain(99, 13), -12.0, "clamped");
        assert_eq!(row_gain(0, 1), 12.0);
    }

    #[test]
    fn detail_and_title() {
        let mut c = EqCurve {
            preamp_db: -1.5,
            ..EqCurve::default()
        };
        c.bands[5] = EqBand {
            kind: EqBandType::HighShelf,
            gain_db: 3.0,
            q: 0.7,
        };
        assert_eq!(detail_line(&c, 0), " preamp -1.5 dB");
        assert_eq!(detail_line(&c, 6), " 1k Hz · high shelf · +3.0 dB · Q 0.70");
        let mut v = EqView::default();
        v.sync(&EqState::default());
        let mut eq = EqState::default();
        assert_eq!(editor_title(&v, &eq), " EQ · default · GENRE ");
        eq.enabled = false;
        eq.loudness = true;
        eq.genre_presets = false;
        eq.preview = true;
        assert_eq!(
            editor_title(&v, &eq),
            " EQ · default · EQ off · LOUD · preview "
        );
    }

    fn k(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, crossterm::event::KeyModifiers::NONE)
    }

    fn c(ch: char) -> KeyEvent {
        k(KeyCode::Char(ch))
    }

    fn preview() -> Action {
        Action::Eq(EqAction::Preview)
    }

    #[test]
    fn editor_keys_change_the_curve() {
        let store = Store::default();
        let mut v = EqView::default();
        v.sync(&EqState::default());
        // The preamp: gain only; Q and type do nothing there.
        assert_eq!(v.editor_key(k(KeyCode::Up), &store), preview());
        assert_eq!(v.curve.preamp_db, 0.5);
        assert_eq!(v.editor_key(c(']'), &store), Action::Redraw);
        assert_eq!(v.editor_key(k(KeyCode::Left), &store), Action::Redraw);
        assert_eq!(v.slider, 0, "clamped");
        // Band 1 (31 Hz): gain, Q, type, clamps.
        v.editor_key(k(KeyCode::Right), &store);
        assert_eq!(v.editor_key(k(KeyCode::PageDown), &store), preview());
        assert_eq!(v.curve.bands[0].gain_db, -3.0);
        for _ in 0..5 {
            v.editor_key(k(KeyCode::PageDown), &store);
        }
        assert_eq!(v.curve.bands[0].gain_db, -12.0);
        assert_eq!(
            v.editor_key(k(KeyCode::Down), &store),
            Action::Redraw,
            "at the bottom"
        );
        v.editor_key(c(']'), &store);
        assert_eq!(v.curve.bands[0].q, 1.68);
        v.editor_key(c('['), &store);
        v.editor_key(c('['), &store);
        assert_eq!(v.curve.bands[0].q, 1.19);
        for _ in 0..20 {
            v.editor_key(c('['), &store);
        }
        assert_eq!(v.curve.bands[0].q, Q_MIN);
        v.editor_key(c('t'), &store);
        assert_eq!(v.curve.bands[0].kind, EqBandType::LowShelf);
        v.editor_key(c('t'), &store);
        v.editor_key(c('t'), &store);
        assert_eq!(v.curve.bands[0].kind, EqBandType::Peaking);
        assert!(v.dirty());
        assert_eq!(v.editor_key(c('0'), &store), preview());
        assert_eq!(v.curve.bands[0], EqBand::default());
        for _ in 0..20 {
            v.editor_key(k(KeyCode::Right), &store);
        }
        assert_eq!(v.slider, SLIDERS - 1);
        // Esc discards back to the stored curve; nothing to discard passes the key on.
        assert_eq!(
            v.editor_key(k(KeyCode::Esc), &store),
            Action::Eq(EqAction::Discard)
        );
        assert!(!v.dirty());
        assert_eq!(v.editor_key(k(KeyCode::Esc), &store), Action::Ignored);
        assert_eq!(v.editor_key(c('x'), &store), Action::Ignored);
    }

    #[test]
    fn saves_go_to_the_edited_profile_the_song_or_a_tag() {
        let mut store = Store::default();
        let mut v = EqView::default();
        v.sync(&state(
            vec![profile(EqTarget::Default, 0.0), profile(tag("dance"), 6.0)],
            tag("dance"),
        ));
        assert_eq!(
            v.editor_key(k(KeyCode::Enter), &store),
            Action::Eq(EqAction::Save(tag("dance")))
        );
        assert!(matches!(
            v.editor_key(c('S'), &store),
            Action::Notice(Level::Info, _)
        ));
        let song = yamp_proto::Song {
            id: 9,
            path: "a.mp3".into(),
            title: "A".into(),
            artist: None,
            album: None,
            duration_ms: None,
            year: None,
            genre: None,
            missing: false,
            play_count: 0,
            last_played: None,
            tags: vec![],
        };
        store.status = Some(yamp_proto::Status {
            state: PlaybackState::Playing,
            current: Some(0),
            song: Some(song),
            position_ms: 0,
            duration_ms: None,
            volume: 100,
            loop_on: false,
        });
        assert_eq!(
            v.editor_key(c('S'), &store),
            Action::Eq(EqAction::Save(EqTarget::Song { id: 9 }))
        );
        // `T` opens the prompt, which is the child layer and hints known tags.
        assert_eq!(
            v.editor_key(c('T'), &store),
            Action::Eq(EqAction::FetchTags)
        );
        assert_eq!(v.child(), Some(LayerId::EqPrompt));
        v.known_tags = vec!["dance".into(), "disco".into(), "rock".into()];
        for ch in "#D".chars() {
            assert_eq!(v.prompt_key(c(ch)), Action::Redraw);
        }
        assert_eq!(v.tag_hints(), ["dance", "disco"]);
        assert_eq!(fit_hints(&v.tag_hints(), 14), "#dance #disco ");
        assert_eq!(fit_hints(&v.tag_hints(), 10), "#dance ");
        v.prompt_key(c('i'));
        assert_eq!(
            v.prompt_key(k(KeyCode::Enter)),
            Action::Eq(EqAction::Save(tag("di")))
        );
        assert_eq!(v.child(), None);
        // A blank tag isn't sent; Esc closes.
        v.editor_key(c('T'), &store);
        v.prompt_key(c('#'));
        assert_eq!(v.prompt_key(k(KeyCode::Enter)), Action::Redraw);
        assert!(v.prompt.is_some());
        v.prompt_key(k(KeyCode::Esc));
        assert!(v.prompt.is_none());
    }

    #[test]
    fn sync_keeps_unsaved_edits() {
        let mut v = EqView::default();
        let profiles = vec![profile(EqTarget::Default, 0.0), profile(tag("dance"), 6.0)];
        v.sync(&state(profiles.clone(), EqTarget::Default));
        v.set_gain(1, 3.0);
        // Another change (a tag profile saved elsewhere) keeps the edits.
        let mut more = profiles.clone();
        more.push(profile(tag("rock"), 1.0));
        v.sync(&state(more.clone(), EqTarget::Default));
        assert_eq!(v.curve.bands[0].gain_db, 3.0);
        assert!(v.dirty());
        // Saved: the stored curve matches, so later changes load again.
        more[0] = profile(EqTarget::Default, 3.0);
        v.sync(&state(more.clone(), EqTarget::Default));
        assert!(!v.dirty());
        more[0] = profile(EqTarget::Default, -2.0);
        v.sync(&state(more, EqTarget::Default));
        assert_eq!(v.curve.bands[0].gain_db, -2.0);
        // Gains snap to the 0.5 dB step and clamp.
        v.set_gain(0, 1.3);
        assert_eq!(v.curve.preamp_db, 1.5);
        v.set_gain(3, 40.0);
        assert_eq!(v.curve.bands[2].gain_db, 12.0);
    }

    #[test]
    fn preview_is_throttled() {
        let mut t = PreviewThrottle::default();
        let t0 = Instant::now();
        let ms = Duration::from_millis;
        let every = ms(100);
        assert!(t.change(t0, every), "the first change goes at once");
        assert!(!t.change(t0 + ms(30), every));
        assert!(!t.change(t0 + ms(60), every));
        assert_eq!(t.due, Some(t0 + every));
        assert!(t.fire(t0 + every));
        assert!(!t.fire(t0 + every), "nothing waits");
        assert!(t.change(t0 + ms(250), every));
        assert!(t.end(), "ending sends a null");
        assert!(!t.end());
        t.change(t0 + ms(400), every);
        t.change(t0 + ms(410), every);
        t.ended();
        assert_eq!((t.on, t.due), (false, None));
    }

    fn alt(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, crossterm::event::KeyModifiers::ALT)
    }

    fn three_tags() -> Vec<EqProfile> {
        vec![
            profile(EqTarget::Default, 0.0),
            profile(tag("a"), 1.0),
            profile(tag("b"), 2.0),
            profile(tag("c"), 3.0),
            profile(EqTarget::Song { id: 5 }, 4.0),
        ]
    }

    #[test]
    fn profiles_select_edit_and_delete() {
        let mut v = EqView::default();
        v.sync(&state(three_tags(), EqTarget::Default));
        v.set_gain(0, 6.0);
        // The cursor starts on the edited (active) profile: nothing to follow.
        assert!(!v.follow_cursor());
        // Down to `#b`: the editor loads it, edits dropped; Enter goes edit it.
        v.profiles_key(k(KeyCode::Down));
        assert!(v.follow_cursor());
        assert_eq!(v.edited, Some(tag("a")));
        v.profiles_key(k(KeyCode::Down));
        assert!(v.follow_cursor());
        assert!(!v.follow_cursor(), "once per move");
        assert_eq!(v.profiles_key(k(KeyCode::Enter)), Action::CycleFocus(1));
        assert_eq!(v.edited, Some(tag("b")));
        assert!(!v.plays_as_active());
        assert_eq!((v.curve.bands[0].gain_db, v.curve.preamp_db), (2.0, 0.0));
        assert!(!v.dirty());
        assert_eq!(
            v.profiles_key(k(KeyCode::Delete)),
            Action::Eq(EqAction::Delete(tag("b"), "#b".into()))
        );
        v.profiles_key(c('g'));
        assert!(matches!(
            v.profiles_key(k(KeyCode::Delete)),
            Action::Notice(Level::Info, _)
        ));
        // The cursor stays on its profile when the list changes.
        v.profiles_key(c('G'));
        let mut fewer = three_tags();
        fewer.remove(1);
        v.sync(&state(fewer, EqTarget::Default));
        assert_eq!(v.selected().unwrap().target, EqTarget::Song { id: 5 });
        // The filter row: `/` goes there and is the child's business.
        assert_eq!(v.profiles_key(c('/')), Action::Redraw);
        assert!(v.profiles.on_filter());
    }

    fn with_presets(profiles: Vec<EqProfile>, active: EqTarget) -> EqState {
        let overridden = |g: &str| profiles.iter().any(|p| p.target == tag(g));
        let presets = [("dance", 5.0), ("rock", 4.0)]
            .map(|(g, gain)| yamp_proto::EqPreset {
                genre: g.into(),
                curve: profile(EqTarget::Default, gain).curve,
                overridden: overridden(g),
            })
            .to_vec();
        EqState {
            presets,
            ..state(profiles, active)
        }
    }

    fn genre(g: &str) -> EqTarget {
        EqTarget::Genre { genre: g.into() }
    }

    #[test]
    fn genre_presets_list_save_follow_and_toggle() {
        let mut v = EqView::default();
        let mut profiles = three_tags();
        profiles[3] = profile(tag("rock"), 3.0);
        // `#rock` overrides the rock preset: only dance is listed, after the tags.
        let eq = with_presets(profiles.clone(), genre("dance"));
        v.sync(&eq);
        let targets: Vec<_> = v.synced.iter().map(|p| p.target.clone()).collect();
        assert_eq!(
            targets,
            [
                EqTarget::Default,
                tag("a"),
                tag("b"),
                tag("rock"),
                genre("dance"),
                EqTarget::Song { id: 5 }
            ]
        );
        assert_eq!(profile_name(&v.synced[4]), "◇ dance");
        // The first sync edits the playing preset.
        assert_eq!(v.edited, Some(genre("dance")));
        assert_eq!(v.curve.bands[0].gain_db, 5.0);
        // Read-only: no delete, no order; saving goes to its tag.
        v.profiles_key(c('G'));
        v.profiles_key(k(KeyCode::Up));
        assert_eq!(v.selected().unwrap().target, genre("dance"));
        assert!(matches!(
            v.profiles_key(k(KeyCode::Delete)),
            Action::Notice(Level::Info, _)
        ));
        assert!(matches!(
            v.profiles_key(alt(KeyCode::Up)),
            Action::Notice(Level::Info, _)
        ));
        v.set_gain(1, 2.0);
        assert_eq!(
            v.editor_key(k(KeyCode::Enter), &Store::default()),
            Action::Eq(EqAction::Save(tag("dance")))
        );
        // Once saved, the preset gives way to `#dance` and the editor follows it.
        let mut saved = profiles.clone();
        saved.insert(4, profile(tag("dance"), 5.0));
        v.sync(&with_presets(saved, tag("dance")));
        assert_eq!(v.edited, Some(tag("dance")));
        assert!(!v.synced.iter().any(|p| p.target == genre("dance")));
        // Deleting `#rock` brings the rock preset back; the editor on `#rock` follows.
        v.edited = Some(tag("rock"));
        let mut fewer = profiles.clone();
        fewer.remove(3);
        v.sync(&with_presets(fewer, EqTarget::Default));
        assert_eq!(v.edited, Some(genre("rock")));
        // `P` flips the switch from anywhere in the list.
        assert_eq!(v.profiles_key(c('P')), Action::Eq(EqAction::TogglePresets));
    }

    #[test]
    fn tag_profiles_move_within_their_group() {
        let mut v = EqView::default();
        v.sync(&state(three_tags(), EqTarget::Default));
        v.profiles_key(k(KeyCode::Down));
        let order = |t: &[&str]| t.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(
            v.profiles_key(alt(KeyCode::Down)),
            Action::Eq(EqAction::Reorder(order(&["b", "a", "c"])))
        );
        assert_eq!(
            v.profiles_key(alt(KeyCode::Up)),
            Action::Redraw,
            "first tag"
        );
        v.profiles_key(c('G'));
        assert!(matches!(
            v.profiles_key(alt(KeyCode::Up)),
            Action::Notice(Level::Info, _)
        ));
        v.profiles_key(k(KeyCode::Up));
        assert_eq!(
            v.profiles_key(alt(KeyCode::Down)),
            Action::Redraw,
            "last tag"
        );
        // Applying the order keeps the groups; the cursor follows its profile.
        let mut profiles = three_tags();
        reorder_tags(&mut profiles, &order(&["c", "a", "b"]));
        let names: Vec<String> = profiles.iter().map(profile_name).collect();
        assert_eq!(names, ["default", "#c", "#a", "#b", "♪ song 5"]);
        v.sync(&state(profiles, EqTarget::Default));
        assert_eq!(v.selected().unwrap().target, tag("c"));
        // Not while filtered.
        v.profiles_key(c('/'));
        v.profiles.filter_action(c('c'));
        v.profiles.filter_action(k(KeyCode::Down));
        assert!(matches!(
            v.profiles_key(alt(KeyCode::Up)),
            Action::Notice(Level::Info, _)
        ));
    }

    #[test]
    fn spectrum_note_says_why_there_are_no_bars() {
        use PlaybackState::{Paused, Playing, Stopped};
        assert_eq!(spectrum_note(false, Playing), None);
        assert_eq!(spectrum_note(false, Paused), None);
        assert_eq!(spectrum_note(false, Stopped), Some("nothing playing"));
        assert_eq!(
            spectrum_note(true, Playing),
            Some("this daemon has no spectrum")
        );
    }

    #[test]
    fn spectrum_axis_is_logarithmic() {
        assert_eq!(spectrum_x(40.0, 64), 0);
        assert_eq!(spectrum_x(16_000.0, 64), 64);
        assert_eq!(spectrum_x(800.0, 64), 32);
    }
}
