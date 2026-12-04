//! yamp-media: the OS media session (spec 028). A platform-neutral model of what the OS
//! shows ([`Snapshot`]) and the transport commands it sends back ([`Command`]), plus one
//! [`Backend`] per supported OS (MPRIS on Linux, SMTC on Windows).
//!
//! No dependency on the player, library or wire protocol: the daemon converts player
//! events into snapshots and commands into player commands.

pub mod fake;
mod model;
#[cfg(target_os = "linux")]
mod mpris;
#[cfg(any(target_os = "linux", windows))]
mod shared;
#[cfg(windows)]
mod smtc;

pub use model::{PlaybackState, Snapshot, Track};

/// A transport command sent by the OS (media keys, flyout, MPRIS clients).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    /// Play/pause, play or pause: all map to the player's toggle.
    Toggle,
    Next,
    Previous,
    Stop,
}

/// Called by the backend for every OS command, possibly from a backend thread. It must not
/// block.
pub type CommandHandler = Box<dyn Fn(Command) + Send + Sync + 'static>;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// No backend for this OS, or the OS session isn't reachable (e.g. no session D-Bus).
    #[error("media session unavailable: {0}")]
    Unavailable(String),
    /// The backend failed to apply an update.
    #[error("media session error: {0}")]
    Backend(String),
}

/// One registered OS media session. Dropping it without [`Backend::shutdown`] may leave
/// the OS session in place until the process exits.
/// Called from the daemon's async runtime: methods must not block (hand slow OS calls to
/// a backend thread).
pub trait Backend: Send {
    /// Shows `snapshot` (already [`Snapshot::normalized`] by the caller or not: backends
    /// normalize again). An empty snapshot clears the shown track.
    fn publish(&mut self, snapshot: &Snapshot) -> Result<(), Error>;
    /// Clears and unregisters the session. Further calls are no-ops.
    fn shutdown(&mut self) -> Result<(), Error>;
}

/// Registers the session for this OS. `handler` receives the OS commands.
#[cfg(target_os = "linux")]
pub fn connect(handler: CommandHandler) -> Result<Box<dyn Backend>, Error> {
    Ok(Box::new(mpris::connect(handler)?))
}

/// Registers the session for this OS. `handler` receives the OS commands.
#[cfg(windows)]
pub fn connect(handler: CommandHandler) -> Result<Box<dyn Backend>, Error> {
    Ok(Box::new(smtc::connect(handler)?))
}

/// Registers the session for this OS. `handler` receives the OS commands.
#[cfg(not(any(target_os = "linux", windows)))]
pub fn connect(handler: CommandHandler) -> Result<Box<dyn Backend>, Error> {
    let _ = handler;
    Err(Error::Unavailable(format!(
        "no media session backend for {}",
        std::env::consts::OS
    )))
}
