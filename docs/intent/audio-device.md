# Intent: audio device recovery + output picker

Status: **specced** (2026-12-03). See [spec 020](../specs/020-audio-device.md) and
[plan 026](../plans/026-audio-device.md).

## Idea
Keep playing through device changes, and let the user choose the output device.

## Already agreed (roadmap interview, 2026-12-01)
- Auto-recover: pick up a device that shows up after the daemon started (today it falls
  back to a null output), and fall back to another device when the current one disappears.
- TUI output picker to choose the device.
- The chosen device is saved in the config.

## Resolved
- Use one-second device-list polling plus immediate recovery from fatal stream errors.
- Switch back to the saved device automatically when it returns.
- Pause briefly, discard queued samples, and resume from the last heard position.
- Expose `audio.devices`, `audio.set_device`, snapshot/settings audio status, and
  `audio_devices_changed` / `audio_output_changed` events.
- Provide both a Settings choice row and a Now playing output popup.
