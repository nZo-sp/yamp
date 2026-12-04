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
use crate::mouse::{self, Clicks, Hits, ListId, MouseAction};
use crate::notice::{Level, Notice};
use crate::route::{
    self, Binding, Ctx, Flow, KeyLayer, KeyPat, LayerId, Layers, Outcome, Overlay, Path, Phase,
    SongLayer,
};
use crate::settings::TuiSettings;
use crate::state::{Conn, CurrentLyrics, LyricsBody, Store};
use crate::views::dependency::{DependencyModal, Retry, component_name};
use crate::views::download::{Downloads, RemoteSearch, SearchField};
use crate::views::library::Library;
use crate::views::logs::Logs;
use crate::views::now_playing::{Button, LyricsPane, OutputPicker, output_choices};
use crate::views::queue::QueuePane;
use crate::views::quit::{self, Answer, QuitPrompt};
use crate::views::settings::{Settings as SettingsView, SettingsEdit};
use crate::views::song::{SongSub, SongView};
use crate::views::{self, Action};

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

/// What a request's reply is for.
#[derive(Debug)]
pub enum Tag {
    /// A command whose result isn't needed; only an error is shown.
    Command(&'static str),
    /// A page of the library pane's songs: (load generation, offset).
    LibraryPage(u64, usize),
    /// The song view's detail for this request generation.
    SongDetail(u64),
    /// `providers.list`.
    Providers,
    /// `providers.install` / `providers.install_cancel`.
    ProviderInstall,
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
/// How long to wait for the `daemon.shutdown` reply before quitting anyway.
const SHUTDOWN_WAIT: std::time::Duration = std::time::Duration::from_secs(2);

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
    help: "quit (asks whether to stop a daemon this yamp started)",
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
    FocusNext,
    FocusPrev,
    /// `A-1…9`: open `View::ALL[i]`.
    Nav(usize),
    NavPrev,
    NavNext,
    Help,
    /// `o` in Now playing: the output popup.
    Output,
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
            (KeyPat::alt(KeyCode::Char('9')).capture(), MainKey::Nav(8)),
            (KeyPat::alt(KeyCode::Left).capture(), MainKey::NavPrev),
            (KeyPat::alt(KeyCode::Right).capture(), MainKey::NavNext),
        ],
        keys: "A-1…5  A-← A-→",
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
pub const NOW_PLAYING_KEYS: &[Binding<MainKey>] = &[Binding {
    pats: &[(KeyPat::any(KeyCode::Char('o')), MainKey::Output)],
    keys: "o",
    help: "choose the output device",
    bar: None,
}];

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
    Download,
    Logs,
    Settings,
}

/// A popup drawn over the view; it gets keys before the view. Each modal's state lives
/// in an `App` field (`song`): there is only ever one of each.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Modal {
    Song,
    Output,
}

/// A focusable part of a view (F1). Keys go to the focused pane before the global map.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pane {
    Queue,
    Lyrics,
    Library,
    /// The Download section's provider search.
    Search,
    /// The download jobs.
    Jobs,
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
            Pane::Search => "Search",
            Pane::Jobs => "Download",
            Pane::Logs => "Logs",
            Pane::Settings => "Settings",
        }
    }
}

impl View {
    pub const ALL: &[View] = &[
        View::NowPlaying,
        View::Library,
        View::Download,
        View::Logs,
        View::Settings,
    ];

