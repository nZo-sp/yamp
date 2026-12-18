//! Event loop and keymap. One `select!` merges terminal input and messages from the
//! connection task; the screen is redrawn after something changed, and every `FRAME`
//! only while something animates (no timers while idle).

use crossterm::event::{
    Event as TermEvent, EventStream, KeyCode, KeyEvent, KeyEventKind, KeyModifiers,
};
use futures_util::StreamExt;
use ratatui::DefaultTerminal;
use tokio::sync::mpsc::UnboundedReceiver;
use yamp_proto::{ApiError, EnqueuePosition, ErrorCode, Event, Method, PlaybackState, SongId};

use crate::client::{Client, ClientMsg, Reply};
use crate::editor;
use crate::eq_controller::{EqController, EqEffect};
use crate::mouse::{self, Clicks, Hits, ListId, MouseAction};
use crate::notice::{Level, Notice};
use crate::quit_flow::{QuitEffect, QuitFlow};
use crate::route::{
    self, Binding, Ctx, Flow, KeyLayer, KeyPat, LayerId, Layers, Outcome, Overlay, Path, Phase,
    SongLayer,
};
use crate::settings::TuiSettings;
use crate::spectrum_sync::{self, SpectrumSync};
use crate::state::{Conn, CurrentLyrics, LyricsBody, Store};
use crate::theme::Theme;
use crate::views::download::{Downloads, RemoteSearch, SearchField};
use crate::views::eq::{EqAction, EqProfilesPane, EqPrompt};
use crate::views::library::Library;
use crate::views::list_pane::ListPane;
use crate::views::logs::Logs;
use crate::views::now_playing::{
    Button, EqSwitch, LyricsPane, NowPane, OutputPicker, active_output_text, output_choices,
    requested_choice,
};
use crate::views::one_time::{self, NoticeKey, OneTimeNotice, OneTimeNotices};
use crate::views::playlists::{NameModal, NamePrompt, PlaylistsView};
use crate::views::queue::QueuePane;
use crate::views::quit::{self, QuitPrompt};
use crate::views::rec_editor::{SegmentsPane, WavePane};
use crate::views::rec_meta::{FormLayer, MetaPane};
use crate::views::recorder::{RecKey, RecorderView, RenamePrompt, SourcePicker};
use crate::views::settings::{Settings as SettingsView, SettingsDoc, SettingsEdit};
use crate::views::song::{SongSub, SongView};
use crate::views::{self, Action, FetchTarget};

/// Takes the terminal back after `ratatui::restore()` (e.g. when the editor exits).
/// A fresh `Terminal` forces a full redraw; unlike `Terminal::clear` it doesn't query the
/// cursor position, which can time out right after a child program used the tty.
fn resume_terminal(terminal: &mut DefaultTerminal) -> std::io::Result<()> {
    use crossterm::terminal::{Clear, ClearType, EnterAlternateScreen, enable_raw_mode};
    enable_raw_mode()?;
    crossterm::execute!(
        std::io::stdout(),
        EnterAlternateScreen,
        Clear(ClearType::All),
        crossterm::event::EnableMouseCapture
    )?;
    *terminal = ratatui::Terminal::new(ratatui::backend::CrosstermBackend::new(std::io::stdout()))?;
    Ok(())
}

/// An external-editor session the run loop starts after the current turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PendingEdit {
    /// The open song's lyrics.
    Lyrics,
    /// The daemon's lyrics-agent instruction (Settings).
    AgentInstruction,
}

/// Time between animation frames (only while [`App::animating`]).
pub const FRAME: std::time::Duration = std::time::Duration::from_millis(100);
/// How long a transport key shows pressed after its key was used.
pub const FLASH: std::time::Duration = std::time::Duration::from_millis(150);

/// Sleeps until `deadline`, or forever without one.
async fn sleep_until(deadline: Option<tokio::time::Instant>) {
    match deadline {
        Some(d) => tokio::time::sleep_until(d).await,
        None => std::future::pending().await,
    }
}

/// Decodes a reply's result into its DTO.
fn parse<T: serde::de::DeserializeOwned>(v: serde_json::Value) -> Result<T, ApiError> {
    serde_json::from_value(v)
        .map_err(|e| ApiError::new(ErrorCode::Internal, format!("bad reply from daemon: {e}")))
}

/// What the delete confirmation (`Overlay::Delete`) is about.
#[derive(Debug, Clone, PartialEq)]
pub enum DeletePrompt {
    /// Songs and their files (to the trash).
    Songs(Vec<SongId>),
    /// An EQ profile, with its name for the question.
    EqProfile(yamp_proto::EqTarget, String),
    /// A playlist (id, name); its songs stay.
    Playlist(yamp_proto::PlaylistId, String),
    /// A recording session (id, name) and its files.
    RecSession(String, String),
    /// Not a delete: save a recording session (id, name, segments) to the library.
    RecSave(String, String, usize),
    /// After a save: delete the recording session (id, name), the songs stay.
    RecRaw(String, String),
}

/// What a request's reply is for.
#[derive(Debug, PartialEq)]
pub enum Tag {
    /// A command whose result isn't needed; only an error is shown.
    Command(&'static str),
    /// A `playlists.*` request: the info toast on success (`name taken` or the error
    /// otherwise).
    Playlist(String),
    /// A page of the library pane's songs: (load generation, offset).
    LibraryPage(u64, usize),
    /// The song view's detail for this request generation.
    SongDetail(u64),
    /// `providers.list`.
    Providers,
    /// `providers.update`.
    ProviderUpdate,
    /// `downloads.list`.
    Jobs,
    /// `daemon.info` after a connect: is this the daemon we started?
    DaemonInfo,
    /// `daemon.shutdown` from the quit prompt.
    Shutdown,
    /// `library.update_song` from the song modal's form.
    SongEdit,
    /// The Download search pane's hits for this search generation.
    FindRemote(u64),
    /// Is this remote hit (id) in the library? For this lookup generation.
    InLibrary(u64, String),
    /// `library.song` for the current song's timed lyrics.
    CurrentLyrics(SongId),
    /// `library.fetch_lyrics` from the song modal.
    LyricsFetch,
    /// `library.mark_lyrics_synced` from the song modal.
    LyricsSynced,
    /// `library.reset_plays` from the song modal.
    PlaysReset,
    /// `library.delete_songs` from the destructive-action confirmation.
    DeleteSongs,
    /// `spectrum.subscribe`: an `unknown_method` reply marks the daemon as too old (S9).
    Spectrum,
    /// `settings.get` for the Settings section (spec 013 D4).
    Settings,
    /// `audio.devices` for the output picker.
    AudioDevices,
    /// `settings.set` from the Settings section (D8).
    SettingsSet,
    /// `audio.set_device` from the output picker.
    AudioSetDevice,
    /// `eq.save` from the EQ pane: the editor then edits this profile.
    EqSave(yamp_proto::EqTarget),
    /// `library.tags` for the EQ tag prompt's hints.
    EqTags,
    /// `recorder.sessions` for the Recorder view.
    RecSessions,
    /// `recorder.sources` for the deck title and the source picker.
    RecSources,
    /// `recorder.update` (rename, editor): the reply replaces the session in the list.
    RecUpdate,
    /// `recorder.delete` of this session.
    RecDelete(String),
    /// `recorder.waveform` for the editor of this session.
    RecWave(String, crate::views::rec_editor::WaveKey),
    /// `recorder.detect_gaps` for the editor of this session.
    RecGaps(String),
    /// `recorder.start` from the deck: the deck shows `STARTING` until its reply.
    RecStart,
    /// The `recorder.update` before saving this session: its reply sends the save.
    RecSaveUpdate(String),
    /// `recorder.save` of this session (progress and end come as events).
    RecSave(String),
}

/// What the mouse does to a list row (spec 009, M1/M2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListOp {
    /// Move the cursor to this item.
    Select(usize),
    /// Double-click: select, then what `Enter` does.
    Activate(usize),
    /// Move the cursor (or scroll the text) by this many rows, negative = up.
    Scroll(i16),
}

const VOLUME_STEP: u8 = 5;
const SEEK_STEP_MS: u64 = 5_000;

/// Root's keys (spec 024 `Root`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RootKey {
    /// `C-c` (capture) asks, or quits at once while the quit prompt is shown; `q`
    /// (bubble, nothing below took it) asks.
    Quit,
}

/// Root's table (help section `Global`, after Main's).
pub const ROOT_KEYS: &[Binding<RootKey>] = &[Binding {
    pats: &[
        (KeyPat::ctrl(KeyCode::Char('c')).capture(), RootKey::Quit),
        (KeyPat::any(KeyCode::Char('q')), RootKey::Quit),
    ],
    keys: "q  C-c",
    help: "quit (stops a daemon this yamp started, else asks)",
    bar: None,
}];

/// Main's keys (spec 024 `Main`): section navigation (capture), player and global keys
/// (bubble).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MainKey {
    Toggle,
    Next,
    Prev,
    VolumeUp,
    VolumeDown,
    SeekBack,
    SeekForward,
    Loop,
    Stop,
    /// `E`: EQ on/off.
    Eq,
    /// `O`: loudness on/off.
    Loud,
    FocusNext,
    FocusPrev,
    /// `A-1…9`: open `View::ALL[i]`.
    Nav(usize),
    NavPrev,
    NavNext,
    Help,
    /// `o` in Now playing: the output popup.
    Output,
    /// `1` / `2` / `3` in Now playing: show / hide a pane (spec 046 D4).
    TogglePane(NowPane),
    /// `r` / `p` / `s` / `o` in the Recorder view: a deck key (spec 047 D12).
    Rec(RecKey),
}

/// Main's table (help section `Global`).
pub const MAIN_KEYS: &[Binding<MainKey>] = &[
    Binding {
        pats: &[(KeyPat::any(KeyCode::Char(' ')), MainKey::Toggle)],
        keys: "space",
        help: "play / pause",
        bar: None,
    },
    Binding {
        pats: &[
            (KeyPat::any(KeyCode::Char('n')), MainKey::Next),
            (KeyPat::any(KeyCode::Char('p')), MainKey::Prev),
        ],
        keys: "n  p",
        help: "next / previous",
        bar: None,
    },
    Binding {
        pats: &[
            (KeyPat::any(KeyCode::Char('+')), MainKey::VolumeUp),
            (KeyPat::any(KeyCode::Char('=')), MainKey::VolumeUp),
            (KeyPat::any(KeyCode::Char('-')), MainKey::VolumeDown),
        ],
        keys: "+  -",
        help: "volume ±5",
        bar: None,
    },
    Binding {
        pats: &[
            (KeyPat::any(KeyCode::Left), MainKey::SeekBack),
            (KeyPat::any(KeyCode::Right), MainKey::SeekForward),
        ],
        keys: "←  →",
        help: "seek ±5 s",
        bar: None,
    },
    Binding {
        pats: &[(KeyPat::any(KeyCode::Char('L')), MainKey::Loop)],
        keys: "L",
        help: "toggle loop",
        bar: None,
    },
    Binding {
        pats: &[(KeyPat::any(KeyCode::Char('s')), MainKey::Stop)],
        keys: "s",
        help: "stop",
        bar: None,
    },
    Binding {
        pats: &[
            (KeyPat::any(KeyCode::Char('E')), MainKey::Eq),
            (KeyPat::any(KeyCode::Char('O')), MainKey::Loud),
        ],
        keys: "E  O",
        help: "EQ / loudness on/off",
        bar: None,
    },
    Binding {
        pats: &[
            (KeyPat::any(KeyCode::Tab), MainKey::FocusNext),
            (KeyPat::any(KeyCode::BackTab), MainKey::FocusPrev),
        ],
        keys: "Tab  S-Tab",
        help: "next / previous pane",
        bar: None,
    },
    Binding {
        pats: &[
            (KeyPat::alt(KeyCode::Char('1')).capture(), MainKey::Nav(0)),
            (KeyPat::alt(KeyCode::Char('2')).capture(), MainKey::Nav(1)),
            (KeyPat::alt(KeyCode::Char('3')).capture(), MainKey::Nav(2)),
            (KeyPat::alt(KeyCode::Char('4')).capture(), MainKey::Nav(3)),
            (KeyPat::alt(KeyCode::Char('5')).capture(), MainKey::Nav(4)),
            (KeyPat::alt(KeyCode::Char('6')).capture(), MainKey::Nav(5)),
            (KeyPat::alt(KeyCode::Char('7')).capture(), MainKey::Nav(6)),
            (KeyPat::alt(KeyCode::Char('8')).capture(), MainKey::Nav(7)),
            (KeyPat::alt(KeyCode::Left).capture(), MainKey::NavPrev),
            (KeyPat::alt(KeyCode::Right).capture(), MainKey::NavNext),
        ],
        keys: "A-1…8  A-← A-→",
        help: "open a section / previous / next (nav pane)",
        bar: None,
    },
    Binding {
        pats: &[(KeyPat::any(KeyCode::Char('?')), MainKey::Help)],
        keys: "?",
        help: "this help",
        bar: None,
    },
];

