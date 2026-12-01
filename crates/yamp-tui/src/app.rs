//! Event loop and keymap. One `select!` merges terminal input and messages from the
//! connection task; the screen is redrawn only after something changed (no idle ticks).

use crossterm::event::{
    Event as TermEvent, EventStream, KeyCode, KeyEvent, KeyEventKind, KeyModifiers,
};
use futures_util::StreamExt;
use ratatui::DefaultTerminal;
use tokio::sync::mpsc::UnboundedReceiver;
use yamp_proto::{ApiError, ErrorCode, Event, Method};

use crate::client::{Client, ClientMsg, Reply};
use crate::editor;
use crate::state::{Conn, Store};
use crate::views::download::Downloads;
use crate::views::library::Library;
use crate::views::song::SongView;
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
        Clear(ClearType::All)
    )?;
    *terminal = ratatui::Terminal::new(ratatui::backend::CrosstermBackend::new(std::io::stdout()))?;
    Ok(())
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
    /// A library page for this request generation.
    LibraryPage(u64),
    /// The song view's detail for this request generation.
    SongDetail(u64),
    /// `providers.list`.
    Providers,
    /// `downloads.list`.
    Jobs,
    /// Provider search results for this request generation.
    Search(u64),
}

const VOLUME_STEP: u8 = 5;
const SEEK_STEP_MS: u64 = 5_000;

/// The top-level views, in `Tab` order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum View {
    NowPlaying,
    Library,
    Song,
    Download,
}

impl View {
    pub const ALL: &[View] = &[View::NowPlaying, View::Library, View::Song, View::Download];

    pub fn title(self) -> &'static str {
        match self {
            View::NowPlaying => "Now playing",
            View::Library => "Library",
            View::Song => "Song",
            View::Download => "Download",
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
    /// One-line message for the status bar (last command or daemon error).
    pub notice: Option<String>,
    pub view: View,
    pub library: Library,
    pub song: SongView,
    pub downloads: Downloads,
    /// The `?` overlay is shown; the next key closes it.
    pub help: bool,
    /// Set by `e` in the song view; the run loop hands the terminal to the editor.
    edit_lyrics: bool,
    /// Number of successful connects; data fetched under an older count is refetched.
    connects: u64,
    /// Pid of the daemon this process started, if any (see the quit prompt).
    #[expect(dead_code, reason = "read by the quit prompt (plan 005 task 4)")]
    owned_pid: Option<u32>,
    quit: bool,
}

impl App {
    pub fn new(client: Client<Tag>, owned_pid: Option<u32>) -> Self {
        Self {
            client,
            store: Store::default(),
            notice: None,
            view: View::NowPlaying,
            library: Library::default(),
            song: SongView::default(),
            downloads: Downloads::default(),
            help: false,
            edit_lyrics: false,
            connects: 0,
            owned_pid,
            quit: false,
        }
    }

    pub async fn run(
        mut self,
        terminal: &mut DefaultTerminal,
        mut rx: UnboundedReceiver<ClientMsg<Tag>>,
    ) -> anyhow::Result<()> {
        let mut input = EventStream::new();
        let mut dirty = true;
        while !self.quit {
            if dirty {
                terminal.draw(|f| views::draw(f, &self))?;
            }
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
            };
            dirty |= self.sync_views();
            if std::mem::take(&mut self.edit_lyrics) {
                // Stop the input reader so it doesn't steal the editor's keys.
                drop(input);
                ratatui::restore();
                self.run_lyrics_editor().await;
                resume_terminal(terminal)?;
                input = EventStream::new();
                dirty = true;
            }
        }
        Ok(())
    }

    /// Returns whether the screen needs a redraw.
    fn on_term(&mut self, ev: TermEvent) -> bool {
        match ev {
            TermEvent::Key(key) if key.kind != KeyEventKind::Release => self.on_key(key),
            TermEvent::Resize(..) => true,
            _ => false,
        }
    }

