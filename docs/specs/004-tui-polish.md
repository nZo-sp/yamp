# Spec 004: TUI polish (transport buttons, animation, shadows, mouse)

Status: **agreed** (2026-12-01).

TUI only (`yamp-tui`). No daemon or protocol change.

## Problem
The TUI works but looks flat: nothing on screen shows that a song is playing apart from a
`▶` and a progress bar that jumps every 500 ms; the player controls are only listed in the
help; popups have no depth; volume is a plain number.

## Goals
1. It is obvious at a glance that music is playing (or paused).
2. The player controls are visible as buttons, each labelled with its key, and usable
   with the mouse.
3. Popups stand out from the view behind them.
4. No cost while idle: no timer runs when nothing animates.

## Decisions
| # | Decision | Why |
|---|---|---|
| P1 | **Transport buttons** in the Now playing box: `⏮ p`, `⏯ space`, `⏹ s`, `⏭ n`, `🔁 L`, each showing its key. A button flashes (reversed) for ~150 ms when its key is pressed or it is clicked; `🔁 L` stays lit while loop is on. | User request. Visual feedback that a key was taken. |
| P2 | **LED volume bar**: `− ■■■■■■■■■■■■■□□□□□□□ +  65%`, 20 segments of 5 %, lit segments coloured green → yellow → red towards 100 %. | User choice among ramp / fader / LED. |
| P3 | **Mouse support** (mouse capture on). Click a transport button = its key; click a volume segment = set that volume, wheel over the bar = ±5, click `−`/`+` = ±5; click on the progress bar = seek there; click a header tab = switch view. Other mouse input is ignored. Terminal text selection then needs Shift+drag. | User accepted the selection trade-off. |
| P4 | **Fake equalizer** next to the title (`▁▃▅▇…`, ~10 columns): animated while playing, flat bars while paused, hidden when stopped. Generated, not real audio. | User choice. Real levels would need the daemon to stream audio data. |
| P5 | **Pulsing play icon**: `▶` alternates bright/dim while playing; `⏸` blinks while paused. The Now playing tab title gets a `♪` while playing. | Proposal accepted. |
| P6 | **Smooth progress**: between `position` events (every 500 ms) the TUI estimates the position from the local clock (last event position + elapsed time while playing, clamped to the duration); each event resets it. Thicker bar `━` with a `●` knob. | Proposal accepted. |
| P7 | **Scrolling title**: a title wider than its space scrolls sideways (marquee) while playing; otherwise it is cut with `…`. | Proposal accepted. |
| P8 | **Popup shadow + rounded borders**: popups get a 1-cell shadow to the right and below, made by dimming the cells behind (not clearing them); all blocks use rounded borders; popup titles use the accent colour. No fade-in effect (no new dependency). | User choice: shadow only. |
| P9 | **Frame timer only when needed**: a ~100 ms tick runs while the state is Playing or Paused (blinking) or a button flash is pending; otherwise the loop stays event-driven as today. | Keeps goal 4 and the current "no timers while idle" design. |

## Behaviour notes
- Mouse capture must be turned off on exit, before the lyrics editor runs (and back on
  after), and on panic, or the terminal is left sending mouse codes.
- Clicks are matched against the areas drawn in the last frame.
- Keys keep working exactly as today; buttons are another way to send the same commands.

## Risks
- Emoji width (`🔁`, `⏯`) varies across terminals and fonts; if it breaks alignment, use
  narrow symbols (`↻`, `⏯︎`) instead (decide in the plan/task).
- Redrawing at 10 fps costs a little CPU while playing; ratatui only writes changed cells.

## Out of scope
- Real spectrum or level meters (needs daemon audio analysis + streaming).
- An audio equalizer (the daemon has none).
- Popup fade-in or other effects needing `tachyonfx`.
- Mouse on lists (select / scroll rows) and in modals.
