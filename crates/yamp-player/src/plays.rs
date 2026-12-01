//! When a play counts (spec 010, P1): the time a track actually played since it was loaded
//! or restarted, against 50 % of its duration or 4 minutes, whichever comes first.

use std::time::Duration;

use tokio::time::Instant;
use yamp_library::SongId;

/// Played time after which a play always counts.
pub const COUNT_AFTER: Duration = Duration::from_secs(4 * 60);

/// Whether `played` is enough for a song of `duration_ms` (unknown: 4 minutes only).
pub fn counts(played: Duration, duration_ms: Option<u64>) -> bool {
    let threshold = duration_ms.map_or(COUNT_AFTER, |d| {
        COUNT_AFTER.min(Duration::from_millis(d / 2))
    });
    played > Duration::ZERO && played >= threshold
}

/// The played time of the loaded track.
#[derive(Debug, Default)]
pub struct PlayClock {
    song: Option<SongId>,
    played: Duration,
    /// Playing since then (time not yet added to `played`).
    since: Option<Instant>,
    counted: bool,
}

impl PlayClock {
    /// `song` was loaded or restarted: its count starts over.
    pub fn restart(&mut self, song: Option<SongId>) {
        *self = Self {
            song,
            ..Self::default()
        };
    }

    /// Adds the time played up to `now`, then records whether it plays from `now` on.
    pub fn advance(&mut self, now: Instant, playing: bool) {
        if let Some(since) = self.since {
            self.played += now.saturating_duration_since(since);
        }
        self.since = playing.then_some(now);
    }

    /// The song, once per load, when its played time has reached the threshold.
    pub fn take_count(&mut self, duration_ms: Option<u64>) -> Option<SongId> {
        if self.counted || !counts(self.played, duration_ms) {
            return None;
        }
        self.counted = self.song.is_some();
        self.song
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: Duration = Duration::from_secs(1);

    #[test]
    fn half_or_four_minutes() {
        assert!(!counts(Duration::ZERO, Some(0)));
        assert!(!counts(59 * S, Some(120_000)));
        assert!(counts(60 * S, Some(120_000)));
        // A 20-minute track counts after 4 minutes.
        assert!(!counts(239 * S, Some(1_200_000)));
        assert!(counts(240 * S, Some(1_200_000)));
        assert!(!counts(239 * S, None));
        assert!(counts(240 * S, None));
    }

    #[test]
    fn only_playing_time_counts_once_per_load() {
        let t0 = Instant::now();
        let at = |s: u64| t0 + Duration::from_secs(s);
        let song = Some(SongId(7));
        let mut c = PlayClock::default();
        c.restart(song);
        c.advance(at(0), true);
        c.advance(at(30), false); // paused after 30 s
        c.advance(at(100), true); // paused time doesn't count
        assert_eq!(c.take_count(Some(120_000)), None);
        c.advance(at(129), true);
        assert_eq!(c.take_count(Some(120_000)), None);
        c.advance(at(130), true);
        assert_eq!(c.take_count(Some(120_000)), song);
        c.advance(at(200), true);
        assert_eq!(c.take_count(Some(120_000)), None, "once per load");
        // A restart counts again.
        c.restart(song);
        c.advance(at(200), true);
        c.advance(at(261), false);
        assert_eq!(c.take_count(Some(120_000)), song);
        // No song: nothing to count.
        c.restart(None);
        c.advance(at(300), true);
        c.advance(at(900), true);
        assert_eq!(c.take_count(None), None);
    }
}
