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
  }`), `action(hits, layer, status, ev)` → `MouseAction` (pure, tested) and `Clicks`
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
  `Main`, `Modal`, `Song(SongLayer)`, `Pane`, `Filter`, `SettingsEdit`), `Path` (root
  first, last = target), `Phase`, `Flow` (`Pass`/`Handled`/`Block`), `Ctx`, `KeyLayer` (`on_key`,
  `child` = open sub-layer), `blocks(id)` (blocking layers), `Layers` (resolves an id to
  its handler) and `dispatch` (capture root → parent of the target, then bubble target →
  root; first non-`Pass` ends it); `Binding`/`KeyPat` (key, typed text or any key)
  and `lookup` (best-ranked match: needs-a-modifier > key > text > any key).
- `crates/yamp-tui/src/client.rs`: `Client<T>` + connection task.
- `crates/yamp-tui/src/state.rs`: `Store` (daemon state mirror, including audio devices and
  active output) and `Conn`.
- `crates/yamp-tui/src/app.rs`: `App` event loop, keymap, `View` (nav order: Now playing,
  Library, Download, Logs, Settings), `Pane` (focusable parts of a view), `Modal` (song and
  output-device popups over the view), `Tag` (what a reply is for).
- `crates/yamp-tui/src/settings.rs`: `TuiSettings` (S6: `spectrum_fps`, one of
  `FPS_CHOICES` 10/20/30, default 10; `editor`, blank by default), TOML at `path_from_env()` =
  `$XDG_CONFIG_HOME/yamp/tui.toml` (else `~/.config/…`; `%APPDATA%\yamp\tui.toml` on Windows). `load` → defaults when missing
  (no warning) or unreadable/invalid/out of range (with a warning); `save` creates the
  folder. `lib::run` calls `App::load_settings` (a warning → error toast); nothing is
  written until a setting changes (`App::save_settings`, errors → toast).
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
  `Action` (what a view asks the app to do), nav pane (`draw_nav`), key bar, toast, quit and delete dialogs, `fmt_ms`,
  `fit` (longest prefix within a cell width, for table cells);
  `queue.rs`: `QueuePane` (the queue pane, any section: a `ListPane` over `title — artist`
  lines, playing entry `▶` + green, `ListPane::selectable`; `sync`, `queue_changed` (clears
  the marks, then `sync`), `cursor` = entry index, `on_key` (`S` sends `queue.shuffle`) and
  `draw`;
  `now_playing.rs`: the player box above the queue pane. Full layout (11 rows): display window
  (pulsing icon, marquee title, artist — album, `━●─` progress), right panel (2-row
  equalizer, LED volume `VOL ■■□…` with `−`/`+` under the first/last segment), and a row
  of tape-deck keys (`Button`: raised = bold border, pressed = lit face; ▶/⏸/↻ held by
  the state, any key flashes pressed for `FLASH` after use). Compact layout (6 rows,
  one-line buttons) when the main area is under 20 rows or 62 columns. In the full layout
  the area below the box always splits (S1): lyrics pane left, queue right (50/50), or
  stacked (lyrics on top, 33 %) under 80 columns. `draw_lyrics` by `Store.lyrics`: timed
  lyrics roll (current line yellow bold in the middle row, `♪` for a blank one, others
  dim, centred; before the first stamp line 0 sits in the middle, unhighlighted; lyrics
  with `needs_sync` roll the same way with no line highlighted and ` Lyrics · needs sync `
  as the title); plain lyrics are static centred text from `App.lyrics_pane.scroll`
  (`now_playing::LyricsPane`, clamped so the last line stays at the bottom; `.rows` = text
  rows of the last draw;
  `Hit::List(ListId::Lyrics)` for the wheel); none → `no lyrics`. Compact layout: queue
  only. The full layout's equalizer draws the live spectrum (the fake one when the daemon
  is too old; the compact layout always uses the fake one, it doesn't subscribe);
  `anim.rs`: pure functions of the frame clock: fake equalizer (eighth blocks), icon
  pulse/blink, marquee;
  `spectrum.rs`: the live spectrum, drawn in braille dots like btop (two bars per cell,
  4 dot rows per cell, so full bars stay apart): `columns` (64 bands → N bars, max of each
  group) and `equalizer` (the small 2-row widget: real levels while playing, including
  empty bars at silence, one dot per bar when paused, hidden when stopped);
  `library.rs`: `draw_view` (the Library section, S2: the one-row mini player
  (`now_playing::draw_mini`: transport symbols as `Hit::Button`s, state icon, `title —
  artist` marquee, an optional one-row live spectrum when it fits, progress bar
  `Hit::Progress` with the time, `vol N%`), then the library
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
    cursor's song); `Del` asks for confirmation, then submits a best-effort bulk deletion and
   reloads the pane;
  `song.rs`: `SongView` (the song modal: detail with year/genre, tag selection, add-tag
  prompt, lyrics format choice, metadata form, play stats line `plays: N · last: 3h ago`,
   `confirm_reset`; `D` asks for confirmation before deleting the song and its file; lyrics header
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
  The search pane displays provider availability, ffmpeg installability and install
  progress; `f` explicitly starts ffmpeg installation and `c` cancels it. Provider
  status is replaced from `provider_changed` events.
  `dependency.rs` (spec 026 WMD9): `DependencyModal { provider, component, retry, error }`
  (state in `App.dependency`, drawn over the view as `Overlay::Dependency`, mouse
  ignored), `Retry::{Search, Command(Method)}`, `DEPENDENCY_KEYS` (`⏎` download, `Esc`
  close; other keys blocked; `⏎` is blocked while its install runs). It shows the question,
  the install's progress or its error (a `cancelled` install is no error) from the
  provider status. Opened by `App::find` (a search on an unavailable provider listing
  `ytdlp` in `installable`) and by a `downloads.add` whose track's newest job failed with
  `needs` that the provider lists in `installable` (`App::download_need`). `⏎` sends
  `providers.install`; `Esc` closes it with an info notice (`<component> not installed`),
  sending `providers.install_cancel` if the install runs. `App::sync_dependency` (after
  each provider status) closes it once the component works (`ytdlp`: `available`,
  `ffmpeg`: `ffmpeg == Some(true)`) and retries once (`find()` or the saved command).
  While the modal is open, the install's errors show in it, not as toasts.
  `list_pane.rs`: `ListPane` (spec 011 L1/L2), the list component: the owner gives one
  display line per item (`set_lines(lines, keep)`: cursor to item `keep`, else same row,
  clamped; `ListPane::tail()` keeps a cursor on the last item there as items arrive;
  `ListPane::search()` = search mode: starts on the filter row, the query never filters
  (all items in order, no marks or count), `⏎` there → `ListKey::Submit` and the cursor
  leaves the row; placeholder `search, ⏎ to run`);
  filter row as row 0 (`on_filter`), `shown` = item indices matching the query (`Fuzzy`,
  blank = all in order; with `set_tagged_lines(lines, tags, keep)` the query's tag terms
  filter first, in list order, and only its text part is fuzzy-ranked and marked; the
  filter row then shows `tag_hint()` in cyan, as many `#tag`s as fit before the info),
  `ListPane::selectable()` = opt-in selection (spec 014 D6/D7/D14): `marked` item set
  (`marked()` in list order, `set_marked`, `clear_marked`; indices past the end dropped on
  `set_lines`), on the items `Ins` toggles + moves down and `*` marks every shown row or,
  if all are marked, unmarks them; hidden marks stay; marked rows drawn yellow bold under
  the cursor; the filter row info gets `N selected`, `selected_item`, `select(row)` (mouse), `scroll(rows)` (wheel,
  never enters the filter row), `filter_key` (on the filter row: looks the key up in
  `FILTER_KEYS`, or `SEARCH_FIELD_KEYS` in search mode → `ListKey::{Moved, Submit,
  Ignored}`; `filter_action` = the same as an `Action`), `list(ListAction) -> bool` (the
  owner looks its item keys up in its own table and forwards `List(..)` actions; `Mark`/
  `MarkAll` do nothing unless selectable), `draw(…, row(item, marks))` (filter row, then the
  rows from the owner's callback, cursor reversed, `Hit::List` over the item rows,
  `Hit::Key('/')` over the filter row while the cursor is elsewhere, so a click there
  never types a `/`); `highlighted(text, marks, base)` spans;
  `settings.rs`: `Settings` (the Settings section's one pane, S6 + spec 013: a table of
  `ITEMS` = heading `Daemon` (`config.toml`), `Library folder`, `Downloads folder`,
   `Auto lyrics`, `Agent instruction`, `Address`, `Output device`, `Output`, heading `TUI` (`tui.toml`),
  `Spectrum fps`, `Editor`; columns label,
  value (choices `◂ 10 [20] 30 ▸`, a path, or `…` waiting / `—` disconnected via the
  `Daemon` enum built by `app::settings_rows`), description, plus a help line under the
  rows. Headings aren't selectable (cursor and `select` skip them). `←`/`→` previous/next
  value (clamped), `Enter` next (wrapping): `Spectrum fps` → `Action::SettingsChanged` →
  `App::save_settings`; `Auto lyrics` → `Action::DaemonSetting(settings.set patch)`;
  nothing without daemon values. `Enter` on a path row opens `Edit::Typing(Prompt)` drawn
  over the value cell (scrolled to the text cursor); a trimmed, changed value is sent,
  except `Library folder`, which goes to `Edit::Confirm` (`rescan library at <path>?
   [y/N]`, only `y` sends). `Agent instruction` is a daemon text setting: Enter opens the configured
   external editor and submits its multiline contents through `settings.set`; blank restores the
   built-in instructions. `Editor` is a text setting; `Address` and `Output` are read-only. Output choices use the
  current device list and send `settings.set`; while `edit` is open the path ends in
  `SettingsEdit` (every key goes to it, no row clicks). Rows are `Hit::List(ListId::Settings)` with
  row = `ITEMS` index, so a double-click = `Enter`; no filter row);
  `logs.rs`: `Logs` (ring buffer of the last 500 entries, UTC `HH:MM:SS`, on a tail `ListPane`);
  `input.rs`: `Prompt`, the one-line text input with a text cursor (`cursor()`, in
  chars; `←`/`→`/`Home`/`End`/`C-a`/`C-e` move, `Backspace`/`Del` erase around it, `C-u`
  erases before it, `C-w` the word before it; starts at the end);
  `help.rs`: `sections()` (help rows from the layers' binding tables: `Global` = Main +
  Root, one per pane, one per popup, `Prompts`, static `Mouse`) and the `?` overlay (two columns when they fit, else one).

