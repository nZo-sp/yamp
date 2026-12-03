# Spec 020: audio device recovery and output picker

Status: **agreed** (2026-12-03).

Touches `yamp-audio`, `yamp-player`, `yamp-proto`, `yampd`, and `yamp-tui`.

## Problem

The daemon currently opens cpal's default output device once. A device that appears
after startup is not adopted, a device that disappears can leave playback on the null
fallback, and the user cannot choose an output. A selected output must survive daemon
restarts and clients must be able to display the actual output.

## Goals

1. Recover from an output device disappearing without losing the current track or position.
2. Discover devices that appear after startup, including when playback is paused or idle.
3. Let the user choose an output, including returning to the system default.
4. Persist the requested choice in `config.toml`.
5. Expose available, requested, and active output state through the API and events.
6. Show the active output in Settings, with a picker available there and as a popup.

## Decisions

| # | Decision | Why |
|---|---|---|
| D1 | Use hybrid detection: poll cpal's output-device list every 1 second while the daemon is running, and also react to fatal stream errors immediately. | Polling is backend-independent and finds devices while idle; stream errors reduce recovery latency. `DeviceChanged` remains informational unless the stream is actually unusable. |
| D2 | Persist the selected device by its cpal device name. `null`/missing means “system default”. | cpal exposes a portable name but no portable stable identifier. The requested name is therefore best-effort; an unavailable name falls back to the default device and remains selected for automatic return. |
| D3 | When the selected device returns, switch back to it automatically. If it is unavailable, use the system default; if no device exists, use the null output and keep retrying. | The saved choice is a preference, not a one-time command. Playback must remain useful during temporary device loss. |
| D4 | Device changes briefly pause the output, flush the output ring, and resume from the last heard position. The decoder and queue remain intact. | Prevents old-format samples from reaching a new stream while keeping audible position stable. |
| D5 | The active output is identified separately from the requested output. The API reports `default`, `null`, or the cpal device name for each. | A saved device can be unavailable while another device is active; Settings must show the truth. |
| D6 | Add `audio.devices` and `audio.set_device`. `audio.devices` is read-only and returns the device list plus requested and active outputs. `audio.set_device` accepts a device name or `null` for default, applies immediately, and persists the setting. | Separates discovery from mutation and permits a picker to refresh without changing settings. |
| D7 | Broadcast `audio_devices_changed` when the list or requested choice changes, and `audio_output_changed` when the active output changes. Include the same complete audio status in each event. | TUI toasts can describe transitions while Settings can render the current active output without polling. |
| D8 | Include audio status in the connect snapshot and retain `settings.get`/`settings.set` for the persisted requested device. | New clients render correctly immediately; existing settings plumbing remains the source of truth for config. |
| D9 | Settings gets an “Output device” choice row showing the requested value and an “Output” read-only row showing the active value. Enter/arrow selection uses the device list. A separate output popup is available from the Now playing view and uses the same apply action. | Satisfies both persistent configuration and quick switching without duplicating behavior. |
| D10 | If a requested device is unavailable, selecting it is still accepted and saved, with an info toast that playback is using the fallback. Selecting an invalid name is rejected only if it was not in the latest list. | Users can select a device during a transient race and the daemon can return to it automatically. |

## API

### `audio.devices`

`audio.devices {}` returns:

```json
{
  "devices": ["Built-in Audio", "USB DAC"],
  "requested": "USB DAC",
  "active": {"kind": "device", "name": "Built-in Audio"}
}
```

`requested` is `null` for the system default. `active.kind` is `device`, `default`,
or `null`; `name` is present only for `device`.

### `audio.set_device`

`audio.set_device {"name": "USB DAC"}` selects and persists a named device.
`{"name": null}` selects the system default. The response is the complete audio
status. The operation is rejected with `invalid_params` for a non-null name not
present in the current device list; a device can subsequently disappear and be
handled by the fallback rules above.

### Events and snapshot

`audio_devices_changed` and `audio_output_changed` carry:

```json
{
  "devices": ["Built-in Audio", "USB DAC"],
  "requested": "USB DAC",
  "active": {"kind": "device", "name": "Built-in Audio"}
}
```

The snapshot carries the same audio status. The event is broadcast to all clients;
the TUI turns active-output transitions and fallback into info toasts. Repeated
poll results with no change emit nothing.

`settings.get` includes `output_device` (`null` for default), and `settings.set`
accepts the same field. `settings.set` applies the selection and returns the
complete settings; `audio.set_device` is the immediate picker-oriented equivalent.

## Behaviour

- The daemon enumerates devices at startup and once per second thereafter. List
  comparisons are by device name. Enumeration failures keep the last known list and
  are logged; they do not stop playback.
- The requested device is preferred, then the system default, then the null output.
  The daemon retries both enumeration and opening a preferred device.
- A selected or recovered cpal output is opened paused. On a device switch, the
  engine pauses briefly, discards queued samples, seeks the current decoder to the
  last reported position, rebuilds conversion for the new format, and resumes if
  playback was active. If paused before the switch, it stays paused.
- If no output can be opened, the null output continues consuming audio so position
  and track progression remain usable. When a real device becomes available, the
  engine switches back and resumes from the current position.
- The active output shown to clients is the actual stream: `null` while no real
  device is open, `default` when the system default is active, and `device` with
  its name for an explicitly opened device.
- Old clients ignore the new event variants and snapshot fields through the existing
  serde compatibility behavior.

## TUI

- Settings displays the requested device as a choice row, with `default` plus the
  currently enumerated device names, and displays the active output read-only.
- Enter/arrow changes submit `audio.set_device`; successful changes update the
  row and show an info toast. Device-list events rebuild the choices without
  moving the cursor unexpectedly.
- Now playing provides an output popup listing `default`, every known device, and
  the current active output. `Esc` cancels; Enter applies. The popup is also
  mouse-clickable and uses the standard modal backdrop.
- `audio_output_changed` produces a toast for fallback, recovery, and user changes.
  Device-list-only changes update Settings silently.

## Risks

- Device names are not guaranteed unique or stable across backend restarts; duplicate
  names must be de-duplicated for the picker and documented in logs.
- Polling may wake the audio worker once per second while idle, but avoids a separate
  thread and is negligible.
- Re-seeking at a device switch can repeat or skip a small amount around device
  latency; the position is kept at the engine's last acknowledged sink position.
- cpal host enumeration and stream opening are backend-dependent and must remain
  best-effort.

## Out of scope

- Per-song or per-queue output routing.
- Volume or equalizer settings per device.
- Stable OS-specific device IDs or a device-management abstraction beyond cpal.
- Selecting input, MIDI, Bluetooth profile, or host backend.
