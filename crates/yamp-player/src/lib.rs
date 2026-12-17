//! yamp-player: the play queue (pure logic) and the player actor that drives `yamp-audio`.

mod actor;
mod plays;
mod queue;

pub use actor::{
    Command, EqQuery, EqResolver, Event, OutputKind, POSITION_TICK, PlayerConfig, PlayerError,
    PlayerHandle, PlayerState, Source, spawn,
};
pub use plays::{COUNT_AFTER, counts};
pub use queue::{Effect, EnqueuePosition, FastRng, Queue, QueueError, Rng, Status, shuffle};
