# Yamp reference

This page contains the details that do not belong in the short project
introduction. The running daemon is the authoritative source for the complete
API: `GET /`, `GET /llms.txt`, and `GET /openapi.json`.

## Local MCP

Register `yamp` once in the desktop app under Settings → MCP servers. Choose
**STDIO**, enter the full path to your `yamp` executable as the command and use
`--mcp` as its sole argument. Restart the client after saving. For user-level
registration in `~/.codex/config.toml` on Windows, use the same path and argument:

```toml
[mcp_servers.yamp]
command = 'C:\path\to\yamp.exe'
args = ['--mcp']
tool_timeout_sec = 90
```

Local desktop, VS Code and CLI sessions share user-level registration on the
same host. Try “what is playing in Yamp?”, “skip this song”, or “play my Evening
playlist”. The `yamp://llms.txt` resource serves the live agent guide. The
`providers_list` tool reports whether online search is available, and local
playback works without providers.

The first tool or resource read starts the daemon if needed. The daemon must
be reachable on loopback. A daemon launched by MCP survives the session and
can be stopped with `yamp --stop`. The TUI attaches to it when opened. If the
TUI started the daemon first, exiting the TUI ends that daemon. Custom builds
should register their own executable path to keep their embedded providers.
After upgrading Yamp, stop any older daemon with `yamp --stop` so the next
operation starts the new build.

## Daemon

Run the daemon in the foreground:

```sh
yamp --daemon
# From a checkout:
cargo run --release -p yamp -- --daemon
```

Set `RUST_LOG=debug` for more logging. A daemon started automatically by the
TUI logs to `~/.local/state/yamp/daemon.log`.

The config file is `~/.config/yamp/config.toml`. It is created with defaults
on first run. Common settings include:

- `library_path` (default `~/Music`)
- `port` (default `7373`)
- `volume`
- `[lyrics] auto_fetch`
- `[audio] reserve_db` (default `6.0`, `0`..`12`; also TUI Settings `EQ reserve` and
  `PUT /settings`, applied at once)
- `[downloads] subdir` (default `downloads`, inside `library_path`)
- `[[providers]]`: external download providers (`name`, `command`, `args`, `auto_update`)
- `[recorder] source` (the last source recorded from, saved by `recorder.start`) and
  `[recorder] subdir` (default `recordings`, below `library_path`)

The library database is `~/.local/share/yamp/library.db`. The library is
scanned when the daemon starts.

On macOS, the config, `tui.toml`, the database, logs and managed tools are all in
`~/Library/Application Support/yamp` (`XDG_*` variables are ignored); the music folder
is `~/Music`.

### Media keys and OS session

The daemon registers an OS media session: MPRIS (`org.mpris.MediaPlayer2.yamp`)
on the Linux session D-Bus, System Media Transport Controls on Windows. It
accepts play/pause, next, previous and stop, and shows the title, artist,
album, duration, position and playback state. Volume keys, seeking and artwork
are not handled. Without a session bus (SSH, some services, containers) the
daemon logs a warning and runs without it. macOS has no media session yet: media
keys and Now Playing don't control yamp there.

### Output device

`output_device` in the config holds a device id from `GET /audio/devices`
(e.g. `alsa:pipewire`); no value means the system default. To go back to the
default, pick `default` in the TUI, or send `PUT /settings` with
`{"output_device": null}` or `POST /audio/device` with `{"id": null}`. An older config
holding a device name still works. A new pick applies at once: the track,
position and pause state are kept. If the chosen device can't be opened (busy
or unplugged), yamp plays on the system default and goes back to the chosen
device when it can. The device list shows only devices that can be opened.

To run it as a systemd user service (`ExecStart` points at `~/.cargo/bin/yamp`;
with the Linux release binary, set it to `%h/.local/bin/yamp --daemon`):

```sh
cp contrib/yamp.service ~/.config/systemd/user/
systemctl --user daemon-reload
systemctl --user enable --now yamp
journalctl --user -u yamp -f
```

