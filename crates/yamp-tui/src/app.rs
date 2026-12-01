//! Event loop and keymap. One `select!` merges terminal input and messages from the
//! connection task; the screen is redrawn only after something changed (no idle ticks).

use crossterm::event::{
    Event as TermEvent, EventStream, KeyCode, KeyEvent, KeyEventKind, KeyModifiers,
};
use futures_util::StreamExt;
use ratatui::DefaultTerminal;
use tokio::sync::mpsc::UnboundedReceiver;
use yamp_proto::{ApiError, EnqueuePosition, ErrorCode, Event, Method};

use crate::client::{Client, ClientMsg, Reply};
use crate::editor;
use crate::notice::{Level, Notice};
use crate::state::{Conn, Store};
use crate::views::download::Downloads;
use crate::views::library::Library;
use crate::views::logs::Logs;
use crate::views::quit::{self, Answer, QuitPrompt};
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
    /// `daemon.info` after a connect: is this the daemon we started?
    DaemonInfo,
    /// `daemon.shutdown` from the quit prompt.
    Shutdown,
}

const VOLUME_STEP: u8 = 5;
const SEEK_STEP_MS: u64 = 5_000;
/// How long to wait for the `daemon.shutdown` reply before quitting anyway.
const SHUTDOWN_WAIT: std::time::Duration = std::time::Duration::from_secs(2);

/// The top-level views, in `Tab` order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum View {
    NowPlaying,
    Library,
    Song,
    Download,
    Logs,
}

impl View {
    pub const ALL: &[View] = &[
        View::NowPlaying,
        View::Library,
        View::Song,
        View::Download,
        View::Logs,
    ];