## Data flow
- `Client::spawn(url)` starts one task that owns the WebSocket. `Client::request(method,
  tag)` sends a request; replies, events and connection changes all come back on one
  unbounded channel as `ClientMsg<T>` (`Connected`, `Disconnected {error, retry_in}`,
  `Event`, `Reply {tag, reply}`). Request ids are assigned and correlated inside the task.
- Reconnect: backoff 250 ms doubling to 5 s, reset after a successful connect. Requests
  made while disconnected, or pending when the connection drops, get an immediate
  `unavailable` reply.
- The daemon sends a `snapshot` on every connect, so `Store` needs no other resync.
  `Store::apply(Event)` updates status/queue/downloads; `library_rev` is bumped on
  `library_changed` so views know to refetch.
- `App::run`: one `select!` over terminal input and the client channel; redraws when a
  handler returns "dirty". A frame tick (`FRAME`, 100 ms) runs only while
  `App::animating()`: Playing/Paused, or a key flash pending (`App.flash`); otherwise no
  timers. `App.now` is set before each draw; animations use `anim_time()` (`now -
  started`) and the progress uses `Store::position_now(now)` (last `position` event +
  elapsed while playing, clamped to the duration). After each message `sync_views`
  starts the fetches the visible view needs.
- Spectrum (spec 006): `Store.spectrum` (`SpectrumBars`) takes `spectrum` events: a band
  rises at once and falls at most 425/`fps` per frame; `levels(now)` is all 0 once no
  frame came for `SPECTRUM_STALE` (300 ms), and the next frame then starts from 0.
  `App::sync_spectrum` runs after every draw: the wanted rate (`wanted_spectrum_fps`) is
  `App.settings.spectrum_fps` (default 10) while Now playing has its full layout or
  Library's mini-player has room for its one-row spectrum, and `App.main_area` (set by
  the last draw) determines both conditions, else 0; it sends
  `spectrum.subscribe` (`Tag::Spectrum`) when that differs from what this connection last
  got (a new connection counts as 0). An `unknown_method` reply sets
  `SpectrumBars.unsupported` (no more subscribes); `reset()` on every connect.
