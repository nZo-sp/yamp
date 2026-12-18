//! The play queue: pure state transitions, no I/O.
//!
//! Every command mutates the queue and returns an [`Effect`] telling the caller (the player
//! actor) what the audio engine must do. Invariant: `status != Stopped` implies
//! `current.is_some()`.

use yamp_library::SongId;

/// Position (ms) after which `prev` restarts the current song instead of going back.
pub const PREV_RESTART_MS: u64 = 3_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Playing,
    Paused,
    Stopped,
}

/// What the engine must do after a queue command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Effect {
    /// Nothing changed for the engine.
    None,
    /// Load `current_song()` and play it from the start.
    Load,
    /// Seek the loaded song to 0 and play.
    Restart,
    Resume,
    Pause,
    /// Stop and unload.
    Stop,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EnqueuePosition {
    /// Right after the current song.
    Next,
    /// At the end of the queue.
    End,
    /// Right after the current song, and jump to it.
    Now,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum QueueError {
    #[error("the library has no playable songs")]
    EmptyLibrary,
    #[error("no songs match")]
    NoMatch,
    #[error("queue index {index} is out of range (queue length {len})")]
    OutOfRange { index: usize, len: usize },
}

/// Source of randomness for shuffling (injectable for tests).
pub trait Rng {
    /// A uniform value in `0..n` (`n > 0`).
    fn below(&mut self, n: usize) -> usize;
}

/// Default RNG.
#[derive(Default)]
pub struct FastRng(fastrand::Rng);

impl Rng for FastRng {
    fn below(&mut self, n: usize) -> usize {
        self.0.usize(..n)
    }
}

/// Fisher–Yates shuffle.
pub fn shuffle(ids: &mut [SongId], rng: &mut dyn Rng) {
    for i in (1..ids.len()).rev() {
        ids.swap(i, rng.below(i + 1));
    }
}

#[derive(Debug, Clone)]
pub struct Queue {
    songs: Vec<SongId>,
    current: Option<usize>,
    status: Status,
    loop_on: bool,
}

impl Default for Queue {
    fn default() -> Self {
        Self::new()
    }
}

impl Queue {
    pub fn new() -> Self {
        Self {
            songs: Vec::new(),
            current: None,
            status: Status::Stopped,
            loop_on: false,
        }
    }

    pub fn songs(&self) -> &[SongId] {
        &self.songs
    }

    pub fn current(&self) -> Option<usize> {
        self.current
    }

    pub fn current_song(&self) -> Option<SongId> {
        self.current.and_then(|i| self.songs.get(i).copied())
    }

    pub fn status(&self) -> Status {
        self.status
    }

    pub fn loop_on(&self) -> bool {
        self.loop_on
    }

    /// `play` without arguments. `all_playable` is only called when the queue is empty.
    pub fn play(
        &mut self,
        all_playable: impl FnOnce() -> Vec<SongId>,
        rng: &mut dyn Rng,
    ) -> Result<Effect, QueueError> {
        if self.songs.is_empty() {
            let ids = all_playable();
            if ids.is_empty() {
                return Err(QueueError::EmptyLibrary);
            }
            return Ok(self.replace_shuffled(ids, rng));
        }
        Ok(match self.status {
            Status::Playing => Effect::None,
            Status::Paused => {
                self.status = Status::Playing;
                Effect::Resume
            }
            Status::Stopped => self.start_at(self.current.unwrap_or(0)),
        })
    }

    /// `play <tags>`: replaces the queue with the (shuffled) matches.
    pub fn play_tags(
        &mut self,
        matches: Vec<SongId>,
        rng: &mut dyn Rng,
    ) -> Result<Effect, QueueError> {
        if matches.is_empty() {
            return Err(QueueError::NoMatch);
        }
        Ok(self.replace_shuffled(matches, rng))
    }

    /// Replaces the queue with `ids` in this order and plays from index 0 (opening a
    /// playlist, spec 050). The actor skips unplayable songs as it does for `next`.
    pub fn replace(&mut self, ids: Vec<SongId>) -> Result<Effect, QueueError> {
        if ids.is_empty() {
            return Err(QueueError::NoMatch);
        }
        self.songs = ids;
        Ok(self.start_at(0))
    }

    pub fn pause(&mut self) -> Effect {
        if self.status != Status::Playing {
            return Effect::None;
        }
        self.status = Status::Paused;
        Effect::Pause
    }

    /// Pause when playing, otherwise `play`.
    pub fn toggle(
        &mut self,
        all_playable: impl FnOnce() -> Vec<SongId>,
        rng: &mut dyn Rng,
    ) -> Result<Effect, QueueError> {
        if self.status == Status::Playing {
            return Ok(self.pause());
        }
        self.play(all_playable, rng)
    }

    /// Stops playback; the queue and `current` are kept.
    pub fn stop(&mut self) -> Effect {
        if self.status == Status::Stopped {
            return Effect::None;
        }
        self.status = Status::Stopped;
        Effect::Stop
    }

    /// Next song (also used at the end of a track). Past the end: wraps with loop on,
    /// otherwise stops with no current song.
    #[allow(clippy::should_implement_trait)] // mirrors the `next` command, not an iterator
    pub fn next(&mut self) -> Effect {
        if self.songs.is_empty() {
            return Effect::None;
        }
        let next = self.current.map_or(0, |c| c + 1);
        if next < self.songs.len() {
            return self.start_at(next);
        }
        if self.loop_on {
            return self.start_at(0);
        }
        self.current = None;
        let was_stopped = self.status == Status::Stopped;
        self.status = Status::Stopped;
        if was_stopped {
            Effect::None
        } else {
            Effect::Stop
        }
    }

    /// Previous song, or restart the current one when more than 3 s in. At index 0 it
    /// wraps to the last song with loop on, otherwise restarts index 0. With no current
    /// song (stopped past the end) it goes to the last song.
    pub fn prev(&mut self, position_ms: u64) -> Effect {
        if self.songs.is_empty() {
            return Effect::None;
        }
        let last = self.songs.len() - 1;
        let Some(cur) = self.current else {
            return self.start_at(last);
        };
        if position_ms > PREV_RESTART_MS && self.status != Status::Stopped {
            self.status = Status::Playing;
            return Effect::Restart;
        }
        match cur {
            0 if self.loop_on => self.start_at(last),
            0 => self.start_at(0),
            c => self.start_at(c - 1),
        }
    }

    /// Sets the loop mode, or toggles it with `None`. Returns the new value.
    pub fn set_loop(&mut self, enabled: Option<bool>) -> bool {
        self.loop_on = enabled.unwrap_or(!self.loop_on);
        self.loop_on
    }

    /// Stops and empties the queue.
    pub fn clear(&mut self) -> Effect {
        let effect = self.stop();
        self.songs.clear();
        self.current = None;
        effect
    }

    /// Adds songs in the given order. On an empty queue every position behaves like
    /// "set the queue and play".
    pub fn enqueue(
        &mut self,
        ids: Vec<SongId>,
        position: EnqueuePosition,
    ) -> Result<Effect, QueueError> {
        if ids.is_empty() {
            return Err(QueueError::NoMatch);
        }
        if self.songs.is_empty() {
            self.songs = ids;
            return Ok(self.start_at(0));
        }
        let after_current = self.current.map_or(0, |c| c + 1);
        Ok(match position {
            EnqueuePosition::End => {
                self.songs.extend(ids);
                Effect::None
            }
            EnqueuePosition::Next => {
                self.songs.splice(after_current..after_current, ids);
                Effect::None
            }
            EnqueuePosition::Now => {
                self.songs.splice(after_current..after_current, ids);
                self.start_at(after_current)
            }
        })
    }

    /// Removes the entry at `index`. Removing the current song while playing or paused
    /// plays the entry that takes its place (past the end: like `next`, wrapping with loop
    /// on, else stopping). While stopped, the current index just moves along.
    pub fn remove(&mut self, index: usize) -> Result<Effect, QueueError> {
        self.check(index)?;
        self.songs.remove(index);
        let Some(cur) = self.current else {
            return Ok(Effect::None);
        };
        if index < cur {
            self.current = Some(cur - 1);
            return Ok(Effect::None);
        }
        if index > cur {
            return Ok(Effect::None);
        }
        if self.songs.is_empty() {
            self.current = None;
            return Ok(self.stop());
        }
        if self.status == Status::Stopped {
            self.current = (index < self.songs.len()).then_some(index);
            return Ok(Effect::None);
        }
        // `next` from the entry before the removed one lands on its replacement.
        self.current = index.checked_sub(1);
        Ok(self.next())
    }

    /// Removes every entry in `indices` in one step (duplicates collapse; any index out of
    /// range is an error and nothing is removed). Removing the current entry follows the
    /// `remove` rule, with the first remaining entry after it as the replacement.
    pub fn remove_many(&mut self, indices: &[usize]) -> Result<Effect, QueueError> {
        for &i in indices {
            self.check(i)?;
        }
        let mut gone = vec![false; self.songs.len()];
        for &i in indices {
            gone[i] = true;
        }
        let mut i = 0;
        self.songs.retain(|_| {
            i += 1;
            !gone[i - 1]
        });
        let Some(cur) = self.current else {
            return Ok(Effect::None);
        };
        // Entries kept before `cur`: its new index, or its replacement's if it went.
        let kept_before = gone[..cur].iter().filter(|g| !**g).count();
        if !gone[cur] {
            self.current = Some(kept_before);
            return Ok(Effect::None);
        }
        if self.songs.is_empty() {
            self.current = None;
            return Ok(self.stop());
        }
        if self.status == Status::Stopped {
            self.current = (kept_before < self.songs.len()).then_some(kept_before);
            return Ok(Effect::None);
        }
        self.current = kept_before.checked_sub(1);
        Ok(self.next())
    }

    /// Removes every queue entry whose song id is in `ids`.
    pub fn remove_songs(&mut self, ids: &[SongId]) -> Result<Effect, QueueError> {
        let indices = self
            .songs
            .iter()
            .enumerate()
            .filter_map(|(i, id)| ids.contains(id).then_some(i))
            .collect::<Vec<_>>();
        if indices.is_empty() {
            return Ok(Effect::None);
        }
        self.remove_many(&indices)
    }

    /// Moves the entry at `from` to `to` (both indexes in the current queue). The current
    /// song stays current; nothing is reloaded.
    pub fn move_entry(&mut self, from: usize, to: usize) -> Result<Effect, QueueError> {
        self.check(from)?;
        self.check(to)?;
        let id = self.songs.remove(from);
        self.songs.insert(to, id);
        if let Some(c) = self.current {
            self.current = Some(if c == from {
                to
            } else if from < c && to >= c {
                c - 1
            } else if from > c && to <= c {
                c + 1
            } else {
                c
            });
        }
        Ok(Effect::None)
    }

    /// Shuffles the queue while keeping the current song at its current index.
    pub fn shuffle(&mut self, rng: &mut dyn Rng) -> Effect {
        let Some(current) = self.current else {
            shuffle(&mut self.songs, rng);
            return Effect::None;
        };
        let mut rest: Vec<_> = self
            .songs
            .iter()
            .enumerate()
            .filter_map(|(i, &song)| (i != current).then_some(song))
            .collect();
        shuffle(&mut rest, rng);
        let mut rest = rest.into_iter();
        for (i, song) in self.songs.iter_mut().enumerate() {
            if i != current {
                *song = rest
                    .next()
                    .expect("rest has one entry per non-current slot");
            }
        }
        Effect::None
    }

    /// Plays the entry at `index`.
    pub fn jump(&mut self, index: usize) -> Result<Effect, QueueError> {
        self.check(index)?;
        Ok(self.start_at(index))
    }

    fn check(&self, index: usize) -> Result<(), QueueError> {
        if index < self.songs.len() {
            Ok(())
        } else {
            Err(QueueError::OutOfRange {
                index,
                len: self.songs.len(),
            })
        }
    }

    /// `enqueue` for tag matches: shuffles them first.
    pub fn enqueue_shuffled(
        &mut self,
        mut ids: Vec<SongId>,
        position: EnqueuePosition,
        rng: &mut dyn Rng,
    ) -> Result<Effect, QueueError> {
        shuffle(&mut ids, rng);
        self.enqueue(ids, position)
    }

    fn replace_shuffled(&mut self, mut ids: Vec<SongId>, rng: &mut dyn Rng) -> Effect {
        shuffle(&mut ids, rng);
        self.songs = ids;
        self.start_at(0)
    }

    fn start_at(&mut self, index: usize) -> Effect {
        self.current = Some(index);
        self.status = Status::Playing;
        Effect::Load
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use EnqueuePosition::{End, Next, Now};

    /// Deterministic RNG: `below` always returns 0, so the shuffle is a fixed rotation.
    struct ZeroRng;
    impl Rng for ZeroRng {
        fn below(&mut self, _: usize) -> usize {
            0
        }
    }

    fn ids(raw: &[i64]) -> Vec<SongId> {
        raw.iter().map(|&i| SongId(i)).collect()
    }

    fn raw(q: &Queue) -> Vec<i64> {
        q.songs().iter().map(|s| s.0).collect()
    }

    /// A queue `[1..=n]`, playing `current`.
    fn playing(n: i64, current: usize) -> Queue {
        let mut q = Queue::new();
        q.enqueue(ids(&(1..=n).collect::<Vec<_>>()), End).unwrap();
        if current > 0 {
            q.current = Some(current);
        }
        q
    }

    fn no_library() -> Vec<SongId> {
        panic!("library must not be queried")
    }

    #[test]
    fn shuffle_uses_the_rng_and_keeps_all_songs() {
        let mut v = ids(&[1, 2, 3, 4]);
        shuffle(&mut v, &mut ZeroRng);
        assert_eq!(v, ids(&[2, 3, 4, 1]));
        let mut v: Vec<SongId> = ids(&(0..100).collect::<Vec<_>>());
        shuffle(&mut v, &mut FastRng::default());
        let mut sorted = v.clone();
        sorted.sort_by_key(|s| s.0);
        assert_eq!(sorted, ids(&(0..100).collect::<Vec<_>>()));
    }

    // --- play ---

    #[test]
    fn play_on_empty_queue_shuffles_the_library_and_plays_index_0() {
        let mut q = Queue::new();
        assert_eq!(q.play(|| ids(&[1, 2, 3]), &mut ZeroRng), Ok(Effect::Load));
        assert_eq!(raw(&q), [2, 3, 1]);
        assert_eq!(q.current(), Some(0));
        assert_eq!(q.current_song(), Some(SongId(2)));
        assert_eq!(q.status(), Status::Playing);
    }

    #[test]
    fn play_on_empty_queue_with_empty_library_fails() {
        let mut q = Queue::new();
        assert_eq!(
            q.play(Vec::new, &mut ZeroRng),
            Err(QueueError::EmptyLibrary)
        );
        assert_eq!(q.status(), Status::Stopped);
        assert!(q.songs().is_empty());
    }

    #[test]
    fn play_when_paused_resumes() {
        let mut q = playing(3, 1);
        q.pause();
        assert_eq!(q.play(no_library, &mut ZeroRng), Ok(Effect::Resume));
        assert_eq!(q.status(), Status::Playing);
        assert_eq!(q.current(), Some(1));
    }

    #[test]
    fn play_when_stopped_plays_current() {
        let mut q = playing(3, 2);
        q.stop();
        assert_eq!(q.play(no_library, &mut ZeroRng), Ok(Effect::Load));
        assert_eq!(q.current(), Some(2));
        assert_eq!(q.status(), Status::Playing);
    }

    #[test]
    fn play_when_stopped_without_current_plays_index_0() {
        let mut q = playing(2, 1);
        q.next(); // past the end, loop off
        assert_eq!(q.current(), None);
        assert_eq!(q.play(no_library, &mut ZeroRng), Ok(Effect::Load));
        assert_eq!(q.current(), Some(0));
    }

    #[test]
    fn play_when_playing_is_a_noop() {
        let mut q = playing(3, 1);
        assert_eq!(q.play(no_library, &mut ZeroRng), Ok(Effect::None));
        assert_eq!(q.current(), Some(1));
    }

    // --- play <tags> ---

    #[test]
    fn play_tags_replaces_a_non_empty_queue() {
        let mut q = playing(3, 2);
        assert_eq!(q.play_tags(ids(&[7, 8, 9]), &mut ZeroRng), Ok(Effect::Load));
        assert_eq!(raw(&q), [8, 9, 7]);
        assert_eq!(q.current(), Some(0));
        assert_eq!(q.status(), Status::Playing);
    }

    #[test]
    fn play_tags_on_empty_queue() {
        let mut q = Queue::new();
        assert_eq!(q.play_tags(ids(&[5]), &mut ZeroRng), Ok(Effect::Load));
        assert_eq!(raw(&q), [5]);
    }

    // --- replace ---

    #[test]
    fn replace_keeps_the_order_and_starts_at_0() {
        let mut q = playing(3, 2);
        q.pause();
        assert_eq!(q.replace(ids(&[9, 7, 9])), Ok(Effect::Load));
        assert_eq!(raw(&q), [9, 7, 9]);
        assert_eq!(q.current(), Some(0));
        assert_eq!(q.status(), Status::Playing);
    }

    #[test]
    fn replace_with_nothing_leaves_state_unchanged() {
        let mut q = playing(3, 1);
        assert_eq!(q.replace(Vec::new()), Err(QueueError::NoMatch));
        assert_eq!(raw(&q), [1, 2, 3]);
        assert_eq!(q.current(), Some(1));
    }

    #[test]
    fn play_tags_without_match_leaves_state_unchanged() {
        let mut q = playing(3, 1);
        q.pause();
        assert_eq!(
            q.play_tags(Vec::new(), &mut ZeroRng),
            Err(QueueError::NoMatch)
        );
        assert_eq!(raw(&q), [1, 2, 3]);
        assert_eq!(q.current(), Some(1));
        assert_eq!(q.status(), Status::Paused);
    }

    // --- pause / toggle ---

    #[test]
    fn pause_only_affects_playing() {
        let mut q = playing(2, 0);
        assert_eq!(q.pause(), Effect::Pause);
        assert_eq!(q.status(), Status::Paused);
        assert_eq!(q.pause(), Effect::None);
        q.stop();
        assert_eq!(q.pause(), Effect::None);
        assert_eq!(q.status(), Status::Stopped);
        assert_eq!(Queue::new().pause(), Effect::None);
    }

    #[test]
    fn toggle_flips_play_and_pause() {
        let mut q = playing(2, 0);
        assert_eq!(q.toggle(no_library, &mut ZeroRng), Ok(Effect::Pause));
        assert_eq!(q.toggle(no_library, &mut ZeroRng), Ok(Effect::Resume));
        assert_eq!(q.status(), Status::Playing);
    }

    #[test]
    fn toggle_when_stopped_plays() {
        let mut q = playing(2, 1);
        q.stop();
        assert_eq!(q.toggle(no_library, &mut ZeroRng), Ok(Effect::Load));
        assert_eq!(q.current(), Some(1));
        let mut empty = Queue::new();
        assert_eq!(empty.toggle(|| ids(&[4]), &mut ZeroRng), Ok(Effect::Load));
        assert_eq!(raw(&empty), [4]);
    }

    // --- stop ---

    #[test]
    fn stop_keeps_queue_and_current() {
        let mut q = playing(3, 1);
        assert_eq!(q.stop(), Effect::Stop);
        assert_eq!(q.status(), Status::Stopped);
        assert_eq!(q.current(), Some(1));
        assert_eq!(raw(&q), [1, 2, 3]);
        assert_eq!(q.stop(), Effect::None);
    }

    #[test]
    fn stop_from_paused() {
        let mut q = playing(3, 1);
        q.pause();
        assert_eq!(q.stop(), Effect::Stop);
        assert_eq!(q.status(), Status::Stopped);
    }

    // --- next ---

    #[test]
    fn next_moves_forward() {
        let mut q = playing(3, 0);
        assert_eq!(q.next(), Effect::Load);
        assert_eq!(q.current(), Some(1));
        assert_eq!(q.status(), Status::Playing);
    }

    #[test]
    fn next_at_end_without_loop_stops_with_no_current() {
        let mut q = playing(3, 2);
        assert_eq!(q.next(), Effect::Stop);
        assert_eq!(q.current(), None);
        assert_eq!(q.status(), Status::Stopped);
        assert_eq!(raw(&q), [1, 2, 3]);
    }

    #[test]
    fn next_at_end_with_loop_wraps() {
        let mut q = playing(3, 2);
        q.set_loop(Some(true));
        assert_eq!(q.next(), Effect::Load);
        assert_eq!(q.current(), Some(0));
        assert_eq!(q.status(), Status::Playing);
    }

    #[test]
    fn next_single_song_with_loop_restarts_it() {
        let mut q = playing(1, 0);
        q.set_loop(Some(true));
        assert_eq!(q.next(), Effect::Load);
        assert_eq!(q.current(), Some(0));
    }

    #[test]
    fn next_when_paused_or_stopped_plays_the_next_song() {
        let mut q = playing(3, 0);
        q.pause();
        assert_eq!(q.next(), Effect::Load);
        assert_eq!((q.current(), q.status()), (Some(1), Status::Playing));
        q.stop();
        assert_eq!(q.next(), Effect::Load);
        assert_eq!((q.current(), q.status()), (Some(2), Status::Playing));
    }

    #[test]
    fn next_without_current_starts_at_0() {
        let mut q = playing(2, 1);
        q.next(); // stopped past the end
        assert_eq!(q.next(), Effect::Load);
        assert_eq!(q.current(), Some(0));
    }

    #[test]
    fn next_at_end_when_already_stopped_needs_no_engine_action() {
        let mut q = playing(2, 1);
        q.stop();
        assert_eq!(q.next(), Effect::None);
        assert_eq!(q.current(), None);
    }

    #[test]
    fn next_on_empty_queue_does_nothing() {
        let mut q = Queue::new();
        assert_eq!(q.next(), Effect::None);
        assert_eq!(q.status(), Status::Stopped);
    }

    // --- prev ---

    #[test]
    fn prev_after_3s_restarts_current() {
        let mut q = playing(3, 1);
        assert_eq!(q.prev(3_001), Effect::Restart);
        assert_eq!(q.current(), Some(1));
        assert_eq!(q.status(), Status::Playing);
    }

    #[test]
    fn prev_at_exactly_3s_goes_back() {
        let mut q = playing(3, 1);
        assert_eq!(q.prev(3_000), Effect::Load);
        assert_eq!(q.current(), Some(0));
    }

    #[test]
    fn prev_when_paused_after_3s_restarts_and_plays() {
        let mut q = playing(3, 1);
        q.pause();
        assert_eq!(q.prev(10_000), Effect::Restart);
        assert_eq!(q.status(), Status::Playing);
    }

    #[test]
    fn prev_at_index_0_without_loop_restarts_index_0() {
        let mut q = playing(3, 0);
        assert_eq!(q.prev(500), Effect::Load);
        assert_eq!(q.current(), Some(0));
    }

    #[test]
    fn prev_at_index_0_with_loop_wraps_to_last() {
        let mut q = playing(3, 0);
        q.set_loop(Some(true));
        assert_eq!(q.prev(500), Effect::Load);
        assert_eq!(q.current(), Some(2));
    }

    #[test]
    fn prev_without_current_goes_to_last() {
        let mut q = playing(3, 2);
        q.next(); // stopped past the end
        assert_eq!(q.prev(0), Effect::Load);
        assert_eq!(q.current(), Some(2));
        assert_eq!(q.status(), Status::Playing);
    }

    #[test]
    fn prev_when_stopped_ignores_position() {
        let mut q = playing(3, 2);
        q.stop();
        assert_eq!(q.prev(9_999), Effect::Load);
        assert_eq!(q.current(), Some(1));
    }

    #[test]
    fn prev_on_empty_queue_does_nothing() {
        assert_eq!(Queue::new().prev(10_000), Effect::None);
    }

    // --- loop ---

    #[test]
    fn loop_sets_or_toggles() {
        let mut q = Queue::new();
        assert!(!q.loop_on());
        assert!(q.set_loop(None));
        assert!(!q.set_loop(None));
        assert!(q.set_loop(Some(true)));
        assert!(q.set_loop(Some(true)));
        assert!(!q.set_loop(Some(false)));
    }

    // --- clear ---

    #[test]
    fn clear_stops_and_empties() {
        let mut q = playing(3, 1);
        assert_eq!(q.clear(), Effect::Stop);
        assert!(q.songs().is_empty());
        assert_eq!(q.current(), None);
        assert_eq!(q.status(), Status::Stopped);
    }

    #[test]
    fn clear_when_stopped_needs_no_engine_action() {
        let mut q = playing(3, 1);
        q.stop();
        assert_eq!(q.clear(), Effect::None);
        assert!(q.songs().is_empty());
        assert_eq!(Queue::new().clear(), Effect::None);
    }

    // --- enqueue ---

    #[test]
    fn enqueue_on_empty_queue_sets_and_plays_for_every_position() {
        for pos in [Next, End, Now] {
            let mut q = Queue::new();
            assert_eq!(q.enqueue(ids(&[4, 5]), pos), Ok(Effect::Load), "{pos:?}");
            assert_eq!(raw(&q), [4, 5]);
            assert_eq!(q.current(), Some(0));
            assert_eq!(q.status(), Status::Playing);
        }
    }

    #[test]
    fn enqueue_next_inserts_after_current() {
        let mut q = playing(3, 1);
        assert_eq!(q.enqueue(ids(&[8, 9]), Next), Ok(Effect::None));
        assert_eq!(raw(&q), [1, 2, 8, 9, 3]);
        assert_eq!(q.current(), Some(1));
        assert_eq!(q.next(), Effect::Load);
        assert_eq!(q.current_song(), Some(SongId(8)));
    }

    #[test]
    fn enqueue_end_appends() {
        let mut q = playing(3, 1);
        assert_eq!(q.enqueue(ids(&[8]), End), Ok(Effect::None));
        assert_eq!(raw(&q), [1, 2, 3, 8]);
        assert_eq!(q.current(), Some(1));
    }

    #[test]
    fn enqueue_now_inserts_and_jumps() {
        let mut q = playing(3, 1);
        q.pause();
        assert_eq!(q.enqueue(ids(&[8, 9]), Now), Ok(Effect::Load));
        assert_eq!(raw(&q), [1, 2, 8, 9, 3]);
        assert_eq!(q.current(), Some(2));
        assert_eq!(q.status(), Status::Playing);
    }

    #[test]
    fn enqueue_without_current_inserts_at_front() {
        let mut q = playing(2, 1);
        q.next(); // stopped past the end
        assert_eq!(q.enqueue(ids(&[9]), Next), Ok(Effect::None));
        assert_eq!(raw(&q), [9, 1, 2]);
        assert_eq!(q.status(), Status::Stopped);
        assert_eq!(q.enqueue(ids(&[7]), Now), Ok(Effect::Load));
        assert_eq!(raw(&q), [7, 9, 1, 2]);
        assert_eq!(q.current(), Some(0));
    }

    #[test]
    fn enqueue_keeps_status_when_not_now() {
        let mut q = playing(2, 0);
        q.stop();
        q.enqueue(ids(&[5]), End).unwrap();
        assert_eq!(q.status(), Status::Stopped);
        assert_eq!(q.current(), Some(0));
    }

    #[test]
    fn enqueue_nothing_fails_and_changes_nothing() {
        let mut q = Queue::new();
        assert_eq!(q.enqueue(Vec::new(), Now), Err(QueueError::NoMatch));
        assert_eq!(q.status(), Status::Stopped);
        assert!(q.songs().is_empty());
    }

    #[test]
    fn enqueue_shuffled_shuffles_tag_matches() {
        let mut q = playing(1, 0);
        assert_eq!(
            q.enqueue_shuffled(ids(&[7, 8, 9]), End, &mut ZeroRng),
            Ok(Effect::None)
        );
        assert_eq!(raw(&q), [1, 8, 9, 7]);
    }

    // --- track end ---

    #[test]
    fn track_end_advances_like_next_through_the_whole_queue() {
        let mut q = playing(3, 0);
        assert_eq!(q.next(), Effect::Load);
        assert_eq!(q.next(), Effect::Load);
        assert_eq!(q.next(), Effect::Stop);
        assert_eq!(q.current(), None);
        // Then `play` starts over from the top without touching the library.
        assert_eq!(q.play(no_library, &mut ZeroRng), Ok(Effect::Load));
        assert_eq!(q.current(), Some(0));
    }

    // --- remove / move / jump ---

    #[test]
    fn remove_before_after_and_out_of_range() {
        let mut q = playing(4, 2); // [1 2 3* 4]
        assert_eq!(q.remove(0), Ok(Effect::None));
        assert_eq!((raw(&q), q.current()), (vec![2, 3, 4], Some(1)));
        assert_eq!(q.remove(2), Ok(Effect::None));
        assert_eq!((raw(&q), q.current()), (vec![2, 3], Some(1)));
        assert_eq!(
            q.remove(5),
            Err(QueueError::OutOfRange { index: 5, len: 2 })
        );
        assert_eq!(raw(&q), vec![2, 3]);
    }

    #[test]
    fn remove_current_plays_its_replacement() {
        let mut q = playing(3, 1); // [1 2* 3]
        assert_eq!(q.remove(1), Ok(Effect::Load));
        assert_eq!((raw(&q), q.current_song()), (vec![1, 3], Some(SongId(3))));
        assert_eq!(q.status(), Status::Playing);

        // The last entry: past the end stops, or wraps with loop on.
        assert_eq!(q.remove(1), Ok(Effect::Stop));
        assert_eq!(
            (raw(&q), q.current(), q.status()),
            (vec![1], None, Status::Stopped)
        );
        let mut q = playing(3, 2);
        q.set_loop(Some(true));
        assert_eq!(q.remove(2), Ok(Effect::Load));
        assert_eq!(q.current(), Some(0));

        // The only entry: the queue empties and stops.
        let mut q = playing(1, 0);
        assert_eq!(q.remove(0), Ok(Effect::Stop));
        assert_eq!((q.songs().len(), q.current()), (0, None));

        // Paused counts as active: the replacement is loaded and plays.
        let mut q = playing(2, 0);
        q.pause();
        assert_eq!(q.remove(0), Ok(Effect::Load));
        assert_eq!(q.current_song(), Some(SongId(2)));
    }

    #[test]
    fn remove_current_while_stopped_loads_nothing() {
        let mut q = playing(3, 1);
        q.stop();
        assert_eq!(q.remove(1), Ok(Effect::None));
        assert_eq!(
            (q.current_song(), q.status()),
            (Some(SongId(3)), Status::Stopped)
        );
        assert_eq!(q.remove(1), Ok(Effect::None));
        assert_eq!(q.current(), None, "removed the last entry");
        // Nothing current: removing anything is plain.
        assert_eq!(q.remove(0), Ok(Effect::None));
        assert!(q.songs().is_empty());
    }

    #[test]
    fn remove_many_keeps_or_shifts_the_current_entry() {
        let mut q = playing(5, 2); // [1 2 3* 4 5]
        assert_eq!(q.remove_many(&[4, 0, 0]), Ok(Effect::None));
        assert_eq!((raw(&q), q.current()), (vec![2, 3, 4], Some(1)));
        assert_eq!(
            q.remove_many(&[0, 3]),
            Err(QueueError::OutOfRange { index: 3, len: 3 })
        );
        assert_eq!(raw(&q), vec![2, 3, 4], "nothing removed on error");
        assert_eq!(q.remove_many(&[]), Ok(Effect::None));
        assert_eq!(raw(&q), vec![2, 3, 4]);
    }

    #[test]
    fn remove_many_with_the_current_entry() {
        // Playing: the first remaining entry after it plays.
        let mut q = playing(5, 1); // [1 2* 3 4 5]
        assert_eq!(q.remove_many(&[1, 2, 0]), Ok(Effect::Load));
        assert_eq!(
            (raw(&q), q.current_song(), q.status()),
            (vec![4, 5], Some(SongId(4)), Status::Playing)
        );
        // Nothing left after it: stops (or wraps with loop on).
        let mut q = playing(4, 2);
        assert_eq!(q.remove_many(&[2, 3]), Ok(Effect::Stop));
        assert_eq!((raw(&q), q.current()), (vec![1, 2], None));
        let mut q = playing(4, 2);
        q.set_loop(Some(true));
        assert_eq!(q.remove_many(&[3, 2]), Ok(Effect::Load));
        assert_eq!(q.current_song(), Some(SongId(1)));
        // Everything: empties and stops.
        let mut q = playing(3, 1);
        assert_eq!(q.remove_many(&[0, 1, 2]), Ok(Effect::Stop));
        assert_eq!((q.songs().len(), q.current()), (0, None));
        // Stopped: current moves to the replacement, nothing loads.
        let mut q = playing(4, 1);
        q.stop();
        assert_eq!(q.remove_many(&[0, 1]), Ok(Effect::None));
        assert_eq!(
            (q.current_song(), q.status()),
            (Some(SongId(3)), Status::Stopped)
        );
        assert_eq!(q.remove_many(&[0, 1]), Ok(Effect::None));
        assert_eq!(q.current(), None, "removed through the end");
    }

    #[test]
    fn move_keeps_the_current_song() {
        let cases = [
            // (from, to, expected queue, expected current index); start [1 2 3* 4 5]
            (2, 0, vec![3, 1, 2, 4, 5], 0),
            (0, 4, vec![2, 3, 4, 5, 1], 1),
            (4, 0, vec![5, 1, 2, 3, 4], 3),
            (0, 2, vec![2, 3, 1, 4, 5], 1),
            (4, 2, vec![1, 2, 5, 3, 4], 3),
            (3, 4, vec![1, 2, 3, 5, 4], 2),
            (1, 1, vec![1, 2, 3, 4, 5], 2),
        ];
        for (from, to, want, cur) in cases {
            let mut q = playing(5, 2);
            assert_eq!(q.move_entry(from, to), Ok(Effect::None));
            assert_eq!((raw(&q), q.current()), (want, Some(cur)), "{from}->{to}");
            assert_eq!(q.current_song(), Some(SongId(3)));
        }
        let mut q = playing(2, 0);
        assert!(q.move_entry(0, 2).is_err());
        assert!(q.move_entry(2, 0).is_err());
        assert_eq!(raw(&q), vec![1, 2]);
    }

    #[test]
    fn remove_songs_removes_duplicate_queue_entries() {
        let mut q = playing(4, 2);
        q.songs = vec![SongId(1), SongId(2), SongId(2), SongId(4)];
        q.current = Some(2);
        assert_eq!(q.remove_songs(&[SongId(2)]), Ok(Effect::Load));
        assert_eq!(q.songs(), &[SongId(1), SongId(4)]);
        assert_eq!(q.current_song(), Some(SongId(4)));
    }

    #[test]
    fn shuffle_keeps_current_song_and_index() {
        let mut q = playing(5, 2);
        assert_eq!(q.shuffle(&mut ZeroRng), Effect::None);
        assert_eq!(raw(&q), vec![2, 4, 3, 5, 1]);
        assert_eq!(q.current(), Some(2));
        assert_eq!(q.current_song(), Some(SongId(3)));
        assert_eq!(q.status(), Status::Playing);
    }

    #[test]
    fn shuffle_without_current_shuffles_everything() {
        let mut q = Queue::new();
        q.enqueue(ids(&[1, 2, 3]), End).unwrap();
        q.stop();
        q.current = None;
        assert_eq!(q.shuffle(&mut ZeroRng), Effect::None);
        assert_eq!(raw(&q), vec![2, 3, 1]);
        assert_eq!(q.current(), None);
    }

    #[test]
    fn jump_plays_the_entry() {
        let mut q = playing(3, 0);
        q.stop();
        assert_eq!(q.jump(2), Ok(Effect::Load));
        assert_eq!((q.current(), q.status()), (Some(2), Status::Playing));
        assert_eq!(
            q.jump(2),
            Ok(Effect::Load),
            "jumping to the current song reloads it"
        );
        assert!(q.jump(3).is_err());
    }
}