/// Main's Now playing key (help section `Now playing`, after the lyrics pane's).
pub const NOW_PLAYING_KEYS: &[Binding<MainKey>] = &[
    Binding {
        pats: &[(KeyPat::any(KeyCode::Char('o')), MainKey::Output)],
        keys: "o",
        help: "choose the output device",
        bar: None,
    },
    Binding {
        pats: &[
            (
                KeyPat::any(KeyCode::Char('1')),
                MainKey::TogglePane(NowPane::Spectrum),
            ),
            (
                KeyPat::any(KeyCode::Char('2')),
                MainKey::TogglePane(NowPane::Lyrics),
            ),
            (
                KeyPat::any(KeyCode::Char('3')),
                MainKey::TogglePane(NowPane::Queue),
            ),
        ],
        keys: "1  2  3",
        help: "show / hide the Spectrum / Lyrics / Queue pane",
        bar: None,
    },
];

/// Main's Recorder view keys (help section `Recorder`): the deck keys, which win over the
/// global `p` / `s` there.
pub const RECORDER_KEYS: &[Binding<MainKey>] = &[
    Binding {
        pats: &[(KeyPat::any(KeyCode::Char('r')), MainKey::Rec(RecKey::Rec))],
        keys: "r",
        help: "record (resume when paused)",
        bar: Some("rec"),
    },
    Binding {
        pats: &[(KeyPat::any(KeyCode::Char('p')), MainKey::Rec(RecKey::Pause))],
        keys: "p",
        help: "pause / resume the recording",
        bar: Some("pause"),
    },
    Binding {
        pats: &[(KeyPat::any(KeyCode::Char('s')), MainKey::Rec(RecKey::Stop))],
        keys: "s",
        help: "stop the recording (it becomes a session)",
        bar: Some("stop"),
    },
    Binding {
        pats: &[(
            KeyPat::any(KeyCode::Char('o')),
            MainKey::Rec(RecKey::Source),
        )],
        keys: "o",
        help: "choose the source (also: click the deck title)",
        bar: Some("source"),
    },
];

/// The help overlay's key: any key closes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HelpKey {
    Close,
}

/// The help overlay's table (no help section).
pub const HELP_OVERLAY_KEYS: &[Binding<HelpKey>] = &[Binding {
    pats: &[(KeyPat::any_key(), HelpKey::Close)],
    keys: "any key",
    help: "close the help",
    bar: None,
}];

/// The delete prompt's keys (spec 024 `Overlay(Delete)`); any other key keeps it open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeleteKey {
    Yes,
    No,
}

/// The delete prompt's table (no help section: the dialog says it).
pub const DELETE_KEYS: &[Binding<DeleteKey>] = &[
    Binding {
        pats: &[
            (KeyPat::any(KeyCode::Char('y')), DeleteKey::Yes),
            (KeyPat::any(KeyCode::Enter), DeleteKey::Yes),
        ],
        keys: "y  ⏎",
        help: "delete",
        bar: None,
    },
    Binding {
        pats: &[
            (KeyPat::any(KeyCode::Char('n')), DeleteKey::No),
            (KeyPat::any(KeyCode::Esc), DeleteKey::No),
        ],
        keys: "n  Esc",
        help: "keep",
        bar: None,
    },
];

/// The top-level views, in `Tab` order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum View {
    NowPlaying,
    Library,
    Playlists,
    Download,
    Recorder,
    Eq,
    Logs,
    Settings,
}

/// A popup drawn over the view; it gets keys before the view. Each modal's state lives
/// in an `App` field (`song`): there is only ever one of each.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Modal {
    Song,
    Output,
    /// The Recorder's source picker.
    Source,
    /// The playlist name modal (rename, save as); state in `App.name_prompt`.
    Name,
}

/// The open modals, topmost last; each [`Modal`] is in it at most once.
#[derive(Debug, Default)]
pub struct ModalStack(Vec<Modal>);

impl ModalStack {
    /// Puts `m` on top, moving it up if it is already open lower down.
    pub fn push_unique(&mut self, m: Modal) {
        self.remove(m);
        self.0.push(m);
    }

    /// The topmost modal: it gets the keys.
    pub fn top(&self) -> Option<Modal> {
        self.0.last().copied()
    }

    pub fn pop(&mut self) -> Option<Modal> {
        self.0.pop()
    }

    /// Closes `m` wherever it is in the stack.
    pub fn remove(&mut self, m: Modal) {
        self.0.retain(|x| *x != m);
    }

    pub fn clear(&mut self) {
        self.0.clear();
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// Bottom to top, the drawing order.
    pub fn as_slice(&self) -> &[Modal] {
        &self.0
    }
}

/// A focusable part of a view (F1). Keys go to the focused pane before the global map.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pane {
    Queue,
    Lyrics,
    Library,
    /// The Playlists view's list.
    Playlists,
    /// The Download section's provider search.
    Search,
    /// The download jobs.
    Jobs,
    /// The EQ view's profiles list (or its one-line picker).
    EqProfiles,
    /// The EQ view's curve editor.
    EqEditor,
    /// The Recorder view's sessions list.
    RecSessions,
    /// The Recorder editor's waveform.
    RecWave,
    /// The Recorder editor's segment list.
    RecSegments,
    /// The Recorder editor's metadata.
    RecMeta,
    Logs,
    Settings,
}

impl Pane {
    /// The help section with this pane's keys (the lyrics pane has none of its own yet:
    /// it shows Now playing's).
    pub fn section(self) -> &'static str {
        match self {
            Pane::Queue => "Queue",
            Pane::Lyrics => "Now playing",
            Pane::Library => "Library",
            Pane::Playlists => "Playlists",
            Pane::Search => "Search",
            Pane::Jobs => "Download",
            Pane::EqProfiles => "EQ profiles",
            Pane::EqEditor => "EQ",
            Pane::RecSessions => "Recorder",
            Pane::RecWave => "Waveform",
            Pane::RecSegments => "Segments",
            Pane::RecMeta => "Metadata",
            Pane::Logs => "Logs",
            Pane::Settings => "Settings",
        }
    }
}

impl View {
    pub const ALL: &[View] = &[
        View::NowPlaying,
        View::Library,
        View::Playlists,
        View::Download,
        View::Recorder,
        View::Eq,
        View::Logs,
        View::Settings,
    ];

    pub fn title(self) -> &'static str {
        match self {
            View::NowPlaying => "Now playing",
            View::Library => "Library",
            View::Playlists => "Playlists",
            View::Download => "Download",
            View::Recorder => "Recorder",
            View::Eq => "EQ",
            View::Logs => "Logs",
            View::Settings => "Settings",
        }
    }

    /// The pane focused when the view is first shown.
    fn default_pane(self) -> Pane {
        match self {
            View::NowPlaying => Pane::Queue,
            View::Library => Pane::Library,
            View::Playlists => Pane::Playlists,
            View::Download => Pane::Search,
            View::Recorder => Pane::RecSessions,
            View::Eq => Pane::EqProfiles,
            View::Logs => Pane::Logs,
            View::Settings => Pane::Settings,
        }
    }

    fn index(self) -> usize {
        Self::ALL.iter().position(|v| *v == self).unwrap_or(0)
    }

    fn next(self) -> Self {
        Self::ALL[(self.index() + 1) % Self::ALL.len()]
    }

    fn prev(self) -> Self {
        Self::ALL[(self.index() + Self::ALL.len() - 1) % Self::ALL.len()]
    }
}

pub struct App {
    client: Client<Tag>,
    pub store: Store,
    /// The toast (T1): the last message, until it expires or a newer one replaces it.
    pub notice: Option<Notice>,
    pub view: View,
    /// The pane focused last in each view (by [`View::index`]); see [`App::pane`].
    focus: [Pane; View::ALL.len()],
    pub library: Library,
    /// The Playlists view (spec 050).
    pub playlists: PlaylistsView,
    /// The name modal's field (rename, save as).
    pub name_prompt: Option<NamePrompt>,
    pub song: SongView,
    pub search: RemoteSearch,
    pub downloads: Downloads,
    /// The Settings section's pane.
    pub settings_view: SettingsView,
    /// The output-device popup.
    pub output: OutputPicker,
    pub logs: Logs,
    /// The EQ view (spec 038) and its preview / save logic.
    pub eq: EqController,
    /// The Recorder view (spec 047).
    pub recorder: RecorderView,
    /// The deck key last used and when; it shows pressed for [`FLASH`].
    pub rec_flash: Option<(RecKey, std::time::Instant)>,
    /// What waits for the delete confirmation.
    pub delete_prompt: Option<DeletePrompt>,
    /// The one-time notices (spec 048 D5).
    pub one_time: OneTimeNotices,
    pub queue_view: QueuePane,
    /// Open modals, topmost last.
    pub modals: ModalStack,
    /// The `?` overlay is shown; the next key closes it.
    pub help: bool,
    /// Set by an edit action; the run loop hands the terminal to the editor.
    pending_edit: Option<PendingEdit>,
    /// Number of successful connects; data fetched under an older count is refetched.
    connects: u64,
    /// The daemon's settings (spec 013), from this connect's `settings.get` / `settings.set`
    /// reply; `None` until it comes.
    pub daemon_settings: Option<yamp_proto::Settings>,
    /// The connect `settings.get` was sent for (D4: once per connect).
    daemon_settings_for: Option<u64>,
    /// The current song's lyrics were requested for (song, connect count); `None` forces
    /// a fetch (`song_updated` for the current song).
    lyrics_loaded_for: Option<(SongId, u64)>,
    /// The quit prompt, daemon ownership and the quit flag.
    pub quit: QuitFlow,
    /// The time of the frame being drawn (set before each draw), for the position
    /// estimate and animations.
    pub now: std::time::Instant,
    /// When the app started; animations are functions of `now - started`.
    pub started: std::time::Instant,
    /// The transport key last used and when; it shows pressed for [`FLASH`].
    pub flash: Option<(Button, std::time::Instant)>,
    /// Clickable areas of the last frame.
    pub hits: Hits,
    /// The last list click, for double-clicks.
    clicks: Clicks,
    /// The main area (between nav pane and key bar) of the last frame; decides whether
    /// Now playing has the full layout, so whether to subscribe to the spectrum.
    pub main_area: std::cell::Cell<ratatui::layout::Rect>,
    /// TUI preferences (`tui.toml`, spec 011 S6); `spectrum_fps` is the rate to subscribe
    /// to while the equalizer is shown.
    pub settings: TuiSettings,
    /// The style and palette `settings` select; rebuilt whenever they change.
    pub theme: Theme,
    /// Where `settings` are saved; `None` (tests, no `HOME`) = not saved.
    settings_path: Option<std::path::PathBuf>,
    /// The `spectrum.subscribe` state.
    spectrum: SpectrumSync,
    /// The lyrics pane's scroll state.
    pub lyrics_pane: LyricsPane,
}

impl App {
    pub fn new(client: Client<Tag>, owned_pid: Option<u32>) -> Self {
        Self {
            client,
            store: Store::default(),
            notice: None,
            view: View::NowPlaying,
            focus: std::array::from_fn(|i| View::ALL[i].default_pane()),
            library: Library::default(),
            playlists: PlaylistsView::default(),
            name_prompt: None,
            song: SongView::default(),
            search: RemoteSearch::default(),
            downloads: Downloads::default(),
            settings_view: SettingsView::default(),
            output: OutputPicker::default(),
            logs: Logs::default(),
            eq: EqController::default(),
            recorder: RecorderView::default(),
            rec_flash: None,
            delete_prompt: None,
            one_time: OneTimeNotices::default(),
            queue_view: QueuePane::default(),
            modals: ModalStack::default(),
            help: false,
            pending_edit: None,
            connects: 0,
            daemon_settings: None,
            daemon_settings_for: None,
            lyrics_loaded_for: None,
            quit: QuitFlow::new(owned_pid),
            now: std::time::Instant::now(),
            started: std::time::Instant::now(),
            flash: None,
            hits: Hits::default(),
            clicks: Clicks::default(),
            main_area: std::cell::Cell::default(),
            settings: TuiSettings::default(),
            theme: Theme::default(),
            settings_path: None,
            spectrum: SpectrumSync::default(),
            lyrics_pane: LyricsPane::default(),
        }
    }

