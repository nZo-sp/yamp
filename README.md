# yamp

Lightweight audio player with a daemon, terminal interface, HTTP API, and WebSocket
connection for controlling playback.

## Install
One executable, `yamp`, runs both the daemon and the TUI:
```sh
cargo uninstall yampd yamp-tui         # first, if you installed the old separate binaries
cargo install --path crates/yamp
```

| Command | What it does |
|---|---|
| `yamp` | Opens the TUI. If no daemon is running, starts one first that stops when this `yamp` ends (log: `~/.local/state/yamp/daemon.log`). |
| `yamp --daemon [--dev-play]` | Runs only the daemon, in the foreground (logs to stdout). |
| `yamp --addr HOST:PORT` | Runs only the TUI, connected to `HOST:PORT`. Never starts a daemon. |
| `yamp --stop [--addr HOST:PORT]` | Stops the running daemon (default address: the config's) and waits until it's gone. |

A daemon started by `yamp` stops when that `yamp` ends: when you quit it, close its
terminal or window (Linux and Windows), or it crashes, even if other TUIs are attached.
For a player that keeps running without a terminal, run `yamp --daemon` (or the systemd
unit below) and then `yamp` just attaches. To stop such a daemon: `yamp --stop`, or answer
`y` to `Stop the daemon too?` when quitting a TUI attached to it, or
`curl -X POST localhost:7373/daemon/shutdown`.

### Windows builds

Releases target Windows 11+ x86_64 with the MSVC ABI and a statically linked
Visual C++ runtime. Tagged GitHub releases include `yamp-windows-x86_64.zip`
and its SHA-256 checksum. For a local cross-build on Unix, install
[`cargo-xwin`](https://github.com/rust-cross/cargo-xwin) and run:

```sh
RUSTFLAGS="-C target-feature=+crt-static" \
  cargo xwin build --release -p yamp --target x86_64-pc-windows-msvc
```

In an MSVC developer prompt on Windows, use the normal target instead:

```powershell
$env:RUSTFLAGS = "-C target-feature=+crt-static"
cargo build --release -p yamp --target x86_64-pc-windows-msvc
```

## Run the daemon
```sh
yamp --daemon                          # or, from the repo: cargo run --release -p yamp -- --daemon
```
- Listens on `http://127.0.0.1:7373` (localhost only, no auth).
- Config: `~/.config/yamp/config.toml` (written with defaults on first run): `library_path`
  (default `~/Music`), `port`, `volume`, `[providers.ytdlp] subdir`, `[lyrics] auto_fetch`. The DB is at
  `~/.local/share/yamp/library.db`. The library is scanned at startup.
- Logs: `RUST_LOG=debug yamp --daemon` for more detail.

As a systemd user service (then plain `yamp` just attaches the TUI):
```sh
cargo install --path crates/yamp
cp contrib/yamp.service ~/.config/systemd/user/
systemctl --user daemon-reload
systemctl --user enable --now yamp
journalctl --user -u yamp -f
```

## Control it
`curl localhost:7373/` prints the full command list (also at `/llms.txt`; OpenAPI at
`/openapi.json`). Examples:
```sh
curl -s -X POST localhost:7373/player/play                          # whole library, shuffled
curl -s -X POST localhost:7373/player/play -d '{"tags": "rock|metal,live"}'
curl -s -X POST localhost:7373/player/next
curl -s -X POST localhost:7373/queue -d '{"tags": "chill", "position": "next"}'
curl -s -X POST localhost:7373/player/jump -d '{"index": 3}'          # play queue entry 3
curl -s -X POST localhost:7373/queue/move -d '{"from": 3, "to": 0}'
curl -s -X DELETE localhost:7373/queue/2
curl -s -X PATCH localhost:7373/library/songs/1 -d '{"artist": "Muse", "title": "Uprising", "year": 2009}'
curl -s -X POST localhost:7373/player/volume -d '{"volume": 40}'
curl -s 'localhost:7373/library/songs?q=love&limit=10'
curl -s 'localhost:7373/library/songs?sort=recent&limit=20'          # also most_played; played=false
curl -s -X POST localhost:7373/library/songs/1/plays/reset
curl -s -X POST localhost:7373/library/songs/1/tags/rock
curl -s localhost:7373/status
curl -s localhost:7373/daemon                                        # name, version, pid
```
Tag expressions: `,` = AND, `|` = OR (binds tighter): `rock|metal,live` = (rock OR metal) AND live.

Realtime clients connect to `ws://127.0.0.1:7373/ws` (see the index for the protocol).

## TUI
```sh
yamp                                   # attach, or start a daemon and attach
yamp --addr 127.0.0.1:7373             # attach only
```
Plain `yamp` uses the address from the config file. The TUI reconnects by itself if the
daemon restarts. Quitting (`q`) the `yamp` that started the daemon stops it without
asking. Any other TUI asks `Stop the daemon too?` (`y` stop, `n` or `Enter` keep playing,
`Esc` don't quit).

The nav pane at the top lists the sections (`Alt+1…5`, `Alt+←`/`Alt+→`, or click) and shows
the connection state in its title colour. A section has one or more panes; `Tab` /
`Shift-Tab` move the focus between them (or click one), and keys act on the focused pane.
Sections: **Now playing** (song, progress, queue: `Enter` jump, `d`
remove, `J`/`K` move (not while filtered), `C` clear; a lyrics pane beside the queue, or above it under 80 columns: timed lyrics
roll, plain lyrics scroll with the arrows when the pane has the focus; the small
equalizer shows the live spectrum of what plays), **Library** (every song, filtered as you type in its
filter row: title, artist, album and `#tags`, fzf syntax `^` `$` `'` `!`; `t` tag expression,
`u` never played only, `o` sort by recently / most played, `x` clears the filters, `Enter`/`a`/`A`
play now / add at the end / add next; `Plays` and `Last` columns; a one-line player on
top with clickable transport symbols, and the queue pane beside the library, or under it
below 100 columns),
**Download** (a search pane: type a query in its top row and press `Enter` to search
the download provider, `o` changes provider; `Enter` downloads a hit and plays it, `a`/`A`
add it at the end / next once downloaded, `d` only downloads; a hit marked `✓` is
already in the library and is enqueued at once, `i` shows it; below it the jobs with
live progress, filterable by provider, state or title), **Logs** (what happened in this session, UTC
times), **Settings** (TUI preferences, saved in `~/.config/yamp/tui.toml`: the spectrum
rate, 10/20/30 fps; `←`/`→` or `Enter` change the selected one). A list pane has a filter row on top (`/`, or `↑` from the first item): typing there
filters the list instantly (fzf-like), `↓`/`Enter` go back to the items, `Esc` clears it. The **Song** popup (`i` on a queue entry, library row, finished download
or `✓` search hit) opens over any section, dimming everything behind it: tags,
lyrics (`e` opens them in `$VISUAL` / `$EDITOR`, `F` fetches them from lrclib.net, `S` marks them synced) and
`E` to edit title, artist, album, year and genre (written to the file's tags when
possible), play count and last played (`X` resets them, after asking).

The key bar at the bottom shows the main keys of the focused pane or popup (click one to
press it); `?` shows the full keymap. Messages pop up as toasts in the bottom-right corner
(info for 3 s, errors for 5 s). The most used keys work everywhere: `space`
play/pause, `n`/`p` next/prev, `+`/`-` volume, `←`/`→` seek, `L` loop.

The mouse works on the Now playing controls: click the transport keys, a volume segment or
`−`/`+` (the wheel over the volume bar changes it too), the progress bar to seek, the
nav pane sections, the key bar keys, and the Library's one-line player. On every list (queue, Library, Download,
Logs, and the lists in the popups) a click selects a row, a double-click does what `Enter`
does there, and the wheel moves 3 rows. While a popup is open, only the top popup
reacts. Because the TUI captures the mouse, select text with `Shift`+drag. Terminals
shorter than 24 rows (or narrower than 62 columns) get a compact player with one-line
buttons.

## Play stats
A song counts as played once it has actually played for half its length or 4 minutes,
whichever comes first (pauses don't count, seeking doesn't add time). Every counted play
is kept with its time; songs carry `play_count` and `last_played` in the API.

## Lyrics
The first time a song without lyrics plays, the daemon looks them up once on
[LRCLIB](https://lrclib.net) (free, no account). Timed (LRC) lyrics roll in the TUI's Now
playing view; plain ones show in the song popup. A song is checked automatically only once
(a miss is remembered; a network error is retried on the next play). Lyrics you wrote
yourself are never replaced; fetched plain lyrics can be replaced by timed ones.
```sh
curl -s -X POST localhost:7373/library/songs/1/lyrics/fetch          # look up now, wait for it
curl -s -X PUT localhost:7373/settings -d '{"lyrics_auto_fetch": false}'
```
`fetch` answers `{"result": "found"|"not_found"|"instrumental"|"kept", "detail": …}`; it
ignores the earlier check and the setting.

**Lyrics for a different version** (e.g. a video with an intro): when no hit matches the
song's duration, the closest timed lyrics are stored with `"needs_sync": true`. The TUI
rolls them without highlighting a line until you fix them. Fix the timing in `$EDITOR`
(`e` in the song popup) with gap lines: `[+00:05.00]` on its own line shifts every later
line 5 s later, `[-00:02.00]` 2 s earlier, and they add up (`[+hh:mm:ss.xx]` works too).
Saving clears the flag (the lyrics become yours). If the timing was fine after all, `S`
in the song popup (or `POST /library/songs/{id}/lyrics/synced`) clears it.
```
[+00:05.00]
[00:12.00]first line     ← plays at 0:17
[-00:02.00]
[01:00.00]bridge         ← plays at 1:03
``` **Privacy:** each lookup sends the song's title,
artist, album and duration to lrclib.net. Turn `lyrics_auto_fetch` off (or set
`[lyrics] auto_fetch = false` in the config) to send nothing unless you ask.

## Downloads (yt-dlp)
Requirements:
- **`yt-dlp`**. In `auto` mode (the default, every platform) a usable `yt-dlp` on `PATH`
  wins, else a per-user managed copy in `<data_dir>/bin`. Set
  `[providers.ytdlp] binary = "managed" | "path" | "auto"` to choose the source.
  yamp never downloads yt-dlp on its own: with none usable the daemon still runs,
  `GET /providers` lists `ytdlp` as unavailable with `installable: ["ytdlp"]`, and the
  first search in the TUI asks whether to download a managed copy (`Enter` download,
  `Esc` cancel); the search then runs. `POST /providers/ytdlp/install` does the same over
  the API. A managed copy in use is updated in the background at startup; PATH copies are
  never touched. Keep yt-dlp current, since YouTube changes often break old versions.
- **`ffmpeg`** (optional, recommended). yamp plays AAC (m4a) but not Opus/WebM. With
  ffmpeg, tracks without an m4a stream are converted to mp3 and yt-dlp embeds its
  metadata. Without it, only m4a streams are downloaded (no embedded yt-dlp tags) and
  tracks without one fail with a clear "no m4a" error; starting that download again in
  the TUI offers to install ffmpeg and then retries it. The Download view also has an
  explicit `f` action to install the platform's yt-dlp FFmpeg-Builds archive; `c` cancels
  it. Managed ffmpeg is never updated automatically. No ffmpeg build is offered on macOS.
  The static build is GPL-licensed; review redistribution obligations before packaging it
  with a distribution.

Your yt-dlp config file is ignored (`--ignore-config`). On Windows, yt-dlp and ffmpeg run
without console windows.

```sh
curl -s localhost:7373/providers
curl -s 'localhost:7373/providers/ytdlp/search?q=bach+cello+suite&limit=5'
curl -s -X POST localhost:7373/downloads -d '{"provider": "ytdlp", "id": "<id from search>"}'
curl -s -X POST localhost:7373/downloads -d '{"provider": "ytdlp", "id": "<id>", "enqueue": "next"}'
curl -s localhost:7373/downloads                                    # job states and progress
```
Files go to `<library_path>/downloads/` (`[providers.ytdlp] subdir`, or `downloads_subdir`
via `PUT /settings`) as `<Artist> - <Title> [<id>].m4a|mp3`. Artist, title, album and year
come from yt-dlp's music fields when YouTube has them, else from the video title
(`Artist - Title`, minus noise like `(Official Video)`), and are written into the file's
tags. Wrong ones can be fixed with `PATCH /library/songs/{id}`. When a download finishes,
the library is rescanned; with `enqueue` (`now`, `next` or `end`) the song is then added
to the queue, even if no client is connected. Adding a track that is already downloaded
(file still there) returns the finished job instead of downloading it again. Two
downloads run at a time; the rest wait in the queue. Jobs live in memory only, and
stopping the daemon cancels unfinished downloads.