- Mouse: `TermEvent::Mouse` → `App::on_mouse` → `mouse::action` over the last frame's
  `Hits` of the top layer (`modals.len()`), so only the top popup reacts and the player
  box and nav pane don't react under a popup; ignored while the path's target is the help
  or the quit prompt (not the delete confirm). Lists record `Hit::List` over their visible rows with `first` = the `TableState`
  offset after rendering. A list click → `App::on_list` with `ListOp::Select`, a second
  one on the same row in time → `Activate` (select, then a synthetic `Enter`; on song
  tags select only), wheel → `Scroll(±3)` (list panes: `ListPane::scroll`; the song
  popup's lyrics scroll; other lists get synthetic `↑`/`↓` keys). `on_list` does nothing while the
  target below the overlays (`App::main_path`) is a blocking layer (`route::blocks`: a
  song sub-layer, `SettingsEdit`, the Output popup). A transport key
  click = the same `press` (flash + command) as its key; ▶ only when not playing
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
  text is ignored, blank text deletes the lyrics, otherwise the footer asks plain/lrc
  (preselected: lrc if a line starts with a `[mm:ss` time tag).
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
filtered; the cursor row is reversed. While on it the pane's `KeyLayer::child` is `Filter(p)`, so the
path ends there and the key bar shows the `Filter` section. `draw_with` adds an `info` text (dim, right of the filter row) and a
`header` row above the items. Users: Logs, Queue, Library, Download jobs. No list uses `j`/`k` (F3).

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

## Modals
`App.modals` is a stack (topmost last) of `Modal`s drawn over the view (`views::popup`:
a bordered box with a 2/1-cell margin, drawn by `floating`). Every floating box (popups,
help, quit dialog) first dims the screen above the key bar (`backdrop`, P1: fixed grey
fg/bg, so stacked popups look the same); the toast is drawn after it and stays bright.
While any popup is open (modal, help, quit, delete, dependency) the key bar is dimmed with
the same backdrop: the popup's own hints (`views::hints(&[(keys, label)])`, keys black on
cyan bold like the key bar) say which keys apply. The only modal is `Song` (state in `App.song`). `i` on a queue entry,
library row, finished download or `✓` search hit opens it (`Action::Open`,
`App::open_song`). Keys go to the top modal instead of the view; an `Esc` the modal
ignores (no prompt open) pops it; switching views (`Alt+N`, `Alt+←/→`, nav click)
closes all modals. The key bar uses the top modal's help section.