    pub async fn run(
        mut self,
        terminal: &mut DefaultTerminal,
        mut rx: UnboundedReceiver<ClientMsg<Tag>>,
    ) -> anyhow::Result<()> {
        let mut input = EventStream::new();
        let mut dirty = true;
        // The next animation frame; kept across loop turns so frequent input that needs
        // no redraw can't starve it.
        let mut next_frame = None;
        while !self.quit.exiting() {
            if dirty {
                self.now = std::time::Instant::now();
                terminal.draw(|f| views::draw(f, &self))?;
                // After the draw: the layout it used decides the subscription and the
                // waveform range.
                self.sync_spectrum();
                self.sync_waveform();
            }
            next_frame = match next_frame {
                _ if !self.animating() => None,
                None => Some(tokio::time::Instant::now() + FRAME),
                Some(t) => Some(t),
            };
            dirty = tokio::select! {
                ev = input.next() => match ev {
                    Some(Ok(ev)) => self.on_term(ev),
                    Some(Err(e)) => return Err(e.into()),
                    None => break,
                },
                msg = rx.recv() => match msg {
                    Some(msg) => self.on_client(msg),
                    None => anyhow::bail!("connection task ended"),
                },
                () = sleep_until(self.quit.deadline()) => {
                    self.quit.on_deadline();
                    false
                }
                () = sleep_until(self.notice.as_ref().map(|n| n.until)) => {
                    self.expire_notice(tokio::time::Instant::now())
                }
                () = sleep_until(next_frame) => {
                    next_frame = None;
                    true
                }
                () = sleep_until(self.recorder.due().map(tokio::time::Instant::from_std)) => {
                    self.rec_flush();
                    false
                }
                () = sleep_until(self.eq.due().map(tokio::time::Instant::from_std)) => {
                    let effect = self.eq.on_due(std::time::Instant::now());
                    self.run_eq(effect);
                    false
                }
            };
            dirty |= self.sync_views();
            dirty |= self.sync_notices();
            if let Some(edit) = self.pending_edit.take() {
                // Stop the input reader so it doesn't steal the editor's keys.
                drop(input);
                crate::set_mouse_capture(false);
                ratatui::restore();
                match edit {
                    PendingEdit::Lyrics => self.run_lyrics_editor().await,
                    PendingEdit::AgentInstruction => self.run_agent_instruction_editor().await,
                }
                resume_terminal(terminal)?;
                input = EventStream::new();
                dirty = true;
            }
        }
        Ok(())
    }

    /// Whether something on screen moves, so the loop must redraw every [`FRAME`]:
    /// playing (progress, animation), paused (blinking icon) or a key flash pending.
    pub fn animating(&self) -> bool {
        use yamp_proto::PlaybackState;
        let flash = self.flash.is_some_and(|(_, at)| self.now < at + FLASH)
            || self.rec_flash.is_some_and(|(_, at)| self.now < at + FLASH);
        flash
            || self.store.recorder.state != yamp_proto::RecorderState::Idle
            || self.recorder.starting
            || self
                .store
                .status
                .as_ref()
                .is_some_and(|s| matches!(s.state, PlaybackState::Playing | PlaybackState::Paused))
            || (self.view == View::Library
                && self.library.tags_marquee_active(self.main_area.get()))
    }

    /// Whether `b` is in its flash at the frame time.
    pub fn flashing(&self, b: Button) -> bool {
        self.flash
            .is_some_and(|(f, at)| f == b && self.now >= at && self.now < at + FLASH)
    }

    /// Whether deck key `k` is in its flash at the frame time.
    pub fn rec_flashing(&self, k: RecKey) -> bool {
        self.rec_flash
            .is_some_and(|(f, at)| f == k && self.now >= at && self.now < at + FLASH)
    }

    /// A deck key (keys and clicks): flashes it, then sends what it does in the recorder's
    /// state (nothing when it does nothing there).
    fn rec_key(&mut self, k: RecKey) {
        self.rec_flash = Some((k, std::time::Instant::now()));
        if k == RecKey::Source {
            self.recorder.open_picker();
            self.client
                .request(Method::RecorderSources {}, Tag::RecSources);
            self.modals.push_unique(Modal::Source);
            return;
        }
        let state = self.store.recorder.state;
        match k.method(state, self.recorder.source.as_deref()) {
            Some(Method::RecorderStart { .. }) if self.recorder.starting => {}
            Some(m @ Method::RecorderStart { .. }) => {
                self.clear_info();
                self.recorder.starting = true;
                self.client.request(m, Tag::RecStart);
            }
            Some(m) => self.command(m),
            None => {}
        }
    }

    /// A `recorder_saved` event: a toast, then (this client's save, no error) the
    /// question whether to delete the raw recording. The sessions list is fetched again
    /// (the `saved` flag).
    fn rec_saved(&mut self, id: &str, songs: usize, error: Option<String>) {
        if !self.recorder.end_save(id) {
            return;
        }
        self.recorder.sessions_for = None;
        if let Some(e) = error {
            self.error(format!("save: {e}"));
            return;
        }
        self.info(format!("saved {songs} song(s) to the library"));
        let name = self
            .recorder
            .sessions
            .iter()
            .find(|s| s.id == id)
            .map_or_else(String::new, |s| s.name.clone());
        self.delete_prompt = Some(DeletePrompt::RecRaw(id.to_string(), name));
    }

    /// Sends the Recorder editor's pending `recorder.update`, if any.
    fn rec_flush(&mut self) {
        if let Some(m) = self.recorder.take_update() {
            self.client.request(m, Tag::RecUpdate);
        }
    }

    /// Asks for the waveform of the editor's visible range (after a draw, which knows
    /// its width).
    fn sync_waveform(&mut self) {
        if self.view != View::Recorder || self.store.conn != Conn::Connected {
            return;
        }
        if let Some(e) = self.recorder.edit.as_mut()
            && let Some(m) = e.wave_request()
            && let Some(asked) = e.wave_asked()
        {
            let id = e.id.clone();
            self.client.request(m, Tag::RecWave(id, asked));
        }
    }

    /// Flashes a transport key, then sends its command.
    fn press(&mut self, b: Button, method: Method) {
        self.flash = Some((b, std::time::Instant::now()));
        self.command(method);
    }

    /// Flashes `pane`'s toggle key, shows / hides the pane and saves the setting.
    fn toggle_pane(&mut self, pane: NowPane) {
        let b = Button::ALL
            .into_iter()
            .find(|b| b.pane() == Some(pane))
            .unwrap_or(Button::Spectrum);
        self.flash = Some((b, std::time::Instant::now()));
        self.settings.toggle(pane);
        self.save_settings();
    }

    /// Time since the app started, the clock of the animations.
    pub fn anim_time(&self) -> std::time::Duration {
        self.now.saturating_duration_since(self.started)
    }

    /// Returns whether the screen needs a redraw.
    fn on_term(&mut self, ev: TermEvent) -> bool {
        match ev {
            TermEvent::Key(key) if key.kind != KeyEventKind::Release => self.on_key(key),
            TermEvent::Mouse(m) => self.on_mouse(m),
            TermEvent::Resize(..) => true,
            _ => false,
        }
    }

    /// Mouse over the areas of the last frame: only the topmost popup's areas react
    /// (spec 009, M4); ignored under the help and the quit prompt.
    fn on_mouse(&mut self, ev: crossterm::event::MouseEvent) -> bool {
        let redraw = self.mouse_event(ev);
        self.follow_eq_cursor() || redraw
    }

    /// [`Self::on_mouse`] before the EQ cursor follows.
    fn mouse_event(&mut self, ev: crossterm::event::MouseEvent) -> bool {
        // The quit prompt, the help and a one-time notice ignore the mouse; the delete
        // confirm doesn't.
        if matches!(
            self.path().target(),
            LayerId::Overlay(Overlay::Quit | Overlay::Help | Overlay::Notice)
        ) {
            return false;
        }
        // The Settings doc modal (spec 035 D4): a click anywhere closes it, nothing else.
        if self.main_path().target() == LayerId::SettingsDoc {
            if let crossterm::event::MouseEventKind::Down(_) = ev.kind {
                self.settings_view.close_doc();
                return true;
            }
            return false;
        }
        // Popup `n` of the hits = the n-th open modal.
        let layer = self.modals.len();
        // A click inside a pane focuses it (F1), then acts on what is under it.
        let mut focused = false;
        if let crossterm::event::MouseEventKind::Down(crossterm::event::MouseButton::Left) = ev.kind
            && let Some(pane) = self.hits.pane_at(layer, ev.column, ev.row)
            && pane != self.pane()
        {
            self.focus[self.view.index()] = pane;
            focused = true;
        }
        let Some(action) = mouse::action(&self.hits, layer, self.store.status.as_ref(), ev) else {
            return focused;
        };
        match action {
            MouseAction::Press(b, method) => self.press(b, method),
            MouseAction::Toggle(s) => self.press(s.into(), s.toggle(&self.store.eq)),
            MouseAction::TogglePane(p) => self.toggle_pane(p),
            MouseAction::Rec(k) => self.rec_key(k),
            MouseAction::Wave { col, drag } => return self.recorder.wave_mouse(col, drag),
            MouseAction::SetVolume(v) => {
                let current = self
                    .store
                    .status
                    .as_ref()
                    .map_or(0, |s| i16::from(s.volume));
                self.change_volume(i16::from(v) - current);
            }
            MouseAction::ChangeVolume(d) => self.change_volume(d),
            MouseAction::Seek(ms) => self.seek_to(ms),
            MouseAction::Switch(v) => self.switch_view(v),
            MouseAction::EqGain(slider, gain) => {
                self.eq.view.slider = slider;
                if let Action::Eq(a) = self.eq.view.set_gain(slider, gain) {
                    self.eq_action(a);
                }
            }
            MouseAction::Key(k) => return self.on_key(k) || focused,
            MouseAction::Click(list, index) => {
                let op = if self.clicks.register(std::time::Instant::now(), list, index) {
                    ListOp::Activate(index)
                } else {
                    ListOp::Select(index)
                };
                return self.on_list(list, op) || focused;
            }
            MouseAction::Scroll(list, rows) => {
                return self.on_list(list, ListOp::Scroll(rows)) || focused;
            }
        }
        true
    }

    /// A mouse operation on a list (spec 009): select = move the cursor; activate =
    /// select, then `Enter`; scroll = `↑`/`↓` repeated, so it does what the keys do there.
    /// Ignored while a blocking layer below the overlays (a prompt, the Output popup) takes
    /// the keys. Returns whether to redraw.
    fn on_list(&mut self, list: ListId, op: ListOp) -> bool {
        if route::blocks(self.main_path().target()) {
            return false;
        }
        if let ListOp::Scroll(rows) = op
            && let Some(pane) = self.list_pane_mut(list)
        {
            pane.scroll(rows);
            return true;
        }
        match op {
            ListOp::Select(i) => self.select_row(list, i),
            // `Enter` in the song popup plays the song, not the tag: select only (M3).
            ListOp::Activate(i) if list == ListId::SongTags => self.select_row(list, i),
            ListOp::Scroll(rows) if list == ListId::SongLyrics => {
                self.song.scroll_lyrics(rows);
                true
            }
            ListOp::Scroll(rows) if list == ListId::Lyrics => self
                .lyrics_pane
                .scroll_by(self.store.lyrics.as_ref(), isize::from(rows)),
            ListOp::Activate(i) => {
                self.select_row(list, i) && {
                    self.on_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
                    true
                }
            }
            ListOp::Scroll(rows) => {
                let code = if rows < 0 { KeyCode::Up } else { KeyCode::Down };
                for _ in 0..rows.unsigned_abs() {
                    self.on_key(KeyEvent::new(code, KeyModifiers::NONE));
                }
                true
            }
        }
    }

