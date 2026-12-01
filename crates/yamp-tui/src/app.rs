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
use crate::state::{Conn, Store};
use crate::views;
use crate::views::library::{self, Library};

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
}

const VOLUME_STEP: u8 = 5;
const SEEK_STEP_MS: u64 = 5_000;

/// The top-level views, in `Tab` order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum View {
    NowPlaying,
    Library,
}

impl View {
    pub const ALL: &[View] = &[View::NowPlaying, View::Library];

    pub fn title(self) -> &'static str {
        match self {
            View::NowPlaying => "Now playing",
            View::Library => "Library",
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
    /// Number of successful connects; data fetched under an older count is refetched.
    connects: u64,
    quit: bool,
}

impl App {
    pub fn new(client: Client<Tag>) -> Self {
        Self {
            client,
            store: Store::default(),
            notice: None,
            view: View::NowPlaying,
            library: Library::default(),
            connects: 0,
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
        let action = match self.view {
            View::NowPlaying => library::Action::Ignored,
            View::Library => self.library.on_key(key),
        };
        match action {
            library::Action::Ignored if self.view_has_focus() => false,
            library::Action::Ignored => self.global_key(key),
            library::Action::Redraw => true,
            library::Action::Fetch => {
                self.fetch_library();
                true
            }
            library::Action::Command(m) => {
                self.command(m);
                true
            }
        }
    }

    /// A text prompt is open: keys must not fall through to the global keymap.
    fn view_has_focus(&self) -> bool {
        match self.view {
            View::NowPlaying => false,
            View::Library => self.library.has_focus(),
        }
    }

    /// Starts fetches the current view needs (first show, library change, reconnect).
    /// Returns whether anything changed on screen.
    fn sync_views(&mut self) -> bool {
        if self.store.conn != Conn::Connected || self.view != View::Library {
            return false;
        }
        let key = (self.store.library_rev, self.connects);
        if self.library.loaded_for == Some(key) {
            return false;
        }
        self.fetch_library();
        true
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
            ClientMsg::Event(ev) => self.store.apply(ev),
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
            Tag::LibraryPage(_) => {}
        }
    }
}
