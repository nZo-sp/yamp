//! `LibraryHandle`: async access to a [`Library`] owned by one dedicated thread (D10).

use std::sync::mpsc;

use crate::{Error, Library, Result};

type Job = Box<dyn FnOnce(&mut Library) + Send>;

/// Cloneable handle to the `yamp-library` thread. Jobs run one at a time, in order. The
/// thread exits when the last handle is dropped.
#[derive(Clone)]
pub struct LibraryHandle {
    tx: mpsc::Sender<Job>,
}

impl LibraryHandle {
    /// Moves `lib` onto a new thread.
    pub fn spawn(mut lib: Library) -> Result<Self> {
        let (tx, rx) = mpsc::channel::<Job>();
        std::thread::Builder::new()
            .name("yamp-library".into())
            .spawn(move || {
                while let Ok(job) = rx.recv() {
                    // A panicking job must not kill the thread for every later caller. Its
                    // reply sender is dropped, so that caller gets `Error::Closed`; an open
                    // transaction is rolled back while unwinding.
                    let run = std::panic::AssertUnwindSafe(|| job(&mut lib));
                    if std::panic::catch_unwind(run).is_err() {
                        tracing::error!("library job panicked");
                    }
                }
            })
            .map_err(|e| Error::Io("yamp-library thread".into(), e))?;
        Ok(Self { tx })
    }

    /// Runs `f` on the library thread and returns its result.
    pub async fn call<T: Send + 'static>(
        &self,
        f: impl FnOnce(&mut Library) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let (reply, rx) = tokio::sync::oneshot::channel();
        self.tx
            .send(Box::new(move |lib| {
                let _ = reply.send(f(lib));
            }))
            .map_err(|_| Error::Closed)?;
        rx.await.map_err(|_| Error::Closed)?
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::NewSong;

    #[test]
    fn calls_run_in_order_on_the_thread() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let h = LibraryHandle::spawn(Library::open_in_memory().unwrap()).unwrap();
        rt.block_on(async {
            let id = h
                .call(|lib| {
                    lib.insert_song(&NewSong {
                        rel_path: "a.mp3".into(),
                        hash: 1,
                        size: 1,
                        mtime_ms: 0,
                        title: "a".into(),
                        artist: None,
                        album: None,
                        duration_ms: None,
                        year: None,
                        genre: None,
                    })
                })
                .await
                .unwrap();
            let name = std::thread::current().name().map(String::from);
            let thread = h
                .call(|_| Ok(std::thread::current().name().map(String::from)))
                .await
                .unwrap();
            assert_ne!(thread, name);
            assert_eq!(thread.as_deref(), Some("yamp-library"));
            assert_eq!(h.call(move |lib| lib.song(id)).await.unwrap().title, "a");
            assert!(matches!(
                h.call(|lib| lib.song(crate::SongId(99))).await,
                Err(Error::SongNotFound(_))
            ));

            // A panicking job fails only its own call.
            assert!(matches!(
                h.call(|_| -> Result<()> { panic!("boom") }).await,
                Err(Error::Closed)
            ));
            assert_eq!(h.call(move |lib| lib.song(id)).await.unwrap().title, "a");
        });
    }
}
