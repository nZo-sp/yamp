# Changelog

All notable changes to yamp, newest first.

## 0.1.10 (2026-12-14)

### Added
- Daemon recorder (API only for now): record the system loopback or an input device
  into sessions (24-bit WAV, live waveform, pause/resume, 4 h limit, crash recovery).
  `/recorder` routes, `recorder_state` / `recorder_level` events, `[recorder]` config.
- TUI Recorder view (after Download, `Alt+4`): a cassette deck whose reels turn while
  recording, L/R level meters, size and dropped frames, keys `r` record, `p` pause,
  `s` stop, `o` source picker; a sessions list to rename and delete recordings.
- Recorder editing API: `GET /recorder/sessions/{id}/gaps` proposes one segment per
  song (split at quiet gaps, silence trimmed); `POST /recorder/sessions/{id}/preview`
  plays part of a recording (the playing song pauses and comes back paused at its
  position); `POST /recorder/sessions/{id}/save` writes each segment as a tagged 24-bit
  FLAC under `<library>/recordings/<artist>/<album>/` (cuts snapped to zero crossings with
  5 ms fades) and adds them to the library with their yamp tags. Events
  `recorder_preview`, `recorder_save_progress`, `recorder_saved`.
- TUI Recorder editor (`Enter` on a session): a zoomable braille waveform with a cursor,
  segments to crop, split, delete and merge (keys or mouse drag of an edge), gap detection
  that proposes segments, preview from the cursor or of a segment with a playhead, the
  shared metadata and each segment's title and overrides, and `S` to save the segments to
  the library as FLAC (with progress, also in the top bar on every view, then the choice to delete the raw recording).
- TUI mini player: a red `● REC` with the elapsed time while recording (click it to
  open the Recorder).
- macOS (Apple Silicon) release build: `yamp-<version>-macos-aarch64.tar.gz` with a
  `.sha256`, unsigned (see the README for the quarantine flag). On macOS all files live in `~/Library/Application Support/yamp`
  and the music folder is `~/Music`. No media keys or Now Playing on macOS yet.
- TUI one-time notices, shown once and remembered in `tui.toml` (`seen_notices`): in the
  Recorder when the system offers no loopback source (with how to add one, e.g. BlackHole
  on macOS).
- Downloads: search and download songs through external **providers**, programs you
  list in the config (`[[providers]]`, see `docs/providers.md`). yamp ships no download
  source of its own. A documented JSON-lines contract (search, download, update) lets
  anyone write one; an example provider is included. Finished downloads land in the
  `[downloads] subdir` of the library and can go straight into the queue.
- Providers update themselves at daemon start and on request (`u` in the Download view,
  `POST /providers/{name}/update`).
- Each download runs in its own work folder outside the library; only the finished file
  is moved into the downloads folder.
- Cancelling a provider operation also stops the programs the provider started (its
  process group on Unix, its own Job Object on Windows).
- TUI Settings: a **Providers** group shows every provider's version, state and
  running/queued downloads; `u` updates, `Enter`/`a`/`d` edit, add and remove config
  entries (saved to `config.toml`, applied at the next daemon start). `PUT /settings`
  accepts `providers`, and `GET /settings` reports them. Only while the daemon listens
  on a loopback address; otherwise provider changes get `403 forbidden`.
- Custom builds can compile providers into yamp (`yamp::run` with `Extras`).
- API: `spectrum` events carry `peaks`: the left and right channel sample peaks
  (0..=255 over -70..0 dBFS, like the bands).

### Changed
- TUI: the spectrum rate defaults to 30 fps on a fresh install (was 10). An existing
  `tui.toml` keeps its value.
- TUI Now playing: the L/R level meters show each channel's own peak level instead of
  the loudest spectrum band on both rows.
- TUI Now playing: a pressed key stays in place (no longer drops a row); its edges swap
  (dark top edge, no bottom edge) and its face lights green.
- TUI: pressed keys and modes that are on use one colour, green, instead of a
  colour per key (boombox keys, compact key row, mini player, mode row).
- TUI mini player: no more state icon before the title (the transport keys show it).

## 0.1.9 (2026-12-14)

### Added
- TUI Now playing: three new keys show or hide the panes under the player: **SPEC**
  (`1`) a big spectrum, **LYRC** (`2`) the lyrics, **QUEU** (`3`) the queue. The choice
  is kept in `tui.toml` (`show_spectrum`, off by default; `show_lyrics` and `show_queue`,
  on).
- TUI: the one-row mini player (transport keys, title, progress, volume) is now on top
  of every view except Now playing, not only Library.

### Changed
- TUI Now playing: the keys are one row shorter; the keyboard key is printed on the key
  face (`▶ ␣`, `LOUD O`) instead of above it.
- TUI Now playing: while the big spectrum (**SPEC**) is shown, the small equalizer next to
  the volume gives way to `L`/`R` level meters in the volume LED style (the audio level
  with a held peak; the spectrum is mono, so both rows show the same level).

## 0.1.8 (2026-12-11)

### Added
- TUI spectrum: each bar has a peak dot that holds for a moment, then falls back onto
  the bar. Set how long it holds and how fast it falls in Settings (**Peak hold**,
  default 400 ms; **Peak fall**, default 750 ms), stored in `tui.toml` as
  `peak_hold_ms` / `peak_fall_ms`. The one-row spectrum of the Library mini player has
  no peak dots.

### Changed
- TUI EQ view: the large spectrum is coloured like a level meter, green at the bottom,
  yellow in the middle and red at the top.

## 0.1.7 (2026-12-11)

### Changed
- TUI EQ view: it opens with the Profiles list focused and the cursor on the profile
  playing now. Moving the cursor loads the profile and previews it at once; `Enter`
  goes to the editor.
