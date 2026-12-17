/// Playback state shown by the OS.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PlaybackState {
    #[default]
    Stopped,
    Playing,
    Paused,
}

/// The current track. `id` is stable per song (used e.g. for the MPRIS track id).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Track {
    pub id: i64,
    pub title: String,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub duration_ms: Option<u64>,
}

/// Everything the OS session shows. Backends publish whole snapshots.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Snapshot {
    /// `None`: no current song; the session shows nothing and is stopped.
    pub track: Option<Track>,
    pub state: PlaybackState,
    pub position_ms: u64,
}

impl Snapshot {
    /// The empty session: no track, stopped, position 0.
    pub fn empty() -> Self {
        Self::default()
    }

    /// Applies the daemon's status rules: no track → empty; stopped → position 0;
    /// position clamped to a known duration; empty artist/album → `None`.
    pub fn normalized(&self) -> Self {
        let Some(track) = &self.track else {
            return Self::empty();
        };
        let non_empty = |s: &Option<String>| s.clone().filter(|s| !s.trim().is_empty());
        let track = Track {
            artist: non_empty(&track.artist),
            album: non_empty(&track.album),
            ..track.clone()
        };
        let position_ms = match (self.state, track.duration_ms) {
            (PlaybackState::Stopped, _) => 0,
            (_, Some(d)) => self.position_ms.min(d),
            (_, None) => self.position_ms,
        };
        Self {
            track: Some(track),
            state: self.state,
            position_ms,
        }
    }

    /// True when `other` differs from `self` in anything but the position.
    pub fn differs_besides_position(&self, other: &Self) -> bool {
        self.track != other.track || self.state != other.state
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track() -> Track {
        Track {
            id: 7,
            title: "Song".into(),
            artist: Some("Artist".into()),
            album: Some("  ".into()),
            duration_ms: Some(10_000),
        }
    }

    #[test]
    fn no_track_is_empty_and_stopped() {
        let s = Snapshot {
            track: None,
            state: PlaybackState::Playing,
            position_ms: 500,
        };
        assert_eq!(s.normalized(), Snapshot::empty());
        assert_eq!(Snapshot::empty().state, PlaybackState::Stopped);
    }

    #[test]
    fn stopped_position_is_zero() {
        let s = Snapshot {
            track: Some(track()),
            state: PlaybackState::Stopped,
            position_ms: 4_000,
        };
        assert_eq!(s.normalized().position_ms, 0);
    }

    #[test]
    fn position_clamped_to_duration() {
        let mut s = Snapshot {
            track: Some(track()),
            state: PlaybackState::Playing,
            position_ms: 12_000,
        };
        assert_eq!(s.normalized().position_ms, 10_000);
        s.track.as_mut().unwrap().duration_ms = None;
        assert_eq!(s.normalized().position_ms, 12_000);
    }

    #[test]
    fn blank_album_omitted() {
        let s = Snapshot {
            track: Some(track()),
            state: PlaybackState::Paused,
            position_ms: 1,
        }
        .normalized();
        let t = s.track.unwrap();
        assert_eq!(t.album, None);
        assert_eq!(t.artist.as_deref(), Some("Artist"));
    }

    #[test]
    fn position_only_changes() {
        let a = Snapshot {
            track: Some(track()),
            state: PlaybackState::Playing,
            position_ms: 1,
        };
        let b = Snapshot {
            position_ms: 2,
            ..a.clone()
        };
        assert!(!a.differs_besides_position(&b));
        let c = Snapshot {
            state: PlaybackState::Paused,
            ..a.clone()
        };
        assert!(a.differs_besides_position(&c));
    }
}
