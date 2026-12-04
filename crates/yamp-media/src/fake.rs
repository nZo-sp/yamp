//! An in-memory backend for tests: records what is published and lets tests send OS
//! commands.

use std::sync::{Arc, Mutex};

use crate::{Backend, Command, CommandHandler, Error, Snapshot};

#[derive(Default)]
struct Shared {
    published: Vec<Snapshot>,
    shut_down: bool,
    fail_publish: bool,
}

/// The backend half, handed to the code under test.
pub struct FakeBackend {
    shared: Arc<Mutex<Shared>>,
}

/// The test half: inspects the backend and plays the OS.
#[derive(Clone)]
pub struct FakeControl {
    shared: Arc<Mutex<Shared>>,
    handler: Arc<CommandHandler>,
}

/// Same shape as [`crate::connect`].
pub fn connect(handler: CommandHandler) -> (FakeBackend, FakeControl) {
    let shared = Arc::new(Mutex::new(Shared::default()));
    (
        FakeBackend {
            shared: shared.clone(),
        },
        FakeControl {
            shared,
            handler: Arc::new(handler),
        },
    )
}

impl Backend for FakeBackend {
    fn publish(&mut self, snapshot: &Snapshot) -> Result<(), Error> {
        let mut s = self.shared.lock().unwrap();
        if s.fail_publish {
            return Err(Error::Backend("fake publish failure".into()));
        }
        if !s.shut_down {
            s.published.push(snapshot.normalized());
        }
        Ok(())
    }

    fn shutdown(&mut self) -> Result<(), Error> {
        self.shared.lock().unwrap().shut_down = true;
        Ok(())
    }
}

impl FakeControl {
    /// Sends `command` as the OS would.
    pub fn press(&self, command: Command) {
        (self.handler)(command);
    }

    /// Every published snapshot, normalized, in order.
    pub fn published(&self) -> Vec<Snapshot> {
        self.shared.lock().unwrap().published.clone()
    }

    pub fn last(&self) -> Option<Snapshot> {
        self.shared.lock().unwrap().published.last().cloned()
    }

    pub fn is_shut_down(&self) -> bool {
        self.shared.lock().unwrap().shut_down
    }

    /// Makes every following `publish` fail (or succeed again).
    pub fn fail_publish(&self, fail: bool) {
        self.shared.lock().unwrap().fail_publish = fail;
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;

    use super::*;
    use crate::{PlaybackState, Track};

    #[test]
    fn records_snapshots_and_commands() {
        let (tx, rx) = mpsc::channel();
        let (mut backend, control) = connect(Box::new(move |c| tx.send(c).unwrap()));
        let snap = Snapshot {
            track: Some(Track {
                id: 1,
                title: "t".into(),
                artist: None,
                album: None,
                duration_ms: Some(5),
            }),
            state: PlaybackState::Playing,
            position_ms: 9,
        };
        backend.publish(&snap).unwrap();
        assert_eq!(control.last().unwrap().position_ms, 5);

        control.press(Command::Next);
        assert_eq!(rx.try_recv().unwrap(), Command::Next);

        control.fail_publish(true);
        assert!(backend.publish(&snap).is_err());
        control.fail_publish(false);

        backend.shutdown().unwrap();
        backend.publish(&Snapshot::empty()).unwrap();
        assert!(control.is_shut_down());
        assert_eq!(control.published().len(), 1);
    }
}
