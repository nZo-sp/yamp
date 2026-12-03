# Spec 016: current queue shuffle

## Goals
- Let clients shuffle the existing queue without replacing it.
- Keep the currently playing song and its queue position fixed.
- Expose the operation through the daemon method layer, REST, WebSocket, and TUI.

## Behavior
- `queue.shuffle` shuffles every queue entry except the current entry.
- When there is no current entry, the whole queue is shuffled.
- An empty or one-entry queue is a successful no-op.
- Playback status, current index, position, loop mode, and loaded audio are unchanged.
- The operation emits the normal `queue_changed` event when the queue order changes; no
  `track_changed` or playback effect is produced.
- Randomness is supplied by the player's injectable `Rng`, preserving deterministic tests.

## API
- Add `queue.shuffle` to `Method`.
- Add `POST /queue/shuffle`; it takes an empty object and returns the queue snapshot.
- WebSocket clients may call the same method.

## TUI
- Add a queue-pane action/key for shuffle and show it in the key bar/help.
- The action sends `queue.shuffle`; the queue refreshes through the normal event path.

## Risks and out of scope
- Shuffle order is random and cannot be undone.
- No persistent shuffle mode or reshuffle-on-next behavior is added.
- Existing untracked intent files are preserved.
