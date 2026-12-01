Scope simple and lightweight audio player (modular)
# Player module
- write it in rust, we must keep impact on system low
- run as demon, any gui or tui can attach to it via websocket and gets realtime data and control the demon
- controllable by agents so it needs to expose a simple http on localhost, no protection, it serves an index with commands available, use the starndard that an agents will read. It expose http endpoints to control the demon
- the demon as a queue of playing song, it starts empty everytime
- the demon has access to a library folder, the user can change this in settings
- for each song in the library the demon stores a sqlite with information about the songs that can enrish the song via commands by an human via tui or by agents via http. This info are: tags, lyrics
- if the queue is empty and the user/agent press "play" it set the entire library as queue shuffled
- if the queue is empty and the user/agent press "play <tag1,tag2,...>" it set the library mathing that tags as queue shuffled
- the user/agent can chose to toggle on or off loop of queue
- the user/agent can enqueue a song or songs matching tags after the current playing song, at the end of the queue or just now
- the user/agent can skip to next skip to prev pause stop clear queue skip a song at a specific time set output volume

# Provider module (multiple provider supported)
- write it in rust, we must keep impact on system low
- run as demon, any gui or tui can attach to it via websocket and gets realtime data and control the demon (it should share the same http/IPC handler of the player module)
- Each provider can let the user to: search songs, download them in the library folder
- First provider developed uses yt-dl

# TUI module
- write it in rust, we must keep impact on system low
- It can attach to the demon in order to let the user to search song, download them, enqueue them from library and so on, play pause volume, all controls

# Expansion (not in plan for the current work)
- architecture needs to take in account that in future we can add expansions like, sound effect and tuining, so we should think to a some kind of sound pipeline where we can attach "nodes" affecting the sound and pass to the next node, the last node is the output
# Usage

## Run the daemon
```sh
cargo run --release -p yampd          # or: cargo install --path crates/yampd && yampd
```
- Listens on `http://127.0.0.1:7373` (localhost only, no auth).
- Config: `~/.config/yamp/config.toml` (written with defaults on first run): `library_path`
  (default `~/Music`), `port`, `volume`, `[providers.ytdlp] subdir`. The DB is at
  `~/.local/share/yamp/library.db`. The library is scanned at startup.
- Logs: `RUST_LOG=debug yampd` for more detail.

As a systemd user service:
```sh
cargo install --path crates/yampd
cp contrib/yampd.service ~/.config/systemd/user/
systemctl --user daemon-reload
systemctl --user enable --now yampd
journalctl --user -u yampd -f
```

## Control it
`curl localhost:7373/` prints the full command list (also at `/llms.txt`; OpenAPI at
`/openapi.json`). Examples:
```sh
curl -s -X POST localhost:7373/player/play                          # whole library, shuffled
curl -s -X POST localhost:7373/player/play -d '{"tags": "rock|metal,live"}'
curl -s -X POST localhost:7373/player/next
curl -s -X POST localhost:7373/queue -d '{"tags": "chill", "position": "next"}'
curl -s -X POST localhost:7373/player/volume -d '{"volume": 40}'
curl -s 'localhost:7373/library/songs?q=love&limit=10'
curl -s -X POST localhost:7373/library/songs/1/tags/rock
curl -s localhost:7373/status
```
Tag expressions: `,` = AND, `|` = OR (binds tighter): `rock|metal,live` = (rock OR metal) AND live.

Realtime clients connect to `ws://127.0.0.1:7373/ws` (see the index for the protocol).

## TUI
```sh
cargo run --release -p yamp-tui        # or: cargo install --path crates/yamp-tui && yamp
yamp --addr 127.0.0.1:7373             # default address
```
The TUI only connects to a running `yampd` (it never starts one) and reconnects by itself
if the daemon restarts. Quitting it (`q`) leaves the music playing.

Views (`Tab` / `Shift-Tab`): **Now playing** (song, progress, queue), **Library** (search,
tag filter, enqueue), **Song** (tags and lyrics; `e` opens the lyrics in `$VISUAL` /
`$EDITOR`), **Download** (provider search, downloads with live progress). Press `?` for
the full keymap. The most used keys work everywhere: `space` play/pause, `n`/`p`
next/prev, `+`/`-` volume, `←`/`→` seek, `L` loop, `/` library search.

## Downloads (yt-dlp)
Requirements:
- **`yt-dlp`** on `PATH`, needed for search and downloads. Without it the daemon still
  runs and `GET /providers` lists `ytdlp` as `"available": false`. Keep it up to date
  (`yt-dlp -U` or your package manager), since YouTube changes often break old versions.
- **`ffmpeg`** on `PATH` (optional, recommended). yamp plays AAC (m4a) but not Opus/WebM.
  With ffmpeg, tracks without an m4a stream are converted to mp3. Without it, such tracks
  fail with a clear "no m4a" error.

Both are checked once at startup; restart `yampd` after installing them. Your yt-dlp
config file is ignored (`--ignore-config`).

```sh
curl -s localhost:7373/providers
curl -s 'localhost:7373/providers/ytdlp/search?q=bach+cello+suite&limit=5'
curl -s -X POST localhost:7373/downloads -d '{"provider": "ytdlp", "id": "<id from search>"}'
curl -s localhost:7373/downloads                                    # job states and progress
```
Files go to `<library_path>/downloads/` (`[providers.ytdlp] subdir`, or `downloads_subdir`
via `PUT /settings`) as `<uploader> - <title> [<id>].m4a|mp3`. When a download finishes,
the library is rescanned and the song can be queued at once. Two downloads run at a time;
the rest wait in the queue. Jobs live in memory only, and stopping the daemon cancels
unfinished downloads.
