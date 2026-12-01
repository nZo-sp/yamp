# Module: yamp-player

## Purpose
Playback control: the play queue (pure logic). The player actor that drives `yamp-audio`
lands here in 001 task 8.

## Main files
- `crates/yamp-player/src/queue.rs`: `Queue`, `Effect`, `Status`, `EnqueuePosition`,
  `QueueError`, `Rng` / `FastRng` / `shuffle`.

## Queue
State: `songs: Vec<SongId>`, `current: Option<usize>`, `status`, `loop_on`. Volume and
position live in the actor and engine, not here.

Every command mutates the queue and returns an `Effect` for the engine:
`None | Load` (play `current_song()` from 0) `| Restart` (seek 0 and play) `| Resume | Pause | Stop`.

Commands: `play(all_playable, rng)`, `play_tags(matches, rng)`, `pause`, `toggle`, `stop`,
`next`, `prev(position_ms)`, `set_loop(Option<bool>)`, `clear`,
`enqueue(ids, position)` / `enqueue_shuffled(ids, position, rng)`. Behavior follows the
queue table in spec 001.

Choices where the spec is silent:
- `next`/`prev` always start playing the new song, even from Paused/Stopped.
- `next` with no current song starts at index 0. Past the end with loop off it gives
  Stopped, `current = None`, and `Effect::Stop` (or `None` if already stopped).
- `prev` restarts only when the status isn't Stopped and the position is > 3000 ms. At index
  0 with loop off it restarts index 0. With no current song it goes to the last song.
- `enqueue next|now` with no current song inserts at the front.
- Empty input: `play_tags` / `enqueue` give `QueueError::NoMatch`, and `play` on an empty
  queue with an empty library gives `EmptyLibrary`. State is unchanged in both cases.

## Invariants / gotchas
- `status != Stopped` ⇒ `current.is_some()`.
- `play`'s `all_playable` closure is only called when the queue is empty (it hits the DB).
- End of track = `next()`. The actor must cap consecutive decode failures, or a queue of
  broken files with loop on would spin.
- Shuffling only goes through the `Rng` trait. Tests use a deterministic RNG.