    fn on_key(&mut self, key: KeyEvent) -> bool {
        if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
            self.quit = true;
            return false;
        }
        if self.help {
            self.help = false;
            return true;
        }
        let action = match self.view {
            View::NowPlaying => match key.code {
                KeyCode::Char('i') => self
                    .store
                    .current_song()
                    .map_or(Action::Ignored, |s| Action::Open(s.id)),
                _ => Action::Ignored,
            },
            View::Library => self.library.on_key(key),
            View::Song => self.song.on_key(key),
            View::Download => self.downloads.on_key(key, &self.store),
        };
        match action {
            Action::Ignored if self.view_has_focus() => false,
            Action::Ignored => self.global_key(key),
            Action::Redraw => true,
            Action::Fetch => {
                match self.view {
                    View::Library => self.fetch_library(),
                    View::Song => self.fetch_song(),
                    View::Download => self.search(),
                    View::NowPlaying => {}
                }
                true
            }
            Action::Command(m) => {
                self.command(m);
                true
            }
            Action::Open(id) => {
                self.song.open(id);
                self.view = View::Song;
                true
            }
            Action::EditLyrics => {
                self.edit_lyrics = true;
                false
            }
        }
    }

    /// A text prompt is open: keys must not fall through to the global keymap.
    fn view_has_focus(&self) -> bool {
        match self.view {
            View::NowPlaying => false,
            View::Library => self.library.has_focus(),
            View::Song => self.song.has_focus(),
            View::Download => self.downloads.has_focus(),
        }
    }

    /// Hands the terminal to `$EDITOR` for the song view's lyrics, then sends the result
    /// (or asks for the format first).
    async fn run_lyrics_editor(&mut self) {
        let Some((id, text, ext)) = self.song.lyrics_for_editing() else {
            return;
        };
        match editor::edit(&text, ext).await {
            Ok(new) => match self.song.edited(id, new) {
                Some(Some(method)) => self.command(method),
                Some(None) => self.notice = Some("lyrics unchanged".into()),
                None => {}
            },
            Err(e) => self.notice = Some(format!("editor: {e:#}")),
        }
    }

    /// Starts fetches the current view needs (first show, library change, reconnect).
    /// Returns whether anything changed on screen.
    fn sync_views(&mut self) -> bool {
        if self.store.conn != Conn::Connected {
            return false;
        }
        let key = Some((self.store.library_rev, self.connects));
        match self.view {
            View::Library if self.library.loaded_for != key => self.fetch_library(),
            View::Song if self.song.id.is_some() && self.song.loaded_for != key => {
                self.fetch_song();
            }
            View::Download if self.downloads.loaded_for != Some(self.connects) => {
                // The snapshot has no jobs; events keep them current after this.
                self.downloads.loaded_for = Some(self.connects);
                self.client.request(Method::Providers {}, Tag::Providers);
                self.client.request(Method::Downloads {}, Tag::Jobs);
            }
            _ => return false,
        }
        true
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

    fn search(&mut self) {
        match self.downloads.search_method() {
            Ok(method) => {
                let d = &mut self.downloads;
                d.generation += 1;
                d.searching = true;
                self.notice = None;
                self.client.request(method, Tag::Search(d.generation));
            }
            Err(e) => self.notice = Some(format!("search: {e}")),
        }
    }

    fn fetch_library(&mut self) {
        let lib = &mut self.library;
        lib.generation += 1;
        lib.loading = true;
        lib.loaded_for = Some((self.store.library_rev, self.connects));
        let method = lib.page_method();
        self.client
            .request(method, Tag::LibraryPage(lib.generation));
    }

    /// Keys that work in every view (unless a text input has focus).
    fn global_key(&mut self, key: KeyEvent) -> bool {
        match key.code {
            KeyCode::Char('q') => self.quit = true,
            KeyCode::Char('?') => self.help = true,
            KeyCode::Char(' ') => self.command(Method::Toggle {}),
            KeyCode::Char('n') => self.command(Method::Next {}),
            KeyCode::Char('p') => self.command(Method::Prev {}),
            KeyCode::Char('s') => self.command(Method::Stop {}),
            KeyCode::Char('L') => self.command(Method::Loop { enabled: None }),
            KeyCode::Char('C') => self.command(Method::QueueClear {}),
            KeyCode::Char('+' | '=') => self.change_volume(VOLUME_STEP as i16),
            KeyCode::Char('-') => self.change_volume(-(VOLUME_STEP as i16)),
            KeyCode::Right => self.seek_by(SEEK_STEP_MS as i64),
            KeyCode::Left => self.seek_by(-(SEEK_STEP_MS as i64)),
            KeyCode::Char('/') => {
                self.view = View::Library;
                self.library.open_search();
            }
            KeyCode::Tab => self.view = self.view.next(),
            KeyCode::BackTab => self.view = self.view.prev(),
            _ => return false,
        }
        true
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
        let Some(status) = &mut self.store.status else {
            return;
        };
        if status.song.is_none() {
            return;
        }
        let mut target = status.position_ms.saturating_add_signed(delta_ms);
        if let Some(d) = status.duration_ms {
            target = target.min(d);
        }
        status.position_ms = target;
        self.command(Method::Seek {
            position_ms: target,
        });
    }

    /// Sends a command whose result is only used to report errors.
    fn command(&mut self, method: Method) {
        self.notice = None;
        let name = method.name();
        self.client.request(method, Tag::Command(name));
    }

    fn on_client(&mut self, msg: ClientMsg<Tag>) -> bool {
        match msg {
            ClientMsg::Connected => {
                self.store.conn = Conn::Connected;
                self.connects += 1;
                self.notice = None;
            }
            ClientMsg::Disconnected { error, retry_in } => {
                self.store.conn = Conn::Disconnected { error, retry_in };
            }
            ClientMsg::Event(Event::Error { message }) => self.notice = Some(message),
            ClientMsg::Event(Event::DownloadFailed(job)) => {
                self.notice = Some(format!(
                    "download failed: {}: {}",
                    job.track.title,
                    job.error.as_deref().unwrap_or("unknown error")
                ));
                self.store.apply(Event::DownloadFailed(job));
            }
            ClientMsg::Event(ev) => {
                if let Event::SongUpdated(s) = &ev {
                    self.library.patch(s);
                    if self.song.id == Some(s.id) {
                        // Tags or lyrics changed: refetch the detail.
                        self.song.loaded_for = None;
                    }
                }
                self.store.apply(ev);
            }
            ClientMsg::Reply { tag, reply } => self.on_reply(tag, reply),
        }
        true
    }

    fn on_reply(&mut self, tag: Tag, reply: Reply) {
        match tag {
            Tag::Command(name) => {
                if let Err(e) = reply {
                    self.notice = Some(format!("{name}: {}", e.message));
                }
            }
            Tag::LibraryPage(generation) if generation == self.library.generation => {
                self.library.loading = false;
                match reply.and_then(parse) {
                    Ok(page) => self.library.set_page(page),
                    Err(e) => {
                        // Leave `loaded_for` set so a bad filter isn't retried in a loop.
                        self.notice = Some(format!("library: {}", e.message));
                    }
                }
            }
            Tag::SongDetail(generation) if generation == self.song.generation => {
                self.song.loading = false;
                match reply.and_then(parse) {
                    Ok(detail) => self.song.set_detail(detail),
                    Err(e) => {
                        self.song.detail = None;
                        self.notice = Some(format!("song: {}", e.message));
                    }
                }
            }
            Tag::Providers => match reply.and_then(parse) {
                Ok(providers) => self.downloads.set_providers(providers),
                Err(e) => self.notice = Some(format!("providers: {}", e.message)),
            },
            Tag::Jobs => match reply.and_then(parse) {
                Ok(jobs) => self.store.set_downloads(jobs),
                Err(e) => self.notice = Some(format!("downloads: {}", e.message)),
            },
            Tag::Search(generation) if generation == self.downloads.generation => {
                self.downloads.searching = false;
                match reply.and_then(parse) {
                    Ok(results) => self.downloads.set_results(results),
                    Err(e) => self.notice = Some(format!("search: {}", e.message)),
                }
            }
            Tag::LibraryPage(_) | Tag::SongDetail(_) | Tag::Search(_) => {}
        }
    }
}
