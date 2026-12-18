# Spec 049: TUI themes (style + palette)

## Goals
1. Let the user choose how the TUI is drawn: the current **classic** style (line borders,
   terminal background) or a new **filled** style (solid surfaces, no line borders).
2. Let the user choose a **palette**, in either style.
3. Make colours consistent across views: every colour in the TUI comes from a named
   **semantic role** (accent, highlight, dim, disabled, …), not from a hard-coded colour.
4. Nothing changes for existing users: the default is classic + the `terminal` palette,
   which looks exactly like today.

## Decisions
- D1. **Two settings, independent.** `style` = `classic` | `filled`, `palette` = one of
  the built-ins (D5). Every style works with every palette.
- D2. **Stored in `tui.toml`** as `style = "classic"` and `palette = "terminal"`
  (defaults). Unknown values fall back to the default with a warning, like the other
  settings. Saved when changed.
- D3. **Chosen only in the Settings view**: two rows, `Style` and `Palette`, each opening
  the existing choice picker. A choice applies at once (next frame), no restart. No
  hotkey.
- D4. **Semantic roles.** A palette maps each role to a `Style` (not just a colour), so a
  role can be a modifier: the `terminal` palette uses `DIM` for `dim` and `REVERSED` for
  `cursor`, which is how it reproduces today's look exactly. No view uses `Color::*`,
  `.dim()` or `.reversed()` directly any more; they ask for a role.

  | Group | Role | Used for (today's colour) |
  |---|---|---|
  | Surfaces (filled style only) | `base` | Screen background behind panels |
  | | `surface`, `surface_alt` | Panel body; alternate list rows (zebra) |
  | | `strip` | Unfocused title strip; unfocused list cursor |
  | | `screen` | Data displays: spectrum, waveform, EQ curve, the box's display window |
  | Text | `text` | Normal text |
  | | `dim` | Secondary text: labels, hints, inactive lyric lines, ruler (`.dim()`, grey shades) |
  | | `disabled` | Off/unavailable: unlit LEDs, gaps, empty progress, stopped state, built-in presets while off (`DarkGray`, 240) |
  | Interaction | `accent`, `on_accent` | Focus border/strip, current nav item, key bar keys, popup titles, volume LEDs; text on accent fills (`Cyan`, `Black`) |
  | | `cursor`, `cursor_inactive` | List cursor in the focused / unfocused pane (both `REVERSED` today) |
  | | `highlight` | Current lyric line, marked rows, filter text, fuzzy matches, prompt questions (`Yellow`) |
  | | `active` | Pressed keys, modes on, playing entry, `▶`, playhead (`Green`) |
  | Status | `success`, `warning`, `error` | Done/connected; running/connecting/paused/saving; failed/missing/error toast (`Green`, `Yellow`, `Red`) |
  | | `record` | `● REC`, recording counter (`Red`) |
  | Levels | `level_low`, `level_mid`, `level_high`, `peak` | Spectrum, level meters, EQ bars (green/yellow/red, white) |
  | Data | `segment` (2), `curve` | Alternating waveform segments; EQ response curve (`Cyan`/`Blue`, `LightCyan`) |
  | Devices | `key_face`, `key_edge`, `key_shadow` | Boombox keys (`Gray`, `DarkGray`) |
  | | `display`, `display_dim` | Text in the box's display window |
  | | `deck_*` | Cassette: frame, print, glass, tape, hub, stripes (its 12 fixed colours) |
  | Overlay | `backdrop` | Dimmed area behind popups (242 on 234) |

  The plan may merge or add roles as long as each colour on screen has exactly one
  meaning. Selected segment = `segment` + bold (not a third colour).
- D5. **Built-in palettes**, no user-defined ones:
  - `terminal` (default): ANSI colours and modifiers, follows the terminal's theme. In
    the filled style its surfaces use ANSI `Black`/`DarkGray`.
  - `graphite`: dark greys, cyan accent, teal display.
  - `amber`: near-black, orange accent, amber display (matches the cassette).
  - `light`: light greys, blue accent, dark text.

  All but `terminal` use the 256-colour palette (`Indexed`), no truecolor.
- D6. **Classic style uses the terminal's background and default text.** It never paints
  the surface roles (`base`, `surface*`, `strip`, `screen`); `text` is the terminal
  default. Everything else (accent, highlight, status, levels, devices, …) comes from the
  palette. So classic + `amber` = today's layout with amber accents.
- D7. **Filled style** (as in the `pixel_preview` mockup):
  - Every cell has a background. The screen is `base`; panes are `surface` panels.
  - A pane's top row is its **title strip** (`strip`, `dim` text); its sides and bottom
    are half-cell edges (`▐ ▌ ▀`, rounded corners `▗ ▖ ▝ ▘`). Focused: strip in `accent`
    with `on_accent` bold text, edges in `accent`. Unfocused: edges in `surface`
    (no visible frame). Panes without a title (box, nav) get a half-block top cap.
  - **Same inner rectangle as a bordered block** (1 cell on each side), so layouts,
    mouse hit areas, scrolling and sizes don't change between styles.
  - Nav bar: a filled panel with the views as chips (`surface_alt`); the current view in
    `accent`. Key bar: `base`-dark row, keys in `accent`.
  - Lists: zebra rows (`surface` / `surface_alt`); cursor = `cursor` / `cursor_inactive`
    fill.
  - Data displays (spectrum, waveform, EQ curve, display window) sit on `screen`; their
    glyphs and resolution don't change (braille stays). Unlit spectrum cells show a faint
    `disabled` floor.
  - Popups and floating boxes are panels with an accent title strip, over the
    `backdrop`.
  - Boombox keys: the same 3-row shape, a light top edge and a dark bottom edge drawn
    with half blocks over `surface`.
- D8. **One drawing entry point for chrome.** A `theme` module owns the style switch:
  pane (block vs panel, returning the inner rect), fill, nav, key bar, floating box,
  backdrop, list rows. Views don't branch on the style themselves, except where a widget
  needs a surface behind it.
- D9. **How views get the theme.** Views reach it through `App` (like settings). Pure
  renderers (`cassette`, `waveform`, `spectrum`) take the palette as an argument, so they
  stay pure and testable.

## Behaviour notes / risks
- **Test churn.** Many tests check `Color::*` or `REVERSED`; they will check roles of
  the active palette instead. Tests of the `terminal` palette must still pass unchanged
  in meaning, which proves the default look didn't move.
- **Fonts.** Half-block edges can show hairline seams with some fonts or line spacing;
  the classic style is the fallback.
- **16-colour terminals** approximate the 256-colour palettes badly; `terminal` is the
  safe choice there. No detection.
- **Light palette on a dark terminal in classic style**: semantic colours may have low
  contrast, because classic keeps the terminal background (D6). The user picks.
- Hard-coded colours are spread over ~15 files (≈134 `Color::*`, 76 `dim`, 14
  `reversed`). Moving them all is most of the work; the plan should be split.

## Out of scope
- User-defined palettes, a palette file format, truecolor.
- A hotkey to cycle palettes; previewing a palette while moving the picker cursor.
- Detecting the terminal's colour support or light/dark background.
- Changing glyphs or resolution of data displays (e.g. an eighth-block spectrum).
- Changing how focus is shown in the classic + `terminal` look (that is a separate
  request, see the `focus_preview` mockup).