    /// Moves `list`'s cursor to item `i`; false when the list has no cursor or no such
    /// item.
    fn select_row(&mut self, list: ListId, i: usize) -> bool {
        match list {
            ListId::SongTags => self.song.select_tag(i),
            ListId::Settings => self.settings_view.select(
                i,
                settings_rows(&self.store.conn, self.daemon_settings.as_ref()),
            ),
            ListId::AudioDevices => {
                if i < output_choices(&self.store.audio).len() {
                    self.output.cursor = i;
                    true
                } else {
                    false
                }
            }
            ListId::RecSources => self.recorder.select_source(i),
            ListId::RecSegments => self.recorder.select_segment(i),
            ListId::SongLyrics | ListId::Lyrics => false,
            _ => self.list_pane_mut(list).is_some_and(|p| p.select(i)),
        }
    }

    /// The [`ListPane`] behind `list`, for the lists that are one; `None` for the song
    /// tags and lyrics, the lyrics pane, settings and audio devices.
    fn list_pane_mut(&mut self, list: ListId) -> Option<&mut ListPane> {
        match list {
            ListId::Queue => Some(&mut self.queue_view.pane),
            ListId::Library => Some(&mut self.library.pane),
            ListId::Playlists => Some(&mut self.playlists.pane),
            ListId::Downloads => Some(&mut self.downloads.pane),
            ListId::Search => Some(&mut self.search.pane),
            ListId::Logs => Some(&mut self.logs.pane),
            ListId::EqProfiles => Some(&mut self.eq.view.profiles),
            ListId::RecSessions => Some(&mut self.recorder.pane),
            ListId::SongTags
            | ListId::SongLyrics
            | ListId::Lyrics
            | ListId::Settings
            | ListId::AudioDevices
            | ListId::RecSources
            | ListId::RecSegments => None,
        }
    }

    /// The propagation path for the next key (spec 024 K1), from the state now:
    /// `Root → Overlay` while one is shown, else `Root → Main → top modal | focused pane`,
    /// then the modal's or pane's open sub-layer (song form/prompt/…, filter row, settings
    /// edit).
    pub fn path(&self) -> Path {
        let overlay = if self.quit.prompt().shown() {
            Some(Overlay::Quit)
        } else if self.help {
            Some(Overlay::Help)
        } else if self.delete_prompt.is_some() {
            Some(Overlay::Delete)
        } else if self.one_time.open().is_some() {
            Some(Overlay::Notice)
        } else {
            None
        };
        match overlay {
            Some(o) => Path(vec![LayerId::Root, LayerId::Overlay(o)]),
            None => self.main_path(),
        }
    }

    /// The path below the overlays: `Root → Main → top modal | focused pane`, then its
    /// open sub-layer ([`KeyLayer::child`]).
    fn main_path(&self) -> Path {
        let top = match self.modals.top() {
            Some(m) => LayerId::Modal(m),
            // Now playing with every focusable pane hidden: Main is the target.
            None if self.panes().is_empty() => return Path(vec![LayerId::Root, LayerId::Main]),
            None => LayerId::Pane(self.pane()),
        };
        let mut path = vec![LayerId::Root, LayerId::Main, top];
        let child = match top {
            // Two panes on one view: the profiles' child is its filter row.
            LayerId::Pane(Pane::EqProfiles) => self
                .eq
                .view
                .profiles
                .on_filter()
                .then_some(LayerId::Filter(Pane::EqProfiles)),
            // The editor's panes share its gap dialog and inline metadata edit.
            LayerId::Pane(Pane::RecWave | Pane::RecSegments | Pane::RecMeta) => {
                let r = &self.recorder;
                (r.form.is_some() || r.meta_edit.is_some()).then_some(LayerId::RecForm)
            }
            _ => self.view(top).and_then(KeyLayer::child),
        };
        path.extend(child);
        Path(path)
    }

    /// A modal's or pane's layer, for reading (sub-layers have no children).
    fn view(&self, id: LayerId) -> Option<&dyn KeyLayer> {
        Some(match id {
            LayerId::Modal(Modal::Song) => &self.song,
            LayerId::Modal(Modal::Output) => &self.output,
            LayerId::Pane(Pane::Queue) => &self.queue_view,
            LayerId::Pane(Pane::Lyrics) => &self.lyrics_pane,
            LayerId::Pane(Pane::Library) => &self.library,
            LayerId::Pane(Pane::Playlists) => &self.playlists,
            LayerId::Pane(Pane::Search) => &self.search,
            LayerId::Pane(Pane::Jobs) => &self.downloads,
            LayerId::Pane(Pane::Logs) => &self.logs,
            LayerId::Pane(Pane::Settings) => &self.settings_view,
            LayerId::Pane(Pane::EqEditor) => &self.eq.view,
            LayerId::Pane(Pane::RecSessions) => &self.recorder,
            _ => return None,
        })
    }

    /// Dispatches `key` along [`App::path`], then runs the action. Returns whether to
    /// redraw.
    fn on_key(&mut self, key: KeyEvent) -> bool {
        let path = self.path();
        let redraw = match route::dispatch(self, &path, key) {
            Outcome::Handled(action) => self.run_action(action),
            Outcome::Unhandled | Outcome::Blocked => false,
        };
        self.follow_eq_cursor() || redraw
    }

    /// On the EQ view, a Profiles cursor move (keys, mouse, filter) loads and previews
    /// that profile. Returns whether it did.
    fn follow_eq_cursor(&mut self) -> bool {
        if self.view != View::Eq {
            return false;
        }
        let now = std::time::Instant::now();
        let fps = self.settings.spectrum_fps;
        let Some(effect) = self.eq.follow(now, fps) else {
            return false;
        };
        self.run_eq(effect);
        true
    }

    /// Root ([`ROOT_KEYS`]): `C-c` (capture) asks to quit, or quits at once while the
    /// prompt is shown; `q` (bubble) asks.
    fn root_key(&self, key: KeyEvent, phase: Phase) -> Flow<Action> {
        match route::lookup(&[ROOT_KEYS], key, phase) {
            Some(RootKey::Quit) if self.quit.prompt().shown() => Flow::Handled(Action::QuitNow),
            Some(RootKey::Quit) => Flow::Handled(Action::RequestQuit),
            None => Flow::Pass,
        }
    }

    /// An overlay (the target): it takes every key.
    fn overlay_key(&self, overlay: Overlay, key: KeyEvent) -> Flow<Action> {
        let phase = Phase::Bubble;
        match overlay {
            Overlay::Quit => match self.quit.prompt() {
                QuitPrompt::Asking => Flow::Handled(Action::AnswerQuit(quit::answer(key))),
                // Under `Stopping` every other key is dropped.
                QuitPrompt::Stopping | QuitPrompt::Hidden => Flow::Block,
            },
            Overlay::Help => match route::lookup(&[HELP_OVERLAY_KEYS], key, phase) {
                Some(HelpKey::Close) => Flow::Handled(Action::CloseHelp),
                None => Flow::Block,
            },
            Overlay::Delete => Flow::Handled(match route::lookup(&[DELETE_KEYS], key, phase) {
                Some(DeleteKey::Yes) => Action::ConfirmDelete(true),
                Some(DeleteKey::No) => Action::ConfirmDelete(false),
                // Kept open.
                None => Action::Redraw,
            }),
            Overlay::Notice => match OneTimeNotices::key(key) {
                Some(NoticeKey::Close) => Flow::Handled(Action::CloseNotice),
                None => Flow::Block,
            },
        }
    }

    /// Carries out what a layer asked for (not [`Action::Ignored`]).
    fn run_action(&mut self, action: Action) -> bool {
        match action {
            Action::Ignored => false,
            Action::Redraw => true,
            Action::Fetch(target) => {
                match target {
                    FetchTarget::Search => self.find(),
                    FetchTarget::Library => self.fetch_library(),
                }
                true
            }
            Action::Command(m @ Method::ProviderUpdate { .. }) => {
                self.clear_info();
                self.client.request(m, Tag::ProviderUpdate);
                true
            }
            Action::Command(m) => {
                self.command(m);
                true
            }
            Action::Open(id) => {
                self.open_song(id);
                true
            }
            Action::EditLyrics => {
                self.pending_edit = Some(PendingEdit::Lyrics);
                false
            }
            Action::EditAgentInstruction => {
                self.pending_edit = Some(PendingEdit::AgentInstruction);
                false
            }
            Action::EditSong(m) => {
                self.clear_info();
                self.client.request(m, Tag::SongEdit);
                true
            }
            Action::FetchLyrics(id) => {
                self.info("fetching lyrics…".into());
                self.client
                    .request(Method::FetchLyrics { id }, Tag::LyricsFetch);
                true
            }
            Action::MarkLyricsSynced(id) => {
                self.clear_info();
                self.client
                    .request(Method::MarkLyricsSynced { id }, Tag::LyricsSynced);
                true
            }
            Action::ResetPlays(id) => {
                self.clear_info();
                self.client
                    .request(Method::ResetPlays { id }, Tag::PlaysReset);
                true
            }
            Action::Delete(ids) => {
                self.delete_prompt = Some(DeletePrompt::Songs(ids));
                true
            }
            Action::Notice(level, text) => {
                self.notify(level, text);
                true
            }
            Action::SettingsChanged => {
                self.apply_settings();
                self.save_settings();
                true
            }
            Action::DaemonSetting(m) => {
                self.clear_info();
                self.client.request(m, Tag::SettingsSet);
                true
            }
            Action::QuitNow => {
                let effect = self.quit.quit_now();
                self.run_quit(effect)
            }
            Action::RequestQuit => {
                let effect = self.quit.request(self.store.conn == Conn::Connected);
                self.run_quit(effect)
            }
            Action::AnswerQuit(quit::Answer::None) => false,
            Action::AnswerQuit(answer) => {
                let effect = self.quit.answer(answer);
                self.run_quit(effect);
                true
            }
            Action::OpenHelp => {
                self.help = true;
                true
            }
            Action::CloseHelp => {
                self.help = false;
                true
            }
            Action::CloseNotice => {
                self.close_notice();
                true
            }
            Action::ConfirmDelete(yes) => {
                match self.delete_prompt.take() {
                    Some(DeletePrompt::Songs(ids)) if yes => {
                        self.library.clear_marked();
                        self.client
                            .request(Method::DeleteSongs { ids }, Tag::DeleteSongs);
                    }
                    Some(DeletePrompt::EqProfile(target, _)) if yes => {
                        self.command(Method::EqDelete { target });
                    }
                    Some(DeletePrompt::RecSave(id, ..)) if yes => {
                        self.clear_info();
                        if let Some(m) = self.recorder.begin_save(&id) {
                            self.client.request(m, Tag::RecSaveUpdate(id));
                        }
                    }
                    Some(DeletePrompt::Playlist(id, _)) if yes => {
                        self.playlist_request(Method::PlaylistsDelete { id });
                    }
                    Some(DeletePrompt::RecSession(id, _) | DeletePrompt::RecRaw(id, _)) if yes => {
                        self.clear_info();
                        self.client.request(
                            Method::RecorderDelete { id: id.clone() },
                            Tag::RecDelete(id),
                        );
                    }
                    _ => {}
                }
                true
            }
            Action::SwitchView(view) => {
                self.switch_view(view);
                true
            }
            Action::CloseModal => {
                self.modals.pop();
                true
            }
            Action::OpenOutput => {
                self.open_output();
                true
            }
            Action::SetOutput(id) => {
                self.client
                    .request(Method::AudioSetDevice { id }, Tag::AudioSetDevice);
                self.modals.pop();
                true
            }
            Action::Press(b, method) => {
                self.press(b, method);
                true
            }
            Action::TogglePane(p) => {
                self.toggle_pane(p);
                true
            }
            Action::Volume(delta) => {
                self.change_volume(delta);
                true
            }
            Action::Seek(delta_ms) => {
                self.seek_by(delta_ms);
                true
            }
            Action::CycleFocus(step) => {
                self.cycle_focus(step);
                true
            }
            Action::Eq(a) => {
                self.eq_action(a);
                true
            }
            Action::Rec(k) => {
                self.rec_key(k);
                true
            }
            Action::RecRename { id, name } => {
                self.clear_info();
                let m = Method::RecorderUpdate {
                    id,
                    name: Some(name),
                    segments: None,
                    shared: None,
                };
                self.client.request(m, Tag::RecUpdate);
                true
            }
            Action::Playlist(m) => {
                self.modals.remove(Modal::Name);
                self.name_prompt = None;
                self.playlist_request(m);
                true
            }
            Action::PlaylistName(target) => {
                self.name_prompt = Some(NamePrompt::new(target));
                self.modals.push_unique(Modal::Name);
                true
            }
            Action::DeletePlaylist { id, name } => {
                self.delete_prompt = Some(DeletePrompt::Playlist(id, name));
                true
            }
            Action::RecDelete { id, name } => {
                self.delete_prompt = Some(DeletePrompt::RecSession(id, name));
                true
            }
            Action::RecOpen(id) => {
                self.rec_flush();
                if self.recorder.open_editor(&id) {
                    self.focus[self.view.index()] = Pane::RecWave;
                }
                true
            }
            Action::RecClose => {
                self.rec_flush();
                if let Some(e) = self.recorder.close_editor()
                    && self.recorder.playhead_of(&e.id).is_some()
                {
                    self.command(Method::RecorderPreviewStop {});
                }
                true
            }
            Action::RecSave(id) => {
                let name = self
                    .recorder
                    .open_session()
                    .map_or_else(String::new, |s| s.name.clone());
                let n = self
                    .recorder
                    .edit
                    .as_ref()
                    .map_or(0, |e| e.ed.segments.len());
                self.delete_prompt = Some(DeletePrompt::RecSave(id, name, n));
                true
            }
            Action::RecGaps(m) => {
                if let Method::RecorderDetectGaps { id, .. } = &m {
                    let tag = Tag::RecGaps(id.clone());
                    self.client.request(m, tag);
                }
                true
            }
        }
    }

