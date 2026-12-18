//! DOM-style key routing (spec 024): a key travels a [`Path`] of layers, root first.
//! Capture runs root → parent of the target, then bubble runs target → root; the target
//! runs once, in bubble. Each handler returns a [`Flow`]: go on, act and stop, or stop.
//!
//! The path is derived from the app state when the key arrives (`App::path`) and stays
//! fixed for the whole dispatch, so a handler that closes a layer doesn't change who
//! sees the rest of this key.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::app::{Modal, Pane};
use crate::settings::TuiSettings;
use crate::state::Store;
use crate::views::Action;

/// An overlay over everything (`App` fields, not modals; K5). At most one is shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Overlay {
    Quit,
    Help,
    Delete,
    /// A one-time notice (spec 048 D5).
    Notice,
}

/// A sub-layer of the song modal: each takes every key while open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SongLayer {
    Form,
    Prompt,
    ResetConfirm,
}

/// One node of the layer tree (spec 024, *Layer tree*).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LayerId {
    /// Ctrl-C (capture).
    Root,
    Overlay(Overlay),
    /// Section navigation (capture), player and global keys (bubble).
    Main,
    Modal(Modal),
    Song(SongLayer),
    Pane(Pane),
    /// A pane's filter row (or the Download search field).
    Filter(Pane),
    /// The Settings pane's open text edit.
    SettingsEdit,
    /// The Settings pane's `?` doc modal.
    SettingsDoc,
    /// The EQ pane's `T` prompt (the tag to save to).
    EqPrompt,
    /// The Recorder sessions pane's rename prompt.
    RecRename,
    /// The Recorder editor's metadata form.
    RecForm,
}

/// The propagation path, root first; the last entry is the target.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Path(pub Vec<LayerId>);

impl Path {
    /// The deepest layer (`Root` for an empty path).
    pub fn target(&self) -> LayerId {
        self.0.last().copied().unwrap_or(LayerId::Root)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    /// Root → parent of the target.
    Capture,
    /// Target → root.
    Bubble,
}

/// What a handler does with a key (K3).
#[derive(Debug, Clone, PartialEq)]
pub enum Flow<A> {
    /// Not mine: the key goes on.
    Pass,
    /// Handled: run this, stop.
    Handled(A),
    /// Stop here, do nothing.
    Block,
}

/// How a dispatch ended.
#[derive(Debug, PartialEq)]
pub enum Outcome<A> {
    /// Every layer passed.
    Unhandled,
    Handled(A),
    Blocked,
}

/// Shared state a layer may read (and the TUI settings, which the Settings pane edits).
/// Effects that need the `App` are returned as an [`Action`].
pub struct Ctx<'a> {
    pub store: &'a Store,
    pub settings: &'a mut TuiSettings,
    pub daemon: Option<&'a yamp_proto::Settings>,
}

/// A layer's key handler (K4).
pub trait KeyLayer {
    fn on_key(&mut self, key: KeyEvent, phase: Phase, ctx: &mut Ctx) -> Flow<Action>;

    /// The open sub-layer below this one, if any; `App::path` puts it last (the target).
    fn child(&self) -> Option<LayerId> {
        None
    }
}

/// Whether `id` blocks every key it doesn't handle (spec 024): overlays, the Output popup,
/// the song sub-layers, the settings edit and doc modal. Below the overlays, such a target also
/// gates the mouse list ops.
pub fn blocks(id: LayerId) -> bool {
    matches!(
        id,
        LayerId::Overlay(_)
            | LayerId::Modal(Modal::Output | Modal::Name)
            | LayerId::Song(_)
            | LayerId::SettingsEdit
            | LayerId::SettingsDoc
            | LayerId::EqPrompt
            | LayerId::RecRename
            | LayerId::RecForm
    )
}

/// Resolves a path entry to its handler and runs it; the app borrows one layer at a time.
pub trait Layers<A> {
    fn handle(&mut self, id: LayerId, key: KeyEvent, phase: Phase) -> Flow<A>;
}

