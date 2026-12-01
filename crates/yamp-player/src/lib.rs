//! yamp-player: the play queue (pure logic) and, later, the player actor.

mod queue;

pub use queue::{Effect, EnqueuePosition, FastRng, Queue, QueueError, Rng, Status, shuffle};