## TUI

The TUI reconnects automatically if the daemon restarts. Every view but Now playing and
the Recorder starts with a one-row mini player; while a recording runs it shows a red
`● REC` with the elapsed time (click it to open the Recorder). `Tab` and
`Shift-Tab` move between panes; `/` filters a list; `Esc` clears a filter.

The main views are:

- **Now playing** — current song, progress and the boombox keys; under them the
  Spectrum, Lyrics and Queue panes, shown or hidden with `1`, `2`, `3` (or the `SPEC`,
  `LYRC`, `QUEU` keys).
- **Library** — search and filter songs, sort by artist, title, recently played or most played, and
  add songs to the queue.
- **Playlists** — your playlists beside the queue (see *Playlists*): `Enter` open,
  `a` append, `r` rename, `Del` delete, `/` filter. `●` marks the playlist the queue
  came from.
- **Download** — search a provider and monitor download jobs.
- **Recorder** — record what the computer plays or an input (see *Recorder*): a
  cassette deck with level meters and the keys `r` record, `p` pause/resume, `s` stop,
  `o` pick the source (or click the source in the title). Below it, the sessions list:
  `Enter` open in the editor, `e` rename, `Del`/`d` delete, `/` filter.
  In this view `p` and `s` belong to the deck, not to playback.
- **EQ** — edit the equalizer profiles while you listen (see *Equalizer*).
- **Logs** — events from the current session.
- **Settings** — daemon and TUI settings. Press `?` on a row for that setting's
  doc: what it does, its values and default, and where it is stored. The
  **Providers** group lists the download providers: `u` update, `Enter` edit, `a`
  add, `d` remove. Provider changes apply after a daemon restart and only while the
  daemon listens on localhost (see [providers.md](providers.md)).

**Style and palette.** Settings → TUI has two rows, **Style** and **Palette**, saved in
`tui.toml` as `style` and `palette`. Style `classic` (default) draws line borders on the
terminal's own background; `filled` draws solid panels with no line borders (some fonts
show thin seams between half blocks; `classic` avoids them). Palette `terminal` (default)
uses the terminal's ANSI colours; `graphite`, `amber` and `light` use the 256-colour
palette. Any style works with any palette, and a change applies at once. In `filled`,
the data displays (spectra, the recorder's waveform, the EQ graph, the box's display
window) sit on a darker screen, and the boombox keys get raised edges.

In lists, `Enter` acts on the selected row. Double-clicking a row does the
same thing. The mouse works for navigation, transport controls, volume,
seeking, and list selection. Because the TUI captures the mouse, use
`Shift`+drag to select terminal text.

Press `i` on a queue entry, library song, or finished download to open the
song popup. It includes tags, lyrics, metadata editing, and play statistics.

## HTTP API

The API is local-only. Examples:

```sh
# Playback and queue
curl -s -X POST localhost:7373/player/play
curl -s -X POST localhost:7373/player/play \
  -d '{"tags": "rock|metal,live"}'
curl -s -X POST localhost:7373/player/next
curl -s -X POST localhost:7373/queue \
  -d '{"tags": "chill", "position": "next"}'
curl -s -X POST localhost:7373/player/jump -d '{"index": 3}'
curl -s -X POST localhost:7373/queue/move -d '{"from": 3, "to": 0}'
curl -s -X DELETE localhost:7373/queue/2
curl -s -X POST localhost:7373/player/volume -d '{"volume": 40}'

# Library
curl -s 'localhost:7373/library/songs?q=love&limit=10'
curl -s 'localhost:7373/library/songs?sort=recent&limit=20'
curl -s -X PATCH localhost:7373/library/songs/1 \
  -d '{"artist": "Muse", "title": "Uprising", "year": 2009}'
curl -s -X POST localhost:7373/library/songs/1/tags/rock

# Status and output device
curl -s localhost:7373/status
curl -s localhost:7373/audio/devices
curl -s -X POST localhost:7373/audio/device -d '{"id": "alsa:pipewire"}'
curl -s localhost:7373/daemon
```