## Focus
`Pane` (spec 011 F1): `Queue`, `Lyrics`, `Library`, `Search`, `Jobs`, `Logs`, `Settings`. `App::panes()` lists the
current view's panes in `Tab` order (Now playing: `Lyrics`, `Queue` while `lyrics_shown()`,
else `Queue`; Library: `Library`, `Queue`; Download: `Search`, `Jobs`). `App.focus` remembers the last focused pane per view; `App::pane()` returns
it, or the view's default (`View::default_pane`) while it isn't shown. `Tab`/`S-Tab`
cycle the panes (wrapping; nothing while a popup is open). A left click inside a pane
focuses it (`Hit::Pane`, pushed over the whole pane before its rows; `Hits::pane_at`;
`mouse::action` skips pane areas, so the row/button under the click still acts).
`App::focused(pane)` (focus and no popup) picks the pane's border: `views::pane_block`,
bold cyan border and title when focused, dim otherwise. `Pane::section()` names the
help section for the hints (`Lyrics` → `Now playing`).

## Keymap
Keys are dispatched along `App::path()` (`route::dispatch`, spec 024). The path is
derived from the state when the key arrives and stays fixed for the dispatch:
- `Root → Overlay` (quit prompt, help, delete confirm, dependency modal; at most one)
  while one is shown;
- else `App::main_path`: `Root → Main → top modal | focused pane → [child]`, the child
  being the modal's/pane's `KeyLayer::child`: `Song(ResetConfirm|LyricsFormat|Form|
  Prompt)` (`SongView::layer()`, in that precedence), `Filter(p)` (cursor on the pane's
  filter row / the search field) or `SettingsEdit`.