    /// Carries out an EQ view request.
    fn eq_action(&mut self, a: EqAction) {
        let now = std::time::Instant::now();
        let fps = self.settings.spectrum_fps;
        let effect = self.eq.action(a, &mut self.store.eq, now, fps);
        self.run_eq(effect);
    }

    /// Executes an [`EqController`] effect.
    fn run_eq(&mut self, effect: EqEffect) {
        match effect {
            EqEffect::None => {}
            EqEffect::Request(m, tag) => self.client.request(m, tag),
            EqEffect::Command(m) => self.command(m),
            EqEffect::Save(m, tag) => {
                self.clear_info();
                self.client.request(m, tag);
            }
            EqEffect::ConfirmDelete(target, name) => {
                self.delete_prompt = Some(DeletePrompt::EqProfile(target, name));
            }
        }
    }

    /// Shows `id` in the song modal, on top (opening it if needed; one lower in the stack
    /// moves up, as it shares the one song state).
    fn open_song(&mut self, id: yamp_proto::SongId) {
        self.song.open(id);
        self.modals.push_unique(Modal::Song);
    }

    /// The focusable panes of the current view, in `Tab` order. Now playing: the lyrics and
    /// queue panes its toggles show (spec 046 D4; the compact box: the queue only), maybe
    /// none; the spectrum pane takes no keys.
    pub fn panes(&self) -> &'static [Pane] {
        match self.view {
            View::NowPlaying if views::now_playing::compact(self.main_area.get()) => &[Pane::Queue],
            View::NowPlaying => match (
                self.settings.shows(NowPane::Lyrics),
                self.settings.shows(NowPane::Queue),
            ) {
                (true, true) => &[Pane::Lyrics, Pane::Queue],
                (true, false) => &[Pane::Lyrics],
                (false, true) => &[Pane::Queue],
                (false, false) => &[],
            },
            View::Library => &[Pane::Library, Pane::Queue],
            View::Playlists => &[Pane::Playlists, Pane::Queue],
            View::Download => &[Pane::Search, Pane::Jobs],
            View::Recorder if self.recorder.editing(&self.store.recorder).is_some() => {
                &[Pane::RecWave, Pane::RecSegments, Pane::RecMeta]
            }
            View::Recorder => &[Pane::RecSessions],
            View::Eq => &[Pane::EqProfiles, Pane::EqEditor],
            View::Logs => &[Pane::Logs],
            View::Settings => &[Pane::Settings],
        }
    }

    /// The focused pane of the current view: the one focused last, else the first shown
    /// (the view's default when it shows none; then [`App::main_path`] targets no pane).
    pub fn pane(&self) -> Pane {
        let p = self.focus[self.view.index()];
        let panes = self.panes();
        if panes.contains(&p) {
            p
        } else if panes.contains(&self.view.default_pane()) {
            self.view.default_pane()
        } else {
            panes.first().copied().unwrap_or(self.view.default_pane())
        }
    }

    /// Whether `pane` draws as focused: it has the focus and no popup is open.
    pub fn focused(&self, pane: Pane) -> bool {
        self.modals.is_empty() && self.pane() == pane
    }

    /// `Tab` / `S-Tab`: the next / previous pane of the view, wrapping.
    fn cycle_focus(&mut self, step: isize) {
        let panes = self.panes();
        if panes.is_empty() {
            return;
        }
        let i = panes.iter().position(|p| *p == self.pane()).unwrap_or(0);
        let next = (i as isize + step).rem_euclid(panes.len() as isize) as usize;
        self.focus[self.view.index()] = panes[next];
    }

    /// Switches the view behind the modals; they close.
    fn switch_view(&mut self, view: View) {
        self.modals.clear();
        self.settings_view.close_doc();
        let leaving = self.view == View::Eq && view != View::Eq;
        let entering = self.view != View::Eq && view == View::Eq;
        let effect = self.eq.switch_view(
            leaving,
            entering,
            std::time::Instant::now(),
            self.settings.spectrum_fps,
        );
        self.run_eq(effect);
        if entering {
            // Arrows pick a profile at once.
            self.focus[View::Eq.index()] = Pane::EqProfiles;
        }
        self.view = view;
    }

    /// Executes a [`QuitFlow`] effect; returns whether to redraw.
    fn run_quit(&mut self, effect: QuitEffect) -> bool {
        match effect {
            QuitEffect::None => true,
            QuitEffect::SendShutdown => {
                self.client
                    .request(Method::DaemonShutdown {}, Tag::Shutdown);
                true
            }
            QuitEffect::Exit => false,
        }
    }

    /// The help section whose keys the key bar shows: the target layer's below the
    /// overlays.
    pub fn hint_context(&self) -> &'static str {
        match self.main_path().target() {
            LayerId::Song(SongLayer::Form) | LayerId::RecForm => "Song form",
            // The Output popup blocks like a prompt, so it shows the prompt keys.
            LayerId::Song(_)
            | LayerId::SettingsEdit
            | LayerId::EqPrompt
            | LayerId::RecRename
            | LayerId::Modal(Modal::Output | Modal::Source | Modal::Name) => "Prompts",
            LayerId::Filter(Pane::Search) => "Search field",
            LayerId::Filter(_) => "Filter",
            LayerId::Modal(Modal::Song) => "Song",
            LayerId::Pane(p) => p.section(),
            LayerId::SettingsDoc => Pane::Settings.section(),
            LayerId::Main if self.panes().is_empty() => self.view.title(),
            LayerId::Root | LayerId::Main | LayerId::Overlay(_) => self.pane().section(),
        }
    }

    /// Hands the terminal to `$EDITOR` for the song view's lyrics, then sends the result.
    async fn run_lyrics_editor(&mut self) {
        let Some((id, text, ext)) = self.song.lyrics_for_editing() else {
            return;
        };
        match editor::edit(&text, ext, &self.settings.editor).await {
            Ok(new) => match self.song.edited(id, new) {
                Some(method) => self.command(method),
                None => self.info("lyrics unchanged".into()),
            },
            Err(e) => self.error(format!("editor: {e:#}")),
        }
    }

    async fn run_agent_instruction_editor(&mut self) {
        let Some(current) = self
            .daemon_settings
            .as_ref()
            .map(|settings| settings.agent_instruction.clone())
        else {
            return;
        };
        match editor::edit(&current, "md", &self.settings.editor).await {
            Ok(new) if new != current => {
                self.client.request(
                    Method::SettingsSet {
                        library_path: None,
                        downloads_subdir: None,
                        volume: None,
                        lyrics_auto_fetch: None,
                        output_device: None,
                        agent_instruction: Some(new),
                        reserve_db: None,
                        providers: None,
                    },
                    Tag::SettingsSet,
                );
            }
            Ok(_) => self.info("agent instruction unchanged".into()),
            Err(e) => self.error(format!("editor: {e:#}")),
        }
    }

    /// Starts fetches the current view needs (first show, library change, reconnect).
    /// Returns whether anything changed on screen.
    fn sync_views(&mut self) -> bool {
        if self.store.conn != Conn::Connected {
            return false;
        }
        let key = Some((self.store.library_rev, self.connects));
        let mut dirty = self.eq.sync(&self.store.eq);
        if let Some(id) = self.store.current_song().map(|s| s.id)
            && self.lyrics_loaded_for != Some((id, self.connects))
        {
            self.lyrics_loaded_for = Some((id, self.connects));
            self.client
                .request(Method::Song { id }, Tag::CurrentLyrics(id));
        }
        if self.modals.top() == Some(Modal::Song)
            && self.song.id.is_some()
            && self.song.loaded_for != key
        {
            self.fetch_song();
            dirty = true;
        }
        // The Settings view shows the providers too (spec 044 E11).
        if matches!(self.view, View::Download | View::Settings)
            && self.search.providers_for != Some(self.connects)
        {
            self.search.providers_for = Some(self.connects);
            self.client.request(Method::Providers {}, Tag::Providers);
        }
        if self.view == View::Download {
            // New songs (a finished download) can change the markers.
            if !self.search.remote.is_empty() && self.search.looked_up_for != key {
                self.lookup_remote_hits();
                dirty = true;
            }
        }
        if self.view == View::Recorder && self.recorder.sources_for != Some(self.connects) {
            self.recorder.sources_for = Some(self.connects);
            self.client
                .request(Method::RecorderSources {}, Tag::RecSources);
        }
        let rec_key = Some((self.store.recorder_rev, self.connects));
        if self.view == View::Recorder && self.recorder.sessions_for != rec_key {
            self.recorder.sessions_for = rec_key;
            self.client
                .request(Method::RecorderSessions {}, Tag::RecSessions);
        }
        if self.view == View::Settings && self.daemon_settings_for != Some(self.connects) {
            self.daemon_settings_for = Some(self.connects);
            self.client.request(Method::SettingsGet {}, Tag::Settings);
        }
        match self.view {
            View::Library if self.library.loaded_for != key => self.fetch_library(),
            View::Download if self.downloads.loaded_for != Some(self.connects) => {
                // The snapshot has no jobs; events keep them current after this.
                self.downloads.loaded_for = Some(self.connects);
                self.client.request(Method::Downloads {}, Tag::Jobs);
            }
            _ => return dirty,
        }
        true
    }

    /// The spectrum rate this TUI wants now (S7, [`spectrum_sync::wanted_fps`]).
    pub fn wanted_spectrum_fps(&self) -> u32 {
        spectrum_sync::wanted_fps(
            self.view,
            self.main_area.get(),
            self.settings.spectrum_fps,
            self.store.spectrum.unsupported,
        )
    }

    /// Sends `spectrum.subscribe` when the wanted rate changed or after a (re)connect.
    fn sync_spectrum(&mut self) {
        let wanted = self.wanted_spectrum_fps();
        let unsupported = self.store.spectrum.unsupported;
        let Some(fps) = self
            .spectrum
            .sync(&self.store.conn, self.connects, wanted, unsupported)
        else {
            return;
        };
        if fps > 0 {
            self.store.spectrum.fps = fps;
        }
        self.client
            .request(Method::SpectrumSubscribe { fps }, Tag::Spectrum);
    }

    fn fetch_song(&mut self) {
        let Some(id) = self.song.id else { return };
        let song = &mut self.song;
        song.generation += 1;
        song.loading = true;
        song.loaded_for = Some((self.store.library_rev, self.connects));
        self.client
            .request(Method::Song { id }, Tag::SongDetail(song.generation));
    }

    /// Runs the search pane's query on the current provider.
    fn find(&mut self) {
        self.clear_info();
        let s = &mut self.search;
        s.generation += 1;
        match s.remote_method() {
            Ok(method) => {
                s.loading = true;
                s.error = None;
                self.client.request(method, Tag::FindRemote(s.generation));
            }
            Err(e) => {
                s.loading = false;
                s.error = Some(e.to_string());
            }
        }
    }

    /// A provider's new status. The end of an update seen running is announced: a toast
    /// with the error, or a notice that it finished.
    fn provider_changed(&mut self, provider: yamp_proto::ProviderInfo) {
        let was_running = self
            .search
            .provider_named(&provider.name)
            .and_then(|p| p.update.as_ref())
            .is_some_and(|u| u.running);
        match &provider.update {
            _ if !was_running => {}
            Some(u) if u.running => {}
            Some(u) => self.error(format!(
                "{} update failed: {}",
                provider.name,
                u.error.as_deref().unwrap_or("unknown error")
            )),
            None => self.info(format!("{} updated", provider.name)),
        }
        self.search.update_provider(provider);
        self.settings_view.set_providers(&self.search.providers);
    }

    /// Looks up every hit in the library (`✓` markers), under a new lookup generation.
    fn lookup_remote_hits(&mut self) {
        let s = &mut self.search;
        s.lookup_generation += 1;
        s.looked_up_for = Some((self.store.library_rev, self.connects));
        for t in &s.remote {
            self.client.request(
                RemoteSearch::lookup_method(&t.id),
                Tag::InLibrary(s.lookup_generation, t.id.clone()),
            );
        }
    }

    /// Loads every song matching the library pane's daemon-side filters (S3): the first
    /// page now, each reply asks for the next.
    fn fetch_library(&mut self) {
        let generation = self
            .library
            .start_load((self.store.library_rev, self.connects));
        self.client
            .request(self.library.page_method(0), Tag::LibraryPage(generation, 0));
    }

    /// Main ([`MAIN_KEYS`], [`NOW_PLAYING_KEYS`]): section navigation (capture), the
    /// player and global keys (bubble, for keys nothing below handled).
    fn main_key(&self, key: KeyEvent, phase: Phase) -> Flow<Action> {
        // The deck keys first: they win over the global `p` / `s` there.
        let recorder: &[Binding<MainKey>] = if self.view == View::Recorder {
            RECORDER_KEYS
        } else {
            &[]
        };
        let Some(k) = route::lookup(&[recorder, MAIN_KEYS, NOW_PLAYING_KEYS], key, phase) else {
            return Flow::Pass;
        };
        let press = |b, m| Flow::Handled(Action::Press(b, m));
        let step = VOLUME_STEP as i16;
        let seek = SEEK_STEP_MS as i64;
        match k {
            MainKey::Toggle => {
                // Flash the key space switches to.
                let playing = self
                    .store
                    .status
                    .as_ref()
                    .is_some_and(|s| s.state == yamp_proto::PlaybackState::Playing);
                let b = if playing { Button::Pause } else { Button::Play };
                press(b, Method::Toggle {})
            }
            MainKey::Next => press(Button::Next, Method::Next {}),
            MainKey::Prev => press(Button::Prev, Method::Prev {}),
            MainKey::Stop => press(Button::Stop, Method::Stop {}),
            MainKey::Loop => press(Button::Loop, Method::Loop { enabled: None }),
            MainKey::Eq => press(Button::Eq, EqSwitch::Eq.toggle(&self.store.eq)),
            MainKey::Loud => press(Button::Loud, EqSwitch::Loud.toggle(&self.store.eq)),
            MainKey::VolumeUp => Flow::Handled(Action::Volume(step)),
            MainKey::VolumeDown => Flow::Handled(Action::Volume(-step)),
            MainKey::SeekForward => Flow::Handled(Action::Seek(seek)),
            MainKey::SeekBack => Flow::Handled(Action::Seek(-seek)),
            // Popups hold the focus while open (F1).
            MainKey::FocusNext | MainKey::FocusPrev if !self.modals.is_empty() => Flow::Pass,
            MainKey::FocusNext => Flow::Handled(Action::CycleFocus(1)),
            MainKey::FocusPrev => Flow::Handled(Action::CycleFocus(-1)),
            // `Alt+N` / `Alt+←/→` (capture) switch sections from anywhere, even over a
            // prompt (N1).
            MainKey::Nav(i) => View::ALL
                .get(i)
                .map_or(Flow::Pass, |v| Flow::Handled(Action::SwitchView(*v))),
            MainKey::NavPrev => Flow::Handled(Action::SwitchView(self.view.prev())),
            MainKey::NavNext => Flow::Handled(Action::SwitchView(self.view.next())),
            MainKey::Help => Flow::Handled(Action::OpenHelp),
            MainKey::Output if self.view == View::NowPlaying => Flow::Handled(Action::OpenOutput),
            MainKey::Output => Flow::Pass,
            MainKey::TogglePane(p) if self.view == View::NowPlaying => {
                Flow::Handled(Action::TogglePane(p))
            }
            MainKey::TogglePane(_) => Flow::Pass,
            MainKey::Rec(k) => Flow::Handled(Action::Rec(k)),
        }
    }

    fn open_output(&mut self) {
        self.client
            .request(Method::AudioDevices {}, Tag::AudioDevices);
        self.output.cursor = requested_choice(&self.store.audio);
        self.modals.push_unique(Modal::Output);
    }

    // Volume and seek update the local state at once, so repeated keys add up before the
    // daemon's event comes back (the event then confirms or corrects the value).

    fn change_volume(&mut self, delta: i16) {
        let Some(status) = &mut self.store.status else {
            return;
        };
        let volume = (i16::from(status.volume) + delta).clamp(0, 100) as u8;
        status.volume = volume;
        self.command(Method::Volume { volume });
    }

    fn seek_by(&mut self, delta_ms: i64) {
        let now = std::time::Instant::now();
        let target = self.store.position_now(now).saturating_add_signed(delta_ms);
        self.seek_to(target);
    }

    /// Seeks to `position_ms` (clamped to the duration), updating the local position at
    /// once.
    fn seek_to(&mut self, position_ms: u64) {
        let Some(status) = &self.store.status else {
            return;
        };
        if status.song.is_none() {
            return;
        }
        let target = status
            .duration_ms
            .map_or(position_ms, |d| position_ms.min(d));
        self.store.set_position(target, std::time::Instant::now());
        self.command(Method::Seek {
            position_ms: target,
        });
    }

    /// Loads the settings from `path` (defaults when missing; an unusable file is
    /// reported as an error toast) and saves them there on change.
    pub fn load_settings(&mut self, path: Option<std::path::PathBuf>) {
        if let Some(p) = &path {
            let (settings, warning) = TuiSettings::load(p);
            self.settings = settings;
            if let Some(w) = warning {
                self.error(w);
            }
        }
        self.settings_path = path;
        self.apply_settings();
    }

    /// Applies the settings that need more than a read at draw time: the peak times to
    /// the spectrum bars, and the theme.
    fn apply_settings(&mut self) {
        self.theme = self.settings.theme();
        let (hold, fall) = self.settings.peak_times();
        self.store.spectrum.peak_hold = hold;
        self.store.spectrum.peak_fall = fall;
    }

    /// Whether a modal or overlay other than a one-time notice is shown: a due notice waits
    /// for none (spec 048 D5), and the key bar steps back under any.
    pub fn popup_open(&self) -> bool {
        !self.modals.is_empty()
            || (self.view == View::Settings
                && (self.settings_view.doc_open() || self.settings_view.picking()))
            || self.help
            || self.quit.prompt().shown()
            || self.delete_prompt.is_some()
    }

    /// Queues a one-time notice unless `tui.toml` says it was seen.
    pub fn request_notice(&mut self, n: &'static OneTimeNotice) {
        self.one_time.request(n, &self.settings.seen_notices);
    }

    /// Opens a due one-time notice once no other popup is open (the notices are requested
    /// where their condition shows up, spec 048 D4). Returns whether it did.
    fn sync_notices(&mut self) -> bool {
        let busy = self.popup_open();
        self.one_time.promote(busy)
    }

    /// Closes the open one-time notice, adds its id to `seen_notices` and saves (a failure
    /// is an error toast; the notice stays closed this session anyway).
    fn close_notice(&mut self) {
        let Some(n) = self.one_time.close() else {
            return;
        };
        if !self.settings.seen_notices.iter().any(|s| s == n.id) {
            self.settings.seen_notices.push(n.id.to_string());
        }
        self.save_settings();
    }

    /// Writes the settings to their file (an error goes to the toast).
    pub fn save_settings(&mut self) {
        let Some(path) = &self.settings_path else {
            return;
        };
        if let Err(e) = self.settings.save(path) {
            self.error(format!("{}: {e:#}", path.display()));
        }
    }

    /// Shows `text` as a toast (replacing the current one) and logs it.
    fn notify(&mut self, level: Level, text: String) {
        self.logs.push(level, text.clone());
        self.notice = Some(Notice::new(level, text, tokio::time::Instant::now()));
    }

    fn info(&mut self, text: String) {
        self.notify(Level::Info, text);
    }

    fn error(&mut self, text: String) {
        self.notify(Level::Error, text);
    }

    /// Removes an info toast (a new action makes it stale); errors stay until they expire
    /// or are replaced.
    fn clear_info(&mut self) {
        if self.notice.as_ref().is_some_and(|n| n.level == Level::Info) {
            self.notice = None;
        }
    }

    /// Drops the message if it expired by `now`. Returns whether it did.
    fn expire_notice(&mut self, now: tokio::time::Instant) -> bool {
        if self.notice.as_ref().is_some_and(|n| n.expired(now)) {
            self.notice = None;
            true
        } else {
            false
        }
    }

    /// The log line for a command worth keeping (queue edits, rescans, downloads).
    fn describe(&self, method: &Method) -> Option<String> {
        let title = |i: usize| {
            self.store
                .queue
                .songs
                .get(i)
                .map_or_else(|| format!("#{}", i + 1), |s| format!("\"{}\"", s.title))
        };
        Some(match method {
            Method::QueueAdd {
                songs,
                tags,
                position,
            } => {
                let what = match (songs, tags) {
                    (Some(ids), _) => format!("{} song(s)", ids.len()),
                    (None, Some(t)) => format!("tags `{t}`"),
                    (None, None) => "nothing".into(),
                };
                let at = match position {
                    EnqueuePosition::Now => "to play now",
                    EnqueuePosition::Next => "next",
                    EnqueuePosition::End => "at the end",
                };
                format!("queue: add {what} {at}")
            }
            Method::Play { tags: Some(t) } => format!("queue: replaced by tags `{t}`"),
            Method::QueueClear {} => "queue: cleared".into(),
            Method::QueueRemove {
                index: Some(i),
                indices: None,
            } => format!("queue: remove {}", title(*i)),
            Method::QueueRemove {
                indices: Some(is), ..
            } => format!("queue: remove {} entries", is.len()),
            Method::QueueMove { from, to } => {
                format!("queue: move {} to #{}", title(*from), to + 1)
            }
            Method::QueueShuffle {} => "queue: shuffled".into(),
            Method::Next {} => format!("skip \"{}\"", self.store.current_song()?.title),
            Method::AddTag { id, tag } => format!("tags: add `{tag}` to {}", self.song_name(*id)),
            Method::RemoveTag { id, tag } => {
                format!("tags: remove `{tag}` from {}", self.song_name(*id))
            }
            Method::SetTags { id, tags } => {
                format!("tags: set `{}` on {}", tags.join(" "), self.song_name(*id))
            }
            Method::SetLyrics { id, text, .. } if text.trim().is_empty() => {
                format!("lyrics: cleared for {}", self.song_name(*id))
            }
            Method::SetLyrics { id, .. } => format!("lyrics: saved for {}", self.song_name(*id)),
            Method::Rescan {} => "library: rescan".into(),
            Method::DownloadAdd {
                provider,
                id,
                enqueue,
            } => {
                let then = match enqueue {
                    None => "",
                    Some(EnqueuePosition::Now) => ", then play it",
                    Some(EnqueuePosition::Next) => ", then add it next",
                    Some(EnqueuePosition::End) => ", then add it at the end",
                };
                format!("download: request {provider}:{id}{then}")
            }
            _ => return None,
        })
    }

    /// `"title"` of a song the TUI knows (open in the song popup or playing), else `song #id`.
    fn song_name(&self, id: SongId) -> String {
        let open = self.song.detail.as_ref().map(|d| &d.song);
        open.into_iter()
            .chain(self.store.current_song())
            .find(|s| s.id == id)
            .map_or_else(|| format!("song #{id}"), |s| format!("\"{}\"", s.title))
    }

    /// Sends a `playlists.*` request; its reply goes to a toast ([`Tag::Playlist`]).
    fn playlist_request(&mut self, method: Method) {
        self.clear_info();
        let name = |id| {
            self.store
                .playlists
                .iter()
                .find(|p| p.id == id)
                .map_or_else(|| format!("playlist #{id}"), |p| format!("\"{}\"", p.name))
        };
        let done = match &method {
            Method::PlaylistsOpen { id } => format!("opened {}", name(*id)),
            Method::PlaylistsAppend { id } => format!("added {} to the queue", name(*id)),
            Method::PlaylistsRename { id, name: new } => {
                format!("renamed {} to \"{new}\"", name(*id))
            }
            Method::PlaylistsDelete { id } => format!("deleted {}", name(*id)),
            Method::PlaylistsSave { name: Some(new) } => format!("saved \"{new}\""),
            Method::PlaylistsSave { name: None } => match &self.store.queue.playlist {
                Some(l) => format!("saved \"{}\"", l.name),
                None => "saved".into(),
            },
            m => m.name().to_string(),
        };
        self.client.request(method, Tag::Playlist(done));
    }

    /// Sends a command whose result is only used to report errors.
    fn command(&mut self, method: Method) {
        self.clear_info();
        if let Some(text) = self.describe(&method) {
            self.logs.push(Level::Info, text);
        }
        let name = method.name();
        self.client.request(method, Tag::Command(name));
    }

    fn on_client(&mut self, msg: ClientMsg<Tag>) -> bool {
        match msg {
            ClientMsg::Connected => {
                self.store.conn = Conn::Connected;
                self.connects += 1;
                // A reconnect may be a different daemon (D4).
                self.daemon_settings = None;
                self.notice = None;
                // T2: no toast when we just started the daemon ourselves.
                match self.connects {
                    1 if self.quit.started_daemon() => {
                        self.logs.push(Level::Info, "connected".into())
                    }
                    1 => self.info("connected".into()),
                    _ => self.info("reconnected".into()),
                }
                let check_owner = self.quit.on_connected();
                self.store.spectrum.reset();
                self.client
                    .request(Method::AudioDevices {}, Tag::AudioDevices);
                if check_owner {
                    self.client.request(Method::DaemonInfo {}, Tag::DaemonInfo);
                }
            }
            ClientMsg::Disconnected { error, retry_in } => {
                // Retries repeat this; log only the first one.
                if !matches!(self.store.conn, Conn::Disconnected { .. }) {
                    self.logs
                        .push(Level::Error, format!("disconnected: {error}"));
                }
                self.store.conn = Conn::Disconnected { error, retry_in };
                self.eq.on_disconnected();
                if self.recorder.on_disconnected() {
                    self.error("connection lost while saving: see the sessions list".into());
                }
                self.quit.on_disconnected();
            }
            ClientMsg::Event(Event::Error { message }) => self.error(message),
            ClientMsg::Event(Event::DownloadFailed(job)) => {
                self.error(format!(
                    "download failed: {}: {}",
                    job.track.title,
                    job.error.as_deref().unwrap_or("unknown error")
                ));
                self.store.apply(Event::DownloadFailed(job));
            }
            ClientMsg::Event(Event::RecorderState(r)) => {
                if r.state != yamp_proto::RecorderState::Idle {
                    self.recorder.starting = false;
                }
                self.log_recorder(&r);
                if let Some(m) = &r.message {
                    self.error(format!("recorder: {m}"));
                }
                self.store.apply(Event::RecorderState(r));
            }
            ClientMsg::Event(Event::RecorderPreview { position_ms }) => {
                self.recorder.set_playhead(position_ms);
            }
            ClientMsg::Event(Event::RecorderSaveProgress { id, done, total }) => {
                self.recorder.save_progress(&id, done, total);
            }
            ClientMsg::Event(Event::RecorderSaved {
                id,
                song_ids,
                error,
            }) => self.rec_saved(&id, song_ids.len(), error),
            ClientMsg::Event(Event::AudioOutputChanged(audio)) => {
                self.info(format!("output: {}", active_output_text(&audio.active)));
                self.store.apply(Event::AudioOutputChanged(audio));
            }
            ClientMsg::Event(Event::ProviderChanged(provider)) => {
                self.provider_changed(*provider);
                self.downloads.sync(&self.store);
            }
            ClientMsg::Event(ev) => {
                self.log_event(&ev);
                if let Event::SongUpdated(s) = &ev {
                    self.library.patch(s);
                    if self.song.id == Some(s.id) {
                        // Tags or lyrics changed: refetch the detail.
                        self.song.loaded_for = None;
                    }
                    if self.store.current_song().is_some_and(|c| c.id == s.id) {
                        self.lyrics_loaded_for = None;
                    }
                }
                let queue_changed = matches!(ev, Event::QueueChanged(_) | Event::Snapshot(_));
                self.store.apply(ev);
                if queue_changed {
                    self.queue_view.queue_changed(&self.store.queue);
                } else {
                    self.queue_view.sync(&self.store.queue);
                }
                self.playlists.sync(&self.store.playlists);
                self.downloads.sync(&self.store);
            }
            ClientMsg::Reply { tag, reply } => self.on_reply(tag, reply),
        }
        true
    }

    /// Logs a recorder state change (`r`, not applied yet).
    fn log_recorder(&mut self, r: &yamp_proto::RecorderStatus) {
        use yamp_proto::RecorderState::{Idle, Paused, Recording};
        let source = r
            .source_name
            .as_deref()
            .or(r.source.as_deref())
            .unwrap_or("?");
        let text = match (self.store.recorder.state, r.state) {
            (Idle, Recording) => format!("recording from {source}"),
            (Recording, Paused) => "recording paused".into(),
            (Paused, Recording) => "recording resumed".into(),
            (Recording | Paused, Idle) => {
                format!("recording stopped at {}", views::fmt_ms(r.elapsed_ms))
            }
            _ => return,
        };
        self.logs.push(Level::Info, text);
    }

    /// Log lines for events (errors and failed downloads are logged as notices).
    fn log_event(&mut self, ev: &Event) {
        let text = match ev {
            Event::DownloadProgress(job) if !self.store.downloads.contains_key(&job.id) => {
                format!("download queued: {}", job.track.title)
            }
            Event::DownloadFinished { job, .. } => format!(
                "download finished: {} → {}",
                job.track.title,
                job.path.as_deref().unwrap_or("?")
            ),
            Event::LibraryChanged {} => "library changed".into(),
            // A reload of the same entry (metadata change, restart) isn't a new play; a start
            // from stopped is logged by the `status_changed` that follows.
            Event::TrackChanged {
                index,
                song: Some(s),
                ..
            } => {
                let Some(b) = self.store.status.as_ref() else {
                    return;
                };
                let same = b.current == *index && b.song.as_ref().map(|c| c.id) == Some(s.id);
                if same || b.state == PlaybackState::Stopped {
                    return;
                }
                format!("playing \"{}\"", s.title)
            }
            Event::StatusChanged { state } => {
                let Some(before) = self.store.status.as_ref() else {
                    return;
                };
                let title = before
                    .song
                    .as_ref()
                    .map_or_else(String::new, |s| format!(" \"{}\"", s.title));
                // The `track_changed` before this one is already applied: `song` is current.
                match (before.state, *state) {
                    (PlaybackState::Stopped, PlaybackState::Playing) if before.song.is_some() => {
                        format!("playing{title}")
                    }
                    (PlaybackState::Playing, PlaybackState::Paused) => format!("paused{title}"),
                    (PlaybackState::Paused, PlaybackState::Playing) => format!("resumed{title}"),
                    (PlaybackState::Playing | PlaybackState::Paused, PlaybackState::Stopped) => {
                        "stopped".into()
                    }
                    _ => return,
                }
            }
            _ => return,
        };
        self.logs.push(Level::Info, text);
    }

    fn on_reply(&mut self, tag: Tag, reply: Reply) {
        match tag {
            Tag::Command(name) => {
                if let Err(e) = reply {
                    self.error(format!("{name}: {}", e.message));
                }
            }
            Tag::Playlist(done) => match reply {
                Ok(_) => self.info(done),
                Err(e) if e.code == ErrorCode::NameTaken => self.error("name taken".into()),
                Err(e) => self.error(format!("playlists: {}", e.message)),
            },
            Tag::LibraryPage(generation, offset) if generation == self.library.generation => {
                match reply.and_then(parse) {
                    Ok(page) => {
                        if let Some(next) = self.library.add_page(offset, page) {
                            self.client.request(
                                self.library.page_method(next),
                                Tag::LibraryPage(generation, next),
                            );
                        }
                    }
                    Err(e) => {
                        self.library.loading = false;
                        // Leave `loaded_for` set so a bad filter isn't retried in a loop;
                        // disconnected: the reconnect loads again.
                        if e.code != ErrorCode::Unavailable {
                            self.error(format!("library: {}", e.message));
                        }
                    }
                }
            }
            Tag::SongDetail(generation) if generation == self.song.generation => {
                self.song.loading = false;
                match reply.and_then(parse) {
                    Ok(detail) => self.song.set_detail(detail),
                    Err(e) => {
                        self.song.detail = None;
                        self.error(format!("song: {}", e.message));
                    }
                }
            }
            Tag::Providers => match reply.and_then(parse::<Vec<yamp_proto::ProviderInfo>>) {
                Ok(providers) => {
                    self.search.set_providers(providers);
                    self.settings_view.set_providers(&self.search.providers);
                }
                Err(e) => self.error(format!("providers: {}", e.message)),
            },
            Tag::ProviderUpdate => match reply.and_then(parse::<yamp_proto::ProviderInfo>) {
                Ok(provider) => self.provider_changed(provider),
                Err(e) => self.error(format!("update: {}", e.message)),
            },
            Tag::Jobs => match reply.and_then(parse) {
                Ok(jobs) => {
                    self.store.set_downloads(jobs);
                    self.downloads.sync(&self.store);
                }
                Err(e) => self.error(format!("downloads: {}", e.message)),
            },
            Tag::DaemonInfo => {
                if let Ok(info) = reply.and_then(parse::<yamp_proto::DaemonInfo>) {
                    self.quit.on_daemon_info(info.pid);
                }
            }
            Tag::Shutdown => self.quit.on_shutdown_reply(),
            // The modal refreshes from the `song_updated` event.
            Tag::SongEdit => match reply.and_then(parse::<yamp_proto::SongEdit>) {
                Ok(e) if e.file_written => self.info(format!("saved \"{}\"", e.song.title)),
                Ok(e) => self.info(format!(
                    "saved \"{}\" in the library only (file not written: {})",
                    e.song.title,
                    e.warning.as_deref().unwrap_or("unknown reason")
                )),
                Err(e) => self.error(format!("edit: {}", e.message)),
            },
            Tag::FindRemote(generation) if generation == self.search.generation => {
                let s = &mut self.search;
                s.loading = false;
                match reply.and_then(parse) {
                    Ok(tracks) => {
                        s.set_remote(tracks);
                        self.lookup_remote_hits();
                    }
                    Err(e) => s.error = Some(e.message),
                }
            }
            Tag::InLibrary(generation, id) if generation == self.search.lookup_generation => {
                // A failed lookup just leaves the hit unmarked.
                if let Ok(page) = reply.and_then(parse::<yamp_proto::SongPage>) {
                    self.search.mark(id, page.songs.first().map(|s| s.id));
                }
            }
            Tag::CurrentLyrics(id) => {
                // A failure just shows no lyrics; a stale reply (song changed) is dropped.
                if self.store.current_song().is_some_and(|s| s.id == id)
                    && let Ok(detail) = reply.and_then(parse::<yamp_proto::SongDetail>)
                {
                    self.lyrics_pane.scroll = 0;
                    self.store.lyrics = detail.lyrics.and_then(|l| {
                        LyricsBody::parse(&l.text, l.format).map(|body| CurrentLyrics {
                            song: id,
                            body,
                            needs_sync: l.needs_sync,
                        })
                    });
                }
            }
            // The modal refreshes from the `song_updated` event (only sent on a change).
            Tag::LyricsFetch => match reply.and_then(parse::<yamp_proto::LyricsFetch>) {
                Ok(r) => self.info(fetch_message(&r).into()),
                Err(e) => self.error(format!("lyrics: {}", e.message)),
            },
            Tag::LyricsSynced => match reply {
                Ok(_) => self.info("lyrics marked as synced".into()),
                Err(e) => self.error(format!("lyrics: {}", e.message)),
            },
            Tag::PlaysReset => match reply {
                Ok(_) => self.info("play stats reset".into()),
                Err(e) => self.error(format!("play stats: {}", e.message)),
            },
            Tag::DeleteSongs => match reply.and_then(parse::<yamp_proto::SongDeleteResult>) {
                Ok(result) => {
                    self.library.loaded_for = None;
                    if let Some(id) = self.song.id
                        && result.deleted.contains(&id)
                    {
                        self.modals.remove(Modal::Song);
                        self.song = SongView::default();
                    }
                    match delete_message(&result) {
                        Ok(msg) => self.info(msg),
                        Err(msg) => self.error(msg),
                    }
                }
                Err(e) => self.error(format!("delete: {}", e.message)),
            },
            Tag::Spectrum => match reply {
                Err(e) if e.code == ErrorCode::UnknownMethod => {
                    self.store.spectrum.unsupported = true;
                }
                // Not connected: the next connect subscribes again.
                Err(e) if e.code == ErrorCode::Unavailable => {}
                Err(e) => self.error(format!("spectrum: {}", e.message)),
                Ok(_) => {}
            },
            Tag::Settings => match reply.and_then(parse) {
                Ok(settings) => self.daemon_settings = Some(settings),
                // Not connected: the next connect fetches again.
                Err(e) if e.code == ErrorCode::Unavailable => {}
                Err(e) => self.error(format!("settings: {}", e.message)),
            },
            // D8: the reply is the full settings; an error leaves the shown values.
            Tag::SettingsSet => match reply.and_then(parse) {
                Ok(settings) => {
                    self.daemon_settings = Some(settings);
                    self.info("saved to config.toml".into());
                }
                Err(e) => self.error(format!("settings: {}", e.message)),
            },
            Tag::AudioDevices => match reply.and_then(parse) {
                Ok(audio) => self.store.audio = audio,
                Err(e) if e.code == ErrorCode::Unavailable => {}
                Err(e) => self.error(format!("audio: {}", e.message)),
            },
            Tag::AudioSetDevice => match reply.and_then(parse::<yamp_proto::AudioStatus>) {
                Ok(audio) => {
                    self.store.audio = audio;
                    self.info("output device changed".into());
                }
                Err(e) if e.code == ErrorCode::Unavailable => {}
                Err(e) => self.error(format!("audio: {}", e.message)),
            },
            Tag::EqSave(target) => match reply.and_then(parse::<yamp_proto::EqState>) {
                Ok(eq) => {
                    // Keeps the store's headroom (see `EqController::on_saved`).
                    let notice = self.eq.on_saved(target, eq, &mut self.store.eq);
                    self.info(notice);
                }
                Err(e) => self.error(format!("eq: {}", e.message)),
            },
            Tag::EqTags => match reply.and_then(parse::<Vec<yamp_proto::TagCount>>) {
                Ok(tags) => self.eq.on_tags(tags),
                Err(e) if e.code == ErrorCode::Unavailable => {}
                Err(e) => self.error(format!("tags: {}", e.message)),
            },
            Tag::RecSources => match reply.and_then(parse::<Vec<yamp_proto::RecorderSource>>) {
                Ok(list) => {
                    let loopback = yamp_proto::RecorderSourceKind::Loopback;
                    if !list.iter().any(|s| s.kind == loopback) {
                        self.request_notice(&one_time::RECORDER_NO_LOOPBACK);
                    }
                    self.recorder.set_sources(list);
                }
                Err(e) if matches!(e.code, ErrorCode::Unavailable | ErrorCode::UnknownMethod) => {}
                Err(e) => self.error(format!("recorder sources: {}", e.message)),
            },
            Tag::RecUpdate => match reply.and_then(parse) {
                Ok(session) => self.recorder.update_session(session),
                Err(e) => self.error(format!("recorder update: {}", e.message)),
            },
            Tag::RecDelete(id) => match reply {
                Ok(_) => {
                    self.recorder.remove_session(&id);
                    self.info("recording deleted".into());
                }
                Err(e) => self.error(format!("delete: {}", e.message)),
            },
            Tag::RecWave(id, asked) => match reply.and_then(parse) {
                Ok(wave) => self.recorder.set_wave(&id, asked, wave),
                Err(e) => self.error(format!("waveform: {}", e.message)),
            },
            Tag::RecStart => {
                self.recorder.starting = false;
                if let Err(e) = reply {
                    self.error(format!("recorder: {}", e.message));
                }
            }
            Tag::RecSaveUpdate(id) => match reply.and_then(parse) {
                Ok(session) => {
                    self.recorder.update_session(session);
                    let m = Method::RecorderSave { id: id.clone() };
                    self.client.request(m, Tag::RecSave(id));
                }
                Err(e) => {
                    self.recorder.end_save(&id);
                    self.error(format!("save: {}", e.message));
                }
            },
            Tag::RecSave(id) => {
                if let Err(e) = reply {
                    self.recorder.end_save(&id);
                    self.error(format!("save: {}", e.message));
                }
            }
            Tag::RecGaps(id) => match reply.and_then(parse) {
                Ok(segments) => {
                    if let Some(text) = self.recorder.set_proposal(&id, segments) {
                        self.info(text);
                    }
                }
                Err(e) => self.error(format!("gap detection: {}", e.message)),
            },
            Tag::RecSessions => match reply.and_then(parse) {
                Ok(list) => self.recorder.set_sessions(list),
                // A daemon without the recorder: the view says so (no toast loop).
                Err(e) if matches!(e.code, ErrorCode::Unavailable | ErrorCode::UnknownMethod) => {}
                Err(e) => self.error(format!("recorder: {}", e.message)),
            },
            Tag::LibraryPage(..) | Tag::SongDetail(_) | Tag::FindRemote(_) | Tag::InLibrary(..) => {
            }
        }
    }
}