Tag expressions use `,` for AND and `|` for OR. OR binds more tightly, so
`rock|metal,live` means `(rock OR metal) AND live`.

WebSocket clients connect to `ws://127.0.0.1:7373/ws`. See `/llms.txt` for
the methods and event format.

## Equalizer

A 10-band EQ (31 Hz to 16 kHz, plus a preamp) applies to everything the
daemon plays. Each band has a type (`peaking`, `low_shelf`, `high_shelf`), a
gain from -12 to +12 dB in 0.5 dB steps and a Q from 0.3 to 8. Curves are
stored as profiles in the library database:

- the **default** profile (flat at first, can't be deleted);
- **tag** profiles, one per tag, in a priority order;
- **song** profiles, one per song (deleted with the song).

A song plays with its song profile, else the profile of its first tag in
priority order, else its **genre preset**, else the default. Profiles are never
mixed.

Genre presets are built in and read-only: `metal`, `hip-hop`, `rnb`, `dance`,
`rock`, `jazz`, `classical`, `acoustic`, `pop` (moderate curves, at most +5 dB).
yamp picks one from the song's genre field (the first part that matches, when it
lists several separated by `;` `/` `,` `|`), else from its tags. Matching is by
whole words, more specific first: `dance pop` → dance, `pop rock` → rock,
`Italo Disco` → dance, `R&B` → rnb. To change a preset, save a tag profile with
its name (e.g. `dance`): it replaces the preset for every song that would use it,
even songs without that tag. Delete the tag profile to get the preset back.

Three switches apply to all profiles: `enabled` (EQ on/off; off skips the curve
but keeps the profiles), `genre_presets` (on by default; off skips the genre
step) and `loudness` (off by default: bass and treble boost
that grows as the volume goes down, independent of `enabled`). Every curve
plays about as loud as a flat one: yamp keeps a hidden level reserve
(`[audio] reserve_db` in the config, TUI Settings `EQ reserve`, or `reserve_db` in
`PUT /settings`; default 6 dB, so everything plays that
much below full scale) and turns boosting curves down and cutting curves up
by their loudness change for typical music. It never raises a curve so far
that a full-scale song would clip at 100 % volume; extreme boosts are turned
down more and play somewhat quieter. `headroom_db` is that automatic level
change. `reserve_db = 0` turns the reserve off: curves are then only turned
down to avoid clipping. Changes are heard within about half a second,
without clicks.

```sh
curl -s localhost:7373/eq
curl -s -X PUT localhost:7373/eq -d '{"loudness": true}'
curl -s -X POST localhost:7373/eq/save -d '{"target": {"kind": "tag", "tag": "dance"},
  "curve": {"preamp_db": 0, "bands": [ ...10 x {"type": "peaking", "gain_db": 0, "q": 1.41} ]}}'
curl -s -X POST localhost:7373/eq/delete -d '{"target": {"kind": "song", "id": 42}}'
curl -s -X POST localhost:7373/eq/reorder -d '{"tags": ["dance", "rock"]}'
```

Every call returns the EQ state: the switches, the profiles, the `presets`
(each with its curve and `overridden` when a tag profile replaces it), the `active`
profile (`{"kind": "genre", "genre": "dance"}` for a preset) for the loaded song, `preview` and `headroom_db`. The same state comes
as the `eq_changed` WebSocket event after any change, and in the `snapshot`.

Over the WebSocket, `eq.preview {"curve": {...}}` plays an unsaved curve while
you tune it. It ends with `eq.save`, `eq.preview {"curve": null}`, a track
change, or when that WebSocket connection closes.

### In the TUI

The player has two more deck keys after `↻`: **EQ** (`E`) and **LOUD** (`O`).
They stay pressed while the EQ or the loudness switch is on; click or press
the key to flip it, from any view.