    pub fn title(self) -> &'static str {
        match self {
            View::NowPlaying => "Now playing",
            View::Library => "Library",
            View::Song => "Song",
            View::Download => "Download",
            View::Logs => "Logs",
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
    /// The status bar's message (last error, info).
    pub notice: Option<Notice>,
    pub view: View,
    pub library: Library,
    pub song: SongView,
    pub downloads: Downloads,
    pub logs: Logs,
    /// The `?` overlay is shown; the next key closes it.
    pub help: bool,
    /// Set by `e` in the song view; the run loop hands the terminal to the editor.
    edit_lyrics: bool,
    /// Number of successful connects; data fetched under an older count is refetched.
    connects: u64,
    /// Pid of the daemon this process started, if any (see the quit prompt).
    owned_pid: Option<u32>,
    /// The connected daemon is the one we started (checked with `daemon.info` on every
    /// connect, since a reconnect may reach another daemon).
    owns_daemon: bool,
    pub quit_prompt: QuitPrompt,
    /// When to give up waiting for the `daemon.shutdown` reply.
    stop_deadline: Option<tokio::time::Instant>,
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
            logs: Logs::default(),
            help: false,
            edit_lyrics: false,
            connects: 0,
            owned_pid,
            owns_daemon: false,
            quit_prompt: QuitPrompt::Hidden,
            stop_deadline: None,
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
                () = sleep_until(self.stop_deadline) => {
                    // The daemon didn't confirm the shutdown in time; quit anyway.
                    self.quit = true;
                    false
                }
                () = sleep_until(self.notice.as_ref().and_then(|n| n.until)) => {
                    self.expire_notice(tokio::time::Instant::now())
                }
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
        let ctrl_c =
            key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c');
        match self.quit_prompt {
            // A second C-c while asking/stopping quits at once, leaving the daemon.
            QuitPrompt::Asking | QuitPrompt::Stopping if ctrl_c => {
                self.quit = true;
                return false;
            }
            QuitPrompt::Asking => return self.answer_quit(quit::answer(key)),
            QuitPrompt::Stopping => return false,
            QuitPrompt::Hidden if ctrl_c => return self.request_quit(),
            QuitPrompt::Hidden => {}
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
            View::Logs => self.logs.on_key(key),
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
                    View::NowPlaying | View::Logs => {}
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

    /// `q` / C-c: quit, or ask first if we started the connected daemon.
    fn request_quit(&mut self) -> bool {
        if self.owns_daemon && self.store.conn == Conn::Connected {
            self.quit_prompt = QuitPrompt::Asking;
            true
        } else {
            self.quit = true;
            false
        }
    }

    fn answer_quit(&mut self, answer: Answer) -> bool {
        match answer {
            Answer::StopDaemon => {
                self.client
                    .request(Method::DaemonShutdown {}, Tag::Shutdown);
                self.quit_prompt = QuitPrompt::Stopping;
                self.stop_deadline = Some(tokio::time::Instant::now() + SHUTDOWN_WAIT);
            }
            Answer::KeepDaemon => self.quit = true,
            Answer::Cancel => self.quit_prompt = QuitPrompt::Hidden,
            Answer::None => return false,
        }
        true
    }

    /// The `KEYMAP` section whose hints the status bar shows.
    pub fn hint_context(&self) -> &'static str {
        if self.view_has_focus() {
            "Prompts"
        } else {
            self.view.title()
        }
    }

    /// A text prompt is open: keys must not fall through to the global keymap.
    fn view_has_focus(&self) -> bool {
        match self.view {
            View::NowPlaying | View::Logs => false,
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
                Some(None) => self.info("lyrics unchanged".into()),
                None => {}
            },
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
                self.clear_info();
                let d = &mut self.downloads;
                d.generation += 1;
                d.searching = true;
                self.client.request(method, Tag::Search(d.generation));
            }
            Err(e) => self.error(format!("search: {e}")),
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
            KeyCode::Char('q') => return self.request_quit(),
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

    /// Shows `text` in the status bar, replacing the current message.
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

    /// Removes an info message (a new action makes it stale); errors stay until they
    /// expire or are replaced.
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
            Method::QueueRemove { index } => format!("queue: remove {}", title(*index)),
            Method::QueueMove { from, to } => {
                format!("queue: move {} to #{}", title(*from), to + 1)
            }
            Method::Rescan {} => "library: rescan".into(),
            Method::DownloadAdd { provider, id, .. } => {
                format!("download: request {provider}:{id}")
            }
            _ => return None,
        })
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
                self.logs.push(Level::Info, "connected".into());
                self.store.conn = Conn::Connected;
                self.connects += 1;
                self.notice = None;
                self.owns_daemon = false;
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
                    QuitPrompt::Asking => self.quit_prompt = QuitPrompt::Hidden,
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
            ClientMsg::Event(ev) => {
                self.log_event(&ev);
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
            Tag::LibraryPage(generation) if generation == self.library.generation => {
                self.library.loading = false;
                match reply.and_then(parse) {
                    Ok(page) => self.library.set_page(page),
                    Err(e) => {
                        // Leave `loaded_for` set so a bad filter isn't retried in a loop.
                        self.error(format!("library: {}", e.message));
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
            Tag::Providers => match reply.and_then(parse) {
                Ok(providers) => self.downloads.set_providers(providers),
                Err(e) => self.error(format!("providers: {}", e.message)),
            },
            Tag::Jobs => match reply.and_then(parse) {
                Ok(jobs) => self.store.set_downloads(jobs),
                Err(e) => self.error(format!("downloads: {}", e.message)),
            },
            Tag::Search(generation) if generation == self.downloads.generation => {
                self.downloads.searching = false;
                match reply.and_then(parse) {
                    Ok(results) => self.downloads.set_results(results),
                    Err(e) => self.error(format!("search: {}", e.message)),
                }
            }
            Tag::DaemonInfo => {
                if let Ok(info) = reply.and_then(parse::<yamp_proto::DaemonInfo>) {
                    self.owns_daemon = Some(info.pid) == self.owned_pid;
                }
            }
            // Quit whether it worked or not; there is nothing else to do.
            Tag::Shutdown => self.quit = true,
            Tag::LibraryPage(_) | Tag::SongDetail(_) | Tag::Search(_) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn key(code: KeyCode) -> KeyEvent {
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
    async fn errors_expire_info_waits_for_replacement() {
        let (mut app, _rx) = owning_app();
        let now = tokio::time::Instant::now();
        app.error("boom".into());
        assert!(!app.expire_notice(now));
        assert!(app.expire_notice(now + crate::notice::ERROR_TTL + Duration::from_millis(10)));
        assert_eq!(app.notice, None);

        // A newer message replaces an older one.
        app.error("boom".into());
        app.info("hello".into());
        assert_eq!(
            app.notice.as_ref().map(|n| (n.text.as_str(), n.until)),
            Some(("hello", None))
        );
        assert!(!app.expire_notice(now + Duration::from_secs(3600)));
        // A command clears an info message, but not an error.
        app.command(Method::Next {});
        assert_eq!(app.notice, None);
        app.error("boom".into());
        app.command(Method::Next {});
        assert!(app.notice.is_some());
    }

    #[tokio::test]
    async fn status_bar_shows_message_left_and_hints_right() {
        let (mut app, _rx) = owning_app();
        app.error("next: queue is empty".into());
        let mut t = ratatui::Terminal::new(ratatui::backend::TestBackend::new(60, 5)).unwrap();
        t.draw(|f| views::draw(f, &app)).unwrap();
        let buf = t.backend().buffer();
        let bar: String = (0..60).map(|x| buf[(x, 4)].symbol()).collect();
        assert_eq!(
            bar,
            " connected  next: queue is empty             i info  ? help "
        );
    }

    #[tokio::test]
    async fn logs_notices_queue_edits_and_connection_changes() {
        let (mut app, _rx) = owning_app();
        app.error("boom".into());
        app.command(Method::QueueClear {});
        app.command(Method::Next {});
        app.command(Method::QueueRemove { index: 2 });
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
    async fn hint_context_follows_view_and_prompts() {
        let (mut app, _rx) = owning_app();
        assert_eq!(app.hint_context(), "Now playing");
        app.on_key(key(KeyCode::Tab));
        assert_eq!(app.hint_context(), "Library");
        app.library.open_search();
        assert_eq!(app.hint_context(), "Prompts");
    }

    #[tokio::test]
    async fn quit_asks_only_for_an_owned_daemon() {
        let (client, _rx) = Client::spawn("ws://127.0.0.1:1/ws".into());
        let mut app = App::new(client, None);
        app.store.conn = Conn::Connected;
        app.on_key(key(KeyCode::Char('q')));
        assert!(app.quit);

        let (mut app, _rx) = owning_app();
        app.on_key(key(KeyCode::Char('q')));
        assert_eq!((app.quit_prompt, app.quit), (QuitPrompt::Asking, false));
        // Other keys don't leak to the global keymap while asking.
        assert!(!app.on_key(key(KeyCode::Tab)));
        assert_eq!(app.view, View::NowPlaying);
        app.on_key(key(KeyCode::Esc));
        assert_eq!((app.quit_prompt, app.quit), (QuitPrompt::Hidden, false));
        app.on_key(key(KeyCode::Char('q')));
        app.on_key(key(KeyCode::Char('n')));
        assert!(app.quit);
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
        let (mut app, _rx) = owning_app();
        app.on_key(key(KeyCode::Char('q')));
        app.on_client(ClientMsg::Disconnected {
            error: "gone".into(),
            retry_in: std::time::Duration::from_secs(1),
        });
        assert_eq!(
            (app.quit_prompt, app.owns_daemon),
            (QuitPrompt::Hidden, false)
        );
        // Not ours any more (until `daemon.info` says so): quit without asking.
        app.on_key(key(KeyCode::Char('q')));
        assert!(app.quit);
    }
}
