# yamp

Back in the '90s I used to sit next to my Aiwa stereo, finger on the REC button, waiting
for my favourite song to come on the radio so I could tape it. Out of pure nostalgia I
thought... why can't I do the same thing on my PC, and record whatever is playing, just
like I used to? So here it is: YAMP.

Yamp (Yet Another Music Player)

Here's what you can do with it:

- run it in the background as a service and control it with HTTP calls;
- the service only answers on localhost (maybe we'll improve that one day);
- record whatever your PC is playing (or a line-in/mic), then cut it, tag it, and file
  it into your library as FLAC songs;
- organise your song library with tags;
- play with an equalizer, like the ones we all used to fiddle with on our stereos;
- get song lyrics downloaded automatically (thanks to [LRCLIB](https://lrclib.net));
- use your keyboard's media keys, and see what's playing on your desktop (MPRIS on
  Linux, system media controls on Windows);
- drive it all from a terminal interface (TUI), or let an AI agent do it for you.

Made with Claude and ChatGPT.

## Install

### Linux release binary

Every release comes with a ready-made `yamp-<version>-linux-x86_64.tar.gz` and its
`.sha256` file. It runs on any x86_64 distro with glibc 2.28 or newer (Debian 10,
Ubuntu 20.04, RHEL 8 and later) and only needs `libasound2` (ALSA), which desktop
distros already have. On a minimal or headless system, install it first
(`sudo apt install libasound2`).

```sh
sha256sum -c yamp-<version>-linux-x86_64.tar.gz.sha256
tar xzf yamp-<version>-linux-x86_64.tar.gz
install -Dm755 yamp-<version>/yamp ~/.local/bin/yamp
```

Want it as a systemd service? Use the `yamp.service` in the archive and change its
`ExecStart` to `%h/.local/bin/yamp --daemon` (see *Configuration and data* below).

### macOS release binary (Apple Silicon)

There's also a `yamp-<version>-macos-aarch64.tar.gz` (with its `.sha256`) for Apple
Silicon Macs. The binary isn't signed, so before the first run you have to remove the
quarantine flag macOS puts on downloads:

```sh
shasum -a 256 -c yamp-<version>-macos-aarch64.tar.gz.sha256
tar xzf yamp-<version>-macos-aarch64.tar.gz
cd yamp-<version>
xattr -d com.apple.quarantine ./yamp
```

On macOS all of yamp's files live in `~/Library/Application Support/yamp`.

### From source

If you have Rust, you can build and install the single `yamp` executable straight
from the repository:

```sh
cargo install --path crates/yamp
```

If you installed the old split binaries in the past, remove them first:

```sh
cargo uninstall yampd yamp-tui
```

## Press play

```sh
yamp
```

That's it: the TUI opens. If no daemon is running, yamp starts one for you and stops
it again when you close the TUI. By default your music is read from `~/Music`.

If you want the daemon to keep playing after you close the terminal:

```sh
yamp --daemon
yamp
```

And to stop it:

```sh
yamp --stop
```

All the ways to start it:

| Command | What it does |
|---|---|
| `yamp` | Starts a daemon (or attaches to a running one), then opens the TUI |
| `yamp --daemon` | Runs only the daemon, in the foreground |
| `yamp --addr HOST:PORT` | Opens the TUI without starting a daemon |
| `yamp --stop` | Stops the daemon |

The daemon listens on `127.0.0.1:7373` by default. It only answers locally and has
no authentication, so don't expose it to the network.

## TUI basics

- `space`: play/pause
- `n` / `p`: next/previous track
- `+` / `-`: volume up/down
- `←` / `→`: seek
- `L`: toggle loop
- `?`: show the full keymap

The TUI has a section for everything: now playing, library, downloads, recorder,
equalizer, logs and settings. Jump between them with `Alt+1` to `Alt+7`. Press `i` on
a song to see its details, tags and lyrics.

While the daemon runs, your keyboard's play/pause, next, previous and stop keys control
yamp even when the TUI isn't in focus, and the desktop shows the current track
(try `playerctl -p yamp status` on Linux).

## Downloads

yamp doesn't download anything by itself. Searching and downloading go through
**providers**: programs you install yourself and list in the config. yamp talks to
each one with a small JSON-lines contract (search, download, update), so you can
write a provider in any language you like:

```toml
# ~/.config/yamp/config.toml
[[providers]]
name = "example"
command = "/path/to/provider"
```

No providers, no downloads. [docs/providers.md](docs/providers.md) explains the
configuration, the contract, the example provider, and how to build yamp with a
provider compiled in. The [detailed reference](docs/reference.md#downloads) has API
examples.

## Configuration and data

- Config: `~/.config/yamp/config.toml`
- Library database: `~/.local/share/yamp/library.db`
- Music: `~/Music` by default
- TUI settings: `~/.config/yamp/tui.toml`

The daemon writes a default config the first time it runs. That's where you change
`library_path`, `port`, `volume`, and the lyrics and download settings.

To have systemd manage the daemon (the unit runs `~/.cargo/bin/yamp`; for the release
binary, change `ExecStart` to `%h/.local/bin/yamp --daemon`):

```sh
cp contrib/yamp.service ~/.config/systemd/user/
systemctl --user daemon-reload
systemctl --user enable --now yamp
```

## HTTP API

Everything the TUI does goes through the API, so your scripts can do it too:

```sh
curl -s -X POST localhost:7373/player/play
curl -s -X POST localhost:7373/player/next
curl -s localhost:7373/status
```

A running daemon serves its own complete, generated API reference:

- `http://localhost:7373/` or `/llms.txt`: the command list
- `http://localhost:7373/openapi.json`: the OpenAPI document
- `ws://localhost:7373/ws`: real-time events

More examples and details are in the [detailed reference](docs/reference.md).

## Let an agent play DJ

An AI agent (Claude Code, Codex, etc.) can drive yamp through the HTTP API. Point it
at `http://localhost:7373/llms.txt` and just ask: "play something by Bach", "queue my
rock songs", "download this song".

## Building for Windows

Releases target Windows 11+ x86_64 with the MSVC ABI. To cross-build from Unix,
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
their owners. Lyrics lookups send the song's title, artist, album, and duration to
[LRCLIB](https://lrclib.net).

## License

MIT, see [LICENSE](LICENSE). The release binaries include third-party Rust crates
under their own licenses (MIT, Apache-2.0, MPL-2.0 and others); their notices are in
`THIRD-PARTY-LICENSES.txt` inside each release archive.
