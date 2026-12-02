# Intent: audio device recovery + output picker

Status: **parked** (2026-12-02). Not specced yet; start with the interview, then spec + plan.

## Idea
Keep playing through device changes, and let the user choose the output device.

## Already agreed (roadmap interview, 2026-12-01)
- Auto-recover: pick up a device that shows up after the daemon started (today it falls
  back to a null output), and fall back to another device when the current one disappears.
- TUI output picker to choose the device.
- The chosen device is saved in the config.

## Still open
- How to detect device changes with cpal (polling the device list vs. stream errors) and
  how often.
- When the saved device comes back: switch back to it automatically or not.
- What happens to playback during the switch (pause vs. keep going, position kept).
- API shape (e.g. `audio.devices`, a `settings` field) and events for clients.
- Where the picker lives in the TUI (Settings, popup, key).
