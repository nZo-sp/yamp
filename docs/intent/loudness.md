# Intent: loudness normalization

Status: **parked** (2026-12-02). Not specced yet; start with the interview, then spec + plan.

## Idea
Play every song at a similar loudness.

## Already agreed (roadmap interview, 2026-12-01)
- Compute EBU R128 loudness per song in the background at scan time.
- Store the result in the library DB.
- Apply it as a playback gain in the audio pipeline.
- Use our own measurement, not ReplayGain tags from the files.

## Still open
- Target loudness (e.g. -14 / -18 LUFS) and whether it is configurable.
- Track vs album gain; peak/clipping protection.
- On/off setting (config, `settings.set`, TUI).
- Re-measure triggers (file changed, moved) and how progress is shown.
- Crate choice for the R128 meter (e.g. `ebur128`).
