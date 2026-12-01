//! Event loop and keymap. One `select!` merges terminal input and messages from the
//! connection task; the screen is redrawn only after something changed (no idle ticks).

use crossterm::event::{
    Event as TermEvent, EventStream, KeyCode, KeyEvent, KeyEventKind, KeyModifiers,
};
use futures_util::StreamExt;
use ratatui::DefaultTerminal;
use tokio::sync::mpsc::UnboundedReceiver;
use yamp_proto::Method;

use crate::client::{Client, ClientMsg, Reply};
use crate::state::{Conn, Store};
use crate::views;

/// What a request's reply is for.
#[derive(Debug)]
pub enum Tag {
    /// A command whose result isn't needed; only an error is shown.
    Command(&'static str),
}

pub struct App {
    client: Client<Tag>,
    pub store: Store,
    /// One-line message for the status bar (last command error, ...).
    pub notice: Option<String>,
    quit: bool,
}

impl App {
    pub fn new(client: Client<Tag>) -> Self {
        Self {
            client,
            store: Store::default(),
            notice: None,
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
        match key.code {
            KeyCode::Char('q') => self.quit = true,
            _ => return false,
        }
        false
    }

    #[allow(dead_code)] // used by the transport keys (task 2)
    fn command(&mut self, method: Method) {
        let name = method.name();
        self.client.request(method, Tag::Command(name));
    }

    fn on_client(&mut self, msg: ClientMsg<Tag>) -> bool {
        match msg {
            ClientMsg::Connected => {
                self.store.conn = Conn::Connected;
                self.notice = None;
            }
            ClientMsg::Disconnected { error, retry_in } => {
                self.store.conn = Conn::Disconnected { error, retry_in };
            }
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
        }
    }
}
