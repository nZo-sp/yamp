# Yamp reference

This page contains the details that do not belong in the short project
introduction. The running daemon is the authoritative source for the complete
API: `GET /`, `GET /llms.txt`, and `GET /openapi.json`.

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
- `[providers.ytdlp] subdir`

The library database is `~/.local/share/yamp/library.db`. The library is
scanned when the daemon starts.

### Media keys and OS session

The daemon registers an OS media session: MPRIS (`org.mpris.MediaPlayer2.yamp`)
on the Linux session D-Bus, System Media Transport Controls on Windows. It
accepts play/pause, next, previous and stop, and shows the title, artist,
album, duration, position and playback state. Volume keys, seeking and artwork
are not handled. Without a session bus (SSH, some services, containers) the
daemon logs a warning and runs without it.

To run it as a systemd user service:

```sh
cp contrib/yamp.service ~/.config/systemd/user/
systemctl --user daemon-reload
systemctl --user enable --now yamp
journalctl --user -u yamp -f
```

## TUI

The TUI reconnects automatically if the daemon restarts. `Tab` and
`Shift-Tab` move between panes; `/` filters a list; `Esc` clears a filter.

The main views are:

- **Now playing** — current song, progress, queue, lyrics, and spectrum.
- **Library** — search and filter songs, sort by recent or most played, and
  add songs to the queue.
- **Download** — search a provider and monitor download jobs.
- **Logs** — events from the current session.
- **Settings** — TUI preferences.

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

# Status
curl -s localhost:7373/status
curl -s localhost:7373/daemon
```

Tag expressions use `,` for AND and `|` for OR. OR binds more tightly, so
`rock|metal,live` means `(rock OR metal) AND live`.

WebSocket clients connect to `ws://127.0.0.1:7373/ws`. See `/llms.txt` for
the methods and event format.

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

Yamp uses yt-dlp and ignores the user's yt-dlp config (`--ignore-config`).
The provider can use a copy on `PATH`, a managed copy, or automatic selection:

```toml
[providers.ytdlp]
binary = "auto" # "auto", "path", or "managed"
```

If yt-dlp is unavailable, the daemon still runs. The first TUI search can
offer to install a managed copy, or use:

```sh
curl -s localhost:7373/providers
curl -s -X POST localhost:7373/providers/ytdlp/install
```

ffmpeg is optional but recommended. It enables conversion of formats without
an m4a stream and lets yt-dlp embed metadata. Without it, only m4a streams
are downloaded.

Search and download through the API:

```sh
curl -s 'localhost:7373/providers/ytdlp/search?q=bach+cello+suite&limit=5'
curl -s -X POST localhost:7373/downloads \
  -d '{"provider": "ytdlp", "id": "<id from search>"}'
curl -s -X POST localhost:7373/downloads \
  -d '{"provider": "ytdlp", "id": "<id>", "enqueue": "next"}'
curl -s localhost:7373/downloads
```

Downloads are stored below `<library_path>/downloads/`, or the configured
`[providers.ytdlp] subdir`. Files are named from the artist, title, and
provider ID. The library is rescanned when a download finishes. At most two
downloads run at once; unfinished jobs are cancelled when the daemon stops.
