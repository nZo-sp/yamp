//! The quit flow (spec 002 S4, spec 007 T3, spec 041 D4): `q` / `C-c` stops a daemon this
//! process started without asking, asks about one it attached to, and quits at once when
//! disconnected. It never holds the client: methods return a [`QuitEffect`] for `App`.

use tokio::time::Instant;

use crate::views::quit::{Answer, QuitPrompt};

/// How long to wait for the `daemon.shutdown` reply before quitting anyway.
pub const SHUTDOWN_WAIT: std::time::Duration = std::time::Duration::from_secs(2);

/// What `App` must do after a quit-flow call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuitEffect {
    /// Nothing to send; redraw if the prompt changed.
    None,
    /// Send `daemon.shutdown` (`Tag::Shutdown`); the flow is now `Stopping`.
    SendShutdown,
    /// Quit now ([`QuitFlow::exiting`] is set).
    Exit,
}

#[derive(Debug)]
pub struct QuitFlow {
    /// Pid of the daemon this process started, if any.
    owned_pid: Option<u32>,
    /// The connected daemon is the one we started (checked with `daemon.info` on every
    /// connect, since a reconnect may reach another daemon).
    owns_daemon: bool,
    prompt: QuitPrompt,
    /// When to give up waiting for the `daemon.shutdown` reply.
    stop_deadline: Option<Instant>,
    exiting: bool,
}

impl QuitFlow {
    pub fn new(owned_pid: Option<u32>) -> Self {
        Self {
            owned_pid,
            owns_daemon: false,
            prompt: QuitPrompt::Hidden,
            stop_deadline: None,
            exiting: false,
        }
    }

    /// The dialog's state.
    pub fn prompt(&self) -> QuitPrompt {
        self.prompt
    }

    /// Whether the app must leave its loop.
    pub fn exiting(&self) -> bool {
        self.exiting
    }

    /// Whether this process started a daemon (so it checks every connect's pid).
    pub fn started_daemon(&self) -> bool {
        self.owned_pid.is_some()
    }

    /// When to stop waiting for the shutdown reply (a `select!` branch in `App::run`).
    pub fn deadline(&self) -> Option<Instant> {
        self.stop_deadline
    }

    /// `q` / `C-c` with no prompt shown: while connected, stop the daemon if we started
    /// it, else ask; disconnected, quit at once.
    pub fn request(&mut self, connected: bool) -> QuitEffect {
        if !connected {
            return self.exit();
        }
        if self.owns_daemon {
            return self.stop();
        }
        self.prompt = QuitPrompt::Asking;
        QuitEffect::None
    }

    /// A key's answer while [`QuitPrompt::Asking`].
    pub fn answer(&mut self, answer: Answer) -> QuitEffect {
        match answer {
            Answer::StopDaemon => self.stop(),
            Answer::KeepDaemon => self.exit(),
            Answer::Cancel => {
                self.prompt = QuitPrompt::Hidden;
                QuitEffect::None
            }
            Answer::None => QuitEffect::None,
        }
    }

    /// A second `C-c` while the prompt is shown: quit, leaving the daemon running.
    pub fn quit_now(&mut self) -> QuitEffect {
        self.exit()
    }

    /// A (re)connect: ownership is unknown until `daemon.info` answers. Returns whether
    /// to send `daemon.info`.
    pub fn on_connected(&mut self) -> bool {
        self.owns_daemon = false;
        self.started_daemon()
    }

    /// A disconnect: `Stopping` got what it asked for; `Asking` has nothing left to stop.
    pub fn on_disconnected(&mut self) {
        self.owns_daemon = false;
        match self.prompt {
            QuitPrompt::Stopping => self.exiting = true,
            QuitPrompt::Asking => self.prompt = QuitPrompt::Hidden,
            QuitPrompt::Hidden => {}
        }
    }

    /// The `daemon.info` reply's pid.
    pub fn on_daemon_info(&mut self, pid: u32) {
        self.owns_daemon = Some(pid) == self.owned_pid;
    }

    /// The `daemon.shutdown` reply, ok or not: there is nothing else to do.
    pub fn on_shutdown_reply(&mut self) {
        self.exiting = true;
    }

