# Intent: configurable audio effect pipeline + parametric EQ

Status: **parked** (2026-12-04). Not specced yet; start with the interview, then
spec + plan.

## Idea
An audio pipeline made of nodes: each node takes the samples from the one before it,
changes them and passes the result on. The first effect is a parametric EQ with presets.
Later effects can be chained to build more complex ones.

Inspired by the 10-band parametric EQ with presets in github.com/AntonZubritski/yamp.

## Already agreed (2026-12-04)
- A chain of nodes, each one changing the signal and feeding the next.
- First node: a parametric EQ with presets.
- The design must allow more complex effects later, made by combining nodes.

## Starting point in the code
`crates/yamp-audio/src/node.rs` already has `AudioNode` (`configure`, in-place `process`,
`reset`) and `Pipeline` (an ordered `Vec`), run on the engine thread after the resampler
and before the volume `Sink`. Today the pipeline is always empty and fixed when the
engine is built. What's missing:
- changing the chain and its parameters at runtime (commands to the engine thread,
  without clicks: smooth parameter changes, or a short crossfade);
- node parameters and their storage (config file), and an API to read and change them;
- nodes that change the channel count or the length (in-place `&mut [f32]` doesn't allow
  it), and nodes with latency (lookahead limiters) and how that affects the position;
- branching/mixing (parallel paths, wet/dry), if "more complex effects" needs a graph
  rather than a line.

## Still open
- Line or graph: is a linear chain plus a wet/dry mix per node enough?
- EQ design: number of bands (fixed 10, or any number), filter types (peaking, low/high
  shelf, low/high pass), per-band freq/gain/Q, a preamp, clipping protection.
- Presets: built-in list, user presets in the config, per-song or per-tag presets?
- Which other effects come next (e.g. loudness gain from `loudness.md`, compressor/
  limiter, crossfeed, reverb)? The loudness gain should probably be a node in this chain.
- TUI: an EQ view (bands as sliders, preset cycle), and a bypass toggle.
- API: `audio.effects.get/set`-style methods and a WS event when they change.
- Does it apply to the remote stream (`streaming.md`)? Only if the stream is encoded
  from the daemon's pipeline output.
- Crate for the biquad filters (e.g. `biquad`) or hand-written.