/// What the Settings view's daemon rows show (spec 013 D4).
pub fn settings_rows<'a>(
    conn: &Conn,
    settings: Option<&'a yamp_proto::Settings>,
) -> crate::views::settings::Daemon<'a> {
    use crate::views::settings::Daemon;
    match (conn, settings) {
        (Conn::Connected, Some(s)) => Daemon::Loaded(s),
        (Conn::Connected, None) => Daemon::Waiting,
        _ => Daemon::Disconnected,
    }
}

/// The delete result toast (spec 034): `Ok` is info, `Err` stays visible as an error.
fn delete_message(r: &yamp_proto::SongDeleteResult) -> Result<String, String> {
    let failed = match r.failed.len() {
        0 => String::new(),
        n => format!(", failed {n}"),
    };
    if !r.renamed.is_empty() {
        Err(format!(
            "no trash: {} file(s) renamed to *.yamp-deleted{failed}",
            r.renamed.len()
        ))
    } else if r.failed.is_empty() {
        Ok(format!("moved {} song(s) to trash", r.deleted.len()))
    } else {
        Err(format!("deleted {}{failed}", r.deleted.len()))
    }
}

/// The toast text for a `library.fetch_lyrics` reply (L11).
fn fetch_message(r: &yamp_proto::LyricsFetch) -> &'static str {
    use yamp_proto::{FetchResult, LyricsFormat};
    match r.result {
        FetchResult::Found => match r.detail.lyrics.as_ref().map(|l| (l.format, l.needs_sync)) {
            Some((LyricsFormat::Lrc, true)) => "lyrics found (timed, needs sync)",
            Some((LyricsFormat::Lrc, false)) => "lyrics found (timed)",
            _ => "lyrics found (plain)",
        },
        FetchResult::NotFound => "no lyrics found",
        FetchResult::Instrumental => "instrumental",
        FetchResult::Kept => "kept your lyrics",
    }
}

