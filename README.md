# yamp

Yamp is a lightweight music player with:

- a background daemon that owns the library and audio playback;
- a terminal interface (TUI);
- a local HTTP API and WebSocket interface;
- media keys and desktop "now playing" integration (MPRIS on Linux, system media
  controls on Windows).

Made with Claude and ChatGPT.

## Install

Install the single `yamp` executable from the repository:

```sh
cargo install --path crates/yamp
```

If you previously installed the old split binaries, remove them first:

```sh
cargo uninstall yampd yamp-tui
```

## Start playing

```sh
yamp
```

This opens the TUI. If no daemon is running, yamp starts one for you and stops
it when the TUI exits. Your music is read from `~/Music` by default.

For a daemon that keeps running after the terminal closes:

```sh
yamp --daemon
yamp
```

To stop it:

```sh
yamp --stop
```

Useful modes:

| Command | Action |
|---|---|
| `yamp` | Start or attach to a daemon, then open the TUI |
| `yamp --daemon` | Run only the daemon in the foreground |
| `yamp --addr HOST:PORT` | Open the TUI without starting a daemon |
| `yamp --stop` | Stop the daemon |

The daemon listens on `127.0.0.1:7373` by default. It is local-only and has
no authentication.

## TUI basics

- `space` — play/pause
- `n` / `p` — next/previous track
- `+` / `-` — change volume
- `←` / `→` — seek
- `L` — toggle loop
- `?` — show the full keymap

The TUI includes views for the current queue, library, downloads, logs, and
settings. Use `Alt+1` through `Alt+5` to switch views. Press `i` on a song to
see its details, tags, and lyrics.

While the daemon runs, the keyboard's play/pause, next, previous and stop keys
control yamp even when the TUI isn't focused, and the desktop shows the current
track (e.g. `playerctl -p yamp status` on Linux).

## Downloads

Downloads use [yt-dlp](https://github.com/yt-dlp/yt-dlp). Install `yt-dlp` and
optionally [ffmpeg](https://ffmpeg.org/) for broader format support:

```sh
# Debian/Ubuntu
sudo apt install yt-dlp ffmpeg
```

The TUI can also offer to install managed copies when the tools are missing.
See the [detailed reference](docs/reference.md#downloads) for provider
configuration and API examples.

## Configuration and data

- Config: `~/.config/yamp/config.toml`
- Library database: `~/.local/share/yamp/library.db`
- Music: `~/Music` by default
- TUI settings: `~/.config/yamp/tui.toml`

The daemon writes a default config on first run. Change `library_path`, `port`,
`volume`, lyrics settings, and download settings there.

For a daemon managed by systemd:

```sh
cp contrib/yamp.service ~/.config/systemd/user/
systemctl --user daemon-reload
systemctl --user enable --now yamp
```

## HTTP API

The API is useful for scripts and integrations:

```sh
curl -s -X POST localhost:7373/player/play
curl -s -X POST localhost:7373/player/next
curl -s localhost:7373/status
```

Get the complete, generated API reference from a running daemon:

- `http://localhost:7373/` or `/llms.txt` — command list
- `http://localhost:7373/openapi.json` — OpenAPI document
- `ws://localhost:7373/ws` — real-time events

More examples and behavior are in the [detailed reference](docs/reference.md).

## Building for Windows

Releases target Windows 11+ x86_64 with the MSVC ABI. To cross-build on Unix,
install [`cargo-xwin`](https://github.com/rust-cross/cargo-xwin):

```sh
RUSTFLAGS="-C target-feature=+crt-static" \
  cargo xwin build --release -p yamp --target x86_64-pc-windows-msvc
```

## Documentation

- [Detailed user reference](docs/reference.md)
- [Module documentation and project design](docs/)