/// Walks `path`: capture root → parent of the target, then bubble target → root. The
/// first handler that doesn't pass ends the walk.
pub fn dispatch<A>(layers: &mut impl Layers<A>, path: &Path, key: KeyEvent) -> Outcome<A> {
    let Some((_, ancestors)) = path.0.split_last() else {
        return Outcome::Unhandled;
    };
    let capture = ancestors.iter().map(|id| (*id, Phase::Capture));
    let bubble = path.0.iter().rev().map(|id| (*id, Phase::Bubble));
    for (id, phase) in capture.chain(bubble) {
        match layers.handle(id, key, phase) {
            Flow::Pass => {}
            Flow::Handled(a) => return Outcome::Handled(a),
            Flow::Block => return Outcome::Blocked,
        }
    }
    Outcome::Unhandled
}

/// What a [`KeyPat`] matches besides modifiers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PatCode {
    Key(KeyCode),
    /// Any `Char` (typed text; the handler reads the char from the event).
    Text,
    /// Any key at all (a layer that closes on any key).
    Any,
}

/// A key pattern of a binding table (K6): a code, the modifiers that must be held and
/// those that must not, and the phase it is looked up in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyPat {
    pub code: PatCode,
    pub need: KeyModifiers,
    pub deny: KeyModifiers,
    pub phase: Phase,
}

const CTRL_ALT: KeyModifiers = KeyModifiers::CONTROL.union(KeyModifiers::ALT);

impl KeyPat {
    /// `code` with any modifiers (bubble).
    pub const fn any(code: KeyCode) -> Self {
        Self {
            code: PatCode::Key(code),
            need: KeyModifiers::NONE,
            deny: KeyModifiers::NONE,
            phase: Phase::Bubble,
        }
    }

    /// `code` without Ctrl or Alt.
    pub const fn plain(code: KeyCode) -> Self {
        Self::any(code).deny(CTRL_ALT)
    }

    /// `code` with Ctrl held.
    pub const fn ctrl(code: KeyCode) -> Self {
        Self::any(code).need(KeyModifiers::CONTROL)
    }

    /// `code` with Alt held.
    pub const fn alt(code: KeyCode) -> Self {
        Self::any(code).need(KeyModifiers::ALT)
    }

    /// Typed text: any char, without the `deny` modifiers.
    pub const fn text(deny: KeyModifiers) -> Self {
        Self {
            code: PatCode::Text,
            need: KeyModifiers::NONE,
            deny,
            phase: Phase::Bubble,
        }
    }

    /// Any key, with any modifiers.
    pub const fn any_key() -> Self {
        Self {
            code: PatCode::Any,
            need: KeyModifiers::NONE,
            deny: KeyModifiers::NONE,
            phase: Phase::Bubble,
        }
    }

    pub const fn need(mut self, m: KeyModifiers) -> Self {
        self.need = m;
        self
    }

    pub const fn deny(mut self, m: KeyModifiers) -> Self {
        self.deny = m;
        self
    }

    /// Looked up in the capture phase instead of bubble.
    pub const fn capture(mut self) -> Self {
        self.phase = Phase::Capture;
        self
    }

    pub fn matches(&self, key: KeyEvent, phase: Phase) -> bool {
        let code = match self.code {
            PatCode::Key(c) => c == key.code,
            PatCode::Text => matches!(key.code, KeyCode::Char(_)),
            PatCode::Any => true,
        };
        code && phase == self.phase
            && key.modifiers.contains(self.need)
            && !key.modifiers.intersects(self.deny)
    }

    /// Patterns that need a modifier win over those that don't (`A-↑` over `↑`), then
    /// keys over typed text over any key.
    fn rank(&self) -> u8 {
        match (self.need.is_empty(), self.code) {
            (false, _) => 0,
            (true, PatCode::Key(_)) => 1,
            (true, PatCode::Text) => 2,
            (true, PatCode::Any) => 3,
        }
    }
}

/// One entry of a layer's binding table (K6): its key patterns, each with the layer
/// action it stands for, and the help row (`keys` and `help` as the `?` overlay shows
/// them, `bar` the key bar label, `None` = help only). The help keys are written out,
/// not derived from the patterns, so ranges and groups read as before.
#[derive(Debug)]
pub struct Binding<A: 'static> {
    pub pats: &'static [(KeyPat, A)],
    pub keys: &'static str,
    pub help: &'static str,
    pub bar: Option<&'static str>,
}