Handlers (`App` implements `route::Layers`):
- `Root` capture: Ctrl-C (`root_capture`). Overlays take every key (`overlay_key`).
- `Main` capture: `Alt`-nav (`nav_key`); `Main` bubble: the global keys (`global_key`).
- Every other id → `view_layer`, a `KeyLayer` on its view with a `Ctx` (store, TUI
  settings, daemon settings; a disjoint borrow of `App`): `SongView` (`Modal(Song)`; an
  `Esc` it ignores → `CloseModal`), `SongSub` (`Song(_)`), `OutputPicker`
  (`Modal(Output)`), `LyricsPane`, `QueuePane`, `Library`, `RemoteSearch`, `Downloads`,
  `Logs`, `Settings` (the `Pane`s), `ListPane` (`Filter` of Queue/Library/Jobs/Logs),
  `SearchField` (`Filter(Search)`), `SettingsEdit`. A modal/pane layer passes while its
  child is open (the child is the target and already ran). The views' own `on_key`
  methods stay whole; the layer impls wrap them.
- Blocking (`Action::or_block`: an ignored key stops; `route::blocks`): overlays,
  `OutputPicker`, `SongSub`, `SettingsEdit`. Filter rows and the rest use
  `Action::or_pass`, so keys they ignore (`←`/`→` seek, `Tab`) reach the global keys.

Handlers return `Flow<Action>`; `run_action(action, &path)` carries it out after the walk
(`Fetch` goes to the song modal, Search or Library, whichever is on the path; App-level
variants: `QuitNow`, `RequestQuit`, `AnswerQuit`, `OpenHelp`/`CloseHelp`,
`ConfirmDelete`, `AnswerDependency`, `SwitchView`, `CloseModal`, `OpenOutput`, `SetOutput`, `Press`,
`Volume`, `Seek`, `CycleFocus`). A prompt takes every key: `Enter` submit, `Esc` cancel,
`←`/`→`/`Home`/`End` move the text cursor, `Ctrl-U`/`Ctrl-W` delete.

Global (every view): `space` toggle, `n`/`p` next/prev, `+`/`-` volume ±5, `←`/`→` seek
±5 s, `L` loop, `s` stop (`/` belongs to the list panes; no global search key, R1), `Tab`/`Shift-Tab` next/previous pane, `Alt+1…5` open a section, `Alt+←`/`Alt+→` previous/next (wrapping; checked
before modals and prompts; closes modals), `?` help overlay (the next key only closes it), `q`/`Ctrl-C`
quit (see *Quit prompt*).

Routing safety net (spec 024): `app_routing_tests.rs` (a child of `app`) records today's
behavior in goldens under `crates/yamp-tui/testdata/`: `routing_matrix.txt` (each target
layer × representative keys → redraw, state changes, requests sent via
`Client::capture`), `key_bar.txt` (the bar in every context, at 200 and 60 columns, `^` =
highlighted key cell), `help.txt` and `paths.txt` (`App::path()` per target). `UPDATE_GOLDEN=1 cargo test -p yamp-tui routing_tests`
rewrites them; review the diff.

## Quit prompt
`views/quit.rs`: `QuitPrompt` (`Hidden`/`Asking`/`Stopping`) and `answer(key)`.
- `owned_pid` is set only when the `yamp` binary started the daemon. On every connect the
  app sends `daemon.info` (`Tag::DaemonInfo`); `owns_daemon` = the pid matches. It is reset
  on connect and disconnect.
