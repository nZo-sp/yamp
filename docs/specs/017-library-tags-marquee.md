---
status: active
---
# Spec 017: Library tags marquee

## Goal

Let users read the complete tag list for a Library song without opening the song
detail popup, even when the Tags column is narrower than the list.

## Behavior

- The Library table's Tags cell is the only cell that scrolls.
- Only the currently selected Library row scrolls; other rows retain the normal
  truncated rendering.
- When the selected tag text fits its cell, it is rendered unchanged.
- When it does not fit, scrolling starts automatically after a short pause and
  loops continuously through the tag text with a visible separator gap.
- Moving the Library selection, changing the filter, or reloading the library
  resets the marquee phase for the newly selected row.
- The marquee is part of the existing TUI animation tick and does not add a
  timer while no overflowing selected Tags cell is visible.
- Existing filtering highlights, row selection styling, tag formatting, and
  narrow-terminal layout remain unchanged.

## Decisions

- Scope is Tags only, because the request is specifically about seeing all tags.
- Selection rather than hover or all rows keeps motion legible and avoids
  animating a whole table.
- Automatic looping avoids requiring a new keybinding.
- The existing pure marquee helper and frame clock are reused.

## Out of scope

- Marquee behavior for title, artist, album, or other columns.
- User-configurable speed, pause, or animation settings.
- Changes to the song detail editor or tag data model.

## Risks

- The app currently only schedules animation frames for playback and flashes;
  the animation predicate must include this Library-only condition without
  keeping the process awake unnecessarily.
- Rendering the marquee must preserve fuzzy-match highlight positions for the
  visible tag content.
