---
status: active
spec: docs/specs/049-themes.md
depends_on: [docs/plans/049-themes-part1.md]
---
# Plan 049 part 2: views on roles

## Scope
Move every view's own colours and modifiers to spec D4 roles, give data displays and
devices their filled look (`screen`, key edges, display window), and guard against new
hard-coded colours. Ends with the docs, changelog and the spec's review.

Invariant for every task: classic + `terminal` renders exactly as before.

## Files / modules touched
- `views/now_playing.rs` (box full/compact, mini player, keys, modes line, progress,
  level meters, volume LEDs)
- `views/spectrum.rs`, `views/anim.rs`, `views/eq.rs`, `views/eq_response.rs`
- `views/queue.rs`, `views/song.rs`, lyrics drawing in `now_playing.rs`
- `views/recorder.rs`, `views/cassette.rs`, `views/waveform.rs`, `views/rec_editor.rs`,
  `views/rec_meta.rs`, `views/meta_form.rs`
- `views/download.rs`, `views/library.rs`, `views/logs.rs`, `views/settings.rs`,
  `views/help.rs`, `views/one_time.rs`, `views/quit.rs`, `views/input.rs`
- tests in those files and `crates/yamp-tui/src/app/*_tests.rs`
- docs: `docs/modules/tui.md`, `docs/reference.md`, `CHANGELOG.md`, `AGENTS.md`

## Tasks
- [x] 1. [L] Now playing box and mini player: display window (`screen` bg in filled,
  `display`/`display_dim` text), modes line (`active` when on, `dim` off), progress
  (`active` played, `disabled` rest), play-state symbol (`active`/`warning`/`disabled`),
  level meters and volume LEDs (`level_*`, `accent`, `disabled`), boombox keys
  (`key_face`/`key_edge`/`key_shadow`, pressed = `active`; filled: half-block edges over
  `surface`), compact box, mini player badges (`record`). Tests updated to roles.
- [x] 2. [M] Spectra: `spectrum::equalizer` and `anim::equalizer`/`eq_color` take the
  palette (`level_low/mid/high`, `peak`, `disabled`); filled: bars area on `screen` with
  the faint `disabled` floor; frequency labels `dim`. Used by the Now playing Spectrum
  pane, the box panel, the mini player and the EQ view.
  Done: both take the `Theme`; `eq_color` became `anim::level_style`. Peak dots share
  their bar's braille cell, so they keep the row's level colour (`peak` is unused for
  now). Floor: `⣀` (braille) / `▁` (fake bars) in `disabled` on unlit cells.
- [x] 3. [M] Lyrics pane (current line `highlight` bold, others `dim`, `needs sync`
  title), queue (playing entry `active` bold, `(missing)` `error`), song modal
  (`error`, `dim`, form highlights).
  Done: the `needs sync` title stays plain text; song modal tags list `accent`, cursor
  `cursor`. The edit form's own colours move with `meta_form` in task 6.
- [x] 4. [M] EQ view: profile list marks (`active` target, `disabled` built-ins while
  off), editor sliders and dB scale, response curve (`curve`), prompt hints; filled:
  editor graph on `screen`.
  Done: new level role `cut` (Blue in `terminal`) for a slider's bar below 0 dB; boost
  `level_low`, knob `peak` (`highlight` selected), track and scale `display_dim` (on the
  screen). Built-ins while off went from `DIM` to `disabled` (DarkGray), as the spec says.
- [x] 5. [L] Recorder deck: `cassette` takes the palette (`deck_*` roles, counter/lamp
  `record`/`warning`/`dim`), recorder panel badges and source picker, save note
  (`warning`). Each palette's `deck_*` values picked by eye against the mockup.
  Done: `cassette::draw` takes the `Palette`. New `deck.ink` (label name, stopped counter;
  `White` in `terminal`). The mockups were already gone, so the decks are: `terminal` and
  `amber` today's deck, `graphite` cyan/teal stripes, `light` blue stripes. The "save
  note" is the sessions list's `unsaved` state (`warning`).
- [x] 6. [M] Recorder editor: `waveform` takes the palette (segments `segment[i]`, selected
  bold, gaps `disabled`, playhead `active`, proposal `highlight`, ruler `dim`, cursor
  column `cursor`); filled: wave area on `screen`; segment list and metadata pane
  (inherited values `dim`), meta/gap form.
  Done: `waveform::draw` takes the `Palette`. Selected segment = its `segment` colour +
  bold (the light variants are gone, per D4); strip text `on_accent`, `▼` `peak` bold;
  the playhead column `on_accent` on `active`. Editor info line: proposal `highlight`,
  saving `warning` bold, `▶` `active`. Segment list cursor `cursor` (unfocused stays
  bold). `theme::fg_of` is public for renderers.
- [x] 7. [M] Remaining views: Download (job states → `warning`/`success`/`error`, `✓`),
  Library, Logs (level colours), Settings table (errors, headings), help overlay,
  one-time notice, quit, input prompts.
  Done: Settings headings and help sections `accent` bold; choices, prompts and `[y/N]`
  questions `highlight` bold (like the quit dialog); row cursor `cursor`. Library tags
  column `accent`; a missing song is `error` plus `dim`'s modifiers (Red + DIM in
  `terminal`, plain `error` where `dim` is a colour). One-time, quit and input had no
  colours of their own.
- [x] 8. [S] Guard test: scan `crates/yamp-tui/src/views/*.rs` (non-test code) and fail
  on `Color::`, `.dim()`, `.reversed()`, `Modifier::DIM`, `Modifier::REVERSED` outside
  `theme.rs`. Also the `Stylize` colour shorthands (`.yellow()`, `.green()`, `.red()`,
  `.cyan()`, …): task 6 found some.
  Done: `views::tests::views_use_no_hard_coded_colours` (also `.on_<colour>()`); it cuts
  each file at its top-level `#[cfg(test)]` and skips `//` comment lines.
- [ ] 9. [M] Docs and review: `docs/modules/tui.md` (roles per view), `docs/reference.md`,
  `CHANGELOG.md` entry, delete the untracked mockups in `crates/yamp-tui/examples/`.
  Review the diff of both parts against the spec; the user runs every view in each
  style × palette by hand. Once documented, delete the spec and both plans and update
  the `AGENTS.md` index and *Current state*; status `done`.

## Review notes
