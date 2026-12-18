# Module: yamp-tui (TUI library)

## Purpose
Terminal client (`ratatui` + `crossterm`), run by the `yamp` binary (see `yamp.md`). Talks
to the daemon only over `/ws` (D2); starting a daemon is the binary's job.

## Main files
- `crates/yamp-tui/src/lib.rs`: `run(addr, owned_pid)`: current-thread tokio runtime,
  `ratatui::init()`/`restore()`, mouse capture on/off (`set_mouse_capture`, also in a
  panic hook chained before ratatui's). `owned_pid` = pid of a daemon this process started.
- `crates/yamp-tui/src/mouse.rs`: `Hits` (click areas of the last frame, `RefCell`,
  cleared at the start of `views::draw`, pushed by the views while drawing, each tagged
  with the popup layer it was drawn in: 0 = view, n = n-th modal), `Hit` (`Button`,
  `Volume`, `VolumeStep`, `Progress`, `Nav`, `List { list: ListId, first
  }`, `EqSlider(n)`: a left click or drag sets the gain of the row,
  `MouseAction::EqGain`), `action(hits, layer, status, ev)` → `MouseAction` (pure, tested) and `Clicks`
  (double-click detection: same row of the same list within `DOUBLE_CLICK`, 400 ms).
- `crates/yamp-tui/src/tag_filter.rs`: the filter row's tag terms (spec 014 D2–D4):
  `parse(query) -> Parsed { text, terms }` (space tokens outside `"`, `#a|b` / `-#a|b`,
  quotes stripped, tags trimmed + lowercased, incomplete terms dropped),
  `Parsed::matches(tags)` (exact; terms AND), `hint(query, known)` (known tags starting
  with the last `|` alternative of a trailing unquoted `#prefix`, unless it is already a
  known tag).
- `crates/yamp-tui/src/fuzzy.rs`: `song_line` (`title — artist · album  #tag …`, the library
  pane's lines) and
  `Fuzzy` (`nucleo-matcher`, smart case and normalization; `filter(query, lines)` →
  indices best first, ties in input order, blank query = all; `highlights` → matched
  `char` indices).
- `crates/yamp-tui/src/route.rs`: key routing (spec 024): `LayerId` (`Root`, `Overlay`,
  `Main`, `Modal`, `Song(SongLayer)`, `Pane`, `Filter`, `SettingsEdit`, `SettingsDoc`, `EqPrompt`), `Path` (root
  first, last = target), `Phase`, `Flow` (`Pass`/`Handled`/`Block`), `Ctx`, `KeyLayer` (`on_key`,
  `child` = open sub-layer), `blocks(id)` (blocking layers), `Layers` (resolves an id to
  its handler) and `dispatch` (capture root → parent of the target, then bubble target →
  root; first non-`Pass` ends it); `Binding`/`KeyPat` (key, typed text or any key)
  and `lookup` (best-ranked match: needs-a-modifier > key > text > any key).
- `crates/yamp-tui/src/client.rs`: `Client<T>` + connection task.
- `crates/yamp-tui/src/state.rs`: `Store` (daemon state mirror, including audio devices,
  `playlists` (snapshot + `playlists_changed`),
  active output and the recorder: see *Recorder*) and `Conn`.
- `crates/yamp-tui/src/app.rs`: `App` event loop, keymap, `View` (nav order: Now playing,
  Library, Playlists, Download, Recorder, EQ, Logs, Settings), `Pane` (focusable parts of a view), `Modal` (song, output-device and
  recorder-source popups over the view), `Tag` (what a reply is for).
- `crates/yamp-tui/src/app/`: `App` tests, child modules of `app` (so they reach private
  fields), one file per area (`eq_tests.rs`, `lyrics_tests.rs`, `settings_tests.rs`,
  `mouse_tests.rs`, …). Shared helpers (`owning_app`, `render`, `rows`, `click`, `wheel`,
  `song`, …) are in `test_support.rs`; helpers used by one file stay in it.
- `crates/yamp-tui/src/settings.rs`: `TuiSettings` (S6: `spectrum_fps`, one of
  `FPS_CHOICES` 10/20/30, default 30; `peak_hold_ms`, one of `PEAK_HOLD_CHOICES` 0..1000,
  default 400; `peak_fall_ms` (full-height fall time), one of `PEAK_FALL_CHOICES`
  250..2000, default 750; `editor`, blank by default; `show_spectrum` / `show_lyrics` /
  `show_queue`, the Now playing panes (`shows`/`toggle` by `NowPane`), default off/on/on;
  `seen_notices`, ids of closed one-time notices, unknown ids kept; `style` /
  `palette`, names from `UiStyle::NAMES` / `Palette::NAMES`, default `classic` /
  `terminal`, `theme()` builds the `Theme`), TOML at `path_from_env()` =
  `$XDG_CONFIG_HOME/yamp/tui.toml` (else `~/.config/…`; `%APPDATA%\yamp\tui.toml` on Windows; `~/Library/Application Support/yamp/tui.toml` on macOS, XDG ignored, `macos_path` pure). `load` → defaults when missing
  (no warning) or unreadable/invalid/out of range (with a warning); `save` creates the
  folder. `lib::run` calls `App::load_settings` (a warning → error toast); nothing is
  written until a setting changes (`App::save_settings`, errors → toast).
- `crates/yamp-tui/src/theme.rs` (spec 049): `UiStyle` (`Classic` | `Filled`), `Palette`
  (one `Style` per semantic role: surfaces `base`/`surface`/`surface_alt`/`strip`/`screen`,
  text, interaction, status, levels, data, devices, `deck: Deck`, `backdrop`; built-ins
  `TERMINAL`, `GRAPHITE`, `AMBER`, `LIGHT`, `Palette::named`), `Theme { style, palette }`
  (`Copy`, `App.theme`, rebuilt by `App::apply_settings`; default classic + terminal =
  the original look). Classic never paints surfaces and keeps the terminal's default text
  (`surface()` / `text()` return an empty style). The chrome API is the one place that
  switches on the style: `pane(f, area, title, focused)`, `boxed`, `floating`, `popup`,
  `toast`, `nav_frame` / `nav_titles` / `nav_chip` / `nav_sep`, `backdrop`, `fill`,
  `cursor(focused)`, `hints`; each returns the same inner rect (1 cell in) in both
  styles, so layouts and hit areas don't move. Filled (`Theme::panel`): the inside
  cleared to `surface` + `text`; the top row a title strip (`strip` + `dim`, focused:
  `accent` fill, `on_accent` bold) or, without a title, a `▄` cap with `▗ ▖` corners;
  sides `▐ ▌` and bottom `▀` with `▝ ▘` corners in the edge colour (focused: accent,
  else the panel colour, so no frame shows); the outer half of an edge cell keeps the
  cell's background (`base`, or the backdrop under a floating box). `views::draw` fills
  the whole frame with `base` first; `Theme::screen(buf, area)` paints a data display
  (`screen` + `display`) in filled only. Views take every colour and fading modifier from
  a role (`theme.palette.*`, `Theme::cursor`, `accent_fill`, `hints`); the test
  `views::tests::views_use_no_hard_coded_colours` fails on `Color::`, `.dim()`,
  `.reversed()`, `Modifier::DIM`/`REVERSED` and `Stylize` colour shorthands in non-test
  view code. Common mappings: secondary text `dim`; off/unavailable `disabled`; prompts,
  questions and current choices `highlight` bold; headings `accent` bold; job and
  provider states `warning` (running) / `success` (done) / `error` (failed); a missing
  library song `error` plus `dim`'s modifiers. `cassette::draw` takes the `Palette`
  (`deck.*`, `deck.ink` for the label and stopped counter).
- `crates/yamp-tui/src/notice.rs`: `Notice { text, level: Info | Error, until }`, the
  toast; info expires after `INFO_TTL` (3 s), errors after `ERROR_TTL` (5 s).
- `crates/yamp-tui/src/lrc.rs`: `Lrc::parse(text)` (L10: `[mm:ss(.f{1,3})]` stamps, several per
  line, `[offset:±ms]` with positive = earlier; gap tags `[+T]`/`[-T]` (`T` = `mm:ss(.f)` or
  `hh:mm:ss(.f)`) on their own line shift every later line's stamps, adding up (spec 008 S5);
  tag lines and unstamped lines dropped; sorted, stable) and `line_at(position_ms)` (last line whose time has come, `None` before the first).
- `crates/yamp-tui/src/editor.rs`: `edit(text, ext, configured)` runs the configured editor,
  else `$VISUAL`/`$EDITOR`, else `vi` (`notepad` on Windows), on a temp file and returns its
  contents. Commands may include arguments. Unix: `sh -c` with the path as a positional
  argument. Windows: `cmd` with a raw `/S /C "<command> "<path>""` line (`Command::arg`
  would escape the quotes as `\"`, which `cmd` mangles). `code` (also `code.cmd`/`.exe`, any
  path, quoted or not) without `--wait`/`-w` gets ` --wait`, since it otherwise returns at once.
- `crates/yamp-tui/src/views/`: per-view state, key handling and rendering. `mod.rs`:
  `draw` (nav pane, then the view; every view but Now playing and the Recorder starts with
  the one-row mini player (spec 046 D6, `now_playing::draw_mini`: transport symbols
  (`Button::TRANSPORT`, no EQ keys; pressed ones in `active`) as `Hit::Button`s, `title — artist`
  marquee, an optional one-row live spectrum (no peak dots) when it fits, progress bar
  `Hit::Progress` with the time, a `record` `● REC m:ss` badge (`Hit::Nav(Recorder)`) while
  recording or paused, `vol N%`); modals cover the whole main area, mini row
  included), `Action` (what a view asks the app to do), nav pane (`draw_nav`), key bar, toast, quit and delete dialogs, `fmt_ms`,
  `fit` (longest prefix within a cell width, for table cells);
  `queue.rs`: `QueuePane` (the queue pane, any section: a `ListPane` over `title — artist`
  lines, playing entry `▶` + `active` bold, `(missing)` `error`, `ListPane::selectable`; `sync`, `queue_changed` (clears
  the marks, then `sync`), `cursor` = entry index, `on_key` (`S` sends `queue.shuffle`) and
  `draw` (title ` Queue (N) `, plus `· <playlist> ` when `Queue.playlist` links it and
  `• modified ` when that link is `dirty`);
  `now_playing.rs`: the player box above the queue pane. Full layout (12 rows): display window
  (pulsing icon, marquee title, artist — album, mode row `modes_line`: `EQ ON · <matched
  profile>` (`EqState.active` named as in the EQ view: `default` / `#tag` / `◇ genre` /
  `♪ this song`, `(preview)` while previewing) or `EQ off`, `LOUD on/off`, `↻ REPEAT
  on/off`, `active` when on, `dim` off; `━●─` progress), right panel (2-row
  equalizer, replaced while the Spectrum pane is shown by `L`/`R` level meters in the
  volume LED style (`level_meters`: each row its channel's smoothed sample peak and peak
  marker from `SpectrumBars::channels`, -40..0 dBFS at 2 dB a segment), LED volume `VOL ■■□…` with `−`/`+` under the first/last segment), and a row
  of boombox keys (`Button::ALL`: ⏮ ⏹ ▶ ⏸ ⏭ ↻ `EQ` `LOUD` `SPEC` `LYRC` `QUEU`, the last three
  pane toggles held while their pane is shown (`Button::pane`, keys `1`/`2`/`3` in Now
  playing → `Action::TogglePane` → `App::toggle_pane` flips the setting and saves;
  the compact box shows `Button::COMPACT`, without them); `draw_key`, 3 rows: raised = `▁`
  edge, `key_face`, `▔` edge (`key_edge`/`key_shadow`; filled: half-block edges over
  `surface`); pressed = same rows, face lit in `active` (the one colour of pressed keys
  and modes on; the compact row uses it too), a `key_shadow` `▁` top edge and no bottom edge; the face shows `<symbol> <key>` (`▶ ␣`, `LOUD O`), symbol only on
  5-cell keys; ▶/⏸/↻ held by the player state, `EQ`/`LOUD` by `Store.eq`
  `enabled`/`loudness`; any key flashes pressed for `FLASH` after use; the whole 3-row
  rect is the click target; `key_row` picks the first that fits: 8-cell keys one apart,
  7-cell one apart, 7-cell touching, else 5-cell touching). Compact layout (6 rows,
  one-line buttons) when the main area is under 20 rows or 62 columns. In the full layout
  the area below the box holds the panes the toggles show (`pane_areas`, spec 046 D4):
  the Spectrum pane on top, full width, 40 % (min 5 rows; all the room when alone;
  braille bars with peak dots + frequency labels via `eq::{bar_areas, draw_bars,
  draw_labels}`, no bars with the `eq::spectrum_note` reason in the title, not focusable), then lyrics left, queue
  right (50/50), stacked (lyrics on top, 33 %) under 80 columns, or one of them full width.
  `App::panes` lists only the shown lyrics/queue panes (maybe none: `main_path` then ends
  at `Main`, `Tab` does nothing); `App::pane` falls back from a hidden focused pane to the
  default, else the first shown. `draw_lyrics` by `Store.lyrics`: timed
  lyrics roll (current line `highlight` bold in the middle row, `♪` for a blank one, others
  `dim`, centred; before the first stamp line 0 sits in the middle, unhighlighted; lyrics
  with `needs_sync` roll the same way with no line highlighted and ` Lyrics · needs sync `
  as the title); plain lyrics are static centred text from `App.lyrics_pane.scroll`
  (`now_playing::LyricsPane`, clamped so the last line stays at the bottom; `.rows` = text
  rows of the last draw;
  `Hit::List(ListId::Lyrics)` for the wheel); none → `no lyrics`. Compact layout: queue
  only. The full layout's equalizer draws the live spectrum (the fake one when the daemon
  is too old; the compact layout always uses the fake one, it doesn't subscribe);
  `eq.rs`: the EQ view (spec 038): `EqView` (`profiles: ListPane` with one line per
  profile, `default` / `#tag` / `◇ genre` + dim `built-in` (spec 039: presets not
  overridden, after the tags, dimmed while `genre_presets` is off) / `♪ title — artist`;
  `listed(&EqState)` builds it; `edited`
  target (`▶`, the active one at the first sync, the default when its profile goes;
  kept equal to the Profiles cursor: `sync` moves the cursor to it (`select_target`), and
  `follow_cursor` makes a moved cursor's profile the edited one with its stored curve,
  dropping edits; `App::on_key`/`on_mouse` end with `follow_eq_cursor` →
  `EqController::follow`); `active` = `EqState.active` as synced;
  `curve` in the editor; `slider` 0 = preamp, 1..=10 = bands; `prompt` = the `T` tag
  prompt, `known_tags` its hints from `library.tags`); `sync(&EqState)` runs in
  `sync_views` after every message and keeps unsaved edits (`dirty()`: `curve` ≠ the
  edited profile's stored curve, `saved()`) unless the edited profile itself goes.
  Editor keys (`EQ_EDITOR_KEYS`, help section `EQ`; `editor_key`): `←/→` slider, `↑/↓`
  ±0.5 dB, `PgUp/PgDn` ±3 (`set_gain`: 0.5 dB steps, ±12 clamp; also for the mouse),
  `[`/`]` Q ÷/× 2^¼ (0.3..8, 2 decimals), `t` type, `0` reset, `⏎` save over the edited
  profile, `S` save to the playing song (info toast when none), `T` prompt (`EqPrompt`
  layer, blocking; `Enter` saves to the typed tag, `#` dropped, normalized), `Esc`
  discard (only when dirty, else it passes). They return `Action::Eq(EqAction)`, which
  `src/eq_controller.rs` handles: `EqController` (field `App.eq`; `view: EqView` plus the
  `PreviewThrottle`; never the client: `action`, `switch_view`, `follow`, `on_due` return an
  `EqEffect` (`Request` / `Command` / `Save` / `ConfirmDelete`) that `App::run_eq` executes;
  `due()` is a `select!` branch in `run`; `on_saved` / `on_tags` take the replies).
  `Preview` → `PreviewThrottle`: at most one `eq.preview` per
  `1 s / spectrum_fps`, the rest sent by the `run` timer at `due`; `Discard` and a cursor
  move → `listen`: `eq.preview {curve: null}` (if ours may play) when the editor holds the
  active profile unedited (`plays_as_active`), else a preview of the editor's curve; `Save(target)` → `eq.save` (`Tag::EqSave(target)`:
  the reply's state goes to `Store.eq`, keeping the store's `headroom_db`, which only
  `eq_changed` sets right, and the editor then edits `target`), `FetchTags`
  → `Tag::EqTags`. Leaving the view ends the preview and closes the prompt (edits stay);
  entering (`App::switch_view`) focuses `Pane::EqProfiles` (also the view's default
  pane) and `EqView::land`s on the active profile (its edits stay, others' are dropped),
  then `listen`s. A save or a disconnect marks the preview
  ended (the daemon drops it). Profiles keys (`EQ_PROFILES_KEYS`, help section `EQ
  profiles`; `profiles_key`, layer `EqProfilesPane`, its filter row = the
  `Filter(EqProfiles)` child, special-cased in `App::main_path`): list moves, `/` filter,
  `⏎` edit (`Action::CycleFocus(1)` → the editor; the cursor already loaded it), `P` → `eq.set
  {genre_presets}` flip; on a preset `⏎` in the editor saves as tag profile `<genre>` and
  the editor follows it (and back to the preset when that tag profile is deleted), `Del`
  → info toast, `Alt+↑/↓` → the not-a-tag toast; `Del` →
  `EqAction::Delete` → the delete overlay (`App.delete_prompt: DeletePrompt::{Songs,
  EqProfile}`; `y` → `eq.delete`; not the default), `Alt+↑/↓` on a tag profile →
  `EqAction::Reorder(tags)`: `reorder_tags` applies it to `Store.eq` at once (repeated
  keys add up; the cursor follows its target on sync), then `eq.reorder` (info toast
  while filtered or on a non-tag). `draw_view`: the editor part gets 60 % of the rows but
  at least `EDITOR_MIN_HEIGHT` (6, +1 for the picker row) so its sliders stay; the
  spectrum pane gives way first. ≥ `WIDE` (80) columns: Profiles pane
  (26 cols, `▶`/`✓` marks) left of the EQ pane; narrower: a one-line `▶ edited ✓ active`
  picker above it (focused: ` profile: <cursor's profile>  ↑↓ ⏎`). EQ pane: title ` EQ · name ` + `EQ off`/`LOUD`/`GENRE`/`preview`, dB scale,
  11 vertical sliders (`gain_row`: +12 dB top, −12 bottom; bar from 0 dB, `level_low` boost /
  `cut` below, knob `peak` (`highlight` when selected), track and scale `display_dim`;
  filled: on `screen`), labels, detail line and `headroom`. Spectrum
  pane (bottom, full width): `spectrum::equalizer` over the whole area plus log-axis
  frequency labels (`spectrum_x`), and over the bars the response line of the editor's
  `curve` (spec 040; `eq_response::line`, cells it touches show only its dots, `curve`
  bold); drawn also without bars, whose reason (`spectrum_note`: `nothing playing`,
  `this daemon has no spectrum`) goes in the title.
  `eq_response.rs`: pure; `curve_db(curve, hz)` = the 10 RBJ biquads' magnitudes at 48 kHz
  plus the preamp (no loudness, no headroom; formulas copied from `yamp-audio` `eq.rs`,
  keep in sync); `line(curve, w, h)` → braille bits per cell: one point per dot column on
  the axis (`AXIS_MIN_HZ` 40 · `AXIS_SPAN` 400, shared with `spectrum_x`; a band centre
  inside a column is sampled too and the value furthest from 0 dB wins), ±12 dB
  clamped, 0 dB fixed on dot row `rows / 2`, vertical joins between points. Panes `EqProfiles`, `EqEditor` (default);
  `ListId::EqProfiles` (click selects, double-click edits, wheel scrolls); each slider
  cell is a `Hit::EqSlider` (`row_gain`, the inverse of `gain_row`; the app selects the
  slider and goes through `set_gain`, so a preview follows; no drag capture: a drag that
  leaves the slider cell stops following); the `T` tag prompt shows hints but has no
  completion key;
  `anim.rs`: pure functions of the frame clock: fake equalizer (eighth blocks), icon
  pulse/blink, marquee; `level_style` (row roles: ≤ 2 rows `level_mid` over `level_low`,
  taller a `level_high` / `level_mid` / `level_low` gradient, top fifth / next three
  tenths / bottom half; filled: unlit cells get a `disabled` floor, `⣀` braille / `▁` bars);
  `spectrum.rs`: the live spectrum, drawn in braille dots like btop (two bars per cell,
  4 dot rows per cell, so full bars stay apart): `columns` (64 bands → N bars, max of each
  group) and `equalizer` (bands + peaks; real levels while playing with one peak dot
  above each bar, including
  empty bars at silence, one dot per bar when paused, hidden when stopped);
  `library.rs`: `draw_view` (the Library section, S2: the library
  pane (60 %) and the queue pane side by side, stacked (library on top) under 100
  columns); `Library` (the library pane, S3: `sort`, `never_played`, every
  matching song (`songs`, loaded in pages of `PAGE` = 1000) on a `ListPane` over their
  `song_line`s and tags (`set_tagged_lines`); `on_key` → `Action`; a table with a column header
  (Title, Artist, Album, Time, Plays (blank for 0), Last (`fmt_ago`), Tags as `#a #b`),
  filter marks split per column (`fields`); the selected row's overflowing Tags cell uses
  the animated marquee and resets when the selected song changes; the filter row shows
  `sort:`, `never played`
  and `loading n/total…` on its right; a `ListPane::selectable` whose marks are kept by
  song id in `marked` across reloads and patches (`sync_marked` before `songs` change,
  `relist` re-marks; ids missing from a finished load are dropped); `Enter`/`A`/`a` add
  the marked songs in list order (not-yet-loaded ids last) and clear the marks, else the
    cursor's song); `Del` asks for confirmation (`Move N song(s) to trash?`), then submits a
   best-effort bulk deletion and reloads the pane. Result toast (`delete_message`): all
   ok → info `moved N song(s) to trash`; any `renamed` → error `no trash: N file(s) renamed
   to *.yamp-deleted[, failed M]`; failures only → error `deleted X, failed Y`;
  `playlists.rs` (spec 050 D11): `draw_view` (the Playlists view: the playlists pane
  (60 %) beside the queue pane, stacked under 100 columns, like Library);
  `PlaylistsView` (`App.playlists`: `list`, a copy of `Store.playlists` that `sync`
  refreshes after every event, the cursor kept on its playlist by id; a `ListPane` over
  the names; table `●` (the queue's linked playlist, `active`), Name, Songs, Time,
  Edited (`fmt_ago` of `updated_ms`); `PLAYLISTS_KEYS`, help section `Playlists`:
  `⏎` → `Action::Playlist(playlists.open)`, `a` → `playlists.append`, `r` →
  `Action::PlaylistName(Rename)`, `Del` → `Action::DeletePlaylist` (the delete overlay,
  `DeletePrompt::Playlist`: `Delete playlist "X"? [y/N]`, `y` → `playlists.delete`);
  `ListId::Playlists`: a click selects, a double click opens, the wheel scrolls). Name modal (`Modal::Name`, state `App.name_prompt`): `NamePrompt
  { target: NameTarget, prompt }`, layer `NameModal` (blocking, key bar `Prompts`),
  `draw_name_popup` (a 56-wide box: the field and `⏎ save  Esc cancel`); a blank name
  does nothing, an unchanged rename just closes. `Action::Playlist(m)` closes the modal
  and `App::playlist_request` sends `m` with `Tag::Playlist(done)`: the reply gives the
  info toast `done` (`opened "X"`, `added "X" to the queue`, `renamed "X" to "Y"`,
  `deleted "X"`, `saved "X"`), `name taken` for `name_taken`, else
  `playlists: <message>`;
  `song.rs`: `SongView` (the song modal: detail with year/genre, tag selection, add-tag
  prompt, metadata form, play stats line `plays: N · last: 3h ago`,
   `confirm_reset`; `D` asks for confirmation before moving the song's file to the trash; lyrics header
   `(lrc|plain · yours|lrclib)`);
  `meta_form.rs`: `MetaForm` (title/artist/album/year/genre fields; submit → the
  `library.update_song` with only the changed, trimmed fields, `""`/year `0` clears;
  empty title and years outside 1-9999 are rejected locally);
  `download.rs`: `draw_view` (the Download section, S4: search pane on top, jobs pane
  below, 50/50); `RemoteSearch` (the search pane: a search-mode `ListPane` whose filter
  row is the query, provider choice (`info` right of the field: `o provider: NAME`),
  remote hits (`✓`, title, uploader, time), in-library markers; `on_key` → `Action`);
  `Downloads` (the jobs pane: a `ListPane` over `provider state title`
  lines, newest first, columns provider, state, title, progress or path; `sync(&Store)`
  after every jobs change keeps the cursor on its job; `on_key(key, &Store)` → `Action`).
  The search pane's provider line (right of the filter row): `o provider: <name>
  [version] [(unavailable)]`, then the running update's progress (`updating 42%`) or
  `update failed: <error>`, then the provider's message. No providers (once fetched):
  `no download providers configured (see docs/providers.md)`, also as the empty text.
  `u` sends `providers.update` (`Tag::ProviderUpdate`) unless one runs. Provider status is
  replaced from `provider_changed` events and the `providers.update` reply
  (`App::provider_changed`); an update seen running that ends gives an info `<name>
  updated` or an error toast `<name> update failed: <error>`.
  `one_time.rs` (spec 048 D5): one-time notices. `OneTimeNotice { id, title, body }`
  (static; `id` is stored, never change it), `NOTICE_KEYS` (`⏎`/`Esc` close, other keys
  blocked), `draw` (wrapped paragraphs, box sized to fit). `OneTimeNotices` (field
  `App.one_time`): `request(n, seen)` queues unless seen in `tui.toml`, closed this
  session, or already due/open; `promote(popup_open)` opens the first due one when none
  is open and no other popup is; `close` returns it and remembers it for the session.
  Notice: `RECORDER_NO_LOOPBACK` (`recorder-no-loopback`: requested by a `recorder.sources` reply
  without a `loopback` source; BlackHole + Multi-Output Device hint on macOS, a generic
  virtual-input hint elsewhere).
  App side: `App::request_notice(n)`; the run loop calls `sync_notices` after every
  event: it promotes a due notice (with
  `App::popup_open`: modals, Settings doc/picker, help, quit, delete); `Action::CloseNotice` → `close_notice` adds the id to `seen_notices` and
  saves (failure → error toast; still not shown again this session). Drawn as
  `Overlay::Notice` (after help, before the quit/delete dialogs; mouse
  ignored).
  `list_pane.rs`: `ListPane` (spec 011 L1/L2), the list component: the owner gives one
  display line per item (`set_lines(lines, keep)`: cursor to item `keep`, else same row,
  clamped; `ListPane::tail()` keeps a cursor on the last item there as items arrive;
  `ListPane::search()` = search mode: starts on the filter row, the query never filters
  (all items in order, no marks or count), `⏎` there → `ListKey::Submit` and the cursor
  leaves the row; placeholder `search, ⏎ to run`);
  filter row as row 0 (`on_filter`), `shown` = item indices matching the query (`Fuzzy`,
  blank = all in order; with `set_tagged_lines(lines, tags, keep)` the query's tag terms
  filter first, in list order, and only its text part is fuzzy-ranked and marked; the
  filter row then shows `tag_hint()` in `accent`, as many `#tag`s as fit before the info),
  `ListPane::selectable()` = opt-in selection (spec 014 D6/D7/D14): `marked` item set
  (`marked()` in list order, `set_marked`, `clear_marked`; indices past the end dropped on
  `set_lines`), on the items `Ins` toggles + moves down and `*` marks every shown row or,
  if all are marked, unmarks them; hidden marks stay; marked rows drawn `highlight` bold under
  the cursor; the filter row info gets `N selected`, `selected_item`, `select(row)` (mouse), `scroll(rows)` (wheel,
  never enters the filter row), `filter_key` (on the filter row: looks the key up in
  `FILTER_KEYS`, or `SEARCH_FIELD_KEYS` in search mode → `ListKey::{Moved, Submit,
  Ignored}`; `filter_action` = the same as an `Action`), `list(ListAction) -> bool` (the
  owner looks its item keys up in its own table and forwards `List(..)` actions; `Mark`/
  `MarkAll` do nothing unless selectable), `draw(…, row(item, marks))` (filter row, then the
  rows from the owner's callback, cursor `Theme::cursor(focused)`, `Hit::List` over the item rows,
  `Hit::Key('/')` over the filter row while the cursor is elsewhere, so a click there
  never types a `/`); `highlighted(text, marks, base)` spans;
  `settings.rs`: `Settings` (the Settings section's one pane, S6 + spec 013: a table of
  rows built by `items()` = `DAEMON_ITEMS` (heading `Daemon` (`config.toml`), `Library folder`, `Downloads folder`,
   `Auto lyrics`, `Agent instruction`, `Address`, `Output device`, `Output`, `EQ reserve`), the Providers group, `TUI_ITEMS` (heading `TUI` (`tui.toml`),
  `Spectrum fps`, `Peak hold`, `Peak fall`, `Editor`); `cursor` indexes those rows and
  `fix_cursor` moves it off a row that stopped being selectable. Providers group (spec 044
  E11): `ProvidersHeading` (note: read-only off loopback, else `restart the daemon to
  apply` while `providers_restart`), one `Item::Provider(i)` per `provider_rows()` entry
  (running ones from the view's copy of `providers.list`, which the app sets with
  `set_providers` on the reply and on `provider_changed`, then saved entries not running;
  embedded = running but not in `providers_started`; marks `removed/changed after
  restart`, `after restart`), then `+ add` while editable (else `none` if empty).
  `provider_value` shows version, state, the job counts from `Store.downloads` and the
  marks. `u` → `Action::Command(providers.update)` (not while updating; works read-only);
  `Enter`/`a` open `Edit::Provider(ProviderForm)` (steps name (add only) → command → args
  (`split_args`/`join_args`, `"…"` quoting) → auto update (`AUTO_UPDATE_KEYS`)), `d` opens
  `Edit::Remove` (`[y/N]`); both send the whole list as `settings.set providers`.
  `u`/`a`/`d` return `Ignored` where they don't apply. The app fetches `providers.list`
  in the Settings view too. Columns label and
  value (choices `◂ 10 [20] 30 ▸`, only the window around the current value that fits the
  cell with `…` on cut sides, `choice_window`; a path, or `…` waiting / `—` disconnected via the
  `Daemon` enum built by `app::settings_rows`), plus a help line under the rows ending in
  `· ? help`. Spec 035: each `Item` has static `doc`/`values`/`keys`/`stored` texts; `?`
  sets `doc_open` and `draw_doc` floats a centered popup (≤74 wide, clamped, cut at the
  bottom) with them and a `? all key help · any key closes` footer. While open the path
  ends in `SettingsDoc` (blocking): `?` closes and opens the help overlay (`DOC_KEYS`),
  any other key just closes; any mouse press closes it (`App::on_mouse`, nothing else
  happens), and `switch_view` closes it. Headings aren't selectable (cursor and `select` skip them). `←`/`→` previous/next
  value (clamped); `Enter` opens a picker: `Output device` → `Action::OpenOutput` (the shared
  `Modal(Output)` popup, `audio.set_device`), the others → `Edit::Pick(cursor)` (path ends in
  `SettingsEdit`; `OUTPUT_KEYS` ↑↓/⏎/Esc; `draw_pick` centered popup, current value marked;
  `picking()` dims the key bar). A chosen value: `Spectrum fps`, `Peak hold`, `Peak fall` →
  `Action::SettingsChanged` → `App::apply_peak_times` + `App::save_settings`; `Auto lyrics` and `EQ reserve` (0..=12 dB, whole dB; a fractional
  value shows rounded) → `Action::DaemonSetting(settings.set patch)`;
  nothing without daemon values. `Enter` on a path row opens `Edit::Typing(Prompt)` drawn
  over the value cell (scrolled to the text cursor); a trimmed, changed value is sent,
  except `Library folder`, which goes to `Edit::Confirm` (`rescan library at <path>?
   [y/N]`, only `y` sends). `Agent instruction` is a daemon text setting: Enter opens the configured
   external editor and submits its multiline contents through `settings.set`; blank restores the
   built-in instructions. `Editor` is a text setting; `Address` and `Output` are read-only. Output choices show device names
  and send the id via `settings.set` (the requested row matches by id, or by name for a legacy value); while `edit` is open the path ends in
  `SettingsEdit` (every key goes to it, no row clicks). Rows are `Hit::List(ListId::Settings)` with
  row = row index (`select(i, daemon)`), so a double-click = `Enter`; no filter row);
  `logs.rs`: `Logs` (ring buffer of the last 500 entries, UTC `HH:MM:SS`, on a tail `ListPane`);
  `input.rs`: `Prompt`, the one-line text input with a text cursor (`cursor()`, in
  chars; `←`/`→`/`Home`/`End`/`C-a`/`C-e` move, `Backspace`/`Del` erase around it, `C-u`
  erases before it, `C-w` the word before it; starts at the end);
  `help.rs`: `sections()` (help rows from the layers' binding tables: `Global` = Main +
  Root, one per pane, one per popup, `Prompts`, static `Mouse`) and the `?` overlay
  (`draw(f, area, view)`: only `view_sections(view)` = Global, the view's panes, its
  popups, Filter/Prompts as used there, Mouse; two columns split between whole sections
  to even their heights when they fit, else one).

## Data flow
- `Client::spawn(url)` starts one task that owns the WebSocket. `Client::request(method,
  tag)` sends a request; replies, events and connection changes all come back on one
  unbounded channel as `ClientMsg<T>` (`Connected`, `Disconnected {error, retry_in}`,
  `Event`, `Reply {tag, reply}`). Request ids are assigned and correlated inside the task.
- Reconnect: backoff 250 ms doubling to 5 s, reset after a successful connect. Requests
  made while disconnected, or pending when the connection drops, get an immediate
  `unavailable` reply.
- The daemon sends a `snapshot` on every connect, so `Store` needs no other resync.
  `Store::apply(Event)` updates status/queue/downloads and `eq` (`EqState` from the
  snapshot and `eq_changed`; an older daemon's snapshot gives the default); `library_rev` is bumped on
  `library_changed` so views know to refetch.
- `App::run`: one `select!` over terminal input and the client channel; redraws when a
  handler returns "dirty". A frame tick (`FRAME`, 100 ms) runs only while
  `App::animating()`: Playing/Paused, or a key flash pending (`App.flash`); otherwise no
  timers. `App.now` is set before each draw; animations use `anim_time()` (`now -
  started`) and the progress uses `Store::position_now(now)` (last `position` event +
  elapsed while playing, clamped to the duration). After each message `sync_views`
  starts the fetches the visible view needs.
- Spectrum (spec 006): `Store.spectrum` (`SpectrumBars`) takes `spectrum` events: a band
  rises at once and falls at most 425/`fps` per frame; each band's peak jumps up with it,
  holds `peak_hold`, then falls the full height in `peak_fall`, never below the band
  (both from `TuiSettings::peak_times`, set by `App::apply_peak_times` on load and on
  every settings change). The frame's left/right `peaks` are smoothed the same way as
  two more bars (`channels(now)` → levels and peak markers); a daemon that sends no
  `peaks` gets both channels following the loudest band. `levels(now)`, `peaks(now)`
  and `channels(now)` are all 0 once no frame came for `SPECTRUM_STALE` (300 ms), and the
  next frame then starts from 0.
  `App::sync_spectrum` runs after every draw; the logic is in `src/spectrum_sync.rs`
  (no client): `wanted_fps(view, area, fps, unsupported)` is `App.settings.spectrum_fps`
  (default 10) while Now playing has its full layout or another view's mini player has
  room for its one-row spectrum, and always on the EQ view, else 0 (`area` = `App.main_area`,
  set by the last draw). `SpectrumSync` (field `App.spectrum`) remembers the last
  (fps, connect count) sent; `sync(conn, connects, wanted, unsupported)` returns the rate
  for `App` to send as `spectrum.subscribe` (`Tag::Spectrum`) when it differs from what
  this connection last got (a new connection counts as 0). An `unknown_method` reply sets
  `SpectrumBars.unsupported` (no more subscribes); `reset()` on every connect.
- Mouse: `TermEvent::Mouse` → `App::on_mouse` → `mouse::action` over the last frame's
  `Hits` of the top layer (`modals.len()`), so only the top popup reacts and the player
  box and nav pane don't react under a popup; ignored while the path's target is the help
  or the quit prompt (not the delete confirm). Lists record `Hit::List` over their visible rows with `first` = the `TableState`
  offset after rendering. A list click → `App::on_list` with `ListOp::Select`, a second
  one on the same row in time → `Activate` (select, then a synthetic `Enter`; on song
  tags select only), wheel → `Scroll(±3)` (lists backed by a `ListPane`, found by
  `App::list_pane_mut`: `ListPane::scroll`; the song popup's lyrics scroll; other lists get synthetic `↑`/`↓` keys). `on_list` does nothing while the
  target below the overlays (`App::main_path`) is a blocking layer (`route::blocks`: a
  song sub-layer, `SettingsEdit`, `SettingsDoc`, the Output popup). A transport key
  click = the same `press` (flash + command) as its key (`EQ`/`LOUD`:
  `MouseAction::Toggle(EqSwitch)`, the app builds the `eq.set` with `EqSwitch::toggle` from `Store.eq`); ▶ only when not playing
  (`player.toggle`), ⏸ only when playing (`player.pause`). Volume/seek go through the
  same optimistic `change_volume` / `seek_to` as the keys.
- Library (S3): while the view is shown and `library.loaded_for` ≠ (library revision,
  connect count), `sync_views` loads every song matching `u`/`o`: `library.songs`
  pages of 1000 (`Tag::LibraryPage(generation, offset)`), each reply requesting the next
  until `total` (or an empty page); stale generations are dropped. `u`/`o` clear
  `loaded_for` and reload at once (`Action::Fetch`), and the first page then puts the
  cursor on the top row. The old songs stay until the new load's first page; each page
  relists the pane (the cursor stays on its song). The filter row's query is kept across
  reloads.
- Song modal: `library.song` fetched (while it is the top modal) the same way (`Tag::SongDetail`), and again on a
  `song_updated` for that id (tag/lyrics edits come back as events, not from replies).
  `song_updated` (incl. counted plays and resets) also patches the loaded library songs
  and their lines, without re-sorting them (spec 010, P8).
- Download search (S4, remote only): a submitted query (`Action::Fetch`, `App::find`)
  sends `providers.search {limit: 10}` on the chosen provider (`Tag::FindRemote(generation)`;
  stale generations dropped; an unusable provider → the pane's empty text `⚠ …`). The
  hits replace the list, cursor on the first. Then, for each hit, a `library.songs {q:
  "[<id>]", limit: 1}` lookup (`Tag::InLibrary(lookup_generation, id)`) sets or clears
  its `✓` marker. While Download is shown, a library change or reconnect reruns the
  lookups (new `lookup_generation`, `looked_up_for`), not the search; `providers.list` is
  fetched once per connect.
- Download view: `downloads.list` is fetched when the view is shown after each connect
  (the snapshot carries no jobs); `Store::set_downloads` replaces the jobs, events keep
  them live. `downloads.add` (from the search pane) is a plain command (the queued job
  arrives as a `download_progress` event). `Store` keeps the
  library song id of each `download_finished` (`downloaded_songs`), so only jobs finished
  while connected can be enqueued. A snapshot clears both (job ids restart with the
  daemon). A `download_failed` event is also shown as an error toast.
- Current song's lyrics (L11): `sync_views` requests `library.song` for the current song
  (`Tag::CurrentLyrics(id)`) when `lyrics_loaded_for` ≠ (song, connect count); a
  `song_updated` for the current song resets it. The reply sets `Store.lyrics` only if that
  song is still current (`LyricsBody::parse`: `lrc` with at least one stamp → `Timed`,
  other non-blank text → `Plain` lines with blank lines around trimmed, else `None`) and
  resets `App.lyrics_pane.scroll`; `CurrentLyrics.needs_sync` copies the flag.
  `Store::apply` clears `lyrics` as soon as the current song changes.
- Daemon settings (spec 013): `daemon_settings: Option<proto::Settings>`, cleared on
  every connect. `sync_views` sends `settings.get` (`Tag::Settings`) while the view is
  Settings and `daemon_settings_for` ≠ the connect count (once per connect; an
  `unavailable` reply is silent). `Action::DaemonSetting` sends `settings.set`
  (`Tag::SettingsSet`): the reply replaces `daemon_settings` + info toast `saved to
  config.toml`; an error → error toast `settings: <message>`, values kept. Other clients'
  changes aren't pushed (no settings event).
- Lyrics fetch: `F` in the song modal → `Action::FetchLyrics` → `library.fetch_lyrics`
  (`Tag::LyricsFetch`); the reply goes to a toast (`fetch_message`: "lyrics found
  (timed|timed, needs sync|plain)", "no lyrics found", "instrumental", "kept your lyrics"); the modal
  refreshes from `song_updated` (sent only when the lyrics changed).
- Lyrics editing: `e` sets a flag; the run loop drops the `EventStream` (so its reader
  thread doesn't steal the editor's keys), turns mouse capture off, calls
  `ratatui::restore()`, awaits the editor
  (the WS task keeps running), then `resume_terminal` (which turns mouse capture back on) and a new `EventStream`. Unchanged
  text is ignored, blank text deletes the lyrics, otherwise it is saved at once as lrc
  if a line starts with a `[mm:ss` time tag, else as plain (`SongView::edited`).
   The command comes from the TUI `Editor` setting, falling back through `VISUAL`, `EDITOR`,
   and `vi`.

## List pane
Keys (L2, F3): on the filter row every printable key without Ctrl/Alt edits the query
(so `space`, `n`, `q` don't reach the global map), `Backspace`/`C-u`/`C-w` too; `↓`/`⏎` go
to the first item (nothing when no item matches), `Esc` clears a non-empty query, else leaves
the row (also with no items, so the owner's keys stay reachable); other keys (`Tab`, `Alt+N`, arrows `←`/`→`) fall through. On the items:
`↑`/`↓`, `g`/`G`/`Home`/`End`, `PgUp`/`PgDn` (the height of the last draw); `↑` on the
first item or `/` go to the filter row. Editing the query puts the cursor on the best
match. The filter row shows ` / filter` (dim) or the query, and `shown/total` while
filtered; the cursor row is `Theme::cursor(focused)` (`cursor` / `cursor_inactive`,
both reversed in `terminal`), marked rows `highlight` bold, the query and fuzzy marks
`highlight` (`highlighted(text, marks, base, mark)` / `highlighted_parts`: callers pass
`palette.highlight`), empty/no-match text `dim`. Filled: odd items (by item index) on
`surface_alt`, a zebra over the panel's `surface`. While on it the pane's `KeyLayer::child` is `Filter(p)`, so the
path ends there and the key bar shows the `Filter` section. `draw_with` adds an `info` text (dim, right of the filter row) and a
`header` row above the items. Users: Logs, Queue, Library, Playlists, Download jobs. No list uses `j`/`k` (F3).

## Logs
`App.logs` records, in memory only: every notice (`notify` logs it), connect and the first
disconnect of a retry series, commands sent by this TUI (`App::describe`: queue edits,
rescans, download requests, `skip "…"` on Next, tag add/remove/set, lyrics saved/cleared;
songs are named via `App::song_name`, else `song #id`), and the events download queued (a
`download_progress` for a job not yet in `Store`), download finished, `library_changed` and
playback (`App::log_event`, compared with the store before the event is applied, so any
client or media key counts): `playing "…"` on a `track_changed` to another entry while not
stopped, or on `status_changed` stopped → playing (the daemon sends `track_changed` first; a
reload of the same entry is not logged), `paused`/`resumed "…"`, `stopped`. Metadata edits
are logged through their `saved "…"` notice. The pane's lines are `HH:MM:SS  text` (the filter
matches the time too). Its cursor starts on the last entry and follows the tail while it
is there (title ` Log (UTC) `); moved up, it stays on its entry (title `· scrolled, G
follows`), also when the oldest entry is dropped.

## Metadata edit
`Action::EditSong` sends `library.update_song` with `Tag::SongEdit`. The reply goes to the
toast as info (`saved "…"`, or `… in the library only (file not written: <warning>)`
when `file_written` is false) and so to the log; an error reply is an error notice. The
modal shows the new values once the `song_updated` event triggers a refetch.

## Recorder
Spec 047 D12, plans 047 part 2 (deck, sessions) and part 4 (editor).
- State: `Store.recorder` (`RecorderStatus`, from the snapshot and `recorder_state`; each
  bumps `Store.recorder_rev`); `recorder_level` updates its `elapsed_ms`/`bytes`/
  `dropped_frames` (ignored once idle, so a late level can't bring the counter back) and
  pushes L/R into `Store.rec_levels` (`RecorderLevels`: the spectrum channel meters'
  smoothing and peak markers at 20 fps). A `recorder_state` with a `message` (limit
  reached, write error) is shown as an error toast. `App::animating` is true while the
  recorder isn't idle.
- `views/cassette.rs`: pure renderer, `draw(width, height, &Tape { state, elapsed_ms,
  fraction, label }, t)` → lines. The cassette is seen through the deck's door. Full
  60 × 13: door frame with print (`▲ EJECT`, `NORMAL · TYPE I`), a glass window (bg
  `GLASS`) over the label (name or `BLANK_LABEL`, `▀`/`▄` orange stripes), two braille
  reels (`Dots` canvas, 100 × 16 dots: wound tape pack of radius `PACK_MIN..PACK_MAX` by
  √fill, where fill comes from `fraction` = elapsed / limit; hub ring + 3 spokes turning while recording at
  `SPIN / radius` rad/s, so a fuller reel turns slower) and an 8-cell tape window; below
  the glass `COUNTER` (blinks while paused) and the state lamp. Else the 7-row compact
  door (≥ 30 columns: text hubs `│ ╱ ─ ╲` in 4 pack sizes, 10-cell window, counter row),
  else one line.
- `views/recorder.rs`: `RecorderView` (in `App.recorder`: chosen `source`, `sources`,
  `sessions`, the sessions `ListPane`, rename prompt, `open` session). `draw_view`: deck on
  top (full when the sessions list keeps 5 rows, else compact), sessions list below. Deck =
  block titled `Recorder · <source> ⇄` (a click opens the picker), cassette, right panel
  (`panel_lines`: `● REC`/`⏸ PAUSE`/`■ STOP` + counter, limit, L/R meters −40..0 dB with
  scale, size, dropped frames, rate · channels; dropped when narrow) and the boombox keys
  (`RecKey`: `● REC r`, `⏸ PAUSE p`, `■ STOP s`, `⇄ SOURCE o`; `Hit::Rec`; REC held while
  not idle, PAUSE while paused; any flashes on use via `App.rec_flash`). `RecKey::method`
  maps key × state to `recorder.start {source}` / `pause` / `resume` / `stop`.
  `recorder.start` (`Tag::RecStart`) sets `RecorderView.starting` until its reply, a
  non-idle `recorder_state` or a disconnect: the panel's first line becomes a spinning
  `STARTING  opening the source…`, REC blinks, further REC presses send nothing.
- Keys: `RECORDER_KEYS` (`app.rs`) are Main-level in this view, ahead of the global `p`/`s`.
  The view has no mini player (deck instead), so playback isn't on `p`/`s` there.
- Fetches (`sync_views`, while the view is shown): `recorder.sources` once per connect,
  `recorder.sessions` once per (`recorder_rev`, connect).
- Sessions pane (`Pane::RecSessions`, `SESSION_KEYS`): name, created (`fmt_ago`), length,
  size (duration × rate × channels × 3 bytes), state (`saved`/`unsaved`, the recording row
  `● rec` with the live length; it can't be opened or deleted). `⏎` opens the editor (see
  below), `e` rename (`LayerId::RecRename` prompt →
  `recorder.session_update`), `Del`/`d` delete (`DeletePrompt::RecSession` confirm), `/`
  filter.
- Source picker (`Modal::Source`, `SourcePicker` layer, `SOURCE_KEYS`): one row per source,
  `✓` on the current, kind (loopback/input) right; choosing sets `RecorderView.source`
  for the next REC.
- Mini player (other views): `record` `● REC m:ss` while recording or paused (counter blinks
  when paused); click → `Hit::Nav(Recorder)`.

### Recorder editor
- `recorder_edit.rs` (pure): `Editor` (`duration_ms`, `segments`, `selected`, `cursor_ms`,
  `from_ms`, zoom = fit or `ZOOMS` 60 s..20 ms per column; `view(width)` → visible range;
  zoom keeps the cursor's column). Ops `crop_start`/`crop_end`/`split`/`delete`/
  `merge_next`, `move_boundary(i, edge, ms)` (a cut shared with the neighbour moves both),
  `nudge_boundary` (one column, `COARSE` = 10). Invariants (`valid`): ordered,
  non-overlapping, inside the recording, each ≥ `MIN_SEGMENT_MS` (500); an op that would
  break them returns `Err(reason)` → info toast. Segments from the daemon aren't checked;
  a boundary with no room (`hi < lo`, e.g. two short segments) stays where it is.
- `views/waveform.rs` (pure): `draw(&Wave, width, height, &Palette)` → lines. Rows: segment strip
  (alternating `segment[0]`/`[1]` spans, selected bold, numbers `on_accent`, cursor `▼` `peak` bold), braille wave
  (min/max, two buckets per cell, one per dot column; L above R when the wave has ≥ 4
  rows, else mixed), time ruler (`STEPS`); < 3 rows drops the ruler, then the strip. Gaps
  `disabled`, cursor column `cursor`, playhead `on_accent` on `active`, proposal boundaries
  `highlight` `┆`, ruler `dim`; filled: the wave area on `screen`. `col_of`/`ms_of`
  map ms ↔ column.
- `views/rec_editor.rs`: `EditState` (`RecorderView.edit`: id, `Editor`, last `Waveform`,
  width at the last draw (`Cell`), drag, `shared`, pending `name`, `proposal`).
  `wave_request` → `recorder.waveform {from, to, buckets = 2 × width}` when the visible
  range changed (`App::sync_waveform` after a draw, `Tag::RecWave(id, WaveKey)`); only
  the reply to the last request is kept (the daemon may answer out of order). Every edit calls
  `touch`: `recorder.update {segments, shared, name?}` is sent `DEBOUNCE` (400 ms) after the
  last edit (`due`/`take_update` in the event loop), and flushed on open/close. A new
  name goes with every update until a reply carries it (`update_session`).
  `close_editor` also writes the edits into the sessions list, so reopening before the
  reply shows them.
  Keys: `WAVE_KEYS` (help `Waveform`) + `SEGMENT_KEYS` (help `Segments`, also in the
  waveform pane); `EditKey`. Mouse (`MouseAction::Wave`): click = cursor (+ select the
  segment; within one column of an edge starts a drag), drag moves that edge
  (`wave_mouse`); a segment row click selects it (`ListId::RecSegments`).
- `views/rec_meta.rs`: metadata pane (`Pane::RecMeta`), edited inline. Rows (`Field`):
  0 name, 1..=6 shared `SegmentMeta`, then with a selected segment 7 title, 8..=13 its
  overrides (tags = extra tags). `META_KEYS` (shadow the segment keys' `↑↓`/`⏎` in this
  pane): `↑↓` move `RecorderView.meta_row` (`cursor` when focused), `⏎` opens
  `RecorderView.meta_edit` (`MetaEdit`: row, segment index, `Prompt`) on it, starting
  from the row's own value (empty when a segment value inherits; the inherited value is
  a dim hint). The edit is `LayerId::RecForm` (takes every key, help `Song form`): `⏎`
  applies, `Esc` cancels, `↑↓`/`Tab`/`S-Tab` apply and edit the previous / next row
  (wrapping). Applying validates (non-empty name, year 1..9999, tags split at commas,
  deduped; an error keeps the edit open) and `touch`es only when something changed.
  The gap dialog (`g`: threshold dB −120..0, min gap 0.1..60 s, remembered in
  `RecorderView.gaps`) is `RecorderView.form` (`meta_form::Fields`), drawn in the
  metadata pane's place, also `LayerId::RecForm`.
- Layout (`recorder::draw_view` when `editing`): waveform on top (half the rows, 6..16),
  segment list (55 %) and metadata (45 %) below; panes `RecWave` (default),
  `RecSegments`, `RecMeta`.
- Gaps: `recorder.detect_gaps` (`Tag::RecGaps`) → `set_proposal` (segments under
  `MIN_SEGMENT_MS` left out; drawn, info toast with the counts); `a` applies it as the segments, `Esc` discards it (else closes the editor).
- Preview: `space` = `recorder.preview {from: cursor}` or `recorder.preview_stop` when
  ours plays; `⏎` = the selected segment. `recorder_preview` events → `set_playhead`
  (`None` at the end); the view scrolls to follow it. `RecorderView.preview` = the session
  our last preview played: `space` only stops a preview of the open session that we
  started (events from other clients' previews update `playhead` too). Closing the editor
  stops our preview.
- Save: `S` → `DeletePrompt::RecSave` confirm → `begin_save` sends the current segments
  with `recorder.update` (`Tag::RecSaveUpdate`), and `recorder.save` (`Tag::RecSave`)
  follows its reply (the daemon runs WS requests concurrently, so not both at once).
  `recorder_save_progress` → progress in the waveform's info line and in the top bar
  (`save_note`: `saving "name" done/total`, `warning`, on every view); `recorder_saved` → toast
  (error or `saved N song(s)`), then `DeletePrompt::RecRaw` ("delete the raw recording?"
  → `recorder.delete`). While saving, edits and forms are refused.
- Disconnect (`RecorderView::on_disconnected`): clears `starting`, the playhead and our
  preview, and a running save (error toast: the sessions list shows whether it finished).

## Modals
`App.modals` is a `ModalStack` (topmost last, each `Modal` at most once: `push_unique`
moves an open one to the top) drawn over the view (`views::popup`:
a bordered box with a 2/1-cell margin, drawn by `floating`). Every floating box (popups,
help, quit dialog) first dims the screen above the key bar (`backdrop`, P1: fixed grey
fg/bg, so stacked popups look the same); the toast is drawn after it and stays bright.
While any popup is open (modal, help, quit, delete, one-time notice) the key bar is dimmed with
the same backdrop: the popup's own hints (`views::hints(&[(keys, label)])`, keys `Theme::accent_fill`
bold like the key bar) say which keys apply. Modals: `Song` (state in `App.song`), `Output`, `Source` (see *Recorder*), `Name`
(playlist name, see `playlists.rs`). `i` on a queue entry,
library row, finished download or `✓` search hit opens it (`Action::Open`,
`App::open_song`). Keys go to the top modal instead of the view; an `Esc` the modal
ignores (no prompt open) pops it; switching views (`Alt+N`, `Alt+←/→`, nav click)
closes all modals. The key bar uses the top modal's help section.

## Focus
`Pane` (spec 011 F1): `Queue`, `Lyrics`, `Library`, `Playlists`, `Search`, `Jobs`, `RecSessions`, `RecWave`, `RecSegments`, `RecMeta`, `Logs`, `Settings`. `App::panes()` lists the
current view's panes in `Tab` order (Now playing: `Lyrics`, `Queue` while `lyrics_shown()`,
else `Queue`; Library: `Library`, `Queue`; Playlists: `Playlists`, `Queue`; Download: `Search`, `Jobs`; Recorder: `RecSessions`, or in the editor `RecWave`, `RecSegments`, `RecMeta`). `App.focus` remembers the last focused pane per view; `App::pane()` returns
it, or the view's default (`View::default_pane`) while it isn't shown. `Tab`/`S-Tab`
cycle the panes (wrapping; nothing while a popup is open). A left click inside a pane
focuses it (`Hit::Pane`, pushed over the whole pane before its rows; `Hits::pane_at`;
`mouse::action` skips pane areas, so the row/button under the click still acts).
`App::focused(pane)` (focus and no popup) picks the pane's frame: `Theme::pane`,
`accent` bold border and title when focused, `dim` otherwise (filled: see `theme.rs`). `Pane::section()` names the
help section for the hints (`Lyrics` → `Now playing`).

## Keymap
Keys are dispatched along `App::path()` (`route::dispatch`, spec 024). The path is
derived from the state when the key arrives and stays fixed for the dispatch:
- `Root → Overlay` (quit prompt, help, delete confirm (songs or an EQ profile), one-time notice; at most one, in that precedence)
  while one is shown;
- else `App::main_path`: `Root → Main → top modal | focused pane → [child]`, the child
  being the modal's/pane's `KeyLayer::child`: `Song(ResetConfirm|Form|
  Prompt)` (`SongView::layer()`, in that precedence), `Filter(p)` (cursor on the pane's
  filter row / the search field), `SettingsDoc` (doc modal open) or `SettingsEdit`.

Handlers (`App` implements `route::Layers`):
- `Root` capture: Ctrl-C (`root_capture`). Overlays take every key (`overlay_key`).
- `Main` capture: `Alt`-nav (`nav_key`); `Main` bubble: the global keys (`global_key`).
- Every other id → `view_layer`, a `KeyLayer` on its view with a `Ctx` (store, TUI
  settings, daemon settings; a disjoint borrow of `App`): `SongView` (`Modal(Song)`; an
  `Esc` it ignores → `CloseModal`), `SongSub` (`Song(_)`), `OutputPicker`
  (`Modal(Output)`), `LyricsPane`, `QueuePane`, `Library`, `RemoteSearch`, `Downloads`,
  `Logs`, `Settings`, `EqView` (`EqEditor`), `EqProfilesPane` (the `Pane`s), `ListPane`
  (`Filter` of Queue/Library/Jobs/Logs/EqProfiles), `SearchField` (`Filter(Search)`),
  `SettingsEdit`, `SettingsDoc`, `EqPrompt`. A modal/pane layer passes while its
  child is open (the child is the target and already ran). The views' own `on_key`
  methods stay whole; the layer impls wrap them.
- Blocking (`Action::or_block`: an ignored key stops; `route::blocks`): overlays,
  `OutputPicker`, `SongSub`, `SettingsEdit`, `SettingsDoc`, `EqPrompt`. Filter rows and the rest use
  `Action::or_pass`, so keys they ignore (`←`/`→` seek, `Tab`) reach the global keys.

Handlers return `Flow<Action>`; `run_action(action)` carries it out after the walk
(`Fetch(FetchTarget)` refetches the remote search or the library page; App-level
variants: `QuitNow`, `RequestQuit`, `AnswerQuit`, `OpenHelp`/`CloseHelp`,
`ConfirmDelete`, `SwitchView`, `CloseModal`, `OpenOutput`, `SetOutput`, `Press`,
`Volume`, `Seek`, `CycleFocus`). A prompt takes every key: `Enter` submit, `Esc` cancel,
`←`/`→`/`Home`/`End` move the text cursor, `Ctrl-U`/`Ctrl-W` delete.

Global (every view): `space` toggle, `n`/`p` next/prev, `+`/`-` volume ±5, `←`/`→` seek
±5 s, `L` loop, `s` stop, `E`/`O` EQ / loudness on/off (`eq.set` flipping `Store.eq`; inside the song popup `E` is its edit key) (`/` belongs to the list panes; no global search key, R1), `Tab`/`Shift-Tab` next/previous pane, `Alt+1…8` open a section, `Alt+←`/`Alt+→` previous/next (wrapping; checked
before modals and prompts; closes modals), `?` help overlay (the next key only closes it), `q`/`Ctrl-C`
quit (see *Quit prompt*).

Routing safety net (spec 024): `app/routing_tests.rs` (a child of `app`) records today's
behavior in goldens under `crates/yamp-tui/testdata/`: `routing_matrix.txt` (each target
layer × representative keys → redraw, state changes, requests sent via
`Client::capture`), `key_bar.txt` (the bar in every context, at 200 and 60 columns, `^` =
highlighted key cell), `help.txt` and `paths.txt` (`App::path()` per target). `UPDATE_GOLDEN=1 cargo test -p yamp-tui routing_tests`
rewrites them; review the diff.

## Quit prompt
`views/quit.rs`: `QuitPrompt` (`Hidden`/`Asking`/`Stopping`) and `answer(key)`.
`quit_flow.rs`: `QuitFlow` (field `App.quit`) owns the prompt, `owned_pid`, `owns_daemon`,
`stop_deadline` and the exit flag; it never holds the client: `request(connected)`,
`answer(Answer)` and `quit_now()` return `QuitEffect` (`None` / `SendShutdown` / `Exit`),
which `App::run_quit` executes. Its logic is tested in `quit_flow`; one `App` test checks
the `daemon.shutdown` round trip.
- `owned_pid` is set only when the `yamp` binary started the daemon. On every connect
  (`on_connected` → whether to send `daemon.info`, `Tag::DaemonInfo`) `owns_daemon` resets;
  `on_daemon_info(pid)` sets it when the pid matches. A disconnect resets it too.
- `q`/`Ctrl-C` while connected and owning the daemon stops it without asking (spec 041
  D4): `daemon.shutdown` at once, `Stopping`. Attached, it opens `Asking` (a centred
  dialog, titled ` Quit `: `Stop the daemon too? [y/N]`, and `Esc: don't quit`;
  `stopping the daemon…` while `Stopping`); disconnected → quit at once. While asking,
  the prompt takes every key: `y` → `daemon.shutdown` (`Tag::Shutdown`), `Stopping`; `n`
  or `Enter` → quit; `Esc` → `Hidden`; a second `Ctrl-C` quits leaving the daemon running.
- `Stopping` quits on the reply (ok or error), on disconnect, or after 2 s
  (`SHUTDOWN_WAIT`; `QuitFlow::deadline()` is a `select!` branch in `run`). A disconnect
  while `Asking` hides the prompt.

## Local settings and editor
`TuiSettings` is stored in `tui.toml` under the platform's per-user config directory.
The `editor` value is a shell command string and may include arguments; an empty value
falls back to `VISUAL`, then `EDITOR`, then `vi` on Unix or `notepad` on Windows. Lyrics
and agent-instruction editing write the current text to a temporary file, invoke the
configured command with that file as its positional argument, and submit only after a
successful exit and readable result. Unix uses `sh -c`; Windows uses `cmd /C`.
Editor failures leave the existing value unchanged and show an error notice.

Library pane (list pane keys, then): `Ins`/`*` mark songs, `Enter` enqueue now, `a` end,
`A` next (the marked songs if any, then the marks are cleared), `i` song
detail, `u` never played only (`played: false`), `o` sort artist → recent → most played → title (the filter row always shows `sort: …`),
`R` rescan. Tags are filtered on the filter row (`#tag`, see `tag_filter.rs`), on the
client only: the daemon's tag expressions aren't used by the TUI.

Download (jobs, newest first; list pane keys, then), on a job finished while connected:
`Enter` enqueue now, `a` end, `A` next, `i` song modal.

Download search pane (default focus of Download): the field (filter row, where it starts)
takes every printable key, `Enter` searches, `↓` results, `Esc` clears then leaves (key
bar section `Search field`). On the hits (list pane keys, then): `o` next provider
(searches again), `u` update it, `Enter`/`a`/`A` `downloads.add` with `enqueue` now/end/next, `d`
download only; a `✓` hit: `Enter`/`a`/`A` enqueue the library song at once, `i` song
modal, `d` an info toast (already in the library).

EQ: the editor and Profiles keys are listed with `eq.rs` above (help sections `EQ`,
`EQ profiles`; the prompt uses `Prompts`).

Logs: list pane keys (`G` = last entry, follows again).

Settings: `↑↓`/`g`/`G` select (headings skipped), `←`/`→` previous/next value (so no seek
there; nothing on path rows), `Enter` opens a picker list (↑↓, ⏎ confirm, Esc cancel; `Output device` uses
the output popup) or edits a path/editor row; saved at
once (TUI rows to `tui.toml`, daemon rows via `settings.set`). `?` opens the selected
row's doc modal (the global `?` help is one more `?` away; typed as text in an edit).

Queue pane (list pane keys, then): `Enter` jump (`player.jump`),
`Ins`/`*` mark entries (by index; `App` calls `QueuePane::queue_changed` on
`queue_changed`/snapshot events, which clears the marks, spec 014 D13), `Del` removes every
marked entry (hidden ones too) with one `queue.remove {indices}`, else the cursor's entry
(`{index}`); clear the queue with `*` then `Del`. `Alt+↑`/`Alt+↓` move the cursor's entry
up/down, marks ignored (the cursor moves with it at once; the `queue_changed` event
confirms; while filtered only an info toast, L3), `i` opens the selected entry's song (modal),
`w` saves to the linked playlist (`playlists.save {}`; unlinked: the name modal) and `W`
asks for a new name (`NameTarget::SaveAs` → `playlists.save {name}`); on an empty queue
both only give an info toast. Lyrics pane (plain
lyrics only; `App::lyrics_key`): `↑`/`↓`, `PgUp`/`PgDn`, `g`/`G`/`Home`/`End` scroll. The
queue cursor is set
to the current entry when the queue fills, then stays on its index (track changes don't
move it) and is clamped when the queue shrinks (`QueuePane::sync` after every event; the
cursor holds an entry index, so it stays right while filtered). Song modal: `Esc` close, `E` metadata form (`Tab`/`↑↓`/`S-Tab` field, `Enter` save,
`Esc` cancel; a local error keeps the form open), `Enter` enqueue now, `t` add tag, `d`/`Del`
remove the selected tag, `↑↓` select tag, `e` edit lyrics, `F` fetch lyrics
(lrclib.net), `S` mark lyrics synced (only when they need sync: `Action::MarkLyricsSynced` →
`library.mark_lyrics_synced`, `Tag::LyricsSynced`; else an info toast; the footer shows
`S` only then; the lyrics header adds `· needs sync`), `X` reset play stats (footer
`Reset play stats? [y/N]`: only `y` → `Action::ResetPlays` → `library.reset_plays`,
`Tag::PlaysReset`, status `play stats reset`; any other key cancels), `J`/`K` or
`PgUp`/`PgDn` scroll lyrics.
Commands are fire-and-forget (`Tag::Command`): only an error reply is shown, as an error
toast, as are daemon `error` events.

## Nav pane
`draw_nav`: a 3-row rounded box at the top, title ` yamp ` coloured by `Store.conn` (`success`
connected, `warning` connecting, `error` disconnected); when not connected the right of the top
border says `connecting…` or `disconnected · retry in Ns` (rounded up). Inside, the
section buttons ` Now playing │ Library │ Playlists │ Download │ Recorder │ EQ │ Logs │ Settings `
(` ♪` while playing; without their one-cell padding when they don't all fit, e.g. at 80
columns), the active one bold `cursor`; each button (with its padding) is a `Hit::Nav(View)`. Filled:
a capped panel, the buttons are `surface_alt` chips (current: accent fill) one cell apart,
and ` yamp ` plus the status notes sit right-aligned in the chip row when they fit
(the buttons keep their classic x positions).

## Key bar
The bottom row (K1, `draw_key_bar`): `help::bar_entries(App::hint_context())` (the
help section's entries with a hint label, then `? help`; the section comes from the target of
`App::main_path` (below the overlays): `Song(Form)` → `Song form`, other song sub-layers,
`SettingsEdit` and `Modal(Output)` → `Prompts`, `Filter(Search)` → `Search field`, other
`Filter` → `Filter`, `Modal(Song)` → `Song`, `Pane(p)` → `Pane::section()`), as many whole
entries as `help::fit` lets in. Key tokens are `Theme::accent_fill` (black on cyan in
`terminal`), labels plain (filled: on `base`). Every token
`help::parse_key` understands (`⏎`, `Esc`, `Del`, `Ins`, `A-↑`, `A-↓`, `Tab`, `S-Tab`, `PgUp`, `PgDn`, `↑`, `↓`,
`space`, one printable char, `C-x`) is a `Hit::Key(KeyEvent)`; the label presses the
entry's first such key. A click → `MouseAction::Key` → `App::on_key`, so it goes through the
same routing as the key. The bar is drawn after the popups, so its hits sit on the top layer.
The key bar takes the whole row; it is dimmed (still clickable) while a popup is open.

## Toasts
`App.notice` (spec 011 T1), set by `App::notify` (`info` / `error`; also logged); a newer one
replaces the older. `draw_toast`: a rounded box in the bottom-right corner of the main
area, just above the key bar, at most 60 cells wide, text word-wrapped (`wrap`); `error`
bold for errors. Drawn by `Theme::toast` (filled: a capped panel, edge `error` or `strip`). It expires through a `select!` branch that sleeps until `notice.until` (info
3 s, error 5 s); a new command also clears an info toast. Drawn last, over popups, the help
and the quit dialog. Connect (T2): the first connect gives no toast when `owned_pid` is set
(this process started the daemon; only logged), else `connected`; every later connect
`reconnected`. A disconnect gives none (the nav pane shows it).

## Invariants / gotchas
- Each layer's const binding table (`route::Binding`: key patterns → layer action, help
  keys text, help text, bar label) feeds `help::sections()`, so the `?` help and the key
  bar. Root, Main, the overlays (`QUIT_KEYS`, `HELP_OVERLAY_KEYS` = any key,
  `DELETE_KEYS`), the Output popup and the song modal (with its `RESET_KEYS` and
  `LYRICS_FORMAT_KEYS` sub-layers), the list panes (`QUEUE_KEYS`, `LIBRARY_KEYS`,
  `LOGS_KEYS`, `JOBS_KEYS`, `SEARCH_KEYS`) and the filter rows
  (`FILTER_KEYS`, `SEARCH_FIELD_KEYS`) dispatch through `route::lookup` on their tables
  and match on the action, as do the text inputs (`Prompt::on_key` → `PROMPT_KEYS`;
  `MetaForm` → `FIELD_KEYS`, then the field's `FORM_TEXT_KEYS` via `Prompt::on_text`),
  Settings (`SETTINGS_KEYS`; its library path confirm `PATH_CONFIRM_KEYS`, `y`/`Y`, other
  keys cancel) and the lyrics pane (`LYRICS_KEYS`). Overlay and sub-layer tables have no
  help section. A key not in a layer's table does nothing there; only typed text reads
  the char from the event. Every table is listed per layer in
  `route::tests::tables_have_help_and_no_duplicate_keys` (each entry has a help line, no
  two patterns of one layer tie in `lookup`): add a new table there. Help keys text is written out (not derived), and keys
  without their own help row are grouped under a related row (e.g. `Backspace` under
  `C-u  C-w`). Every `Pane::section()` (and `Song`, `Song form`, `Search field`,
  `Prompts`, `Filter`) must name a help section (tested).
- Volume and seek update `Store` optimistically before the request, so repeated keys add
  up; the daemon's event then confirms or corrects the value.
- `ratatui::init()` installs a panic hook that restores the terminal; keep all terminal
  setup through it (and `restore()` on normal exit). Mouse capture must be off on every
  exit path (normal, editor, panic), or the shell gets mouse codes.
- Click areas must be pushed where the thing is drawn, from the same `Rect`s.
- Transport symbols (`⏮ ⏹ ⏸ ⏭`) may render wide in some fonts; key faces leave room.
- `resume_terminal` builds a new `Terminal` instead of `Terminal::clear()`: `clear()`
  queries the cursor position, which timed out after the editor and killed the app.
- Unknown server messages are skipped, so a newer daemon doesn't break the client.
- While disconnected the last known state stays on screen; the nav pane shows the
  connection state.
- `App` refactor ideas weighed and dropped (2026-12-09), so don't re-propose them without a
  new reason: a `Notifier` component (`notify`/`info`/`error`/`clear_info` are ~20 lines);
  a `DataSync` (cache keys already share one shape, `(library_rev, connects)` or
  `connects`; `sync_views` is readable); splitting `on_reply` (short arms that mostly
  delegate to components); model-level tests instead of render tests (revisit if visual
  tweaks start breaking many render tests). Components (`QuitFlow`,
  `EqController`, `SpectrumSync`) never hold the `Client`; they return effects.
  `ModalStack` has no `contains` (no caller); add it when one appears.
