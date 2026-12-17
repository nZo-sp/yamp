# yamp

Yamp is a lightweight music player with:

- a background daemon that owns the library and audio playback;
- a terminal interface (TUI);
- a local HTTP API and WebSocket interface;
- a recorder for what the computer plays or a line-in/mic, with a waveform editor that
  cuts the recording into tagged FLAC songs in the library;
- media keys and desktop "now playing" integration (MPRIS on Linux, system media
  controls on Windows).

Made with Claude and ChatGPT.

## Install

### Linux release binary

Each release has a ready-made `yamp-<version>-linux-x86_64.tar.gz` with a `.sha256`
file. It runs on x86_64 distros with glibc 2.28 or newer (Debian 10, Ubuntu 20.04,
RHEL 8 and later) and needs only `libasound2` (ALSA), which desktop distros already
have. On a minimal or headless system, install it first (`sudo apt install libasound2`).

```sh
sha256sum -c yamp-<version>-linux-x86_64.tar.gz.sha256
tar xzf yamp-<version>-linux-x86_64.tar.gz
install -Dm755 yamp-<version>/yamp ~/.local/bin/yamp
```

To run it as a systemd service, use the `yamp.service` in the archive and change its
`ExecStart` to `%h/.local/bin/yamp --daemon` (see *Configuration and data* below).

### macOS release binary (Apple Silicon)

Each release also has `yamp-<version>-macos-aarch64.tar.gz` with a `.sha256` file, for
Apple Silicon Macs. The binary is not signed, so remove the quarantine flag macOS puts
on downloads before the first run:

```sh
shasum -a 256 -c yamp-<version>-macos-aarch64.tar.gz.sha256
tar xzf yamp-<version>-macos-aarch64.tar.gz
cd yamp-<version>
xattr -d com.apple.quarantine ./yamp
```

On macOS all yamp files live in `~/Library/Application Support/yamp`.

### From source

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

yamp has no download source of its own. Searching and downloading go through
**providers**: programs you install and list in the config. yamp runs each
one with a small JSON-lines contract (search, download, update), so a provider
can be written in any language:

```toml
# ~/.config/yamp/config.toml
[[providers]]
name = "example"
command = "/path/to/provider"
```

Without providers, downloads are disabled. [docs/providers.md](docs/providers.md)
describes the configuration, the contract, the example provider and how to
build yamp with a provider compiled in. The
[detailed reference](docs/reference.md#downloads) has API examples.

## Configuration and data

- Config: `~/.config/yamp/config.toml`
- Library database: `~/.local/share/yamp/library.db`
- Music: `~/Music` by default
- TUI settings: `~/.config/yamp/tui.toml`

The daemon writes a default config on first run. Change `library_path`, `port`,
`volume`, lyrics settings, and download settings there.

For a daemon managed by systemd (the unit runs `~/.cargo/bin/yamp`; for the release
binary, change `ExecStart` to `%h/.local/bin/yamp --daemon`):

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

## Use it with an agent

An AI agent (Claude Code, Codex, etc.) can drive yamp through the HTTP API.
Point it at `http://localhost:7373/llms.txt` and ask in plain words: "play
something by Bach", "queue my rock songs", "download this song".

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

## Disclaimer

Yamp is a personal project, provided "as is" without warranty of any kind (see
[LICENSE](LICENSE)).

Yamp ships no download provider and does not host or distribute any content.
Providers are third-party programs that you choose to install and run; yamp runs
them with your user's rights, so install only providers you trust. You are
responsible for making sure you have the right to download and keep what you
download, and for following the terms of service of the sites you use.

Yamp is not affiliated with or endorsed by LRCLIB. All trademarks belong to
their owners. Lyrics lookups send the song's title,
artist, album, and duration to [LRCLIB](https://lrclib.net).

## License

MIT, see [LICENSE](LICENSE). The release binaries include third-party Rust crates
under their own licenses (MIT, Apache-2.0, MPL-2.0 and others); their notices are in
`THIRD-PARTY-LICENSES.txt` inside each release archive.