impl App {
    /// A modal's, pane's or sub-layer's handler: each is a [`KeyLayer`] on its view, with
    /// the shared state as [`Ctx`] (a disjoint borrow of the app).
    fn view_layer(&mut self, id: LayerId, key: KeyEvent, phase: Phase) -> Flow<Action> {
        let mut ctx = Ctx {
            store: &self.store,
            settings: &mut self.settings,
            daemon: self.daemon_settings.as_ref(),
        };
        let layer: &mut dyn KeyLayer = match id {
            LayerId::Modal(Modal::Song) => &mut self.song,
            LayerId::Song(_) => &mut SongSub(&mut self.song),
            LayerId::Modal(Modal::Output) => &mut self.output,
            LayerId::Modal(Modal::Source) => &mut SourcePicker(&mut self.recorder),
            LayerId::Modal(Modal::Name) => &mut NameModal(&mut self.name_prompt),
            LayerId::Pane(Pane::Queue) => &mut self.queue_view,
            LayerId::Pane(Pane::Lyrics) => &mut self.lyrics_pane,
            LayerId::Pane(Pane::Library) => &mut self.library,
            LayerId::Pane(Pane::Playlists) => &mut self.playlists,
            LayerId::Pane(Pane::Search) => &mut self.search,
            LayerId::Pane(Pane::Jobs) => &mut self.downloads,
            LayerId::Pane(Pane::Logs) => &mut self.logs,
            LayerId::Pane(Pane::Settings) => &mut self.settings_view,
            LayerId::Filter(Pane::Queue) => &mut self.queue_view.pane,
            LayerId::Filter(Pane::Library) => &mut self.library.pane,
            LayerId::Filter(Pane::Playlists) => &mut self.playlists.pane,
            LayerId::Filter(Pane::Jobs) => &mut self.downloads.pane,
            LayerId::Filter(Pane::Logs) => &mut self.logs.pane,
            LayerId::Filter(Pane::Search) => &mut SearchField(&mut self.search),
            LayerId::SettingsEdit => &mut SettingsEdit(&mut self.settings_view),
            LayerId::SettingsDoc => &mut SettingsDoc(&mut self.settings_view),
            LayerId::Pane(Pane::EqEditor) => &mut self.eq.view,
            LayerId::EqPrompt => &mut EqPrompt(&mut self.eq.view),
            LayerId::Pane(Pane::EqProfiles) => &mut EqProfilesPane(&mut self.eq.view),
            LayerId::Filter(Pane::EqProfiles) => &mut self.eq.view.profiles,
            LayerId::Pane(Pane::RecSessions) => &mut self.recorder,
            LayerId::Pane(Pane::RecWave) => &mut WavePane(&mut self.recorder),
            LayerId::Pane(Pane::RecSegments) => &mut SegmentsPane(&mut self.recorder),
            LayerId::Pane(Pane::RecMeta) => &mut MetaPane(&mut self.recorder),
            LayerId::RecForm => &mut FormLayer(&mut self.recorder),
            LayerId::Filter(Pane::RecSessions) => &mut self.recorder.pane,
            LayerId::RecRename => &mut RenamePrompt(&mut self.recorder),
            LayerId::Filter(
                Pane::Lyrics
                | Pane::Settings
                | Pane::EqEditor
                | Pane::RecWave
                | Pane::RecSegments
                | Pane::RecMeta,
            )
            | LayerId::Root
            | LayerId::Overlay(_)
            | LayerId::Main => return Flow::Pass,
        };
        layer.on_key(key, phase, &mut ctx)
    }
}

