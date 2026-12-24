# Changelog

What's new in each version of yamp, newest first.

## Unreleased

- **Local MCP.** Run `yamp --mcp` to control playback, library search, playlists
  and downloads from a local MCP client. The first operation can start the daemon.

## 0.1.11 (2026-12-18)

### New
- **Themes.** Settings → TUI has two new rows. **Style** picks `classic` (today's line
  borders) or `filled` (solid panels, no lines). **Palette** picks the colours:
  `terminal` (your terminal's own colours, the default), `graphite`, `amber` or
  `light`. Any style works with any palette, and a change shows at once. Nothing
  changes until you pick something.
- **Playlists.** Keep named song lists. In the queue, `w` saves the queue as a
  playlist (`W` saves it under a new name). The new **Playlists** view (`Alt+3`)
  lists them: `Enter` opens one into the queue and plays it, `a` adds it to the end,
  `r` renames, `Del` deletes. The queue's title shows which playlist it came from
  and `• modified` once you change it; `w` then saves your changes. Also in the
  HTTP API (`/playlists`, see the reference).

### Changed
- The sections after Library moved one `Alt` number up for the new Playlists view:
  Download is `Alt+4`, Recorder `Alt+5`, EQ `Alt+6`, Logs `Alt+7`, Settings `Alt+8`.
  On narrow terminals (under 82 columns) the nav buttons lose their padding so all
  of them still fit.

## 0.1.10 (2026-12-14)

### New
- **Recorder.** Record whatever your PC is playing, or a line-in or mic. Open it with
  `Alt+4`: a cassette deck with turning reels and level meters. `r` records, `p`
  pauses, `s` stops, `o` picks the source.
- **Cut your recordings into songs.** Press `Enter` on a recording to open the editor.
  yamp suggests where each song starts and ends; you can move, split, merge or delete
  the cuts, listen to them, fill in the title and artist, then press `S` to save them
  to your library as FLAC files.
- While recording, a red `● REC` with the time shows in the mini player. Click it to
  open the Recorder.
- **Downloads.** Search and download songs through **providers**: small programs you
  install yourself and add in the config or in the TUI's Settings. yamp doesn't come
  with any. Anyone can write one; [docs/providers.md](docs/providers.md) explains how,
  and an example is included. Finished downloads go into your library and can go
  straight into the queue.
- In Settings you can see every provider, update it (`u`), and add, edit or remove one.
- Providers update themselves when the daemon starts, or when you press `u` in the
  Download view.
- Cancelling a download also stops everything the provider started.
- **macOS (Apple Silicon)** build. It isn't signed; the README explains how to run it.
  Media keys don't work on macOS yet.
- The left and right level meters now each show their own channel.

### Changed
- The spectrum moves more smoothly on a new install (30 fps instead of 10). Your
  current setting is kept.
- Pressed keys light up green instead of dropping down, and all keys use the same
  colour.
- The mini player no longer shows a play/pause icon before the title.

## 0.1.9 (2026-12-14)

### New
- Three new keys on the Now playing screen show or hide what's under the player: a big
  spectrum (`1`), the lyrics (`2`) and the queue (`3`). yamp remembers your choice.
- The mini player is now on top of every screen except Now playing.

### Changed
- The player keys are smaller, with the keyboard shortcut printed on each key.
- With the big spectrum on, the small equalizer next to the volume becomes left and
  right level meters.

## 0.1.8 (2026-12-11)

### New
- Each spectrum bar has a small dot at its peak that stays for a moment, then falls.
  You can change how long it stays and how fast it falls in Settings.

### Changed
- The big spectrum in the EQ screen goes green, yellow and red like a level meter.

## 0.1.7 (2026-12-11)

### New
- The release archives include the licenses of yamp and of the code it uses.

### Changed
- **Everything plays 6 dB quieter at the same volume.** yamp now keeps some headroom so
  songs with different EQ settings play at about the same loudness. Turn up your system
  volume to make up for it. On weak speakers (laptops, some Bluetooth) set **EQ
  reserve** to 0 dB in Settings to get the old level back.
- The EQ screen opens on your profiles, with the one playing now selected. Moving
  through the list lets you hear each one right away; `Enter` opens the editor.
- The player keys look like boombox keys that sink when you press them. The display
  shows whether EQ, loudness and repeat are on.

## 0.1.6 (2026-12-07)

### New
- **Equalizer.** A 10-band EQ on everything yamp plays. Set one default curve, plus
  curves for a tag or a single song. A loudness switch adds bass and treble at low
  volume.
- A new **EQ** screen to tune the sound while you listen, with the curve drawn over the
  spectrum. `E` turns the EQ on and off, `O` the loudness.
- Ready-made EQ curves for the main genres (rock, metal, pop, jazz, classical and
  more), picked from the song's genre. Turn them off with `P` in the EQ screen.
- Sort the library by title (`o` changes the sort).

### Changed
- `?` shows only the keys you can use on the current screen.

## 0.1.5 (2026-12-07)

### New
- **Linux build.** Download it from the release page and run it, no Rust needed. Works
  on most distros from 2019 on (glibc 2.28+), and needs `libasound2`.

### Changed
- Changing the output device works right away, without stopping the song. If a device
  can't be opened, yamp uses the default one.
- Press `?` on any setting to see what it does.
- Settings with several choices open a list to pick from.
- Deleted songs go to the trash, so you can get them back.

### Fixed
- Choosing the `default` output device didn't stick.

## 0.1.4 (2026-12-04)

### New
- Your keyboard's media keys control yamp, and your desktop shows what's playing.
- You can edit the instructions given to AI agents in Settings.
- The Logs screen lists what was played, skipped and edited.

### Changed
- The daemon started by `yamp` stops when you close `yamp`.
- The key bar and the help always match what the keys really do.
- The lyrics editor saves synced or plain lyrics without asking.

### Fixed
- Opening an external editor on Windows (including VS Code).

## 0.1.0 (2026-12-04)

First release.

- Plays your music in the background; `yamp` starts it if needed and opens the terminal
  interface. `yamp --stop` stops it.
- A queue you can reorder and shuffle, and a choice of audio output.
- Counts how often you play each song and when you last played it.
- Reads your music folder and keeps track of files you move.
- Edit a song's title, artist, album, year, genre and tags; the changes are saved into
  the file.
- Search by text or tag, select several songs at once, and delete songs.
- Lyrics are fetched automatically from LRCLIB; synced lyrics scroll along with the song.
  You can edit them in your own editor.
- A boombox-style player with tape-deck keys, a live spectrum and full mouse support.
- An HTTP API so scripts and AI agents can control everything.
- Runs on Linux and Windows.
