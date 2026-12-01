//! Client-side copy of the daemon state, fed by the `snapshot` event and kept up to date
//! by the other events. Pure data, no I/O.

use std::collections::BTreeMap;
use std::time::Duration;

use yamp_proto::{DownloadJob, Event, PlaybackState, Queue, Song, SongId, Status};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Conn {
    Connecting,
    Connected,
    Disconnected { error: String, retry_in: Duration },
}

#[derive(Debug)]
pub struct Store {
    pub conn: Conn,
    /// `None` until the first snapshot.
    pub status: Option<Status>,
    pub queue: Queue,
    /// Download jobs seen in events, by job id.
    pub downloads: BTreeMap<u64, DownloadJob>,
    /// The library song each finished download became, by job id (from
    /// `download_finished`; jobs finished before this client connected have none).
    pub downloaded_songs: BTreeMap<u64, SongId>,
    /// Bumped on `library_changed`, so views know to refetch their lists.
    pub library_rev: u64,
}

impl Default for Store {
    fn default() -> Self {
        Self {
            conn: Conn::Connecting,
            status: None,
            queue: Queue::default(),
            downloads: BTreeMap::new(),
            downloaded_songs: BTreeMap::new(),
            library_rev: 0,
        }
    }
}

impl Store {
    pub fn apply(&mut self, ev: Event) {
        match ev {
            Event::Snapshot(snap) => {
                self.status = Some(snap.status);
                self.queue = snap.queue;
                // Job ids restart with the daemon, so old jobs (and their songs) can't be
                // trusted; the download view refetches the list after each connect.
                self.downloads.clear();
                self.downloaded_songs.clear();
            }
            Event::StatusChanged { state } => {
                if let Some(s) = &mut self.status {
                    s.state = state;
                    if state == PlaybackState::Stopped {
                        s.position_ms = 0;
                    }
                }
            }
            Event::TrackChanged {
                index,
                song,
                duration_ms,
            } => {
                if let Some(s) = &mut self.status {
                    s.current = index;
                    s.song = song;
                    s.duration_ms = duration_ms;
                    s.position_ms = 0;
                }
                self.queue.current = index;
            }
            Event::Position { position_ms } => {
                if let Some(s) = &mut self.status {
                    s.position_ms = position_ms;
                }
            }
            Event::QueueChanged(q) => {
                if let Some(s) = &mut self.status {
                    s.current = q.current;
                }
                self.queue = q;
            }
            Event::VolumeChanged { volume } => {
                if let Some(s) = &mut self.status {
                    s.volume = volume;
                }
            }
            Event::LoopChanged { enabled } => {
                if let Some(s) = &mut self.status {
                    s.loop_on = enabled;
                }
            }
            Event::LibraryChanged {} => self.library_rev += 1,
            Event::SongUpdated(song) => self.update_song(&song),
            Event::DownloadProgress(job) | Event::DownloadFailed(job) => {
                self.downloads.insert(job.id, *job);
            }
            // The rescan behind it already sent `library_changed`.
            Event::DownloadFinished { job, song } => {
                if let Some(song) = song {
                    self.downloaded_songs.insert(job.id, song.id);
                }
                self.downloads.insert(job.id, *job);
            }
            // Shown by the app; nothing to store.
            Event::Error { .. } => {}
        }
    }

    fn update_song(&mut self, song: &Song) {
        let same = |s: &&mut Song| s.id == song.id;
        for s in self.queue.songs.iter_mut().filter(|s| same(s)) {
            *s = song.clone();
        }
        if let Some(cur) = self.status.as_mut().and_then(|s| s.song.as_mut())
            && cur.id == song.id
        {
            *cur = song.clone();
        }
    }

    /// Replaces the jobs with a `downloads.list` reply (the snapshot has no jobs).
    pub fn set_downloads(&mut self, jobs: Vec<DownloadJob>) {
        self.downloads = jobs.into_iter().map(|j| (j.id, j)).collect();
        self.downloaded_songs
            .retain(|id, _| self.downloads.contains_key(id));
    }

    /// The song playing (or paused/selected) now.
    pub fn current_song(&self) -> Option<&Song> {
        self.status.as_ref()?.song.as_ref()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use yamp_proto::Snapshot;

    fn song(id: i64, title: &str) -> Song {
        Song {
            id,
            path: format!("{title}.mp3"),
            title: title.into(),
            artist: None,
            album: None,
            duration_ms: Some(1000),
            year: None,
            genre: None,
            missing: false,
            tags: vec![],
        }
    }

    fn snapshot() -> Event {
        Event::Snapshot(Box::new(Snapshot {
            status: Status {
                state: PlaybackState::Playing,
                current: Some(0),
                song: Some(song(1, "a")),
                position_ms: 300,
                duration_ms: Some(1000),
                volume: 50,
                loop_on: false,
            },
            queue: Queue {
                current: Some(0),
                songs: vec![song(1, "a"), song(2, "b")],
            },
        }))
    }

    #[test]
    fn events_before_snapshot_are_harmless() {
        let mut st = Store::default();
        st.apply(Event::Position { position_ms: 5 });
        st.apply(Event::VolumeChanged { volume: 3 });
        assert!(st.status.is_none());
    }

    #[test]
    fn snapshot_then_events_track_state() {
        let mut st = Store::default();
        st.apply(snapshot());
        st.apply(Event::Position { position_ms: 800 });
        assert_eq!(st.status.as_ref().unwrap().position_ms, 800);

        st.apply(Event::TrackChanged {
            index: Some(1),
            song: Some(song(2, "b")),
            duration_ms: Some(2000),
        });
        let s = st.status.as_ref().unwrap();
        assert_eq!(
            (s.current, s.position_ms, s.duration_ms),
            (Some(1), 0, Some(2000))
        );
        assert_eq!(st.queue.current, Some(1));

        st.apply(Event::VolumeChanged { volume: 80 });
        st.apply(Event::LoopChanged { enabled: true });
        st.apply(Event::StatusChanged {
            state: PlaybackState::Stopped,
        });
        let s = st.status.as_ref().unwrap();
        assert_eq!(
            (s.volume, s.loop_on, s.state),
            (80, true, PlaybackState::Stopped)
        );

        st.apply(Event::QueueChanged(Queue::default()));
        assert!(st.queue.songs.is_empty());
        assert_eq!(st.status.as_ref().unwrap().current, None);
    }

    #[test]
    fn song_updated_patches_queue_and_current() {
        let mut st = Store::default();
        st.apply(snapshot());
        let mut a = song(1, "a");
        a.tags = vec!["rock".into()];
        st.apply(Event::SongUpdated(a.clone()));
        assert_eq!(st.queue.songs[0], a);
        assert_eq!(st.current_song(), Some(&a));
        assert!(st.queue.songs[1].tags.is_empty());
    }

    #[test]
    fn snapshot_forgets_downloads() {
        let mut st = Store::default();
        st.downloaded_songs.insert(1, 42);
        st.set_downloads(vec![]);
        assert!(st.downloaded_songs.is_empty());
        st.downloaded_songs.insert(1, 42);
        st.apply(snapshot());
        assert!(st.downloaded_songs.is_empty() && st.downloads.is_empty());
    }

    #[test]
    fn library_changes_bump_revision() {
        let mut st = Store::default();
        st.apply(Event::LibraryChanged {});
        assert_eq!(st.library_rev, 1);
    }
}
