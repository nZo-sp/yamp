# Changelog

All notable changes to yamp, newest first.

## 0.1.4 (2026-12-04)

### Added
- Media keys and OS playback info: play/pause/next/previous from keyboard media keys,
  and track info shown in the system media panel (MPRIS on Linux, SMTC on Windows).
- yt-dlp and ffmpeg are installed only when you agree: the TUI asks in a popup, shows
  download progress and lets you cancel.
- Failed downloads that need ffmpeg now say so and offer to install it.
- Editable agent instruction in Settings (the rules given to AI agents using the API).
- The Logs tab records playback, skips, tag edits and lyrics edits.

### Changed
- The daemon started by `yamp` now runs as its child and stops when `yamp` exits.
- Keys are handled the same way everywhere; the key bar and help always match what
  the keys actually do.
- Popups dim the key bar and highlight their own key hints.
- The lyrics editor saves in the format it detects (plain or synced), without asking.
- No console windows flash on Windows when yamp runs yt-dlp or ffmpeg.
- If ffmpeg is missing, downloads still work (without embedded metadata).

### Fixed
- External editor on Windows (also waits correctly for VS Code).

## 0.1.1 (2026-12-04)

### Fixed
- yt-dlp processes are cleaned up properly on Windows.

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
- Scans a music folder, follows moved files, and skips unfinished downloads.
- Edit title, artist, album, year, genre and tags; changes are written to the files.
- Filter by text and tags, select several songs at once, and delete songs from disk.

### Lyrics
- Lyrics are fetched automatically from LRCLIB when a song starts.
- Synced lyrics scroll with the song; lyrics that need fixing can be marked as synced.
- Edit lyrics in your own editor.

### Downloads
- Search and download songs with yt-dlp; tags and file names are filled in for you.
- Finished downloads can go straight into the queue.
- yt-dlp and ffmpeg can be managed by yamp or taken from your system.

### Terminal UI
- Boombox-style player with tape-deck keys, live spectrum, scrolling titles and
  a rolling lyrics panel.
- Panes for library, queue, downloads, logs and settings, with full mouse support.
- Fuzzy filtering in every list, popups for song details, and a `?` help overlay.

### API
- HTTP and WebSocket API for scripts and AI agents, with an `llms.txt` and OpenAPI
  description.

### Platforms
- Linux and Windows (Windows builds are published on GitHub releases).