/// A help row: keys, what they do, the key bar label.
pub type Row = (&'static str, &'static str, Option<&'static str>);

impl<A> Binding<A> {
    pub fn row(&self) -> Row {
        (self.keys, self.help, self.bar)
    }
}

/// The help rows of `tables`, in order.
pub fn rows<A>(tables: &[&[Binding<A>]]) -> Vec<Row> {
    tables
        .iter()
        .flat_map(|t| t.iter().map(Binding::row))
        .collect()
}

/// The action `key` stands for in `tables` during `phase`: the best-ranked matching
/// pattern ([`KeyPat::rank`]), the first one in table order among equals.
pub fn lookup<A: Copy>(tables: &[&[Binding<A>]], key: KeyEvent, phase: Phase) -> Option<A> {
    tables
        .iter()
        .flat_map(|t| t.iter())
        .flat_map(|b| b.pats.iter())
        .filter(|(p, _)| p.matches(key, phase))
        .min_by_key(|(p, _)| p.rank())
        .map(|(_, a)| *a)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::{KeyCode, KeyModifiers};

    /// A toy tree: each layer answers keys from a fixed list; every call is logged.
    struct Toy {
        rules: Vec<(LayerId, Phase, char, Flow<&'static str>)>,
        log: Vec<(LayerId, Phase)>,
        /// `Root` closing the song modal while handling `c` in capture.
        closed: bool,
    }

    impl Layers<&'static str> for Toy {
        fn handle(&mut self, id: LayerId, key: KeyEvent, phase: Phase) -> Flow<&'static str> {
            self.log.push((id, phase));
            let KeyCode::Char(c) = key.code else {
                return Flow::Pass;
            };
            if (id, phase, c) == (LayerId::Root, Phase::Capture, 'c') {
                self.closed = true;
            }
            for (rid, rphase, rc, flow) in &self.rules {
                if (*rid, *rphase, *rc) == (id, phase, c) {
                    return flow.clone();
                }
            }
            Flow::Pass
        }
    }

    fn k(c: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE)
    }

    const SONG: LayerId = LayerId::Modal(Modal::Song);
    const FORM: LayerId = LayerId::Song(SongLayer::Form);

    fn path() -> Path {
        Path(vec![LayerId::Root, LayerId::Main, SONG, FORM])
    }

    fn toy(rules: Vec<(LayerId, Phase, char, Flow<&'static str>)>) -> Toy {
        Toy {
            rules,
            log: Vec::new(),
            closed: false,
        }
    }

    #[test]
    fn capture_then_bubble_target_once() {
        use Phase::*;
        let mut t = toy(vec![]);
        assert_eq!(dispatch(&mut t, &path(), k('x')), Outcome::Unhandled);
        assert_eq!(
            t.log,
            [
                (LayerId::Root, Capture),
                (LayerId::Main, Capture),
                (SONG, Capture),
                (FORM, Bubble),
                (SONG, Bubble),
                (LayerId::Main, Bubble),
                (LayerId::Root, Bubble),
            ]
        );
    }

    #[test]
    fn handled_and_block_stop_the_walk() {
        use Phase::*;
        // Capture on an ancestor wins over the target.
        let mut t = toy(vec![
            (LayerId::Main, Capture, 'a', Flow::Handled("nav")),
            (FORM, Bubble, 'a', Flow::Handled("form")),
        ]);
        assert_eq!(dispatch(&mut t, &path(), k('a')), Outcome::Handled("nav"));
        assert_eq!(t.log.last(), Some(&(LayerId::Main, Capture)));

        // A blocking target: ancestors' bubble handlers never see the key.
        let mut t = toy(vec![
            (FORM, Bubble, 'q', Flow::Block),
            (LayerId::Main, Bubble, 'q', Flow::Handled("quit")),
        ]);
        assert_eq!(dispatch(&mut t, &path(), k('q')), Outcome::Blocked);
        assert_eq!(t.log.last(), Some(&(FORM, Bubble)));

        // Pass goes on to the next ancestor's bubble.
        let mut t = toy(vec![
            (FORM, Bubble, 'n', Flow::Pass),
            (LayerId::Main, Bubble, 'n', Flow::Handled("next")),
        ]);
        assert_eq!(dispatch(&mut t, &path(), k('n')), Outcome::Handled("next"));
    }

    #[test]
    fn path_is_fixed_during_dispatch() {
        // `Root` closes the modal in capture; the rest of the walk still visits it.
        let mut t = toy(vec![]);
        let p = path();
        dispatch(&mut t, &p, k('c'));
        assert!(t.closed);
        assert_eq!(t.log.len(), 7);
        assert!(t.log.contains(&(FORM, Phase::Bubble)));
    }

    #[test]
    fn root_only_and_empty_paths() {
        let mut t = toy(vec![(
            LayerId::Root,
            Phase::Bubble,
            'x',
            Flow::Handled("x"),
        )]);
        let p = Path(vec![LayerId::Root]);
        assert_eq!(dispatch(&mut t, &p, k('x')), Outcome::Handled("x"));
        assert_eq!(t.log, [(LayerId::Root, Phase::Bubble)]);
        assert_eq!(p.target(), LayerId::Root);
        assert_eq!(
            dispatch(&mut toy(vec![]), &Path(vec![]), k('x')),
            Outcome::<&str>::Unhandled
        );
        assert_eq!(path().target(), FORM);
    }
    #[test]
    fn lookup_ranks_modifiers_then_keys_then_text() {
        use crate::app::{MAIN_KEYS, MainKey, ROOT_KEYS, RootKey};
        use crate::views::input::{PROMPT_KEYS, TextKey};
        use crate::views::list_pane::ListAction;
        use crate::views::queue::{QUEUE_KEYS, QueueKey};
        let ev = |c, m| KeyEvent::new(c, m);
        let (none, alt, ctrl) = (KeyModifiers::NONE, KeyModifiers::ALT, KeyModifiers::CONTROL);
        let q = |e| lookup(&[QUEUE_KEYS], e, Phase::Bubble);
        // `A-↑` wins over `↑` though the list row comes first; plain list keys deny Alt.
        assert_eq!(q(ev(KeyCode::Up, alt)), Some(QueueKey::MoveUp));
        assert_eq!(
            q(ev(KeyCode::Up, none)),
            Some(QueueKey::List(ListAction::Up))
        );
        assert_eq!(q(ev(KeyCode::Char('g'), ctrl)), None);
        // The owner's keys take any modifiers (as the handlers do today).
        assert_eq!(q(ev(KeyCode::Enter, ctrl)), Some(QueueKey::Play));
        // `C-u` over typed text; text denies only Ctrl in a prompt.
        let p = |e| lookup(&[PROMPT_KEYS], e, Phase::Bubble);
        assert_eq!(p(ev(KeyCode::Char('u'), ctrl)), Some(TextKey::ClearBefore));
        assert_eq!(p(ev(KeyCode::Char('u'), none)), Some(TextKey::Type));
        assert_eq!(p(ev(KeyCode::Char('u'), alt)), Some(TextKey::Type));
        assert_eq!(p(ev(KeyCode::Char('x'), ctrl)), None);
        // Phases: Ctrl-C and Alt-nav only in capture, `q` only in bubble.
        let r = |e, ph| lookup(&[ROOT_KEYS], e, ph);
        assert_eq!(
            r(ev(KeyCode::Char('c'), ctrl), Phase::Capture),
            Some(RootKey::Quit)
        );
        assert_eq!(r(ev(KeyCode::Char('c'), ctrl), Phase::Bubble), None);
        assert_eq!(r(k('q'), Phase::Capture), None);
        assert_eq!(r(k('q'), Phase::Bubble), Some(RootKey::Quit));
        let m = |e, ph| lookup(&[MAIN_KEYS], e, ph);
        assert_eq!(
            m(ev(KeyCode::Char('3'), alt), Phase::Capture),
            Some(MainKey::Nav(2))
        );
        assert_eq!(
            m(ev(KeyCode::Left, alt), Phase::Bubble),
            Some(MainKey::SeekBack)
        );
        assert_eq!(
            m(ev(KeyCode::Left, alt), Phase::Capture),
            Some(MainKey::NavPrev)
        );
        assert_eq!(m(k('='), Phase::Bubble), Some(MainKey::VolumeUp));
        // Any key, with any modifiers, in bubble only.
        use crate::app::{HELP_OVERLAY_KEYS, HelpKey};
        let h = |e, ph| lookup(&[HELP_OVERLAY_KEYS], e, ph);
        assert_eq!(
            h(ev(KeyCode::F(5), ctrl), Phase::Bubble),
            Some(HelpKey::Close)
        );
        assert_eq!(h(k('x'), Phase::Capture), None);
    }

    /// A layer's patterns (all the tables it looks up), with each entry's help row.
    fn pats<A>(tables: &[&[Binding<A>]]) -> Vec<(KeyPat, Row)> {
        tables
            .iter()
            .flat_map(|t| t.iter())
            .flat_map(|b| b.pats.iter().map(move |(p, _)| (*p, b.row())))
            .collect()
    }

    /// Two patterns tie in a lookup: same code and phase, same rank, and some modifiers
    /// match both.
    fn clash(a: &KeyPat, b: &KeyPat) -> bool {
        a.code == b.code
            && a.phase == b.phase
            && a.rank() == b.rank()
            && !(a.need | b.need).intersects(a.deny | b.deny)
    }

    /// Spec 024 acceptance: every table entry has a help line, and no two patterns of one
    /// layer tie for a key.
    #[test]
    fn tables_have_help_and_no_duplicate_keys() {
        use crate::app::*;
        use crate::views::{
            download, eq, input, library, list_pane, logs, meta_form, now_playing, one_time, queue,
            quit, settings, song,
        };
        let layers: Vec<(&str, Vec<(KeyPat, Row)>)> = vec![
            ("root", pats(&[ROOT_KEYS])),
            ("main", pats(&[MAIN_KEYS, NOW_PLAYING_KEYS])),
            ("quit", pats(&[quit::QUIT_KEYS])),
            ("help", pats(&[HELP_OVERLAY_KEYS])),
            ("delete", pats(&[DELETE_KEYS])),
            ("notice", pats(&[one_time::NOTICE_KEYS])),
            ("output", pats(&[now_playing::OUTPUT_KEYS])),
            ("lyrics", pats(&[now_playing::LYRICS_KEYS])),
            ("song", pats(&[song::SONG_KEYS])),
            ("song reset", pats(&[song::RESET_KEYS])),
            (
                "song form",
                [
                    pats(&[meta_form::FIELD_KEYS]),
                    pats(&[input::FORM_TEXT_KEYS]),
                ]
                .concat(),
            ),
            ("prompt", pats(&[input::PROMPT_KEYS])),
            ("queue", pats(&[queue::QUEUE_KEYS])),
            ("library", pats(&[library::LIBRARY_KEYS])),
            (
                "playlists",
                pats(&[crate::views::playlists::PLAYLISTS_KEYS]),
            ),
            ("logs", pats(&[logs::LOGS_KEYS])),
            ("jobs", pats(&[download::JOBS_KEYS])),
            ("search", pats(&[download::SEARCH_KEYS])),
            ("filter", pats(&[list_pane::FILTER_KEYS])),
            ("search field", pats(&[list_pane::SEARCH_FIELD_KEYS])),
            ("settings", pats(&[settings::SETTINGS_KEYS])),
            ("path confirm", pats(&[settings::PATH_CONFIRM_KEYS])),
            ("settings doc", pats(&[settings::DOC_KEYS])),
            ("eq", pats(&[eq::EQ_EDITOR_KEYS])),
            ("eq profiles", pats(&[eq::EQ_PROFILES_KEYS])),
        ];
        // The check itself: same rank and overlapping modifiers tie; a needed modifier
        // or another phase doesn't.
        let up = KeyCode::Up;
        assert!(clash(&KeyPat::plain(up), &KeyPat::any(up)));
        assert!(!clash(&KeyPat::plain(up), &KeyPat::alt(up)));
        assert!(!clash(&KeyPat::alt(up), &KeyPat::alt(up).capture()));
        assert!(clash(
            &KeyPat::text(KeyModifiers::CONTROL),
            &KeyPat::text(KeyModifiers::ALT)
        ));
        for (layer, pats) in &layers {
            for (i, (p, (keys, help, _))) in pats.iter().enumerate() {
                assert!(
                    !keys.is_empty() && !help.is_empty(),
                    "{layer}: {p:?} has no help line"
                );
                for (q, (other, _, _)) in &pats[i + 1..] {
                    assert!(
                        !clash(p, q),
                        "{layer}: {p:?} ({keys}) and {q:?} ({other}) share a key"
                    );
                }
            }
        }
    }
}