- `q`/`Ctrl-C` while connected and owning the daemon sends `daemon.shutdown` immediately and
  enters `Stopping`; while attached it opens `Asking { owned: false }` (a centred dialog,
  titled ` Quit `: `Stop the daemon too? [y/N]`, and `Esc: don't quit`; `stopping the daemon…`
  while `Stopping`); disconnected → quit at once. While asking,
  the prompt takes every key: `y` → `daemon.shutdown` (`Tag::Shutdown`), `Stopping`; `n`
  → quit; `Enter` → stop if owned, else quit; `Esc` → `Hidden`; a second `Ctrl-C` quits
  leaving the daemon running. `owned` is fixed when the prompt opens (a `daemon.info`
  reply arriving later doesn't change the default).
- `Stopping` quits on the reply (ok or error), on disconnect, or after 2 s
  (`stop_deadline`, a `select!` branch in `run`). A disconnect while `Asking` hides the
  prompt.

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
detail, `u` never played only (`played: false`), `o` sort default → recent → most played,
`R` rescan. Tags are filtered on the filter row (`#tag`, see `tag_filter.rs`), on the
client only: the daemon's tag expressions aren't used by the TUI.

Download (jobs, newest first; list pane keys, then): `f` explicitly installs a listed
missing ffmpeg dependency and `c` cancels its running install. On a job finished while connected:
`Enter` enqueue now, `a` end, `A` next, `i` song modal.

Download search pane (default focus of Download): the field (filter row, where it starts)
takes every printable key, `Enter` searches, `↓` results, `Esc` clears then leaves (key
bar section `Search field`); with yt-dlp missing and installable, `Enter` opens the
dependency modal instead. On the hits (list pane keys, then): `o` next provider
(searches again), `Enter`/`a`/`A` `downloads.add` with `enqueue` now/end/next, `d`
download only; a `✓` hit: `Enter`/`a`/`A` enqueue the library song at once, `i` song
modal, `d` an info toast (already in the library). A hit whose last job failed with
`needs: "ffmpeg"` (and ffmpeg installable) opens the dependency modal for ffmpeg; the
download is queued once ffmpeg works.

Logs: list pane keys (`G` = last entry, follows again).

Settings: `↑↓`/`g`/`G` select (headings skipped), `←`/`→` previous/next value (so no seek
there; nothing on path rows), `Enter` next value (wrapping) or edit a path/editor row; saved at
once (TUI rows to `tui.toml`, daemon rows via `settings.set`).

Queue pane (list pane keys, then): `Enter` jump (`player.jump`),
`Ins`/`*` mark entries (by index; `App` calls `QueuePane::queue_changed` on
`queue_changed`/snapshot events, which clears the marks, spec 014 D13), `Del` removes every
marked entry (hidden ones too) with one `queue.remove {indices}`, else the cursor's entry
(`{index}`); clear the queue with `*` then `Del`. `Alt+↑`/`Alt+↓` move the cursor's entry
up/down, marks ignored (the cursor moves with it at once; the `queue_changed` event
confirms; while filtered only an info toast, L3), `i` opens the selected entry's song (modal). Lyrics pane (plain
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
`draw_nav`: a 3-row rounded box at the top, title ` yamp ` coloured by `Store.conn` (green
connected, yellow connecting, red disconnected); when not connected the right of the top
border says `connecting…` or `disconnected · retry in Ns` (rounded up). Inside, the
section buttons ` Now playing │ Library │ Download │ Logs │ Settings ` (` ♪` while playing), the
active one bold reversed; each button (with its padding) is a `Hit::Nav(View)`.

## Key bar
The bottom row (K1, `draw_key_bar`): `help::bar_entries(App::hint_context())` (the
help section's entries with a hint label, then `? help`; the section comes from the target of
`App::main_path` (below the overlays): `Song(Form)` → `Song form`, other song sub-layers,
`SettingsEdit` and `Modal(Output)` → `Prompts`, `Filter(Search)` → `Search field`, other
`Filter` → `Filter`, `Modal(Song)` → `Song`, `Pane(p)` → `Pane::section()`), as many whole
entries as `help::fit` lets in. Key tokens are black on cyan, labels plain. Every token
`help::parse_key` understands (`⏎`, `Esc`, `Del`, `Ins`, `A-↑`, `A-↓`, `Tab`, `S-Tab`, `PgUp`, `PgDn`, `↑`, `↓`,
`space`, one printable char, `C-x`) is a `Hit::Key(KeyEvent)`; the label presses the
entry's first such key. A click → `MouseAction::Key` → `App::on_key`, so it goes through the
same routing as the key. The bar is drawn after the popups, so its hits sit on the top layer.
The key bar takes the whole row; it is dimmed (still clickable) while a popup is open.

## Toasts
`App.notice` (spec 011 T1), set by `App::notify` (`info` / `error`; also logged); a newer one
replaces the older. `draw_toast`: a rounded box in the bottom-right corner of the main
area, just above the key bar, at most 60 cells wide, text word-wrapped (`wrap`); red bold
for errors. It expires through a `select!` branch that sleeps until `notice.until` (info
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
  `LOGS_KEYS`, `JOBS_KEYS`, `SEARCH_KEYS` + `INSTALL_KEYS`) and the filter rows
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
