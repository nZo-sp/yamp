# Module: yamp-player

## Purpose
Playback control: the play queue (pure logic) and the player actor that drives
`yamp-audio` (D3).

## Main files
- `crates/yamp-player/src/queue.rs`: `Queue`, `Effect`, `Status`, `EnqueuePosition`,
  `QueueError`, `Rng` / `FastRng` / `shuffle`.
- `crates/yamp-player/src/actor.rs`: `spawn`, `PlayerHandle`, `Command`, `Source`, `Event`,
  `PlayerState`, `PlayerConfig`, `OutputKind`, `PlayerError`, `POSITION_TICK` (500 ms).

## Queue
State: `songs: Vec<SongId>`, `current: Option<usize>`, `status`, `loop_on`. Volume and
position live in the actor and engine, not here.

Every command mutates the queue and returns an `Effect` for the engine:
`None | Load` (play `current_song()` from 0) `| Restart` (seek 0 and play) `| Resume | Pause | Stop`.

Commands: `play(all_playable, rng)`, `play_tags(matches, rng)`, `pause`, `toggle`, `stop`,
`next`, `prev(position_ms)`, `set_loop(Option<bool>)`, `clear`,
`enqueue(ids, position)` / `enqueue_shuffled(ids, position, rng)`, `remove(index)`,
  `remove_many(indices)`, `remove_songs(ids)`, `move_entry(from, to)`, `shuffle(rng)`, `jump(index)`. `shuffle` keeps
the current song at its index and randomizes all other entries; with no current song it
randomizes the whole queue. It returns `Effect::None` and does not reload audio.
Behavior follows the queue table in spec 001.
Index commands give `QueueError::OutOfRange` (state unchanged) for an index ≥ the length.

Choices where the spec is silent:
- `next`/`prev` always start playing the new song, even from Paused/Stopped.
- `next` with no current song starts at index 0. Past the end with loop off it gives
  Stopped, `current = None`, and `Effect::Stop` (or `None` if already stopped).
- `prev` restarts only when the status isn't Stopped and the position is > 3000 ms. At index
  0 with loop off it restarts index 0. With no current song it goes to the last song.
- `enqueue next|now` with no current song inserts at the front.
- `remove`: before the current entry → `current` shifts down; after it → nothing else.
  The current entry while Playing/Paused → its replacement (same index) is loaded and
  plays; if it was the last entry, like `next` past the end (wrap with loop on, else Stopped
  with no current song). The only entry → empty queue, Stopped. While Stopped → no load;
  `current` stays on the same index (or `None` past the end).
- `remove_many`: checks every index before changing anything; duplicates collapse; one
  step. Same rule as `remove`, with the first kept entry after the current one as its
  replacement (its index = kept entries before the current one). Empty list → no-op (the
  dispatcher rejects it first).
- `move_entry`: `current` follows the same song; `Effect::None`.
- `shuffle`: current song and index stay fixed; queue order changes through `QueueChanged`,
  while playback status, position, and loop mode are unchanged.
- `jump`: `start_at(index)` (Playing, `Load`), even for the current entry.
- Empty input: `play_tags` / `enqueue` give `QueueError::NoMatch`, and `play` on an empty
  queue with an empty library gives `EmptyLibrary`. State is unchanged in both cases.

## Player actor
`spawn(PlayerConfig { library_root, volume, output: Cpal(requested_device) | Null(spec) }, LibraryHandle)`
starts the engine and a tokio task (must run inside a runtime). It owns the `Queue`, an
`Arc<Engine>` and the library handle.

- `PlayerHandle` (cloneable): `send(Command).await -> Result<(), PlayerError>` returns once
  the queue and engine effect is applied; `state().await -> Result<PlayerState, PlayerError>` (snapshot);
  `subscribe()` → `broadcast::Receiver<Event>`; `spectrum()` → the engine's `Spectrum`
  (see `audio.md`; called directly, not through the actor). The actor ends when all handles drop.
- `Command`: `Play | PlayTags(TagExpr) | Pause | Toggle | Stop | Next | Prev | Seek(ms) |
   SetVolume(u8) | SetLoop(Option<bool>) | Clear | Remove(index) | RemoveMany(indices) | RemoveSongs(ids) | Move { from, to } | Shuffle | Jump(index) | Enqueue { source: Songs(ids) | Tags(expr), position }
  | SetLibraryRoot(path)` (new folder for resolving `rel_path`; the loaded song keeps playing).
- `Event`: `StatusChanged`, `TrackChanged { index, song, duration_ms }` (also on a reload of
  the same index), `Position { position_ms }`, `QueueChanged { songs, current }`,
  `VolumeChanged`, `LoopChanged`, `Error(msg)`, `Played { song }`. Events are computed by diffing the queue
  before/after each command or engine event.
- Play counting (spec 010, `plays.rs`): `PlayClock` adds the wall time spent in `Playing`
  since the track was loaded or restarted (`Effect::Restart`); `counts(played, duration)` =
  ≥ 50 % of the duration or `COUNT_AFTER` (4 min), whichever is first (4 min only when the
  duration is unknown). `count_play` runs before each command / engine event (so time up
  to a skip or track end counts for the old track), after each change and on each
  position tick; it emits `Event::Played { song }` once per load. The actor writes
  nothing; the daemon records the play.
- Position ticks: a 500 ms `Interval` polled only while `Playing` (reset on entering
  Playing). `Seek`, `Stop` and a `prev` restart emit one `Position` at once. Idle = no
  timers, no CPU.
- `duration_ms` is `None` whenever there is no current song.
- Track end → `next()`. If it ends while paused, the next song is loaded but stays paused.
  A `TrackEnded` while Stopped is ignored.
- Song paths: `library_root.join(song.rel_path)`. Missing or undecodable songs emit
  `Error` and are skipped (`next()`), so `send` can succeed with the queue Stopped.
- `engine.load` blocks until the first packet decodes, so it runs via `spawn_blocking`.
- Volume and the requested cpal output are held by the daemon configuration; the settings
  service persists both. A missing cpal output falls back to `Null` for the daemon run.

## Invariants / gotchas
- `status != Stopped` ⇒ `current.is_some()`.
- `play`'s `all_playable` closure is only called when the queue is empty (it hits the DB).
- End of track = `next()`. The actor caps consecutive failures (load errors + every engine
  `Error`, device errors included) at the queue length, then emits `Error` and stops, so a queue of broken
  files with loop on can't spin. The counter resets on any user command and on a clean
  track end.
- Stale `TrackEnded`: the engine emits events before handling its next command, so after
  a successful `load` the actor drains its engine channel, dropping `TrackEnded` (errors are
  still forwarded). This relies on the new track not ending before the drain; a load
  generation on engine events would make it exact. A `prev` restart does not drain.
- Shuffling only goes through the `Rng` trait. Tests use a deterministic RNG.