    /// The shutdown reply didn't come in time: quit anyway.
    pub fn on_deadline(&mut self) {
        self.exiting = true;
    }

    fn stop(&mut self) -> QuitEffect {
        self.prompt = QuitPrompt::Stopping;
        self.stop_deadline = Some(Instant::now() + SHUTDOWN_WAIT);
        QuitEffect::SendShutdown
    }

    fn exit(&mut self) -> QuitEffect {
        self.exiting = true;
        QuitEffect::Exit
    }

    #[cfg(test)]
    pub fn set_owns_daemon(&mut self, owns: bool) {
        self.owns_daemon = owns;
    }

    #[cfg(test)]
    pub fn owns_daemon(&self) -> bool {
        self.owns_daemon
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn connected_owner() -> QuitFlow {
        let mut q = QuitFlow::new(Some(7));
        assert!(q.on_connected());
        q.on_daemon_info(7);
        q
    }

    #[tokio::test]
    async fn attached_asks_with_default_keep() {
        let mut q = QuitFlow::new(None);
        assert!(!q.on_connected());
        assert_eq!(q.request(true), QuitEffect::None);
        assert_eq!((q.prompt(), q.exiting()), (QuitPrompt::Asking, false));
        // Keep the daemon: quit without a request.
        assert_eq!(q.answer(Answer::KeepDaemon), QuitEffect::Exit);
        assert!(q.exiting());
        assert!(q.deadline().is_none());

        // Stop it.
        let mut q = QuitFlow::new(None);
        q.request(true);
        assert_eq!(q.answer(Answer::StopDaemon), QuitEffect::SendShutdown);
        assert_eq!((q.prompt(), q.exiting()), (QuitPrompt::Stopping, false));
        assert!(q.deadline().is_some());

        // Esc hides the prompt; another key keeps asking.
        let mut q = QuitFlow::new(None);
        q.request(true);
        assert_eq!(q.answer(Answer::None), QuitEffect::None);
        assert_eq!(q.prompt(), QuitPrompt::Asking);
        assert_eq!(q.answer(Answer::Cancel), QuitEffect::None);
        assert_eq!((q.prompt(), q.exiting()), (QuitPrompt::Hidden, false));

        // A second C-c quits.
        let mut q = QuitFlow::new(None);
        q.request(true);
        assert_eq!(q.quit_now(), QuitEffect::Exit);
        assert!(q.exiting());
    }

    #[tokio::test]
    async fn disconnected_quits_at_once() {
        let mut q = QuitFlow::new(Some(7));
        assert_eq!(q.request(false), QuitEffect::Exit);
        assert!(q.exiting());
    }

    #[tokio::test]
    async fn owned_daemon_stops_without_asking() {
        let mut q = connected_owner();
        assert_eq!(q.request(true), QuitEffect::SendShutdown);
        assert_eq!((q.prompt(), q.exiting()), (QuitPrompt::Stopping, false));
        assert!(q.deadline().is_some());
        q.on_shutdown_reply();
        assert!(q.exiting());

        // No reply in time: quit anyway.
        let mut q = connected_owner();
        q.request(true);
        q.on_deadline();
        assert!(q.exiting());

        // The daemon going away is the answer too.
        let mut q = connected_owner();
        q.request(true);
        q.on_disconnected();
        assert!(q.exiting());
    }

    #[tokio::test]
    async fn ownership_follows_each_connect() {
        let mut q = connected_owner();
        assert!(q.owns_daemon());
        // Another daemon answered a reconnect.
        assert!(q.on_connected());
        assert!(!q.owns_daemon());
        q.on_daemon_info(8);
        assert!(!q.owns_daemon());
        assert_eq!(q.request(true), QuitEffect::None);
        assert_eq!(q.prompt(), QuitPrompt::Asking);
    }

    #[tokio::test]
    async fn disconnect_while_asking_hides_the_prompt() {
        let mut q = connected_owner();
        q.on_connected(); // reconnect: not owned until `daemon.info`
        q.request(true);
        q.on_disconnected();
        assert_eq!(
            (q.prompt(), q.owns_daemon(), q.exiting()),
            (QuitPrompt::Hidden, false, false)
        );
        assert_eq!(q.request(false), QuitEffect::Exit);
    }
}