The **EQ** view (`Alt+6`) has the Profiles list on the left (`▶` = the profile
in the editor, `✓` = the one playing now), the editor with the preamp and the
10 sliders, and the spectrum after the EQ below. Over the spectrum a cyan line
draws the edited curve's response (bands plus preamp, ±12 dB), so Q, type and
gain changes show at once, also when nothing plays. Under 80 columns the list
becomes a one-line picker. Opening the view focuses the Profiles list with the
cursor on the profile playing now.

Editor keys: `←`/`→` pick the preamp or a band, `↑`/`↓` gain ±0.5 dB
(`PgUp`/`PgDn` ±3), `[`/`]` Q down/up, `t` band type, `0` reset the band. Every
change plays at once (a preview); the title shows `preview` while it does.
`Enter` saves over the edited profile, `S` saves the curve as the playing
song's profile, `T` as a tag's (type the tag; known tags are hinted), `Esc`
discards the edits. Leaving the view stops the preview; edits of the profile
playing now are kept for the next visit.

Profiles keys: moving the cursor loads that profile into the editor (unsaved
edits are dropped) and previews it (on the profile playing now the preview
ends), `Enter` moves to the editor, `Del` deletes it
(asks first; not the default), `Alt+↑`/`Alt+↓` move a tag profile up or down
the priority order, `/` filters, `P` turns the genre presets on or off (the
editor title shows `GENRE` while on). Presets are listed after the tag profiles
as `◇ dance  built-in` (dimmed while off); `Enter` in the editor saves an edited
preset as the tag profile of its name, and the preset leaves the list. Presets
can't be deleted or moved. With the mouse, click a profile (double-click
edits it) and click or drag a slider to set its gain.

## Deleting songs

Deleting songs (`Del` in the Library, `D` in the song popup, or
`POST /library/songs/delete -d '{"ids": [1, 2]}'`) moves their files to the OS
trash: the Recycle Bin on Windows, the freedesktop trash on Linux. Restore them
from there, then rescan.

If there is no usable trash, for example on some network shares, the file is
renamed to `<name>.yamp-deleted` in the same folder (`<name>.1.yamp-deleted`
and so on if that name is taken) and the TUI shows a warning. Rescans ignore
these files; remove or rename them by hand. yamp never deletes a song file
permanently.

## Playlists

Playlists are named, ordered song lists kept in the library database. You edit
one through the queue: open it (this replaces the queue and starts playing),
change the queue, then save. The daemon remembers which playlist the queue
came from and shows whether the queue still matches it (`playlist` in the
queue: `{id, name, dirty}`).

```sh
curl -s localhost:7373/playlists
curl -s -X POST localhost:7373/playlists/save -d '{"name": "Road trip"}'  # save as
curl -s -X POST localhost:7373/playlists/save -d '{}'      # overwrite the linked one
curl -s -X POST localhost:7373/playlists/3/open
curl -s -X POST localhost:7373/playlists/3/append          # add to the end; no link
curl -s -X POST localhost:7373/playlists/3/rename -d '{"name": "Summer"}'
curl -s -X DELETE localhost:7373/playlists/3
```

Editing the queue keeps the link; clearing the queue, opening another
playlist or deleting the linked one drops it. Names are trimmed and unique
without regard to case (`name_taken`, HTTP 409). A playlist may hold a song
more than once. Songs a rescan marks missing stay in playlists and are
skipped when played; deleting a song from yamp removes it from every playlist.
The link isn't kept across daemon restarts, like the queue.

In the TUI, the **Playlists** view (`Alt+3`) lists them. The queue pane's title
shows the linked playlist (` Queue (12) · Road trip `) and adds ` • modified `
when the queue no longer matches it. In the queue pane of any view, `w` saves
the queue to the linked playlist (or asks for a name when there is none) and
`W` saves it as a new playlist.

## Play statistics

A song counts as played after it has played for half its length or four
minutes, whichever comes first. Pauses do not count, and seeking does not add
time. The API exposes `play_count` and `last_played`.

## Lyrics