/// The app resolves each path entry to its handler (spec 024 K4).
impl Layers<Action> for App {
    fn handle(&mut self, id: LayerId, key: KeyEvent, phase: Phase) -> Flow<Action> {
        match (id, phase) {
            (LayerId::Root, _) => self.root_key(key, phase),
            // Main as the target (a view without focusable panes) gets no capture pass:
            // its capture keys (`A-←/→`, `A-N`) are tried first in the bubble.
            (LayerId::Main, Phase::Bubble) if self.main_path().target() == LayerId::Main => {
                match self.main_key(key, Phase::Capture) {
                    Flow::Pass => self.main_key(key, phase),
                    flow => flow,
                }
            }
            (LayerId::Main, _) => self.main_key(key, phase),
            (LayerId::Overlay(o), Phase::Bubble) => self.overlay_key(o, key),
            (LayerId::Overlay(_), Phase::Capture) => Flow::Pass,
            _ => self.view_layer(id, key, phase),
        }
    }
}

#[cfg(test)]
mod eq_tests;
#[cfg(test)]
mod layout_tests;
#[cfg(test)]
mod library_tests;
#[cfg(test)]
mod lyrics_tests;
#[cfg(test)]
mod mouse_tests;
#[cfg(test)]
mod notice_tests;
#[cfg(test)]
mod now_playing_tests;
#[cfg(test)]
mod one_time_tests;
#[cfg(test)]
mod playlists_tests;
#[cfg(test)]
mod quit_tests;
#[cfg(test)]
mod recorder_tests;
#[cfg(test)]
mod routing_tests;
#[cfg(test)]
mod settings_tests;
#[cfg(test)]
mod song_modal_tests;
#[cfg(test)]
mod test_support;
#[cfg(test)]
mod theme_tests;