    pub fn title(self) -> &'static str {
        match self {
            View::NowPlaying => "Now playing",
            View::Library => "Library",
            View::Download => "Download",
            View::Logs => "Logs",
            View::Settings => "Settings",
        }
    }

    /// The pane focused when the view is first shown.
    fn default_pane(self) -> Pane {
        match self {
            View::NowPlaying => Pane::Queue,
            View::Library => Pane::Library,
            View::Download => Pane::Search,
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
    focus: [Pane; 5],
    pub library: Library,
    pub song: SongView,
    pub search: RemoteSearch,
    pub downloads: Downloads,
    /// The Settings section's pane.
    pub settings_view: SettingsView,
    /// The output-device popup.
    pub output: OutputPicker,
    pub logs: Logs,
    /// Song ids waiting for destructive-action confirmation.
    pub delete_prompt: Option<Vec<SongId>>,
    /// The dependency modal (spec 026 WMD9), while open.
    pub dependency: Option<DependencyModal>,
    pub queue_view: QueuePane,
    /// Open modals, topmost last.
    pub modals: Vec<Modal>,
    /// The `?` overlay is shown; the next key closes it.
    pub help: bool,
    /// Set by `e` in the song view; the run loop hands the terminal to the editor.
    edit_lyrics: bool,
    edit_agent_instruction: bool,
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
    /// Pid of the daemon this process started, if any (the quit prompt's default).
    owned_pid: Option<u32>,
    /// The connected daemon is the one we started (checked with `daemon.info` on every
    /// connect, since a reconnect may reach another daemon).
    owns_daemon: bool,
    pub quit_prompt: QuitPrompt,
    /// When to give up waiting for the `daemon.shutdown` reply.
    stop_deadline: Option<tokio::time::Instant>,
    quit: bool,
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
    /// Where `settings` are saved; `None` (tests, no `HOME`) = not saved.
    settings_path: Option<std::path::PathBuf>,
    /// The last `spectrum.subscribe` sent: (fps, connect count).
    spectrum_sent: Option<(u32, u64)>,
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
            focus: [
                Pane::Queue,
                Pane::Library,
                Pane::Search,
                Pane::Logs,
                Pane::Settings,
            ],
            library: Library::default(),
            song: SongView::default(),
            search: RemoteSearch::default(),
            downloads: Downloads::default(),
            settings_view: SettingsView::default(),
            output: OutputPicker::default(),
            logs: Logs::default(),
            delete_prompt: None,
            dependency: None,
            queue_view: QueuePane::default(),
            modals: Vec::new(),
            help: false,
            edit_lyrics: false,
            edit_agent_instruction: false,
            connects: 0,
            daemon_settings: None,
            daemon_settings_for: None,
            lyrics_loaded_for: None,
            owned_pid,
            owns_daemon: false,
            quit_prompt: QuitPrompt::Hidden,
            stop_deadline: None,
            quit: false,
            now: std::time::Instant::now(),
            started: std::time::Instant::now(),
            flash: None,
            hits: Hits::default(),
            clicks: Clicks::default(),
            main_area: std::cell::Cell::default(),
            settings: TuiSettings::default(),
            settings_path: None,
            spectrum_sent: None,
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
        while !self.quit {
            if dirty {
                self.now = std::time::Instant::now();
                terminal.draw(|f| views::draw(f, &self))?;
                // After the draw: the layout it used decides the subscription.
                self.sync_spectrum();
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
                () = sleep_until(self.stop_deadline) => {
                    // The daemon didn't confirm the shutdown in time; quit anyway.
                    self.quit = true;
                    false
                }
                () = sleep_until(self.notice.as_ref().map(|n| n.until)) => {
                    self.expire_notice(tokio::time::Instant::now())
                }
                () = sleep_until(next_frame) => {
                    next_frame = None;
                    true
                }
            };
            dirty |= self.sync_views();
            if std::mem::take(&mut self.edit_lyrics) {
                // Stop the input reader so it doesn't steal the editor's keys.
                drop(input);
                crate::set_mouse_capture(false);
                ratatui::restore();
                self.run_lyrics_editor().await;
                resume_terminal(terminal)?;
                input = EventStream::new();
                dirty = true;
            }
            if std::mem::take(&mut self.edit_agent_instruction) {
                drop(input);
                crate::set_mouse_capture(false);
                ratatui::restore();
                self.run_agent_instruction_editor().await;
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
        let flash = self.flash.is_some_and(|(_, at)| self.now < at + FLASH);
        flash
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

    /// Flashes a transport key, then sends its command.
    fn press(&mut self, b: Button, method: Method) {
        self.flash = Some((b, std::time::Instant::now()));
        self.command(method);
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
        // The quit prompt, the help and the dependency modal ignore the mouse; the delete
        // confirm doesn't.
        if matches!(
            self.path().target(),
            LayerId::Overlay(Overlay::Quit | Overlay::Help | Overlay::Dependency)
        ) {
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
        match op {
            ListOp::Select(i) => self.select_row(list, i),
            // `Enter` in the song popup plays the song, not the tag: select only (M3).
            ListOp::Activate(i) if list == ListId::SongTags => self.select_row(list, i),
            ListOp::Scroll(rows) if list == ListId::SongLyrics => {
                self.song.scroll_lyrics(rows);
                true
            }
            ListOp::Scroll(rows) if list == ListId::Logs => {
                self.logs.pane.scroll(rows);
                true
            }
            ListOp::Scroll(rows) if list == ListId::Queue => {
                self.queue_view.pane.scroll(rows);
                true
            }
            ListOp::Scroll(rows) if list == ListId::Lyrics => self
                .lyrics_pane
                .scroll_by(self.store.lyrics.as_ref(), isize::from(rows)),
            ListOp::Scroll(rows) if list == ListId::Search => {
                self.search.pane.scroll(rows);
                true
            }
            ListOp::Scroll(rows) if list == ListId::Downloads => {
                self.downloads.pane.scroll(rows);
                true
            }
            ListOp::Scroll(rows) if list == ListId::Library => {
                self.library.pane.scroll(rows);
                true
            }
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
            ListId::Queue => self.queue_view.pane.select(i),
            ListId::Library => self.library.pane.select(i),
            ListId::Downloads => self.downloads.pane.select(i),
            ListId::Search => self.search.pane.select(i),
            ListId::SongTags => self.song.select_tag(i),
            ListId::Logs => self.logs.pane.select(i),
            ListId::Settings => self.settings_view.select(i),
            ListId::AudioDevices => {
                if i < output_choices(&self.store.audio).len() {
                    self.output.cursor = i;
                    true
                } else {
                    false
                }
            }
            ListId::SongLyrics | ListId::Lyrics => false,
        }
    }

    /// The propagation path for the next key (spec 024 K1), from the state now:
    /// `Root → Overlay` while one is shown, else `Root → Main → top modal | focused pane`,
    /// then the modal's or pane's open sub-layer (song form/prompt/…, filter row, settings
    /// edit).
    pub fn path(&self) -> Path {
        let overlay = if self.quit_prompt.shown() {
            Some(Overlay::Quit)
        } else if self.help {
            Some(Overlay::Help)
        } else if self.delete_prompt.is_some() {
            Some(Overlay::Delete)
        } else if self.dependency.is_some() {
            Some(Overlay::Dependency)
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
        let top = match self.modals.last() {
            Some(m) => LayerId::Modal(*m),
            None => LayerId::Pane(self.pane()),
        };
        let mut path = vec![LayerId::Root, LayerId::Main, top];
        path.extend(self.view(top).and_then(KeyLayer::child));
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
            LayerId::Pane(Pane::Search) => &self.search,
            LayerId::Pane(Pane::Jobs) => &self.downloads,
            LayerId::Pane(Pane::Logs) => &self.logs,
            LayerId::Pane(Pane::Settings) => &self.settings_view,
            _ => return None,
        })
    }

    /// Dispatches `key` along [`App::path`], then runs the action. Returns whether to
    /// redraw.
    fn on_key(&mut self, key: KeyEvent) -> bool {
        let path = self.path();
        match route::dispatch(self, &path, key) {
            Outcome::Handled(action) => self.run_action(action, &path),
            Outcome::Unhandled | Outcome::Blocked => false,
        }
    }

    /// Root ([`ROOT_KEYS`]): `C-c` (capture) asks to quit, or quits at once while the
    /// prompt is shown; `q` (bubble) asks.
    fn root_key(&self, key: KeyEvent, phase: Phase) -> Flow<Action> {
        match route::lookup(&[ROOT_KEYS], key, phase) {
            Some(RootKey::Quit) if self.quit_prompt.shown() => Flow::Handled(Action::QuitNow),
            Some(RootKey::Quit) => Flow::Handled(Action::RequestQuit),
            None => Flow::Pass,
        }
    }

    /// An overlay (the target): it takes every key.
    fn overlay_key(&self, overlay: Overlay, key: KeyEvent) -> Flow<Action> {
        let phase = Phase::Bubble;
        match overlay {
            Overlay::Quit => match self.quit_prompt {
                QuitPrompt::Asking { owned } => {
                    Flow::Handled(Action::AnswerQuit(quit::answer(key, owned)))
                }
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
            Overlay::Dependency => {
                let answer = self
                    .dependency
                    .as_ref()
                    .and_then(|d| d.answer(key, self.search.provider_named(&d.provider)));
                answer.map_or(Flow::Block, |yes| {
                    Flow::Handled(Action::AnswerDependency(yes))
                })
            }
        }
    }

    /// Carries out what a layer asked for (not [`Action::Ignored`]); `path` is the one the
    /// key was dispatched along.
    fn run_action(&mut self, action: Action, path: &Path) -> bool {
        match action {
            Action::Ignored => false,
            Action::Redraw => true,
            Action::Fetch => {
                // The view that asked (only these fetch).
                if path.contains(LayerId::Modal(Modal::Song)) {
                    self.fetch_song();
                } else if path.contains(LayerId::Pane(Pane::Search)) {
                    self.find();
                } else if path.contains(LayerId::Pane(Pane::Library)) {
                    self.fetch_library();
                }
                true
            }
            Action::Command(m) => {
                if matches!(
                    m,
                    Method::ProviderInstall { .. } | Method::ProviderInstallCancel { .. }
                ) {
                    self.clear_info();
                    self.client.request(m, Tag::ProviderInstall);
                } else if let Some(component) = self.download_need(&m) {
                    // The track's last job failed for lack of an installable component:
                    // ask first (spec 026 WMD8/WMD9).
                    let Method::DownloadAdd { provider, .. } = &m else {
                        unreachable!("download_need only matches downloads")
                    };
                    self.clear_info();
                    self.dependency = Some(DependencyModal::new(
                        provider.clone(),
                        &component,
                        Retry::Command(m),
                    ));
                } else {
                    self.command(m);
                }
                true
            }
            Action::Open(id) => {
                self.open_song(id);
                true
            }
            Action::EditLyrics => {
                self.edit_lyrics = true;
                false
            }
            Action::EditAgentInstruction => {
                self.edit_agent_instruction = true;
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
                self.delete_prompt = Some(ids);
                true
            }
            Action::Notice(level, text) => {
                self.notify(level, text);
                true
            }
            Action::SettingsChanged => {
                self.save_settings();
                true
            }
            Action::DaemonSetting(m) => {
                self.clear_info();
                self.client.request(m, Tag::SettingsSet);
                true
            }
            Action::QuitNow => {
                self.quit = true;
                false
            }
            Action::RequestQuit => self.request_quit(),
            Action::AnswerQuit(answer) => self.answer_quit(answer),
            Action::OpenHelp => {
                self.help = true;
                true
            }
            Action::CloseHelp => {
                self.help = false;
                true
            }
            Action::ConfirmDelete(yes) => {
                if let Some(ids) = self.delete_prompt.take()
                    && yes
                {
                    self.library.clear_marked();
                    self.client
                        .request(Method::DeleteSongs { ids }, Tag::DeleteSongs);
                }
                true
            }
            Action::AnswerDependency(yes) => {
                self.answer_dependency(yes);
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
            Action::SetOutput(name) => {
                self.client
                    .request(Method::AudioSetDevice { name }, Tag::AudioSetDevice);
                self.modals.pop();
                true
            }
            Action::Press(b, method) => {
                self.press(b, method);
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
        }
    }

    /// Shows `id` in the song modal, on top (opening it if needed; one lower in the stack
    /// moves up, as it shares the one song state).
    fn open_song(&mut self, id: yamp_proto::SongId) {
        self.song.open(id);
        if self.modals.last() != Some(&Modal::Song) {
            self.modals.retain(|m| *m != Modal::Song);
            self.modals.push(Modal::Song);
        }
    }

    /// The panes of the current view, in `Tab` order (the lyrics pane only while shown).
    pub fn panes(&self) -> &'static [Pane] {
        match self.view {
            View::NowPlaying if self.lyrics_shown() => &[Pane::Lyrics, Pane::Queue],
            View::NowPlaying => &[Pane::Queue],
            View::Library => &[Pane::Library, Pane::Queue],
            View::Download => &[Pane::Search, Pane::Jobs],
            View::Logs => &[Pane::Logs],
            View::Settings => &[Pane::Settings],
        }
    }

    /// Whether Now playing shows the lyrics pane: the full layout (from the last draw).
    pub fn lyrics_shown(&self) -> bool {
        !views::now_playing::compact(self.main_area.get())
    }

    /// The focused pane of the current view: the one focused last, or the view's default
    /// when that one isn't shown now.
    pub fn pane(&self) -> Pane {
        let p = self.focus[self.view.index()];
        if self.panes().contains(&p) {
            p
        } else {
            self.view.default_pane()
        }
    }

    /// Whether `pane` draws as focused: it has the focus and no popup is open.
    pub fn focused(&self, pane: Pane) -> bool {
        self.modals.is_empty() && self.pane() == pane
    }

    /// `Tab` / `S-Tab`: the next / previous pane of the view, wrapping.
    fn cycle_focus(&mut self, step: isize) {
        let panes = self.panes();
        let i = panes.iter().position(|p| *p == self.pane()).unwrap_or(0);
        let next = (i as isize + step).rem_euclid(panes.len() as isize) as usize;
        self.focus[self.view.index()] = panes[next];
    }

    /// Switches the view behind the modals; they close.
    fn switch_view(&mut self, view: View) {
        self.modals.clear();
        self.view = view;
    }

    /// `q` / C-c: while connected, ask whether to stop the daemon too (default yes if we
    /// started it, else no); disconnected, quit at once.
    fn request_quit(&mut self) -> bool {
        if self.store.conn == Conn::Connected {
            if self.owns_daemon {
                self.stop_daemon();
                return true;
            }
            self.quit_prompt = QuitPrompt::Asking {
                owned: self.owns_daemon,
            };
            true
        } else {
            self.quit = true;
            false
        }
    }

    fn answer_quit(&mut self, answer: Answer) -> bool {
        match answer {
            Answer::StopDaemon => self.stop_daemon(),
            Answer::KeepDaemon => self.quit = true,
            Answer::Cancel => self.quit_prompt = QuitPrompt::Hidden,
            Answer::None => return false,
        }
        true
    }

    fn stop_daemon(&mut self) {
        self.client
            .request(Method::DaemonShutdown {}, Tag::Shutdown);
        self.quit_prompt = QuitPrompt::Stopping;
        self.stop_deadline = Some(tokio::time::Instant::now() + SHUTDOWN_WAIT);
    }

    /// The help section whose keys the key bar shows: the target layer's below the
    /// overlays.
    pub fn hint_context(&self) -> &'static str {
        match self.main_path().target() {
            LayerId::Song(SongLayer::Form) => "Song form",
            // The Output popup blocks like a prompt, so it shows the prompt keys.
            LayerId::Song(_) | LayerId::SettingsEdit | LayerId::Modal(Modal::Output) => "Prompts",
            LayerId::Filter(Pane::Search) => "Search field",
            LayerId::Filter(_) => "Filter",
            LayerId::Modal(Modal::Song) => "Song",
            LayerId::Pane(p) => p.section(),
            LayerId::Root | LayerId::Main | LayerId::Overlay(_) => self.pane().section(),
        }
    }

    /// Hands the terminal to `$EDITOR` for the song view's lyrics, then sends the result
    /// (or asks for the format first).
    async fn run_lyrics_editor(&mut self) {
        let Some((id, text, ext)) = self.song.lyrics_for_editing() else {
            return;
        };
        match editor::edit(&text, ext, &self.settings.editor).await {
            Ok(new) => match self.song.edited(id, new) {
                Some(Some(method)) => self.command(method),
                Some(None) => self.info("lyrics unchanged".into()),
                None => {}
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
        let mut dirty = false;
        if let Some(id) = self.store.current_song().map(|s| s.id)
            && self.lyrics_loaded_for != Some((id, self.connects))
        {
            self.lyrics_loaded_for = Some((id, self.connects));
            self.client
                .request(Method::Song { id }, Tag::CurrentLyrics(id));
        }
        if self.modals.last() == Some(&Modal::Song)
            && self.song.id.is_some()
            && self.song.loaded_for != key
        {
            self.fetch_song();
            dirty = true;
        }
        if self.view == View::Download {
            if self.search.providers_for != Some(self.connects) {
                self.search.providers_for = Some(self.connects);
                self.client.request(Method::Providers {}, Tag::Providers);
            }
            // New songs (a finished download) can change the markers.
            if !self.search.remote.is_empty() && self.search.looked_up_for != key {
                self.lookup_remote_hits();
                dirty = true;
            }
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

    /// The spectrum rate this TUI wants now (S7): the chosen rate while Now playing is
    /// shown in the full layout, else 0. Always 0 for a daemon without spectrum.
    pub fn wanted_spectrum_fps(&self) -> u32 {
        let area = self.main_area.get();
        let shown = match self.view {
            View::NowPlaying => !views::now_playing::compact(area),
            View::Library => views::now_playing::mini_spectrum_width(area.width) > 0,
            _ => false,
        };
        if shown && !self.store.spectrum.unsupported {
            self.settings.spectrum_fps
        } else {
            0
        }
    }

    /// Sends `spectrum.subscribe` when the wanted rate changed or after a (re)connect.
    fn sync_spectrum(&mut self) {
        if self.store.conn != Conn::Connected || self.store.spectrum.unsupported {
            return;
        }
        let fps = self.wanted_spectrum_fps();
        // The daemon's rate for this connection: the last one sent on it, else 0 (a new
        // connection starts unsubscribed).
        let current = match self.spectrum_sent {
            Some((f, c)) if c == self.connects => f,
            _ => 0,
        };
        if fps == current {
            return;
        }
        self.spectrum_sent = Some((fps, self.connects));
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

    /// Runs the search pane's query on the current provider; an unavailable provider
    /// that can install yt-dlp opens the dependency modal instead (spec 026).
    fn find(&mut self) {
        self.clear_info();
        if let Some(p) = self.search.current_provider()
            && !p.available
            && p.installable.iter().any(|c| c == "ytdlp")
        {
            self.dependency = Some(DependencyModal::new(p.name.clone(), "ytdlp", Retry::Search));
            return;
        }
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

    /// The dependency modal's answer: install (the progress comes with `provider_changed`)
    /// or close, cancelling a running install.
    fn answer_dependency(&mut self, yes: bool) {
        let Some(d) = self.dependency.as_mut() else {
            return;
        };
        let name = d.provider.clone();
        if yes {
            d.error = None;
            let component = d.component.clone();
            self.client.request(
                Method::ProviderInstall { name, component },
                Tag::ProviderInstall,
            );
            return;
        }
        let running = d.running(self.search.provider_named(&name));
        let component = d.component.clone();
        self.dependency = None;
        if running {
            self.client
                .request(Method::ProviderInstallCancel { name }, Tag::ProviderInstall);
        }
        self.info(format!("{} not installed", component_name(&component)));
    }

    /// The component a `downloads.add` needs first: the track's latest job failed with
    /// `needs` set and the provider can install it now.
    fn download_need(&self, m: &Method) -> Option<String> {
        let Method::DownloadAdd { provider, id, .. } = m else {
            return None;
        };
        let job = self
            .store
            .downloads
            .values()
            .rev()
            .find(|j| j.provider == *provider && j.track.id == *id)?;
        let need = job
            .needs
            .as_ref()
            .filter(|_| job.state == yamp_proto::DownloadState::Failed)?;
        let p = self.search.provider_named(provider)?;
        p.installable.contains(need).then(|| need.clone())
    }

    /// After a provider status change: once the modal's component works, close it and
    /// retry its operation (once).
    fn sync_dependency(&mut self) {
        let Some(d) = &self.dependency else { return };
        let Some(p) = self.search.provider_named(&d.provider) else {
            return;
        };
        let ready = match d.component.as_str() {
            "ytdlp" => p.available,
            "ffmpeg" => p.ffmpeg == Some(true),
            _ => false,
        };
        if !ready {
            return;
        }
        let Some(d) = self.dependency.take() else {
            return;
        };
        match d.retry {
            Retry::Search => self.find(),
            Retry::Command(m) => self.command(m),
        }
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
        let Some(k) = route::lookup(&[MAIN_KEYS, NOW_PLAYING_KEYS], key, phase) else {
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
        }
    }

    fn open_output(&mut self) {
        self.client
            .request(Method::AudioDevices {}, Tag::AudioDevices);
        let choices = output_choices(&self.store.audio);
        self.output.cursor = self
            .store
            .audio
            .requested
            .as_ref()
            .and_then(|n| choices.iter().position(|v| v.as_ref() == Some(n)))
            .unwrap_or(0);
        self.modals.retain(|m| *m != Modal::Output);
        self.modals.push(Modal::Output);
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
                    1 if self.owned_pid.is_some() => {
                        self.logs.push(Level::Info, "connected".into())
                    }
                    1 => self.info("connected".into()),
                    _ => self.info("reconnected".into()),
                }
                self.owns_daemon = false;
                self.store.spectrum.reset();
                self.client
                    .request(Method::AudioDevices {}, Tag::AudioDevices);
                if self.owned_pid.is_some() {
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
                self.owns_daemon = false;
                match self.quit_prompt {
                    // The daemon is going away, as asked.
                    QuitPrompt::Stopping => self.quit = true,
                    // Nothing left to stop: hide the question.
                    QuitPrompt::Asking { .. } => self.quit_prompt = QuitPrompt::Hidden,
                    QuitPrompt::Hidden => {}
                }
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
            ClientMsg::Event(Event::AudioOutputChanged(audio)) => {
                let text = match &audio.active {
                    yamp_proto::AudioOutput::Device { name } => format!("output: {name}"),
                    yamp_proto::AudioOutput::Default => "output: system default".into(),
                    yamp_proto::AudioOutput::Null => "output: fallback (no device)".into(),
                };
                self.info(text);
                self.store.apply(Event::AudioOutputChanged(audio));
            }
            ClientMsg::Event(Event::ProviderChanged(provider)) => {
                let name = provider.name.clone();
                let install = provider.install.clone();
                self.search.update_provider(*provider);
                // The dependency modal shows its own install's failure; a cancel was asked
                // for.
                let in_modal = self.dependency.as_ref().is_some_and(|d| d.provider == name);
                if let Some(install) = install
                    && let Some(error) = install.error
                    && !in_modal
                    && error != "cancelled"
                {
                    self.error(format!("{name} {}: {error}", install.component));
                }
                self.sync_dependency();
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
                self.downloads.sync(&self.store);
            }
            ClientMsg::Reply { tag, reply } => self.on_reply(tag, reply),
        }
        true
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
                Ok(providers) => self.search.set_providers(providers),
                Err(e) => self.error(format!("providers: {}", e.message)),
            },
            Tag::ProviderInstall => match reply.and_then(parse::<yamp_proto::ProviderInfo>) {
                Ok(provider) => {
                    self.search.update_provider(provider);
                    self.sync_dependency();
                }
                Err(e) => match self.dependency.as_mut() {
                    Some(d) => d.error = Some(e.message),
                    None => self.error(format!("provider install: {}", e.message)),
                },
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
                    self.owns_daemon = Some(info.pid) == self.owned_pid;
                }
            }
            // Quit whether it worked or not; there is nothing else to do.
            Tag::Shutdown => self.quit = true,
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
                        self.modals.retain(|modal| *modal != Modal::Song);
                        self.song = SongView::default();
                    }
                    if result.failed.is_empty() {
                        self.info(format!("deleted {} song(s)", result.deleted.len()));
                    } else {
                        self.error(format!(
                            "deleted {}, failed {}",
                            result.deleted.len(),
                            result.failed.len()
                        ));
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
            Tag::LibraryPage(..) | Tag::SongDetail(_) | Tag::FindRemote(_) | Tag::InLibrary(..) => {
            }
        }
    }
}

/// The toast text for a `library.fetch_lyrics` reply (L11).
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
            LayerId::Pane(Pane::Queue) => &mut self.queue_view,
            LayerId::Pane(Pane::Lyrics) => &mut self.lyrics_pane,
            LayerId::Pane(Pane::Library) => &mut self.library,
            LayerId::Pane(Pane::Search) => &mut self.search,
            LayerId::Pane(Pane::Jobs) => &mut self.downloads,
            LayerId::Pane(Pane::Logs) => &mut self.logs,
            LayerId::Pane(Pane::Settings) => &mut self.settings_view,
            LayerId::Filter(Pane::Queue) => &mut self.queue_view.pane,
            LayerId::Filter(Pane::Library) => &mut self.library.pane,
            LayerId::Filter(Pane::Jobs) => &mut self.downloads.pane,
            LayerId::Filter(Pane::Logs) => &mut self.logs.pane,
            LayerId::Filter(Pane::Search) => &mut SearchField(&mut self.search),
            LayerId::SettingsEdit => &mut SettingsEdit(&mut self.settings_view),
            LayerId::Filter(Pane::Lyrics | Pane::Settings)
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
            (LayerId::Main, _) => self.main_key(key, phase),
            (LayerId::Overlay(o), Phase::Bubble) => self.overlay_key(o, key),
            (LayerId::Overlay(_), Phase::Capture) => Flow::Pass,
            _ => self.view_layer(id, key, phase),
        }
    }
}

#[cfg(test)]
#[path = "app_routing_tests.rs"]
mod routing_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    pub(super) fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    /// An app that believes it is connected to a daemon it started (pid 7). The client
    /// points nowhere, so every request gets an `unavailable` reply.
    fn owning_app() -> (App, UnboundedReceiver<ClientMsg<Tag>>) {
        let (client, rx) = Client::spawn("ws://127.0.0.1:1/ws".into());
        let mut app = App::new(client, Some(7));
        app.store.conn = Conn::Connected;
        app.owns_daemon = true;
        (app, rx)
    }

    #[tokio::test]
    async fn toasts_expire_and_replace() {
        let (mut app, _rx) = owning_app();
        let now = tokio::time::Instant::now();
        app.error("boom".into());
        assert!(!app.expire_notice(now));
        assert!(app.expire_notice(now + crate::notice::ERROR_TTL + Duration::from_millis(10)));
        assert_eq!(app.notice, None);

        // A newer toast replaces an older one; info lasts 3 s.
        app.error("boom".into());
        app.info("hello".into());
        assert_eq!(app.notice.as_ref().map(|n| n.text.as_str()), Some("hello"));
        assert!(!app.expire_notice(now + Duration::from_secs(2)));
        assert!(app.expire_notice(now + crate::notice::INFO_TTL + Duration::from_millis(10)));
        // A command clears an info toast, but not an error.
        app.info("hello".into());
        app.command(Method::Next {});
        assert_eq!(app.notice, None);
        app.error("boom".into());
        app.command(Method::Next {});
        assert!(app.notice.is_some());
    }

    #[tokio::test]
    async fn key_bar_below_and_toast_bottom_right() {
        let (mut app, _rx) = owning_app();
        app.error("next: queue is empty".into());
        let buf = render(&app, 60, 12);
        let r = rows(&buf);
        assert_eq!(
            r[11],
            " ⏎ play  Del remove  A-↑ A-↓ move  S shuffle  Ins * mark    "
        );
        // Keys are highlighted, labels not.
        assert_eq!(buf[(1, 11)].bg, ratatui::style::Color::Cyan);
        assert_eq!(buf[(3, 11)].bg, ratatui::style::Color::Reset);
        // The toast: a red box in the corner, just above the bar.
        let edge = "─".repeat(22);
        assert!(r[8].ends_with(&format!("╭{edge}╮")), "{}", r[8]);
        assert!(r[9].ends_with("│ next: queue is empty │"), "{}", r[9]);
        assert!(r[10].ends_with(&format!("╰{edge}╯")), "{}", r[10]);
        assert_eq!(buf[(59, 9)].fg, ratatui::style::Color::Red);
        // Long text wraps; the box stays inside the screen.
        app.info("saved \"a song\" in the library only (file not written: read-only)".into());
        let r = rows(&render(&app, 40, 12));
        assert!(
            r[8].ends_with("│ saved \"a song\" in the library only │"),
            "{r:#?}"
        );
        assert!(
            r[9].ends_with("│ (file not written: read-only)      │"),
            "{r:#?}"
        );
        // Expired: gone.
        app.expire_notice(tokio::time::Instant::now() + crate::notice::INFO_TTL);
        let r = rows(&render(&app, 40, 12));
        assert!(!r.iter().any(|l| l.contains("saved")));
    }

    #[tokio::test]
    async fn connect_toasts() {
        // Started the daemon: no toast on the first connect, `reconnected` after a drop.
        let (mut app, _rx) = owning_app();
        app.on_client(ClientMsg::Connected);
        assert_eq!(app.notice, None);
        assert_eq!(app.logs.texts().last(), Some(&"connected"));
        app.on_client(ClientMsg::Disconnected {
            error: "gone".into(),
            retry_in: Duration::from_secs(1),
        });
        assert_eq!(app.notice, None, "the nav pane shows it");
        app.on_client(ClientMsg::Connected);
        assert_eq!(app.notice.as_ref().unwrap().text, "reconnected");
        // Attached to a running daemon: `connected`.
        let (client, _rx) = Client::spawn("ws://127.0.0.1:1/ws".into());
        let mut app = App::new(client, None);
        app.on_client(ClientMsg::Connected);
        assert_eq!(app.notice.as_ref().unwrap().text, "connected");
    }

    #[tokio::test]
    async fn playback_and_edits_are_logged() {
        use yamp_proto::PlaybackState as S;
        let (mut app, _rx) = owning_app();
        app.store.status = Some(playing_status(S::Playing, false));
        let ev = |app: &mut App, e| app.on_client(ClientMsg::Event(e));
        let track = |i: usize, id: i64| Event::TrackChanged {
            index: Some(i),
            song: Some(song(id)),
            duration_ms: None,
        };
        let status = |state| Event::StatusChanged { state };
        app.command(Method::Next {});
        ev(&mut app, track(1, 2));
        // A reload of the same entry isn't logged.
        ev(&mut app, track(1, 2));
        ev(&mut app, status(S::Paused));
        ev(&mut app, status(S::Playing));
        ev(&mut app, status(S::Stopped));
        // Play again from stopped: the same entry reloads, then the status starts it.
        ev(&mut app, track(1, 2));
        ev(&mut app, status(S::Playing));
        app.command(Method::AddTag {
            id: 2,
            tag: "live".into(),
        });
        app.command(Method::RemoveTag {
            id: 9,
            tag: "live".into(),
        });
        app.command(Method::SetLyrics {
            id: 2,
            text: "la".into(),
            format: yamp_proto::LyricsFormat::Plain,
        });
        app.command(Method::SetLyrics {
            id: 2,
            text: " ".into(),
            format: yamp_proto::LyricsFormat::Plain,
        });
        assert_eq!(
            app.logs.texts(),
            [
                "skip \"song 1\"",
                "playing \"song 2\"",
                "paused \"song 2\"",
                "resumed \"song 2\"",
                "stopped",
                "playing \"song 2\"",
                "tags: add `live` to \"song 2\"",
                "tags: remove `live` from song #9",
                "lyrics: saved for \"song 2\"",
                "lyrics: cleared for \"song 2\"",
            ]
        );
    }

    #[tokio::test]
    async fn quit_dialog_is_drawn_centred() {
        let (client, _rx) = Client::spawn("ws://127.0.0.1:1/ws".into());
        let mut app = App::new(client, None);
        app.store.conn = Conn::Connected;
        app.on_key(key(KeyCode::Char('q')));
        let r = rows(&render(&app, 60, 20));
        let (y, line) = row_with(&r, "Stop the daemon too? [y/N]").unwrap();
        assert!(r[y - 1].contains(" Quit "), "{}", r[y - 1]);
        assert!(r[y + 1].contains("Esc don't quit"), "{}", r[y + 1]);
        assert!((8..=11).contains(&y), "centred: {y}");
        let x = col(line, "Stop");
        assert!((15..=20).contains(&x), "centred: {x}");
        app.on_key(key(KeyCode::Char('y')));
        let r = rows(&render(&app, 60, 20));
        assert!(row_with(&r, "stopping the daemon…").is_some());
    }

    #[tokio::test]
    async fn key_bar_clicks_press_keys() {
        let (mut app, _rx) = owning_app();
        app.store.status = Some(playing_status(yamp_proto::PlaybackState::Stopped, false));
        app.store.queue = yamp_proto::Queue {
            current: Some(0),
            songs: vec![song(1), song(2)],
        };
        app.queue_view.sync(&app.store.queue);
        let r = rows(&render(&app, 100, 30));
        let bar = r.last().unwrap();
        assert!(
            bar.starts_with(" ⏎ play  Del remove  A-↑ A-↓ move"),
            "{bar}"
        );
        let y = (r.len() - 1) as u16;
        // A key token presses that key; a label presses the entry's first key.
        app.on_term(click(col(bar, "Del"), y));
        assert_eq!(app.logs.texts().last(), Some(&"queue: remove \"song 1\""));
        app.on_term(click(col(bar, "A-↓"), y));
        assert_eq!(
            app.logs.texts().last(),
            Some(&"queue: move \"song 1\" to #2")
        );
        app.on_term(click(col(bar, "mark"), y));
        assert_eq!(app.queue_view.pane.marked(), [1]);
        app.on_term(click(col(bar, "? help"), y));
        assert!(app.help);
        // A popup's keys replace the pane's, on the popup's layer.
        app.help = false;
        app.open_song(1);
        app.song.set_detail(detail(1));
        let r = rows(&render(&app, 100, 30));
        let bar = r.last().unwrap();
        assert!(bar.starts_with(" ⏎ play  t d tag +/-"), "{bar}");
        app.on_term(click(col(bar, "close"), y));
        assert!(app.modals.is_empty());
    }

    #[tokio::test]
    async fn logs_notices_queue_edits_and_connection_changes() {
        let (mut app, _rx) = owning_app();
        app.error("boom".into());
        app.command(Method::QueueClear {});
        app.command(Method::Next {});
        app.command(Method::QueueRemove {
            index: Some(2),
            indices: None,
        });
        let gone = || ClientMsg::Disconnected {
            error: "refused".into(),
            retry_in: Duration::from_secs(1),
        };
        app.on_client(gone());
        app.on_client(gone());
        app.on_client(ClientMsg::Connected);
        app.on_client(ClientMsg::Event(Event::LibraryChanged {}));
        assert_eq!(
            app.logs.texts(),
            [
                "boom",
                "queue: cleared",
                "queue: remove #3",
                "disconnected: refused",
                "connected",
                "library changed",
            ]
        );
    }

    #[tokio::test]
    async fn hint_context_follows_view_and_filter_row() {
        let (mut app, _rx) = owning_app();
        assert_eq!(app.hint_context(), "Queue");
        app.on_key(alt(KeyCode::Char('2')));
        assert_eq!(app.hint_context(), "Library");
        app.on_key(key(KeyCode::Char('/')));
        assert_eq!(app.hint_context(), "Filter");
    }

    pub(super) fn alt(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::ALT)
    }

    #[tokio::test]
    async fn nav_pane_sections_and_connection_state() {
        let (mut app, _rx) = owning_app();
        let buf = render(&app, 80, 10);
        let r = rows(&buf);
        assert!(r[0].starts_with("╭ yamp "), "{}", r[0]);
        assert_eq!(buf[(2, 0)].fg, ratatui::style::Color::Green);
        assert!(!r[0].contains("retry"), "{}", r[0]);
        assert!(
            r[1].contains(" Now playing │ Library │ Download │ Logs "),
            "{}",
            r[1]
        );
        // The active section is highlighted.
        let x = col(&r[1], "Now playing");
        assert!(
            buf[(x, 1)]
                .modifier
                .contains(ratatui::style::Modifier::REVERSED)
        );
        assert!(
            !buf[(col(&r[1], "Library"), 1)]
                .modifier
                .contains(ratatui::style::Modifier::REVERSED)
        );

        // Alt+N opens a section, Alt+←/→ step (wrapping), even over a popup or prompt.
        app.on_key(alt(KeyCode::Char('3')));
        assert_eq!(app.view, View::Download);
        app.on_key(alt(KeyCode::Right));
        assert_eq!(app.view, View::Logs);
        app.on_key(alt(KeyCode::Right));
        assert_eq!(app.view, View::Settings);
        app.on_key(alt(KeyCode::Right));
        assert_eq!(app.view, View::NowPlaying);
        app.on_key(alt(KeyCode::Left));
        assert_eq!(app.view, View::Settings);
        app.on_key(alt(KeyCode::Char('9')));
        assert_eq!(app.view, View::Settings, "no 9th section");
        app.open_song(1);
        app.on_key(alt(KeyCode::Char('2')));
        assert_eq!((app.view, app.modals.len()), (View::Library, 0));
        app.on_key(key(KeyCode::Char('t')));
        app.on_key(alt(KeyCode::Char('1')));
        assert_eq!(app.view, View::NowPlaying);
        // Plain ←/→ still seek (no song: nothing), they don't switch.
        app.on_key(key(KeyCode::Right));
        assert_eq!(app.view, View::NowPlaying);

        // Disconnected: red title, retry text on the right.
        app.on_client(ClientMsg::Disconnected {
            error: "refused".into(),
            retry_in: Duration::from_millis(1500),
        });
        let buf = render(&app, 80, 10);
        let r = rows(&buf);
        assert!(r[0].contains(" disconnected · retry in 2s ╮"), "{}", r[0]);
        assert_eq!(buf[(2, 0)].fg, ratatui::style::Color::Red);
        app.store.conn = Conn::Connecting;
        let buf = render(&app, 80, 10);
        assert!(rows(&buf)[0].contains(" connecting… ╮"));
        assert_eq!(buf[(2, 0)].fg, ratatui::style::Color::Yellow);
    }

    #[tokio::test]
    async fn animates_only_while_playing_or_paused() {
        use yamp_proto::PlaybackState as S;
        let (mut app, _rx) = owning_app();
        assert!(!app.animating(), "no status yet");
        for (state, on) in [(S::Playing, true), (S::Paused, true), (S::Stopped, false)] {
            app.store.status = Some(yamp_proto::Status {
                state,
                current: None,
                song: None,
                position_ms: 0,
                duration_ms: None,
                volume: 50,
                loop_on: false,
            });
            assert_eq!(app.animating(), on, "{state:?}");
        }
    }

    #[tokio::test]
    async fn quit_asks_an_attached_tui_with_default_keep() {
        let (client, _rx) = Client::spawn("ws://127.0.0.1:1/ws".into());
        let mut app = App::new(client, None);
        app.store.conn = Conn::Connected;
        app.on_key(key(KeyCode::Char('q')));
        assert_eq!(
            (app.quit_prompt, app.quit),
            (QuitPrompt::Asking { owned: false }, false)
        );
        // Enter = keep the daemon: quit without a request.
        app.on_key(key(KeyCode::Enter));
        assert!(app.quit);
        assert!(app.stop_deadline.is_none());

        // `y` stops it.
        let (client, _rx) = Client::spawn("ws://127.0.0.1:1/ws".into());
        let mut app = App::new(client, None);
        app.store.conn = Conn::Connected;
        app.on_key(key(KeyCode::Char('q')));
        app.on_key(key(KeyCode::Char('y')));
        assert_eq!((app.quit_prompt, app.quit), (QuitPrompt::Stopping, false));

        // Disconnected: quit at once.
        let (client, _rx) = Client::spawn("ws://127.0.0.1:1/ws".into());
        let mut app = App::new(client, None);
        app.on_key(key(KeyCode::Char('q')));
        assert!(app.quit);
    }

    #[tokio::test]
    async fn quit_stops_an_owned_daemon_without_asking() {
        let (mut app, _rx) = owning_app();
        app.on_key(key(KeyCode::Char('q')));
        assert_eq!((app.quit_prompt, app.quit), (QuitPrompt::Stopping, false));
        assert!(app.stop_deadline.is_some());
    }

    #[tokio::test]
    async fn stop_sends_shutdown_and_quits_on_reply() {
        let (mut app, mut rx) = owning_app();
        app.on_key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL));
        app.on_key(key(KeyCode::Enter));
        assert_eq!(app.quit_prompt, QuitPrompt::Stopping);
        assert!(app.stop_deadline.is_some());
        assert!(!app.quit);
        loop {
            match rx.recv().await.unwrap() {
                msg @ ClientMsg::Reply { .. } => {
                    assert!(matches!(
                        &msg,
                        ClientMsg::Reply {
                            tag: Tag::Shutdown,
                            ..
                        }
                    ));
                    app.on_client(msg);
                    break;
                }
                _ => continue,
            }
        }
        assert!(app.quit);
    }

    #[tokio::test]
    async fn disconnect_while_asking_hides_the_prompt() {
        let (client, _rx) = Client::spawn("ws://127.0.0.1:1/ws".into());
        let mut app = App::new(client, None);
        app.store.conn = Conn::Connected;
        app.on_key(key(KeyCode::Char('q')));
        app.on_client(ClientMsg::Disconnected {
            error: "gone".into(),
            retry_in: std::time::Duration::from_secs(1),
        });
        assert_eq!(
            (app.quit_prompt, app.owns_daemon),
            (QuitPrompt::Hidden, false)
        );
        // Disconnected: quit without asking.
        app.on_key(key(KeyCode::Char('q')));
        assert!(app.quit);
    }

    pub(super) fn song(id: i64) -> yamp_proto::Song {
        yamp_proto::Song {
            id,
            path: format!("{id}.mp3"),
            title: format!("song {id}"),
            artist: None,
            album: None,
            duration_ms: None,
            year: None,
            genre: None,
            missing: false,
            play_count: 0,
            last_played: None,
            tags: vec!["live".into()],
        }
    }

    pub(super) fn detail(id: i64) -> yamp_proto::SongDetail {
        yamp_proto::SongDetail {
            song: song(id),
            lyrics: None,
        }
    }

    #[tokio::test]
    async fn song_modal_opens_from_each_view_and_esc_closes() {
        let (mut app, _rx) = owning_app();
        // Now playing: the queue cursor's entry.
        app.store.queue = yamp_proto::Queue {
            current: Some(0),
            songs: vec![song(1), song(2)],
        };
        app.queue_view.sync(&app.store.queue);
        app.on_key(key(KeyCode::Char('i')));
        assert_eq!(
            (app.modals.as_slice(), app.song.id),
            (&[Modal::Song][..], Some(1))
        );
        assert!(app.sync_views(), "the detail is fetched");
        assert!(app.song.loading);
        app.on_key(key(KeyCode::Esc));
        assert!(app.modals.is_empty());
        assert_eq!(app.view, View::NowPlaying);

        // Library: the selected row.
        app.on_key(alt(KeyCode::Char('2')));
        app.library.set_songs(vec![song(5)]);
        app.on_key(key(KeyCode::Char('i')));
        assert_eq!((app.modals.len(), app.song.id), (1, Some(5)));
        app.on_key(key(KeyCode::Esc));
        assert_eq!((app.modals.len(), app.view), (0, View::Library));

        // Download: a job finished while connected.
        app.on_key(alt(KeyCode::Right));
        assert_eq!(app.view, View::Download);
        let job = yamp_proto::DownloadJob {
            id: 1,
            provider: "ytdlp".into(),
            track: yamp_proto::RemoteTrack {
                id: "x".into(),
                title: "x".into(),
                uploader: None,
                duration_ms: None,
                url: None,
            },
            state: yamp_proto::DownloadState::Done,
            progress: Default::default(),
            path: None,
            error: None,
            needs: None,
        };
        app.store.set_downloads(vec![job.clone()]);
        app.store.apply(Event::DownloadFinished {
            job: Box::new(job),
            song: Some(song(9)),
        });
        app.downloads.sync(&app.store);
        app.on_key(key(KeyCode::Tab));
        app.on_key(key(KeyCode::Char('i')));
        assert_eq!((app.modals.len(), app.song.id), (1, Some(9)));
        assert_eq!(app.hint_context(), "Song");
        // Switching views closes the modal.
        app.on_key(alt(KeyCode::Right));
        assert_eq!((app.modals.len(), app.view), (0, View::Logs));
    }

    #[tokio::test]
    async fn modal_gets_keys_before_the_view_and_global_map() {
        let (mut app, _rx) = owning_app();
        app.view = View::Library;
        app.library.set_songs(vec![song(1), song(2)]);
        app.on_key(key(KeyCode::Char('i')));
        app.song.set_detail(detail(1));
        // `↓` moves the tag selection, not the library row.
        app.on_key(key(KeyCode::Down));
        assert_eq!(app.library.song().map(|s| s.id), Some(1));
        // The tag prompt takes every key, including `q` and `Esc`.
        app.on_key(key(KeyCode::Char('t')));
        assert_eq!(app.hint_context(), "Prompts");
        app.on_key(key(KeyCode::Char('q')));
        assert!(!app.quit);
        app.on_key(key(KeyCode::Esc));
        assert_eq!(app.modals.len(), 1, "Esc closed the prompt, not the modal");
        // Keys the modal ignores reach the global map.
        app.on_key(key(KeyCode::Char('?')));
        assert!(app.help);
        app.on_key(key(KeyCode::Char('x')));
        app.on_key(key(KeyCode::Esc));
        assert!(app.modals.is_empty());

        let mut t = ratatui::Terminal::new(ratatui::backend::TestBackend::new(60, 12)).unwrap();
        app.store.status = Some(yamp_proto::Status {
            state: yamp_proto::PlaybackState::Stopped,
            current: None,
            song: None,
            position_ms: 0,
            duration_ms: None,
            volume: 50,
            loop_on: false,
        });
        app.on_key(key(KeyCode::Char('i')));
        t.draw(|f| views::draw(f, &app)).unwrap();
        let buf = t.backend().buffer();
        let row: String = (0..60).map(|x| buf[(x, 4)].symbol()).collect();
        assert!(row.contains("Song (Esc closes)"), "{row}");
    }

    #[tokio::test]
    async fn now_playing_animates_while_playing() {
        let (mut app, _rx) = owning_app();
        let song = yamp_proto::Song {
            id: 1,
            path: "a.mp3".into(),
            title: "A rather long song title that cannot fit".into(),
            artist: Some("Artist".into()),
            album: None,
            duration_ms: Some(10_000),
            year: None,
            genre: None,
            missing: false,
            play_count: 0,
            last_played: None,
            tags: vec![],
        };
        app.store.status = Some(yamp_proto::Status {
            state: yamp_proto::PlaybackState::Playing,
            current: Some(0),
            song: Some(song),
            position_ms: 0,
            duration_ms: Some(10_000),
            volume: 50,
            loop_on: false,
        });
        app.store.position_at = Some(app.started);
        let render = |app: &App| {
            let mut t = ratatui::Terminal::new(ratatui::backend::TestBackend::new(50, 10)).unwrap();
            t.draw(|f| views::draw(f, app)).unwrap();
            let buf = t.backend().buffer().clone();
            (0..10)
                .map(|y| (0..50).map(|x| buf[(x, y)].symbol()).collect::<String>())
                .collect::<Vec<_>>()
        };
        app.now = app.started;
        let a = render(&app);
        assert!(a[1].contains("Now playing ♪"), "{}", a[1]);
        assert!(a[4].contains("A rather long"), "{}", a[4]);
        assert!(a[6].contains("0:00 / 0:10"), "{}", a[6]);
        app.now = app.started + Duration::from_millis(5000);
        let b = render(&app);
        // The title scrolled, the equalizer moved, the position advanced.
        assert!(!b[4].contains("A rather long"), "{}", b[4]);
        let tail = |s: &str| s.chars().rev().take(15).collect::<String>();
        assert_ne!(tail(&a[4]), tail(&b[4]));
        assert!(b[6].contains("0:05 / 0:10"), "{}", b[6]);
    }

    pub(super) fn render(app: &App, w: u16, h: u16) -> ratatui::buffer::Buffer {
        let mut t = ratatui::Terminal::new(ratatui::backend::TestBackend::new(w, h)).unwrap();
        t.draw(|f| views::draw(f, app)).unwrap();
        t.backend().buffer().clone()
    }

    pub(super) fn rows(buf: &ratatui::buffer::Buffer) -> Vec<String> {
        let a = buf.area;
        (0..a.height)
            .map(|y| (0..a.width).map(|x| buf[(x, y)].symbol()).collect())
            .collect()
    }

    pub(super) fn playing_status(
        state: yamp_proto::PlaybackState,
        loop_on: bool,
    ) -> yamp_proto::Status {
        yamp_proto::Status {
            state,
            current: Some(0),
            song: Some(song(1)),
            position_ms: 0,
            duration_ms: Some(10_000),
            volume: 65,
            loop_on,
        }
    }

    #[tokio::test]
    async fn small_equalizer_draws_the_live_spectrum() {
        use yamp_proto::PlaybackState as S;
        let (mut app, _rx) = owning_app();
        app.store.status = Some(playing_status(S::Playing, false));
        app.now = app.started;
        // The equalizer: rows 5-6 of the panel (columns 54-77 at 80 wide).
        let eq = |app: &App| -> Vec<String> {
            let r = rows(&render(app, 80, 24));
            r[5..7]
                .iter()
                .map(|l| l.chars().skip(54).take(24).collect())
                .collect()
        };
        let full = "⣿".repeat(24);
        // No frame yet: empty bars.
        assert_eq!(eq(&app), [" ".repeat(24), " ".repeat(24)]);
        app.store.spectrum.push(&[255; 64], app.now);
        assert_eq!(eq(&app), [full.clone(), full.clone()]);
        // Frames stopped coming: back to flat on the frame tick.
        app.now += crate::state::SPECTRUM_STALE;
        assert_eq!(eq(&app)[1], " ".repeat(24));
        // An older daemon: the fake animation instead.
        app.store.spectrum.push(&[255; 64], app.now);
        app.store.spectrum.unsupported = true;
        let fake = eq(&app);
        assert_ne!(fake, [full.clone(), full]);
        assert!(!fake[1].contains(' '), "{fake:?}");
    }

    #[tokio::test]
    async fn boombox_holds_keys_by_state() {
        use yamp_proto::PlaybackState as S;
        let (mut app, _rx) = owning_app();
        app.store.status = Some(playing_status(S::Playing, true));
        app.store.position_at = Some(app.started);
        app.now = app.started;
        let buf = render(&app, 80, 24);
        let r = rows(&buf);
        // Box: rows 3-13 (under the nav pane); keys on rows 10-12.
        assert!(r[3].contains("Now playing"), "{}", r[3]);
        assert!(r[5].contains("song 1"), "{}", r[5]);
        assert!(r[8].contains("0:00 / 0:10"), "{}", r[8]);
        assert!(r[8].contains("VOL ■■■■■■■■■■■■■□□□□□□□"), "{}", r[8]);
        assert!(r[9].contains("65%"), "{}", r[9]);
        for label in ["─ p ─", "─ s ─", "─space─", "─ n ─", "─ L ─"] {
            assert!(r[12].contains(label), "{label}: {}", r[12]);
        }
        assert!(r[14].contains("Queue"), "{}", r[14]);
        let face = |sym: &str| {
            let x = r[11].chars().position(|c| c.to_string() == sym).unwrap() as u16;
            buf[(x, 11)].bg
        };
        // Playing + loop: ▶ and ↻ pressed, the rest raised.
        assert_eq!(face("▶"), ratatui::style::Color::Green);
        assert_eq!(face("↻"), ratatui::style::Color::Cyan);
        assert_eq!(face("⏸"), ratatui::style::Color::Reset);
        assert_eq!(face("⏭"), ratatui::style::Color::Reset);

        app.store.status = Some(playing_status(S::Paused, false));
        let buf = render(&app, 80, 24);
        let r = rows(&buf);
        let face = |sym: &str| {
            let x = r[11].chars().position(|c| c.to_string() == sym).unwrap() as u16;
            buf[(x, 11)].bg
        };
        assert_eq!(face("▶"), ratatui::style::Color::Reset);
        assert_eq!(face("⏸"), ratatui::style::Color::Yellow);
        assert_eq!(face("↻"), ratatui::style::Color::Reset);
    }

    #[tokio::test]
    async fn keys_flash_briefly() {
        use yamp_proto::PlaybackState as S;
        let (mut app, _rx) = owning_app();
        app.store.status = Some(playing_status(S::Stopped, false));
        app.on_key(key(KeyCode::Char('n')));
        let (b, at) = app.flash.unwrap();
        assert_eq!(b, Button::Next);
        app.now = at;
        assert!(app.flashing(Button::Next) && !app.flashing(Button::Prev));
        assert!(app.animating(), "a pending flash needs frames");
        app.now = at + FLASH;
        assert!(!app.flashing(Button::Next));
        assert!(!app.animating(), "stopped, flash over");
        // Space flashes the key it switches to.
        app.on_key(key(KeyCode::Char(' ')));
        assert_eq!(app.flash.unwrap().0, Button::Play);
        app.store.status = Some(playing_status(S::Playing, false));
        app.on_key(key(KeyCode::Char(' ')));
        assert_eq!(app.flash.unwrap().0, Button::Pause);
    }

    #[tokio::test]
    async fn short_terminal_gets_one_line_buttons() {
        use yamp_proto::PlaybackState as S;
        let (mut app, _rx) = owning_app();
        app.store.status = Some(playing_status(S::Playing, false));
        let r = rows(&render(&app, 80, 20));
        assert!(
            r[7].contains(" ⏮ p   ⏹ s   ▶ ␣   ⏸ ␣   ⏭ n   ↻ L "),
            "{}",
            r[7]
        );
        assert!(r[7].contains("vol  65%"), "{}", r[7]);
        assert!(r[9].contains("Queue"), "{}", r[9]);
    }

    fn click(x: u16, y: u16) -> TermEvent {
        TermEvent::Mouse(crossterm::event::MouseEvent {
            kind: crossterm::event::MouseEventKind::Down(crossterm::event::MouseButton::Left),
            column: x,
            row: y,
            modifiers: KeyModifiers::NONE,
        })
    }

    /// Column of the first `needle` in `row`.
    fn col(row: &str, needle: &str) -> u16 {
        let byte = row
            .find(needle)
            .unwrap_or_else(|| panic!("{needle} in {row}"));
        ratatui::text::Span::raw(&row[..byte]).width() as u16
    }

    #[tokio::test]
    async fn library_section_has_mini_player_library_and_queue() {
        use yamp_proto::PlaybackState as S;
        let (mut app, _rx) = owning_app();
        app.store.status = Some(playing_status(S::Playing, false));
        app.store.position_at = Some(app.started);
        app.now = app.started;
        app.store.queue = yamp_proto::Queue {
            current: Some(0),
            songs: vec![song(1), song(2)],
        };
        app.queue_view.sync(&app.store.queue);
        app.switch_view(View::Library);
        app.library.set_songs(vec![song(7)]);
        assert_eq!(app.pane(), Pane::Library, "default focus");
        // Wide: one mini player row, then library and queue side by side.
        let r = rows(&render(&app, 120, 20));
        assert!(
            r[3].contains("song 1") && r[3].contains("vol  65%"),
            "{r:?}"
        );
        assert!(r[3].contains("●") && r[3].contains("0:00 / 0:10"), "{r:?}");
        assert!(
            r[4].contains("Library (1)") && r[4].contains("Queue (2)"),
            "{r:?}"
        );
        // The transport symbols are buttons.
        assert!(app.on_term(click(col(&r[3], "⏭"), 3)));
        assert_eq!(app.flash.unwrap().0, Button::Next);
        // `Tab` focuses the queue: its keys work here too.
        app.on_key(key(KeyCode::Tab));
        assert_eq!(app.pane(), Pane::Queue);
        assert_eq!(app.hint_context(), "Queue");
        app.on_key(alt(KeyCode::Down));
        assert!(
            app.logs
                .texts()
                .iter()
                .any(|t| t.starts_with("queue: move")),
            "{:?}",
            app.logs.texts()
        );
        // A click in the library pane focuses it again.
        let (y, l) = row_with(&r, "song 7").unwrap();
        app.on_term(click(col(l, "song 7"), y as u16));
        assert_eq!(app.pane(), Pane::Library);
        // Narrow: stacked, library on top.
        let r = rows(&render(&app, 90, 30));
        let (ly, _) = row_with(&r, "Library (1)").unwrap();
        let (qy, _) = row_with(&r, "Queue (2)").unwrap();
        assert!(ly < qy, "{r:?}");
    }

    #[tokio::test]
    async fn clicks_hit_what_was_drawn() {
        use yamp_proto::PlaybackState as S;
        let (mut app, _rx) = owning_app();
        app.store.status = Some(playing_status(S::Playing, false));
        app.store.position_at = Some(app.started);
        app.now = app.started;
        let r = rows(&render(&app, 80, 24));

        assert!(app.on_term(click(col(&r[11], "⏭"), 11)));
        assert_eq!(app.flash.unwrap().0, Button::Next);
        // ▶ while playing: nothing.
        assert!(!app.on_term(click(col(&r[11], "▶"), 11)));
        // The 4th volume segment = 20 %; `+` = +5.
        let seg = col(&r[8], "VOL ") + 4 + 3;
        app.on_term(click(seg, 8));
        assert_eq!(app.store.status.as_ref().unwrap().volume, 20);
        app.on_term(click(col(&r[9], "+"), 9));
        assert_eq!(app.store.status.as_ref().unwrap().volume, 25);
        // The middle of the progress bar: about half of 10 s.
        let bar = col(&r[8], "●");
        let end = col(&r[8], " 0:00 /");
        app.on_term(click(bar + (end - bar) / 2, 8));
        let pos = app.store.status.as_ref().unwrap().position_ms;
        assert!((4_500..=5_500).contains(&pos), "{pos}");
        // Nav pane button.
        app.on_term(click(col(&r[1], "Logs"), 1));
        assert_eq!(app.view, View::Logs);
        // Under the help overlay, clicks are ignored.
        app.view = View::NowPlaying;
        render(&app, 80, 24);
        app.help = true;
        assert!(!app.on_term(click(col(&r[1], "Library"), 1)));
        assert_eq!(app.view, View::NowPlaying);

        // Compact buttons are clickable too.
        app.help = false;
        app.flash = None;
        let r = rows(&render(&app, 80, 20));
        app.on_term(click(col(&r[7], "⏮"), 7));
        assert_eq!(app.flash.unwrap().0, Button::Prev);
    }

    fn wheel(down: bool, x: u16, y: u16) -> TermEvent {
        use crossterm::event::MouseEventKind as K;
        TermEvent::Mouse(crossterm::event::MouseEvent {
            kind: if down { K::ScrollDown } else { K::ScrollUp },
            column: x,
            row: y,
            modifiers: KeyModifiers::NONE,
        })
    }

    #[tokio::test]
    async fn mouse_on_the_queue() {
        use yamp_proto::PlaybackState as S;
        let (mut app, _rx) = owning_app();
        app.store.status = Some(playing_status(S::Playing, false));
        app.store.queue = yamp_proto::Queue {
            current: Some(0),
            songs: (1..=5).map(song).collect(),
        };
        app.queue_view.sync(&app.store.queue);
        let r = rows(&render(&app, 80, 30));
        let (y, line) = row_with(&r, "song 3").unwrap();
        let x = col(line, "song 3");
        assert!(app.on_term(click(x, y as u16)));
        assert_eq!(app.queue_view.cursor(), Some(2));
        // Wheel: 3 rows per notch, clamped like the keys.
        app.on_term(wheel(true, x, y as u16));
        assert_eq!(app.queue_view.cursor(), Some(4));
        app.on_term(wheel(false, x, y as u16));
        assert_eq!(app.queue_view.cursor(), Some(1));
        // Double-click = `Enter` = jump (logged as a command error: no daemon).
        render(&app, 80, 30);
        app.on_term(click(x, y as u16));
        app.on_term(click(x, y as u16));
        assert_eq!(app.queue_view.cursor(), Some(2));
        // Under a popup the queue doesn't react.
        app.modals.push(Modal::Song);
        render(&app, 80, 30);
        let (y1, l1) = row_with(&r, "song 1").unwrap();
        assert!(!app.on_term(click(col(l1, "song 1"), y1 as u16)));
        assert_eq!(app.queue_view.cursor(), Some(2));
    }

    #[tokio::test]
    async fn mouse_on_library_and_logs() {
        let (mut app, _rx) = owning_app();
        app.store.status = Some(playing_status(yamp_proto::PlaybackState::Stopped, false));
        app.switch_view(View::Library);
        app.library.set_songs((1..=4).map(song).collect());
        let r = rows(&render(&app, 100, 30));
        let (y, line) = row_with(&r, "song 4").unwrap();
        let x = col(line, "song 4");
        app.on_term(click(x, y as u16));
        assert_eq!(app.library.pane.selected_item(), Some(3));
        // The header row is not a song.
        let (hy, hl) = row_with(&r, "Title").unwrap();
        app.on_term(click(col(hl, "Title"), hy as u16));
        assert_eq!(app.library.pane.selected_item(), Some(3));
        // Double-click on song 2 = enqueue now.
        let (y2, l2) = row_with(&r, "song 2").unwrap();
        app.on_term(click(col(l2, "song 2"), y2 as u16));
        app.on_term(click(col(l2, "song 2"), y2 as u16));
        assert_eq!(app.library.pane.selected_item(), Some(1));
        assert!(
            app.logs.texts().iter().any(|t| t.starts_with("queue: add")),
            "{:?}",
            app.logs.texts()
        );
        // The wheel moves the cursor.
        app.on_term(wheel(true, x, y as u16));
        assert_eq!(app.library.pane.selected_item(), Some(3));
        app.on_term(wheel(false, x, y as u16));
        assert_eq!(app.library.pane.selected_item(), Some(0));

        // Logs: the wheel moves the cursor back, a click selects, the filter row takes `/`.
        app.switch_view(View::Logs);
        for i in 0..60 {
            app.logs
                .push(crate::notice::Level::Info, format!("entry {i}"));
        }
        let r = rows(&render(&app, 80, 20));
        assert!(row_with(&r, "scrolled").is_none());
        let (ly, ll) = row_with(&r, "entry 59").unwrap();
        app.on_term(wheel(false, col(ll, "entry 59"), ly as u16));
        let r = rows(&render(&app, 80, 20));
        assert!(row_with(&r, "scrolled").is_some());
        let selected = |app: &App| app.logs.pane.selected_item();
        let n = app.logs.texts().len();
        assert_eq!(selected(&app), Some(n - 4), "entry 56");
        let (y58, l58) = row_with(&r, "entry 58").unwrap();
        app.on_term(click(col(l58, "entry 58"), y58 as u16));
        assert_eq!(selected(&app), Some(n - 2));
        let (fy, fl) = row_with(&r, "/ filter").unwrap();
        app.on_term(click(col(fl, "filter"), fy as u16));
        assert!(app.logs.pane.on_filter());
        assert_eq!(app.hint_context(), "Filter");
        // Typed keys go to the query, not the global map (`n` = next, `q` = quit).
        app.on_key(key(KeyCode::Char('q')));
        app.on_key(key(KeyCode::Char('n')));
        assert_eq!(app.logs.pane.query(), "qn");
        assert!(!app.quit && app.quit_prompt == QuitPrompt::Hidden);
    }

    pub(super) fn remote(id: &str) -> yamp_proto::RemoteTrack {
        yamp_proto::RemoteTrack {
            id: id.into(),
            title: id.into(),
            uploader: None,
            duration_ms: None,
            url: None,
        }
    }

    #[tokio::test]
    async fn mouse_in_popups() {
        let (mut app, _rx) = owning_app();
        app.store.status = Some(playing_status(yamp_proto::PlaybackState::Stopped, false));
        app.view = View::Download;
        app.search.query = "x".into();
        app.search.remote_provider = "ytdlp".into();
        app.search
            .set_remote(vec![remote("r-one"), remote("r-two")]);
        let r = rows(&render(&app, 100, 30));
        let (y2, l) = row_with(&r, "r-two").unwrap();
        app.on_term(click(col(l, "r-two"), y2 as u16));
        assert_eq!(app.search.pane.selected_item(), Some(1));
        assert_eq!(app.pane(), Pane::Search);
        let (y, l) = row_with(&r, "r-one").unwrap();
        app.on_term(click(col(l, "r-one"), y as u16));
        assert_eq!(app.search.pane.selected_item(), Some(0));
        app.on_term(click(col(l, "r-one"), y as u16));
        assert!(
            app.logs
                .texts()
                .iter()
                .any(|t| t.starts_with("download: request ytdlp:r-one")),
            "double-click = Enter"
        );

        // The song popup on top: only its areas react.
        let mut d = detail(1);
        d.song.tags = vec!["a".into(), "b".into(), "c".into()];
        d.lyrics = Some(yamp_proto::Lyrics {
            text: (1..=40).map(|i| format!("line {i}\n")).collect(),
            format: yamp_proto::LyricsFormat::Plain,
            source: yamp_proto::LyricsSource::User,
            needs_sync: false,
        });
        app.song.set_detail(d);
        app.modals.push(Modal::Song);
        let logged = app.logs.texts().len();
        let r = rows(&render(&app, 100, 30));
        let (ty, tl) = row_with(&r, " c ").unwrap();
        let tx = col(tl, " c ") + 1;
        app.on_term(click(tx, ty as u16));
        assert_eq!(app.song.selected_tag, 2);
        // Double-click on a tag doesn't play the song.
        app.on_term(click(tx, ty as u16));
        assert_eq!(app.logs.texts().len(), logged);
        app.on_term(wheel(false, tx, ty as u16));
        assert_eq!(app.song.selected_tag, 0);
        let (ly, ll) = row_with(&r, "line 1 ").unwrap();
        app.on_term(wheel(true, col(ll, "line 1 "), ly as u16));
        assert_eq!(app.song.scroll, 3);
        // The search hits under it don't react.
        app.on_term(click(0, y2 as u16));
        assert_eq!(app.search.pane.selected_item(), Some(0));
    }

    pub(super) fn ctrl(c: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL)
    }

    fn titled(id: i64, title: &str) -> yamp_proto::Song {
        yamp_proto::Song {
            title: title.into(),
            ..song(id)
        }
    }

    fn songs_page(songs: Vec<yamp_proto::Song>, total: u64) -> Reply {
        Ok(serde_json::to_value(yamp_proto::SongPage { songs, total }).unwrap())
    }

    #[tokio::test]
    async fn library_loads_every_page_filters_and_reloads() {
        let (mut app, _rx) = owning_app();
        app.store.status = Some(playing_status(yamp_proto::PlaybackState::Stopped, false));
        app.switch_view(View::Library);
        // Showing it starts a load; pages chain until `total`.
        assert!(app.sync_views());
        let generation = app.library.generation;
        assert!(app.library.loading);
        assert!(!app.sync_views(), "no second load while fresh");
        app.on_reply(
            Tag::LibraryPage(generation - 1, 0),
            songs_page(vec![titled(9, "stale")], 1),
        );
        assert!(app.library.songs.is_empty(), "stale page dropped");
        app.on_reply(
            Tag::LibraryPage(generation, 0),
            songs_page(vec![titled(1, "Alpha"), titled(2, "Beta")], 3),
        );
        assert!(app.library.loading);
        let r = rows(&render(&app, 100, 30));
        assert!(r.iter().any(|l| l.contains("loading 2/3")), "{r:?}");
        app.on_reply(
            Tag::LibraryPage(generation, 2),
            songs_page(vec![titled(3, "Gamma")], 3),
        );
        assert!(!app.library.loading);
        // `/` then letters go to the filter, not the global keymap.
        app.on_key(key(KeyCode::Char('/')));
        for c in "gam".chars() {
            app.on_key(key(KeyCode::Char(c)));
        }
        assert_eq!(app.library.pane.query(), "gam");
        app.on_key(key(KeyCode::Enter));
        assert_eq!(app.library.song().map(|s| s.id), Some(3));
        app.on_key(key(KeyCode::Char('A')));
        assert!(
            app.logs.texts().contains(&"queue: add 1 song(s) next"),
            "{:?}",
            app.logs.texts()
        );
        // A library change reloads; the old songs and the query stay meanwhile.
        app.store.apply(Event::LibraryChanged {});
        assert!(app.sync_views());
        assert!(app.library.generation > generation);
        assert_eq!(app.library.songs.len(), 3);
        // A daemon-side filter change reloads at once.
        let generation = app.library.generation;
        app.on_key(key(KeyCode::Char('u')));
        assert!(app.library.generation > generation);
        let Method::Songs { played, .. } = app.library.page_method(0) else {
            unreachable!()
        };
        assert_eq!(played, Some(false));
    }

    fn page(songs: Vec<yamp_proto::Song>) -> Reply {
        let total = songs.len() as u64;
        Ok(serde_json::to_value(yamp_proto::SongPage { songs, total }).unwrap())
    }

    fn ytdlp_status(json: serde_json::Value) -> ClientMsg<Tag> {
        ClientMsg::Event(Event::ProviderChanged(Box::new(
            serde_json::from_value(json).unwrap(),
        )))
    }

    fn sent(rx: &mut UnboundedReceiver<(Method, Tag)>) -> Vec<Method> {
        std::iter::from_fn(|| rx.try_recv().ok())
            .map(|(m, _)| m)
            .collect()
    }

    /// Spec 026 WMD9: a search with yt-dlp missing asks first; the install retries it once.
    #[tokio::test]
    async fn missing_ytdlp_opens_the_dependency_modal() {
        let (client, mut rx) = Client::capture();
        let mut app = App::new(client, None);
        app.store.conn = Conn::Connected;
        app.store.status = Some(playing_status(yamp_proto::PlaybackState::Stopped, false));
        app.switch_view(View::Download);
        app.on_reply(
            Tag::Providers,
            Ok(serde_json::json!([
                {"name": "ytdlp", "available": false, "installable": ["ytdlp"]}
            ])),
        );
        for c in "lofi".chars() {
            app.on_key(key(KeyCode::Char(c)));
        }
        sent(&mut rx);
        app.on_key(key(KeyCode::Enter));
        assert!(sent(&mut rx).is_empty(), "no search without yt-dlp");
        assert_eq!(app.path().target(), LayerId::Overlay(Overlay::Dependency));
        let screen = rows(&render(&app, 100, 30)).join("\n");
        assert!(screen.contains("yt-dlp is not installed"), "{screen}");
        // Other keys are blocked.
        assert!(!app.on_key(key(KeyCode::Char('q'))));
        assert!(!app.quit_prompt.shown());

        // Esc: closed, nothing sent, a notice.
        app.on_key(key(KeyCode::Esc));
        assert!(app.dependency.is_none());
        assert!(sent(&mut rx).is_empty());
        assert_eq!(app.notice.as_ref().unwrap().text, "yt-dlp not installed");

        // Download → providers.install; progress shows; Esc while running cancels.
        app.on_key(key(KeyCode::Char('/')));
        app.on_key(key(KeyCode::Enter));
        app.on_key(key(KeyCode::Enter));
        assert_eq!(
            sent(&mut rx),
            [Method::ProviderInstall {
                name: "ytdlp".into(),
                component: "ytdlp".into()
            }]
        );
        app.on_client(ytdlp_status(serde_json::json!({
            "name": "ytdlp", "available": false, "installable": ["ytdlp"],
            "install": {"component": "ytdlp", "running": true, "error": null,
                "progress": {"percent": 42.0, "downloaded_bytes": null, "total_bytes": null,
                    "speed_bps": null, "eta_secs": null}}
        })));
        let screen = rows(&render(&app, 100, 30)).join("\n");
        assert!(screen.contains("yt-dlp 42%"), "{screen}");
        // `⏎` doesn't start a second install.
        app.on_key(key(KeyCode::Enter));
        assert!(sent(&mut rx).is_empty());
        app.on_key(key(KeyCode::Esc));
        assert_eq!(
            sent(&mut rx),
            [Method::ProviderInstallCancel {
                name: "ytdlp".into()
            }]
        );
        assert!(app.dependency.is_none());
        // The cancel's own status is no error toast.
        app.on_client(ytdlp_status(serde_json::json!({
            "name": "ytdlp", "available": false, "installable": ["ytdlp"],
            "install": {"component": "ytdlp", "running": false, "error": "cancelled",
                "progress": {"percent": null, "downloaded_bytes": null, "total_bytes": null,
                    "speed_bps": null, "eta_secs": null}}
        })));
        assert_eq!(app.notice.as_ref().unwrap().text, "yt-dlp not installed");

        // A failed install shows in the modal (no toast); `⏎` retries.
        app.on_key(key(KeyCode::Char('/')));
        app.on_key(key(KeyCode::Enter));
        app.on_key(key(KeyCode::Enter));
        sent(&mut rx);
        app.on_client(ytdlp_status(serde_json::json!({
            "name": "ytdlp", "available": false, "installable": ["ytdlp"],
            "install": {"component": "ytdlp", "running": false, "error": "checksum mismatch",
                "progress": {"percent": null, "downloaded_bytes": null, "total_bytes": null,
                    "speed_bps": null, "eta_secs": null}}
        })));
        assert!(app.dependency.is_some());
        let screen = rows(&render(&app, 100, 30)).join("\n");
        assert!(
            screen.contains("install failed: checksum mismatch"),
            "{screen}"
        );
        app.on_key(key(KeyCode::Enter));
        assert_eq!(sent(&mut rx).len(), 1);

        // Available: the modal closes and the search runs once.
        app.on_client(ytdlp_status(serde_json::json!({
            "name": "ytdlp", "available": true, "source": "managed"
        })));
        assert!(app.dependency.is_none());
        assert_eq!(
            sent(&mut rx),
            [Method::ProviderSearch {
                name: "ytdlp".into(),
                q: "lofi".into(),
                limit: Some(crate::views::download::LIMIT)
            }]
        );
        app.on_client(ytdlp_status(serde_json::json!({
            "name": "ytdlp", "available": true, "source": "managed"
        })));
        assert!(sent(&mut rx).is_empty());
    }

    /// Spec 026 WMD8/WMD9: downloading a track whose last job needs ffmpeg asks first;
    /// the install queues the download once.
    #[tokio::test]
    async fn needs_ffmpeg_opens_the_dependency_modal() {
        let (client, mut rx) = Client::capture();
        let mut app = App::new(client, None);
        app.store.conn = Conn::Connected;
        app.store.status = Some(playing_status(yamp_proto::PlaybackState::Stopped, false));
        app.switch_view(View::Download);
        app.on_reply(
            Tag::Providers,
            Ok(serde_json::json!([
                {"name": "ytdlp", "available": true, "ffmpeg": false, "installable": ["ffmpeg"]}
            ])),
        );
        for c in "lofi".chars() {
            app.on_key(key(KeyCode::Char(c)));
        }
        app.on_key(key(KeyCode::Enter));
        let rem = app.search.generation;
        app.on_reply(
            Tag::FindRemote(rem),
            Ok(serde_json::to_value(vec![remote("a")]).unwrap()),
        );
        sent(&mut rx);
        let add = Method::DownloadAdd {
            provider: "ytdlp".into(),
            id: "a".into(),
            enqueue: Some(EnqueuePosition::End),
        };

        // No failed job: the download goes out as usual.
        app.on_key(key(KeyCode::Char('a')));
        assert_eq!(sent(&mut rx), std::slice::from_ref(&add));
        assert!(app.dependency.is_none());

        // Its job failed for lack of ffmpeg: the modal opens, nothing is sent.
        let mut job: yamp_proto::DownloadJob = serde_json::from_value(serde_json::json!({
            "id": 1, "provider": "ytdlp",
            "track": {"id": "a", "title": "a", "uploader": null, "duration_ms": null,
                "url": null},
            "state": "failed", "progress": {"percent": null, "downloaded_bytes": null,
                "total_bytes": null, "speed_bps": null, "eta_secs": null},
            "path": null, "error": "no m4a format; install ffmpeg", "needs": "ffmpeg"
        }))
        .unwrap();
        app.store.set_downloads(vec![job.clone()]);
        app.on_key(key(KeyCode::Char('a')));
        assert!(sent(&mut rx).is_empty());
        assert_eq!(app.path().target(), LayerId::Overlay(Overlay::Dependency));
        let screen = rows(&render(&app, 100, 30)).join("\n");
        assert!(screen.contains("ffmpeg is not installed"), "{screen}");

        // Esc: closed, not sent.
        app.on_key(key(KeyCode::Esc));
        assert!(app.dependency.is_none());
        assert!(sent(&mut rx).is_empty());
        assert_eq!(app.notice.as_ref().unwrap().text, "ffmpeg not installed");

        // Download: installs; once ffmpeg works the download is queued once.
        app.on_key(key(KeyCode::Char('a')));
        app.on_key(key(KeyCode::Enter));
        assert_eq!(
            sent(&mut rx),
            [Method::ProviderInstall {
                name: "ytdlp".into(),
                component: "ffmpeg".into()
            }]
        );
        let ready = || {
            ytdlp_status(serde_json::json!({
                "name": "ytdlp", "available": true, "ffmpeg": true
            }))
        };
        app.on_client(ready());
        assert!(app.dependency.is_none());
        assert_eq!(sent(&mut rx), std::slice::from_ref(&add));
        app.on_client(ready());
        assert!(sent(&mut rx).is_empty());

        // A newer job for the track wins over the failed one.
        job.id = 2;
        job.state = yamp_proto::DownloadState::Done;
        job.needs = None;
        job.error = None;
        let failed = app.store.downloads[&1].clone();
        app.store.set_downloads(vec![failed, job]);
        app.on_client(ytdlp_status(serde_json::json!({
            "name": "ytdlp", "available": true, "ffmpeg": false, "installable": ["ffmpeg"]
        })));
        app.on_key(key(KeyCode::Char('a')));
        assert_eq!(sent(&mut rx), [add]);
        assert!(app.dependency.is_none());
    }

    #[tokio::test]
    async fn download_search_pane_drops_stale_replies() {
        let (mut app, _rx) = owning_app();
        app.on_key(alt(KeyCode::Char('3')));
        assert_eq!((app.view, app.pane()), (View::Download, Pane::Search));
        assert_eq!(app.hint_context(), "Search field");
        app.sync_views();
        assert_eq!(app.search.providers_for, Some(app.connects));
        app.on_reply(
            Tag::Providers,
            Ok(serde_json::json!([{"name": "ytdlp", "available": true}])),
        );
        // The field takes every printable key (no `n` next track, no `q` quit).
        for c in "nq lofi".chars() {
            app.on_key(key(KeyCode::Char(c)));
        }
        assert!(!app.quit_prompt.shown());
        app.on_key(key(KeyCode::Enter));
        assert_eq!(app.search.query, "nq lofi");
        assert_eq!(app.hint_context(), "Search");
        let rem = app.search.generation;
        assert!(app.search.loading);

        // Replies from an older search are dropped.
        app.on_reply(
            Tag::FindRemote(rem - 1),
            Ok(serde_json::to_value(vec![remote("old")]).unwrap()),
        );
        assert!(app.search.remote.is_empty());
        app.on_reply(
            Tag::FindRemote(rem),
            Ok(serde_json::to_value(vec![remote("a"), remote("b")]).unwrap()),
        );
        assert_eq!(app.search.remote.len(), 2);
        assert_eq!(app.search.pane.selected_item(), Some(0));
        // In-library lookups: only the current generation marks.
        let lk = app.search.lookup_generation;
        app.on_reply(Tag::InLibrary(lk - 1, "a".into()), page(vec![song(5)]));
        app.on_reply(Tag::InLibrary(lk, "b".into()), page(vec![song(6)]));
        app.on_reply(Tag::InLibrary(lk, "a".into()), page(vec![]));
        assert_eq!(
            app.search.in_library,
            std::collections::HashMap::from([("b".to_string(), 6)])
        );
        app.store.status = Some(playing_status(yamp_proto::PlaybackState::Stopped, false));
        let r = rows(&render(&app, 100, 30));
        let b_row = r.iter().find(|l| l.contains(" b ")).unwrap();
        assert!(b_row.contains('✓'), "{b_row}");

        // A library change reruns the lookups, not the search.
        app.on_client(ClientMsg::Event(Event::LibraryChanged {}));
        assert!(app.sync_views());
        assert_eq!(app.search.lookup_generation, lk + 1);
        assert_eq!(app.search.generation, rem);

        // `i` on a marked hit opens the song modal.
        app.on_key(key(KeyCode::Char('G')));
        app.on_key(key(KeyCode::Char('i')));
        assert_eq!(app.modals, [Modal::Song]);
        assert_eq!(app.song.id, Some(6));
        app.on_key(key(KeyCode::Esc));
        // A download request is logged; Tab goes to the jobs.
        app.on_key(key(KeyCode::Up));
        app.on_key(key(KeyCode::Char('a')));
        assert_eq!(
            app.logs.texts().last(),
            Some(&"download: request ytdlp:a, then add it at the end")
        );
        app.on_key(key(KeyCode::Tab));
        assert_eq!(app.pane(), Pane::Jobs);
        // `Ctrl-F` no longer opens a popup.
        app.on_key(ctrl('f'));
        assert!(app.modals.is_empty());
    }

    #[tokio::test]
    async fn metadata_form_in_the_song_modal() {
        let (mut app, _rx) = owning_app();
        app.open_song(1);
        app.song.set_detail(detail(1));
        app.on_key(key(KeyCode::Char('E')));
        assert_eq!(app.hint_context(), "Song form");
        // Every key goes to the form; Esc closes the form, not the modal.
        app.on_key(key(KeyCode::Char('q')));
        assert!(!app.quit);
        app.on_key(key(KeyCode::Esc));
        assert!(app.song.form.is_none());
        assert_eq!(app.modals.len(), 1);

        // An empty title is rejected locally and the form stays open.
        app.on_key(key(KeyCode::Char('E')));
        app.on_key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
        app.on_key(key(KeyCode::Enter));
        assert!(app.song.form.is_some());
        assert_eq!(
            app.notice.as_ref().map(|n| (n.level, n.text.as_str())),
            Some((Level::Error, "the title can't be empty"))
        );
        app.on_key(key(KeyCode::Char('X')));
        app.on_key(key(KeyCode::Enter));
        assert!(app.song.form.is_none());

        // The file couldn't be written: an info warning, also logged.
        let edit = yamp_proto::SongEdit {
            song: song(1),
            file_written: false,
            warning: Some("read-only file".into()),
        };
        app.on_reply(Tag::SongEdit, Ok(serde_json::to_value(edit).unwrap()));
        let text = "saved \"song 1\" in the library only (file not written: read-only file)";
        assert_eq!(
            app.notice.as_ref().map(|n| (n.level, n.text.as_str())),
            Some((Level::Info, text))
        );
        assert_eq!(app.logs.texts().last(), Some(&text));

        // `song_updated` for the open song refetches it.
        app.song.loaded_for = Some((app.store.library_rev, app.connects));
        app.on_client(ClientMsg::Event(Event::SongUpdated(song(1))));
        assert!(app.sync_views());
        assert!(app.song.loading);

        // Play stats reset (spec 010, P7).
        app.on_reply(Tag::PlaysReset, Ok(serde_json::to_value(song(1)).unwrap()));
        assert_eq!(
            app.notice.as_ref().map(|n| (n.level, n.text.as_str())),
            Some((Level::Info, "play stats reset"))
        );
        app.on_reply(
            Tag::PlaysReset,
            Err(yamp_proto::ApiError::new(
                ErrorCode::NotFound,
                "no such song",
            )),
        );
        assert_eq!(
            app.notice.as_ref().map(|n| (n.level, n.text.as_str())),
            Some((Level::Error, "play stats: no such song"))
        );
    }

    // ---- lyrics (spec 005) ----

    pub(super) fn lyrics_detail(id: i64, text: &str, format: yamp_proto::LyricsFormat) -> Reply {
        lyrics_detail_sync(id, text, format, false)
    }

    fn lyrics_detail_sync(
        id: i64,
        text: &str,
        format: yamp_proto::LyricsFormat,
        needs_sync: bool,
    ) -> Reply {
        let mut d = detail(id);
        d.lyrics = Some(yamp_proto::Lyrics {
            text: text.into(),
            format,
            source: yamp_proto::LyricsSource::Lrclib,
            needs_sync,
        });
        Ok(serde_json::to_value(d).unwrap())
    }

    const LRC: &str = "[ti:x]\n[00:01.00]one\n[00:02.00]two\n[00:03.00]three";

    /// Playing song 1 (with `LRC`) at 2.5 s, queue = [song 1].
    fn lyrics_app() -> (App, UnboundedReceiver<ClientMsg<Tag>>) {
        use yamp_proto::PlaybackState as S;
        let (mut app, rx) = owning_app();
        app.store.status = Some(playing_status(S::Playing, false));
        app.store.queue = yamp_proto::Queue {
            current: Some(0),
            songs: vec![song(1)],
        };
        app.store.position_at = Some(app.started);
        app.now = app.started + Duration::from_millis(2500);
        app.on_reply(
            Tag::CurrentLyrics(1),
            lyrics_detail(1, LRC, yamp_proto::LyricsFormat::Lrc),
        );
        (app, rx)
    }

    #[tokio::test]
    async fn current_lyrics_are_fetched_and_follow_the_song() {
        use yamp_proto::LyricsFormat as F;
        let (mut app, _rx) = lyrics_app();
        assert!(matches!(
            &app.store.lyrics.as_ref().unwrap().body,
            LyricsBody::Timed(l) if l.lines().len() == 3
        ));
        // One request per song and connect; `song_updated` for it asks again.
        app.sync_views();
        assert_eq!(app.lyrics_loaded_for, Some((1, app.connects)));
        app.on_client(ClientMsg::Event(Event::SongUpdated(song(2))));
        assert_eq!(app.lyrics_loaded_for, Some((1, app.connects)));
        app.on_client(ClientMsg::Event(Event::SongUpdated(song(1))));
        assert_eq!(app.lyrics_loaded_for, None);
        // Plain lyrics are kept as plain lines (blank ones around trimmed); a stale reply
        // changes nothing; blank lyrics are none.
        app.on_reply(
            Tag::CurrentLyrics(1),
            lyrics_detail(1, "\nwords\n\nmore\n\n", F::Plain),
        );
        assert_eq!(
            app.store.lyrics.as_ref().unwrap().body,
            LyricsBody::Plain(vec!["words".into(), "".into(), "more".into()])
        );
        app.on_reply(Tag::CurrentLyrics(2), lyrics_detail(2, LRC, F::Lrc));
        assert!(matches!(
            app.store.lyrics.as_ref().unwrap().body,
            LyricsBody::Plain(_)
        ));
        app.on_reply(Tag::CurrentLyrics(1), lyrics_detail(1, " \n", F::Plain));
        assert!(app.store.lyrics.is_none());
        app.on_reply(Tag::CurrentLyrics(1), lyrics_detail(1, LRC, F::Lrc));
        assert!(app.store.lyrics.is_some());
        // Another song: cleared at once.
        app.on_client(ClientMsg::Event(Event::TrackChanged {
            index: Some(1),
            song: Some(song(2)),
            duration_ms: None,
        }));
        assert!(app.store.lyrics.is_none());
    }

    fn row_with<'a>(rows: &'a [String], needle: &str) -> Option<(usize, &'a String)> {
        rows.iter().enumerate().find(|(_, r)| r.contains(needle))
    }

    #[tokio::test]
    async fn lyrics_panel_split_beside_the_queue() {
        let (app, _rx) = lyrics_app();
        let buf = render(&app, 90, 30);
        let rows = rows(&buf);
        let (y, title) = row_with(&rows, " Lyrics ").expect("lyrics panel");
        assert!(title.contains("Queue (1)"), "side by side: {title}");
        // `two` (2 s) is current, highlighted, in the middle row of the panel.
        let (ty, line) = row_with(&rows, "two").unwrap();
        let x = line.chars().position(|c| c == 't').unwrap() as u16;
        assert_eq!(buf[(x, ty as u16)].fg, ratatui::style::Color::Yellow);
        let inner_h = rows.len() - 1 - y - 1 - 1; // minus bar, top and bottom border
        assert_eq!(ty, y + 1 + inner_h / 2, "{rows:#?}");
        assert!(rows[ty - 1].contains("one") && rows[ty + 1].contains("three"));
        assert!(!rows.iter().any(|r| r.contains("[ti")));
    }

    #[tokio::test]
    async fn lyrics_panel_stacks_on_narrow_and_hides_on_compact() {
        let (mut app, _rx) = lyrics_app();
        let rows = rows(&render(&app, 70, 30));
        let (ly, lrow) = row_with(&rows, " Lyrics ").expect("lyrics panel");
        let (qy, _) = row_with(&rows, "Queue (1)").unwrap();
        assert!(ly < qy, "lyrics above the queue");
        assert!(!lrow.contains("Queue"));

        // Compact player box: no lyrics.
        let rows = super::tests::rows(&render(&app, 90, 15));
        assert!(row_with(&rows, " Lyrics ").is_none());
        assert!(row_with(&rows, "Queue (1)").is_some());

        // Before the first stamp: first line shown, not highlighted.
        app.now = app.started + Duration::from_millis(500);
        let buf = render(&app, 90, 30);
        let rows = super::tests::rows(&buf);
        let (y, line) = row_with(&rows, "one").unwrap();
        let x = line.chars().position(|c| c == 'o').unwrap() as u16;
        assert_ne!(buf[(x, y as u16)].fg, ratatui::style::Color::Yellow);
    }

    #[tokio::test]
    async fn needs_sync_lyrics_roll_without_highlight() {
        let (mut app, _rx) = lyrics_app();
        app.on_reply(
            Tag::CurrentLyrics(1),
            lyrics_detail_sync(1, LRC, yamp_proto::LyricsFormat::Lrc, true),
        );
        assert!(app.store.lyrics.as_ref().unwrap().needs_sync);
        let buf = render(&app, 90, 30);
        let rows = rows(&buf);
        let (y, title) = row_with(&rows, " Lyrics · needs sync ").expect("flagged panel");
        assert!(title.contains("Queue (1)"));
        // `two` still sits in the middle row, but isn't highlighted.
        let (ty, line) = row_with(&rows, "two").unwrap();
        let x = line.chars().position(|c| c == 't').unwrap() as u16;
        assert_ne!(buf[(x, ty as u16)].fg, ratatui::style::Color::Yellow);
        let inner_h = rows.len() - 1 - y - 1 - 1;
        assert_eq!(ty, y + 1 + inner_h / 2);
    }

    #[tokio::test]
    async fn focus_cycles_panes_routes_keys_and_follows_clicks() {
        use ratatui::style::{Color, Modifier};
        let (mut app, _rx) = lyrics_app();
        app.store.queue.songs = vec![song(1), song(2)];
        app.queue_view.sync(&app.store.queue);
        // Before a draw the layout is unknown (compact): only the queue.
        assert_eq!(app.panes(), [Pane::Queue]);
        let buf = render(&app, 90, 30);
        assert_eq!(app.panes(), [Pane::Lyrics, Pane::Queue]);
        assert_eq!((app.pane(), app.hint_context()), (Pane::Queue, "Queue"));
        // The focused pane's border is bold cyan, the other one dim.
        let r = rows(&buf);
        let (qy, ql) = row_with(&r, "Queue (2)").unwrap();
        let qx = col(ql, "Queue (2)") - 2;
        assert_eq!(buf[(qx, qy as u16)].fg, Color::Cyan);
        assert!(buf[(qx, qy as u16)].modifier.contains(Modifier::BOLD));
        assert!(buf[(0, qy as u16)].modifier.contains(Modifier::DIM));

        // Tab / S-Tab cycle the panes (not the views), wrapping.
        app.on_key(key(KeyCode::Tab));
        assert_eq!((app.view, app.pane()), (View::NowPlaying, Pane::Lyrics));
        assert_eq!(app.hint_context(), "Now playing");
        // Queue keys don't reach the queue now: `Del` does nothing, `↓` doesn't move.
        let logged = app.logs.texts().len();
        app.on_key(key(KeyCode::Delete));
        app.on_key(key(KeyCode::Down));
        assert_eq!(app.logs.texts().len(), logged);
        assert_eq!(app.queue_view.cursor(), Some(0));
        app.on_key(key(KeyCode::BackTab));
        assert_eq!(app.pane(), Pane::Queue);
        // `*` then `Del` clears the queue (D11).
        app.on_key(key(KeyCode::Char('*')));
        app.on_key(key(KeyCode::Delete));
        assert_eq!(app.logs.texts().last(), Some(&"queue: remove 2 entries"));

        // Focus is remembered per view; the lyrics pane gone, the default (queue) takes it.
        app.on_key(key(KeyCode::Tab));
        app.on_key(alt(KeyCode::Char('2')));
        assert_eq!(app.pane(), Pane::Library);
        app.on_key(key(KeyCode::Tab));
        assert_eq!(app.pane(), Pane::Queue);
        app.on_key(key(KeyCode::Tab));
        assert_eq!(app.pane(), Pane::Library, "wraps");
        app.on_key(alt(KeyCode::Char('3')));
        app.on_key(key(KeyCode::Tab));
        assert_eq!(app.pane(), Pane::Jobs, "one pane: stays");
        app.on_key(alt(KeyCode::Char('1')));
        assert_eq!(app.pane(), Pane::Lyrics);
        // The compact layout has no lyrics pane.
        render(&app, 90, 15);
        assert_eq!(app.pane(), Pane::Queue);
        render(&app, 90, 30);
        assert_eq!(app.pane(), Pane::Lyrics, "back when shown again");

        // A popup holds the focus: Tab does nothing, no pane draws focused.
        app.open_song(1);
        app.on_key(key(KeyCode::Tab));
        assert_eq!((app.pane(), app.modals.len()), (Pane::Lyrics, 1));
        assert!(!app.focused(Pane::Lyrics));
        app.modals.clear();

        // A click in a pane focuses it (and still acts on the row under it).
        let r = rows(&render(&app, 90, 30));
        let (y, l) = row_with(&r, "song 2").unwrap();
        assert!(app.on_term(click(col(l, "song 2"), y as u16)));
        assert_eq!(
            (app.pane(), app.queue_view.cursor()),
            (Pane::Queue, Some(1))
        );
        let (ly, ll) = row_with(&r, "three").unwrap();
        assert!(app.on_term(click(col(ll, "three"), ly as u16)));
        assert_eq!(app.pane(), Pane::Lyrics);
    }

    #[tokio::test]
    async fn lyrics_pane_shows_none_or_plain_text_that_scrolls() {
        use yamp_proto::LyricsFormat as F;
        let (mut app, _rx) = lyrics_app();
        // No lyrics: the pane says so, beside the queue.
        app.store.lyrics = None;
        let r = rows(&render(&app, 90, 30));
        let (_, title) = row_with(&r, " Lyrics ").expect("always shown");
        assert!(title.contains("Queue (1)"), "{title}");
        assert!(row_with(&r, "no lyrics").is_some());
        // Plain lyrics: static, from the top.
        let text: Vec<String> = (1..=40).map(|i| format!("line {i}")).collect();
        app.on_reply(
            Tag::CurrentLyrics(1),
            lyrics_detail(1, &text.join("\n"), F::Plain),
        );
        let r = rows(&render(&app, 90, 30));
        assert!(row_with(&r, "line 1 ").is_some(), "{r:#?}");
        let rows_shown = app.lyrics_pane.rows.get();
        assert!(rows_shown > 0 && rows_shown < 40);
        // Focused: the keys scroll it, clamped at the end; g goes back up.
        app.on_key(key(KeyCode::BackTab));
        assert_eq!(app.pane(), Pane::Lyrics);
        app.on_key(key(KeyCode::Down));
        app.on_key(key(KeyCode::PageDown));
        assert_eq!(app.lyrics_pane.scroll, 1 + rows_shown);
        app.on_key(key(KeyCode::Char('G')));
        assert_eq!(app.lyrics_pane.scroll, 40 - rows_shown);
        let r = rows(&render(&app, 90, 30));
        assert!(row_with(&r, "line 40").is_some() && row_with(&r, "line 1 ").is_none());
        app.on_key(key(KeyCode::Char('g')));
        assert_eq!(app.lyrics_pane.scroll, 0);
        // The wheel scrolls it too.
        let r = rows(&render(&app, 90, 30));
        let (y, l) = row_with(&r, "line 2").unwrap();
        app.on_term(wheel(true, col(l, "line 2"), y as u16));
        assert_eq!(app.lyrics_pane.scroll, 3);
        // New lyrics start at the top.
        app.on_reply(Tag::CurrentLyrics(1), lyrics_detail(1, "x", F::Plain));
        assert_eq!(app.lyrics_pane.scroll, 0);
        // Timed lyrics: the keys do nothing here (they fall through to the global map).
        app.on_reply(Tag::CurrentLyrics(1), lyrics_detail(1, LRC, F::Lrc));
        assert!(!app.on_key(key(KeyCode::Char('g'))));
        // `v` / `r` are gone (R1).
        app.on_key(key(KeyCode::Char('v')));
        let r = rows(&render(&app, 90, 30));
        assert!(row_with(&r, "Queue (1)").is_some());
    }

    #[tokio::test]
    async fn settings_load_and_save() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("yamp/tui.toml");
        let (mut app, _rx) = owning_app();
        app.load_settings(Some(path.clone()));
        assert_eq!(app.settings, TuiSettings::default());
        assert!(app.notice.is_none(), "a missing file is not an error");
        assert!(!path.exists(), "nothing written until a change");

        app.settings.spectrum_fps = 20;
        app.save_settings();
        let (mut app, _rx) = owning_app();
        app.load_settings(Some(path.clone()));
        assert_eq!(app.settings.spectrum_fps, 20);

        std::fs::write(&path, "spectrum_fps = 7").unwrap();
        let (mut app, _rx) = owning_app();
        app.load_settings(Some(path));
        assert_eq!(app.settings.spectrum_fps, 10);
        assert_eq!(app.notice.as_ref().map(|n| n.level), Some(Level::Error));
    }

    pub(super) fn daemon_settings(lyrics: bool) -> yamp_proto::Settings {
        yamp_proto::Settings {
            library_path: "/music".into(),
            downloads_subdir: "downloads".into(),
            volume: 80,
            lyrics_auto_fetch: lyrics,
            bind: "127.0.0.1".into(),
            port: 7700,
            output_device: None,
            agent_instruction: String::new(),
        }
    }

    /// The tags of the replies that come back within a short wait (the test client is
    /// never connected, so every request gets an immediate `unavailable` reply).
    async fn reply_tags(rx: &mut UnboundedReceiver<ClientMsg<Tag>>) -> Vec<String> {
        let mut tags = Vec::new();
        while let Ok(Some(msg)) = tokio::time::timeout(Duration::from_millis(50), rx.recv()).await {
            if let ClientMsg::Reply { tag, .. } = msg {
                tags.push(format!("{tag:?}"));
            }
        }
        tags
    }

    #[tokio::test]
    async fn daemon_settings_fetched_once_per_connect() {
        let (mut app, mut rx) = owning_app();
        app.sync_views();
        assert!(!reply_tags(&mut rx).await.contains(&"Settings".into()));
        app.on_key(alt(KeyCode::Char('5')));
        app.sync_views();
        app.on_key(alt(KeyCode::Char('1')));
        app.on_key(alt(KeyCode::Char('5')));
        app.sync_views();
        let tags = reply_tags(&mut rx).await;
        assert_eq!(
            tags.iter().filter(|t| *t == "Settings").count(),
            1,
            "{tags:?}"
        );
        // The `unavailable` reply is no error toast: the next connect fetches again.
        app.on_reply(
            Tag::Settings,
            Err(ApiError::new(ErrorCode::Unavailable, "down")),
        );
        assert!(app.notice.is_none());

        app.on_reply(
            Tag::Settings,
            Ok(serde_json::to_value(daemon_settings(true)).unwrap()),
        );
        assert_eq!(app.daemon_settings, Some(daemon_settings(true)));
        app.on_client(ClientMsg::Connected);
        assert_eq!(
            app.daemon_settings, None,
            "a reconnect may be another daemon"
        );
        app.sync_views();
        let tags = reply_tags(&mut rx).await;
        assert_eq!(
            tags.iter().filter(|t| *t == "Settings").count(),
            1,
            "{tags:?}"
        );
    }

    #[tokio::test]
    async fn daemon_setting_change_and_replies() {
        let (mut app, mut rx) = owning_app();
        app.daemon_settings = Some(daemon_settings(true));
        app.on_key(alt(KeyCode::Char('5')));
        let patch = Method::SettingsSet {
            library_path: None,
            downloads_subdir: None,
            volume: None,
            lyrics_auto_fetch: Some(false),
            output_device: None,
            agent_instruction: None,
        };
        assert!(app.run_action(Action::DaemonSetting(patch), &app.path()));
        assert!(reply_tags(&mut rx).await.contains(&"SettingsSet".into()));

        app.on_reply(
            Tag::SettingsSet,
            Err(ApiError::new(ErrorCode::InvalidParams, "not a directory")),
        );
        assert_eq!(
            app.daemon_settings,
            Some(daemon_settings(true)),
            "values kept"
        );
        let n = app.notice.as_ref().unwrap();
        assert_eq!(
            (n.level, n.text.as_str()),
            (Level::Error, "settings: not a directory")
        );

        app.on_reply(
            Tag::SettingsSet,
            Ok(serde_json::to_value(daemon_settings(false)).unwrap()),
        );
        assert_eq!(app.daemon_settings, Some(daemon_settings(false)));
        let n = app.notice.as_ref().unwrap();
        assert_eq!(
            (n.level, n.text.as_str()),
            (Level::Info, "saved to config.toml")
        );
    }

    #[tokio::test]
    async fn settings_section_changes_and_saves_at_once() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tui.toml");
        let (mut app, _rx) = owning_app();
        app.load_settings(Some(path.clone()));
        app.store.status = Some(playing_status(yamp_proto::PlaybackState::Playing, false));
        app.on_key(alt(KeyCode::Char('5')));
        assert_eq!((app.view, app.pane()), (View::Settings, Pane::Settings));
        assert_eq!(app.hint_context(), "Settings");

        let r = rows(&render(&app, 100, 18));
        assert!(r[1].contains("Settings"), "{}", r[1]);
        assert!(row_with(&r, "Daemon").is_some_and(|(_, l)| l.contains("config.toml")));
        assert!(row_with(&r, "Library folder").is_some());
        let row = r.iter().find(|l| l.contains("Spectrum fps")).unwrap();
        assert!(row.contains("[10]"), "{row}");

        // → changes the value (not a seek) and writes the file.
        assert!(app.on_list(ListId::Settings, ListOp::Select(9)));
        app.on_key(key(KeyCode::Right));
        assert_eq!(app.settings.spectrum_fps, 20);
        assert_eq!(TuiSettings::load(&path).0.spectrum_fps, 20);
        let r = rows(&render(&app, 100, 18));
        assert!(r.iter().any(|l| l.contains("[20]")));

        // A double-click on the row = Enter: next value.
        assert!(app.on_list(ListId::Settings, ListOp::Activate(9)));
        assert_eq!(app.settings.spectrum_fps, 30);
        assert_eq!(TuiSettings::load(&path).0.spectrum_fps, 30);
        // A heading row can't be clicked.
        assert!(!app.on_list(ListId::Settings, ListOp::Select(0)));

        // Daemon rows show the fetched values.
        app.store.conn = Conn::Connected;
        app.daemon_settings = Some(daemon_settings(true));
        let r = rows(&render(&app, 100, 14));
        let row = |s| row_with(&r, s).unwrap().1.clone();
        assert!(row("Library folder").contains("/music"));
        assert!(row("Downloads folder").contains("downloads"));
        assert!(row("Auto lyrics").contains("[on]"));
        assert!(row("Address").contains("127.0.0.1:7700"));

        // A double-click on a path row edits it; typed keys are text, not global keys.
        assert!(app.on_list(ListId::Settings, ListOp::Activate(1)));
        assert_eq!(app.hint_context(), "Prompts");
        for c in "/x y".chars() {
            app.on_key(key(KeyCode::Char(c)));
        }
        assert_eq!(app.pane(), Pane::Settings);
        assert!(!app.help);
        let r = rows(&render(&app, 100, 14));
        assert!(
            row_with(&r, "Library folder")
                .unwrap()
                .1
                .contains("/music/x y")
        );
        app.on_key(key(KeyCode::Enter));
        let r = rows(&render(&app, 100, 14));
        assert!(
            row_with(&r, "Library folder")
                .unwrap()
                .1
                .contains("rescan library at /music/x y? [y/N]")
        );
        app.on_key(key(KeyCode::Esc));
        assert_eq!(app.hint_context(), "Settings", "Esc = no");
    }

    #[tokio::test]
    async fn spectrum_subscription_follows_view_layout_and_connection() {
        use ratatui::layout::Rect;
        let (mut app, _rx) = owning_app();
        app.connects = 1;
        let full = Rect::new(0, 3, 80, 30);
        // Nothing drawn yet (0×0 counts as compact): nothing to send.
        app.sync_spectrum();
        assert_eq!(app.spectrum_sent, None);

        app.main_area.set(full);
        assert_eq!(app.wanted_spectrum_fps(), 10);
        app.sync_spectrum();
        assert_eq!(app.spectrum_sent, Some((10, 1)));
        app.settings.spectrum_fps = 30;
        app.sync_spectrum();
        assert_eq!(app.spectrum_sent, Some((30, 1)));
        assert_eq!(app.store.spectrum.fps, 30, "the fall follows the rate");

        // Compact layout or another view: off.
        app.main_area.set(Rect::new(0, 3, 80, 19));
        app.sync_spectrum();
        assert_eq!(app.spectrum_sent, Some((0, 1)));
        app.main_area.set(full);
        app.switch_view(View::Library);
        assert_eq!(app.wanted_spectrum_fps(), 30);
        app.sync_spectrum();
        assert_eq!(app.spectrum_sent, Some((30, 1)));
        app.main_area.set(Rect::new(0, 3, 69, 19));
        assert_eq!(app.wanted_spectrum_fps(), 0);
        app.sync_spectrum();
        assert_eq!(app.spectrum_sent, Some((0, 1)));

        // A reconnect: nothing to turn off, but the rate is sent again once wanted.
        app.on_client(ClientMsg::Connected);
        app.sync_spectrum();
        assert_eq!(app.spectrum_sent, Some((0, 1)));
        app.main_area.set(full);
        app.switch_view(View::NowPlaying);
        app.sync_spectrum();
        assert_eq!(app.spectrum_sent, Some((30, 2)));

        // An older daemon: remember it, stop asking until the next connect.
        let old = Err(ApiError::new(ErrorCode::UnknownMethod, "unknown method"));
        app.on_reply(Tag::Spectrum, old);
        assert!(app.store.spectrum.unsupported);
        assert_eq!(app.wanted_spectrum_fps(), 0);
        app.sync_spectrum();
        assert_eq!(app.spectrum_sent, Some((30, 2)));
        app.on_client(ClientMsg::Connected);
        assert!(!app.store.spectrum.unsupported);
        app.sync_spectrum();
        assert_eq!(app.spectrum_sent, Some((30, 3)));
    }

    #[test]
    fn fetch_messages() {
        use yamp_proto::{FetchResult as R, LyricsFormat as F};
        let msg = |result, format: Option<F>| {
            let mut d = detail(1);
            d.lyrics = format.map(|format| yamp_proto::Lyrics {
                text: "x".into(),
                format,
                source: yamp_proto::LyricsSource::Lrclib,
                needs_sync: false,
            });
            fetch_message(&yamp_proto::LyricsFetch { result, detail: d })
        };
        assert_eq!(msg(R::Found, Some(F::Lrc)), "lyrics found (timed)");
        let mut d = detail(1);
        d.lyrics = Some(yamp_proto::Lyrics {
            text: "x".into(),
            format: F::Lrc,
            source: yamp_proto::LyricsSource::Lrclib,
            needs_sync: true,
        });
        assert_eq!(
            fetch_message(&yamp_proto::LyricsFetch {
                result: R::Found,
                detail: d
            }),
            "lyrics found (timed, needs sync)"
        );
        assert_eq!(msg(R::Found, Some(F::Plain)), "lyrics found (plain)");
        assert_eq!(msg(R::NotFound, None), "no lyrics found");
        assert_eq!(msg(R::Instrumental, None), "instrumental");
        assert_eq!(msg(R::Kept, Some(F::Plain)), "kept your lyrics");
    }
}