When a song without lyrics plays for the first time, the daemon can look them
up at [LRCLIB](https://lrclib.net). Timed lyrics roll in the Now playing view;
plain lyrics appear in the song popup.

Automatic lookup can be disabled:

```sh
curl -s -X PUT localhost:7373/settings \
  -d '{"lyrics_auto_fetch": false}'
```

A manual lookup ignores the automatic-lookup setting:

```sh
curl -s -X POST localhost:7373/library/songs/1/lyrics/fetch
```

Each lookup sends the song title, artist, album, and duration to LRCLIB.
Lyrics written by the user are not replaced.

For a different version of a song, fetched timed lyrics may be marked
`needs_sync`. In the lyrics editor, gap lines shift later timestamps:

```text
[+00:05.00]
[00:12.00]first line
[-00:02.00]
[01:00.00]bridge
```

Press `S` in the song popup, or call
`POST /library/songs/{id}/lyrics/synced`, when the timing is correct.

## Downloads

Downloads go through the providers listed in the config (`[[providers]]`) or
compiled into a custom build; yamp ships none. Configuration, the provider
contract and the example provider are in [providers.md](providers.md). A
provider that is missing or not ready shows as unavailable with a message; the
daemon still runs.

Each provider runs `update` at daemon start (configured providers only with
`auto_update = true`, the default). Update one by hand with `u` in the TUI's
Download view or its Settings Providers group, or:

```sh
curl -s localhost:7373/providers
curl -s -X POST localhost:7373/providers/example/update
```

Search and download through the API:

```sh
curl -s 'localhost:7373/providers/example/search?q=bach+cello+suite&limit=5'
curl -s -X POST localhost:7373/downloads \
  -d '{"provider": "example", "id": "<id from search>"}'
curl -s -X POST localhost:7373/downloads \
  -d '{"provider": "example", "id": "<id>", "enqueue": "next"}'
curl -s localhost:7373/downloads
```

Downloads are stored below `<library_path>/downloads/`, or the configured
`[downloads] subdir`. The provider names the file; an existing name gets
` (2)`, ` (3)`... The provider's metadata is written into the tags, and the
library is rescanned when a download finishes. At most two
downloads run at once; unfinished jobs are cancelled when the daemon stops.

## Recorder

The daemon can record what the computer plays (loopback) or an input device (line-in,
mic). Recording runs in the daemon, so it continues when the TUI quits. On Linux, sources
come from PulseAudio or PipeWire (`pipewire-pulse`): monitors (`*.monitor`) are loopback,
the other sources are inputs. On Windows, output devices are recorded as loopback.
macOS has no loopback source: to record what's playing, install a virtual audio device
(e.g. BlackHole), add it with the speakers to a Multi-Output Device in Audio MIDI Setup,
make that the system output, and record from the virtual device. The TUI's Recorder says
so once when it finds no loopback source.

```sh
curl -s localhost:7373/recorder/sources       # {id, name, kind: loopback|input, default}
curl -s -X POST localhost:7373/recorder/start -d '{}'   # default source
curl -s -X POST localhost:7373/recorder/start -d '{"source": "<id>"}'
curl -s localhost:7373/recorder               # state, elapsed_ms, bytes, dropped_frames
curl -s -X POST localhost:7373/recorder/pause
curl -s -X POST localhost:7373/recorder/resume
curl -s -X POST localhost:7373/recorder/stop  # returns the session
curl -s localhost:7373/recorder/sessions
curl -s 'localhost:7373/recorder/sessions/<id>/waveform?buckets=80'
curl -s 'localhost:7373/recorder/sessions/<id>/gaps?threshold_db=-50&min_gap_ms=1500'
curl -s -X POST localhost:7373/recorder/sessions/<id>/preview -d '{"from_ms": 60000, "to_ms": 70000}'
curl -s -X POST localhost:7373/recorder/preview/stop
curl -s -X POST localhost:7373/recorder/sessions/<id>/save
curl -s -X DELETE localhost:7373/recorder/sessions/<id>
```

- One recording at a time, at most 4 hours (it stops by itself and says so in the
  status `message`). Pause and resume continue the same file.
- Each session is a folder in `~/.local/share/yamp/recordings/<id>/`: `audio.wav`
  (24-bit, the source's rate, mono or stereo), `peaks.bin` (waveform data) and
  `session.json` (name, segments, metadata). About 17 MB per minute at 48 kHz stereo.
- If the daemon dies while recording, the session is closed on the next start with
  everything up to the last few seconds.
- `PUT /recorder/sessions/<id>` sets the name, the segments
  (`[{start_ms, end_ms, title?, overrides}]`) and the shared metadata (`{artist, album,
  album_artist, year, genre, tags}`).
- `POST /recorder/sessions/<id>/preview` plays part of a recording (`from_ms`, `to_ms`,
  both optional) through the normal output, with volume and EQ. The playing song pauses
  and comes back paused at its position when the preview ends: at `to_ms`, on
  `POST /recorder/preview/stop`, or before any other player command (play, next, …).
  `recorder_preview` events carry the playhead (`null` at the end). Not allowed while
  recording, and starting a recording ends the preview.
- `POST /recorder/sessions/<id>/save` saves every segment as a 24-bit FLAC in
  `<library>/recordings/<album artist or artist>/<album or session name>/<NN> <title>.flac`
  (the folder is `[recorder] subdir` in the config), tagged (title, artist, album, album
  artist, year, genre, track number/total), adds them to the library with their yamp tags
  and marks the session saved. Cuts snap to a zero crossing within 5 ms and get a 5 ms
  fade, so they don't click. It runs in the background: `recorder_save_progress` events,
  then `recorder_saved` with the new song ids, or an `error` naming the segment that failed
  (the files written before it stay).
- `GET /recorder/sessions/<id>/gaps` proposes segments: it splits in the middle of every
  quiet run (RMS below `threshold_db`, default -50 dBFS) of at least `min_gap_ms` (default
  1500) and trims silence at both ends. Send them back with `PUT` to apply them.
- WebSocket events: `recorder_state` on start/pause/resume/stop, and `recorder_level`
  about 20 times a second while recording (L/R peaks on the spectrum scale).
- In the TUI, use the **Recorder** view (see *TUI*).

### Recorder editor (TUI)

`Enter` on a session opens the editor: the waveform on top, the segment list and the
metadata below (`Tab` moves between them). Segments are drawn as alternating coloured
spans with their numbers; the parts between them are dimmed and are not saved. Edits are
sent to the daemon as you make them; `Esc` goes back to the deck.

- Waveform: `←`/`→` move the cursor one column (`Shift` ten), `Home`/`End`, `PgUp`/`PgDn`
  scroll, `z`/`Z` zoom in/out around the cursor (down to 20 ms a column), `f` fit. Click
  to place the cursor; drag a segment edge to move it (a cut shared by two segments moves
  both).
- Segments (in both panes): `↑`/`↓` select, `[`/`]` set the start/end at the cursor, `x`
  split at the cursor, `d`/`Del` delete, `m` merge with the next, `,` `.` / `<` `>` move
  the start / end by one column. Segments are at least 0.5 s long and never overlap.
- `space` previews from the cursor (again to stop), `Enter` previews the segment; a
  green playhead follows it.
- `g` detects gaps (threshold in dB, minimum gap in seconds) and draws the proposal as
  yellow dashed markers: `a` applies it, `Esc` discards it.
- The Metadata pane (`Tab` to it) shows the session name, the shared metadata (artist,
  album, album artist, year, genre, tags) and the selected segment's title, overrides and
  extra tags (comma separated). `↑`/`↓` pick a field, `Enter` edits it in place: `Enter`
  applies, `Esc` cancels, `↑`/`↓`/`Tab` apply and edit the previous / next field. A
  segment field left empty uses the shared value (shown dimmed).
- `S` saves every segment to the library (it asks first and shows the progress), then
  asks whether to delete the raw recording.