- TUI Now playing: the keys are boombox keys that sink when pressed, with their name
  and keyboard key printed above. The display window shows a line with EQ on/off and the
  profile it matched for the song, loudness on/off and repeat on/off.
- Equalizer: curves now play about as loud as a flat curve, so songs with
  different EQ profiles or genre presets no longer jump in level. For this yamp
  keeps a hidden 6 dB level reserve: **everything plays 6 dB quieter than before
  at the same volume**; turn up the system volume to make up for it. On weak
  outputs (laptop speakers, some Bluetooth) set the reserve to 0 dB
  (TUI Settings **EQ reserve**, or `reserve_db` under `[audio]` in `config.toml`)
  to get the full level back (curves are then only turned down to avoid clipping,
  as before). A change in the TUI or through `PUT /settings` applies at once.

### Added
- Release archives now include `LICENSE` and `THIRD-PARTY-LICENSES.txt` (the licenses
  of the Rust crates built into yamp).

## 0.1.6 (2026-12-07)

### Added
- Equalizer: a 10-band EQ with preamp on everything yamp plays. Save a default curve
  plus curves for a tag or a single song; the song's own curve wins, then its
  highest-priority tag, then the default. A loudness switch boosts bass and treble as
  the volume goes down. Boosting curves are automatically turned down so they don't
  clip. See `/eq` in `/llms.txt`.
- TUI: a new **EQ** view to tune the curves while you listen, with the spectrum after
  the EQ: sliders by key or mouse, save to the default, the playing song or a tag,
  delete and reorder profiles. The player gets **EQ** (`E`) and **LOUD** (`O`) deck
  keys.
- Equalizer: built-in presets for the main genres (metal, hip-hop, R&B, dance, rock,
  jazz, classical, acoustic, pop), picked from the song's genre or tags when no
  custom profile applies. Save a tag profile with a preset's name to replace it. Turn
  them off with `P` in the EQ view or `PUT /eq {"genre_presets": false}`.
- TUI: the EQ view draws the edited curve's frequency response as a line over the
  spectrum, so Q, band type, gain and preamp changes are visible as you make them.
- Library: sort by title (`o` cycles artist → recently played → most played → title;
  `sort=title` in `/library/songs`).

### Changed
- TUI: the `?` help shows only the keys of the current view (plus global keys, its
  popups and the mouse).

## 0.1.5 (2026-12-07)

### Added
- Linux release binary: each release has `yamp-<version>-linux-x86_64.tar.gz` (with a
  `.sha256`). It runs on x86_64 distros with glibc 2.28+ and needs only `libasound2`;
  no package manager or Rust toolchain. See the README for install steps.

### Changed
- Changing the output device applies at once, keeping the track and position; no
  restart needed. The `default` entry follows the OS default device. A device that
  can't be opened falls back to the default, and Settings and the output popup show
  the device really in use. The list hides devices that can't be opened, and devices
  are stored by id (older configs naming a device keep working).
- Settings: the short description column is gone. Press `?` on a setting for a popup
  with what it does, its values and default, where it is stored and its keys.
- Settings: `Enter` on a choice row opens a list to pick from (`Enter` confirms, `Esc`
  cancels) instead of jumping to the next value. Long value lists (e.g. many output
  devices) no longer run off-screen: the row shows the values around the current one.
- Deleting songs moves their files to the OS trash. Without a usable trash, the file
  is renamed to `*.yamp-deleted` and the TUI warns; files are never deleted for good.

### Fixed
- Output device: choosing `default` (in Settings or with `PUT /settings`
  `{"output_device": null}`) does reset it to the system default. Before, the change was
  ignored and the stored device stayed.

## 0.1.4 (2026-12-04)

### Added
- Media keys and OS playback info: play/pause/next/previous from keyboard media keys,
  and track info shown in the system media panel (MPRIS on Linux, SMTC on Windows).
- Editable agent instruction in Settings (the rules given to AI agents using the API).
- The Logs tab records playback, skips, tag edits and lyrics edits.

### Changed
- The daemon started by `yamp` now runs as its child and stops when `yamp` exits.
- Keys are handled the same way everywhere; the key bar and help always match what
  the keys actually do.
- Popups dim the key bar and highlight their own key hints.
- The lyrics editor saves in the format it detects (plain or synced), without asking.

### Fixed
- External editor on Windows (also waits correctly for VS Code).

## 0.1.0 (2026-12-04)

First release.

### Player
- Background daemon (`yampd`) plays music from your library; one `yamp` command starts
  it if needed and opens the terminal UI.
- `yamp --stop` stops the daemon; quitting the TUI asks whether to stop it too.
- Queue with play, pause, skip, seek, volume, jump, reorder, remove and shuffle.
- Audio output picker; the chosen device is remembered and recovered if it disappears.
- Play counts and "last played", with sorting and a "never played" filter.

### Library
- Scans a music folder and follows moved files.
- Edit title, artist, album, year, genre and tags; changes are written to the files.
- Filter by text and tags, select several songs at once, and delete songs from disk.

### Lyrics
- Lyrics are fetched automatically from LRCLIB when a song starts.
- Synced lyrics scroll with the song; lyrics that need fixing can be marked as synced.
- Edit lyrics in your own editor.

### Terminal UI
- Boombox-style player with tape-deck keys, live spectrum, scrolling titles and
  a rolling lyrics panel.
- Panes for library, queue, logs and settings, with full mouse support.
- Fuzzy filtering in every list, popups for song details, and a `?` help overlay.

### API
- HTTP and WebSocket API for scripts and AI agents, with an `llms.txt` and OpenAPI
  description.

### Platforms
- Linux and Windows (Windows builds are published on GitHub releases).
