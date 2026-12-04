//! Logic shared by the OS backends (kept OS-independent so it is tested on every host).

use std::time::Duration;

use crate::{Command, PlaybackState, Snapshot};

/// A position further than this from the extrapolated one is a seek: backends report it so
/// OS clients resync their position.
const SEEK_TOLERANCE_MS: u64 = 1_500;

/// The transport buttons/methods yamp supports, as the OS sends them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Button {
    /// MPRIS only: SMTC sends `Play` or `Pause`.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    PlayPause,
    Play,
    Pause,
    Next,
    Previous,
    Stop,
}

impl Button {
    /// The command for a press, given whether the session is shown as playing. `Play` and
    /// `Pause` map to the player's toggle only when they change something.
    pub(crate) fn command(self, playing: bool) -> Option<Command> {
        match self {
            Self::PlayPause => Some(Command::Toggle),
            Self::Play => (!playing).then_some(Command::Toggle),
            Self::Pause => playing.then_some(Command::Toggle),
            Self::Next => Some(Command::Next),
            Self::Previous => Some(Command::Previous),
            Self::Stop => Some(Command::Stop),
        }
    }
}

/// True when `next` jumped away from where `prev` would be after `elapsed` (seek, restart
/// of the same track). Track changes and stops are not seeks.
pub(crate) fn is_seek(prev: &Snapshot, elapsed: Duration, next: &Snapshot) -> bool {
    if prev.track.is_none() || prev.track != next.track || next.state == PlaybackState::Stopped {
        return false;
    }
    let advanced = match prev.state {
        PlaybackState::Playing => u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX),
        _ => 0,
    };
    let mut expected = prev.position_ms.saturating_add(advanced);
    if let Some(d) = next.track.as_ref().and_then(|t| t.duration_ms) {
        expected = expected.min(d);
    }
    next.position_ms.abs_diff(expected) > SEEK_TOLERANCE_MS
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Track;

    fn snap(id: i64, state: PlaybackState, position_ms: u64) -> Snapshot {
        Snapshot {
            track: Some(Track {
                id,
                title: "Song".into(),
                artist: None,
                album: None,
                duration_ms: Some(60_000),
            }),
            state,
            position_ms,
        }
    }

    #[test]
    fn play_and_pause_only_toggle_when_they_change_something() {
        use Button::*;
        assert_eq!(Play.command(false), Some(Command::Toggle));
        assert_eq!(Play.command(true), None);
        assert_eq!(Pause.command(true), Some(Command::Toggle));
        assert_eq!(Pause.command(false), None);
        assert_eq!(PlayPause.command(true), Some(Command::Toggle));
        assert_eq!(PlayPause.command(false), Some(Command::Toggle));
        assert_eq!(Next.command(false), Some(Command::Next));
        assert_eq!(Previous.command(true), Some(Command::Previous));
        assert_eq!(Stop.command(true), Some(Command::Stop));
    }

    #[test]
    fn seeks_are_jumps_from_the_extrapolated_position() {
        use PlaybackState::*;
        let s = Duration::from_secs;
        // Regular progress while playing.
        assert!(!is_seek(
            &snap(7, Playing, 10_000),
            s(1),
            &snap(7, Playing, 11_000)
        ));
        // Jump forward / back, restart of the same track.
        assert!(is_seek(
            &snap(7, Playing, 10_000),
            s(1),
            &snap(7, Playing, 30_000)
        ));
        assert!(is_seek(
            &snap(7, Playing, 10_000),
            s(1),
            &snap(7, Playing, 0)
        ));
        // Paused: the position doesn't advance.
        assert!(!is_seek(
            &snap(7, Paused, 10_000),
            s(30),
            &snap(7, Paused, 10_000)
        ));
        assert!(is_seek(
            &snap(7, Paused, 10_000),
            s(1),
            &snap(7, Paused, 20_000)
        ));
        // Extrapolation is clamped to the duration.
        assert!(!is_seek(
            &snap(7, Playing, 59_000),
            s(10),
            &snap(7, Playing, 60_000)
        ));
        // Track changes, stops and the first track are not seeks.
        assert!(!is_seek(
            &snap(7, Playing, 30_000),
            s(1),
            &snap(8, Playing, 0)
        ));
        assert!(!is_seek(
            &snap(7, Playing, 30_000),
            s(1),
            &snap(7, Stopped, 0)
        ));
        assert!(!is_seek(
            &Snapshot::empty(),
            s(1),
            &snap(7, Playing, 30_000)
        ));
    }
}
