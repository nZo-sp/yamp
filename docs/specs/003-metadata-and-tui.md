# Spec 003: download metadata and TUI workflow

Status: **agreed** (2026-12-01).

Two areas, to be split into two plans: **A** (daemon: provider, library, queue API) and
**B** (TUI). B depends on the new API in A.

## A. Daemon

### Problem
Songs downloaded with the yt-dlp provider have no usable metadata:
- yt-dlp runs with `--ignore-config` and no `--embed-metadata`, so the `.m4a`/`.mp3`
  carries no artist/title/album tags. The scanner (`lofty`) finds none, so the title falls
  back to the file stem: `Afterhours - Afterhours - Male di miele - Hai paura del buio？
  REMASTERED [0ECJoiGkBpk]`, artist and album `null`.
- The file name is `%(uploader)s - %(title)s [%(id)s]`, and the video title often already
  contains the artist, so the artist appears twice. Video titles also carry noise such as
  `(Official Video)`, `(Visual)`, `(Remastered)`, `[OFFICIAL VIDEO]`, `- HQ`.
- The API can't correct title/artist/album. The only fix today is editing the file tags
  outside yamp and rescanning.
- The queue can only be added to or cleared: no remove, move or jump to an entry (needed
  by B2).

Seen while downloading ~50 tracks through the API: every track needed a manual ffmpeg
re-tag afterwards, and a batch had to be polled to finish before anything could be queued.

### Goals
1. A downloaded song shows a sensible artist, title and (when known) album right after the
   download, with no manual step.
2. Users and agents can correct a song's artist/title/album through the API.
3. The queue can be edited entry by entry.

### Proposed decisions (to confirm)
| # | Decision | Why |
|---|---|---|
| M1 | **Embed metadata at download time.** Pass `--embed-metadata` to yt-dlp. For YouTube Music "Topic" uploads yt-dlp already knows `artist`, `track`, `album`, `release_year`; use them when present. | Free, accurate for official audio uploads. |
| M2 | **Fallback parsing of the video title** when yt-dlp has no `artist`/`track`: split `Artist - Title` on the first ` - `; strip a known list of noise suffixes (`(Official Video)`, `(Visual)`, `(Videoclip …)`, `(Remastered…)`, `(Testo/Lyrics)`, `[OFFICIAL VIDEO]`, `- HQ`, …). Without a ` - `, artist = uploader minus a trailing ` - Topic` / `VEVO`, title = cleaned video title. Done with yt-dlp `--parse-metadata` / `--replace-in-metadata`, or in Rust after the download (decide in the plan). | Most music videos follow `Artist - Title`. |
| M3 | **Cleaner file names**: `Artist - Title [id].ext` from the resolved fields; the id stays so `[<id>]` cleanup and lookups still work. | Readable library folder; no doubled artist. |
| M4 | **New method `library.update_song`** (`PATCH /library/songs/{id}`, body `{title?, artist?, album?, year?, genre?}`): writes the tags into the file (via `lofty`) and updates the DB row in one call; emits `song_updated`. Song id, tags and lyrics are kept. If the file can't be written (read-only, unsupported format, missing), the edit is still saved in the DB as an **override** (per-field override columns that take precedence over file tags and survive rescans), and the result says so (`file_written: false` + reason); the TUI shows it as a warning. | Lets agents/TUI fix wrong metadata. Writing the file keeps the edit with the file; the override covers files yamp can't write. User choice: both. |
| M5 | **Download dedup covers finished jobs**: `downloads.add` for an id with a `done` job whose file still exists returns that job instead of downloading again. | Re-queuing a batch re-downloaded 20 finished tracks. |
| M9 | **Year and genre.** The library stores `year` (integer) and `genre` (text) per song (new migration), the scanner reads them from file tags, `Song` exposes them, and M4 can edit them. M1 fills `year` from yt-dlp's `release_year`/upload date when known. | User choice. |
| M10 | **Keep a song's identity across re-tag + rename.** (a) When yamp itself rewrites or renames a file (M3, M4), it updates the DB row's path, size, mtime and hash in the same step, so the scanner sees nothing new. (b) The scanner additionally matches a new file to a missing song with the same `[<provider id>]` token in its file name when the content hash doesn't match. The row keeps its id, tags and lyrics. | User choice: re-tagged and renamed downloads must not lose tags. |
| M8 | **Embed the video thumbnail as cover art** (`--embed-thumbnail`, with ffmpeg; skipped without it). Showing covers in the TUI is out of scope. | User choice. |
| M6 | **`downloads.add` gets an optional `enqueue`** (`now` / `next` / `end`): when the job finishes, the daemon adds the new song to the queue at that position. | Download-then-play (B5) works even if the TUI disconnects or quits; agents don't need to poll. |
| M7 | **Queue editing methods**: `queue.remove {index}`, `queue.move {from, to}`, `player.jump {index}` (play that entry). Indexes refer to the current queue; out of range → `invalid_params`. Emit `queue_changed` (and the usual player events for `jump`). | Needed for acting on a selected queue entry (B2). |

## B. TUI

Current views (tabs): Now playing, Library, Song, Download.

### Proposed decisions (to confirm)
| # | Decision | Why |
|---|---|---|
| T1 | **Status bar = status + key hints.** One bottom line: left, the current message (connection state, last error, prompts); right, the main keys for the focused view or modal (from the same table as the `?` help, so they can't drift). Errors are highlighted and disappear after 5 s; a newer message replaces an older one. | User request. Needs a timer: today the loop redraws only on input/messages. |
| T2 | **New Logs tab.** A list of timestamped entries, newest at the bottom, kept in memory (last 500): commands that failed, daemon `error` events, connection up/down, downloads queued/finished/failed, library rescans, queue edits made from this TUI. Every status-bar message is also logged, so a vanished error can still be read. `↑↓`/`g`/`G` scroll; follows the tail unless scrolled up. | User request: an activity history and a place for errors after they auto-close. |
| T3 | **Queue selection in Now playing.** `↑↓`/`jk` move a cursor over the queue (starts on the current entry, list scrolls to keep it visible). The cursor **stays put** when the track changes; the playing entry and the selected entry are styled differently (e.g. playing = `▶` marker + accent color, selected = reversed), and both styles combine when they are the same row. On the selected entry: `Enter` play it (M7 `player.jump`), `d`/`Del` remove, `J`/`K` move down/up, `i` open the song modal (T4). | User request. |
| T4 | **Song becomes a modal**, not a tab. `i` opens it over any view (library row, queue entry, finished download, search result); `Esc` closes it. Content and keys stay as today (tags, lyrics, enqueue), plus `E` to edit title/artist/album (M4). Tabs become: Now playing, Library, Download, Logs. | User request. |
| T5 | **Search modal** (10 remote results per search), opened with `/` from any view (replaces today's global jump to the library search; the Library tab keeps its own filter keys). One text field; on submit it searches the library (`library.songs q=`) and the current provider (`providers.search`) in parallel and shows two sections, Library and Remote (each fills in as its reply arrives). Library hit: `Enter` play now, `a` add to end, `A` play next, `i` song modal. Remote hit: `Enter` download and play when done, `a`/`A` download and add at end/next (M6), `d` download only. A remote hit that is already in the library (same video id in the path) is marked. `Esc` closes. The Download tab loses its search pane and becomes the jobs list (with provider info). | User request: one place to find and play anything. |

### Open questions
- None. Remote results per search: 10 (yt-dlp allows up to 50).

## Open questions (A)
- None.

## User additions
_Further suggestions go here._

## Risks
- Title parsing is heuristic; some songs will still come out wrong (M4 is the escape hatch).
- `--embed-metadata` and `--parse-metadata` behavior depends on the yt-dlp version.
- Writing tags in place while the same file is playing may cause a playback glitch.
- Queue indexes can go stale between the TUI's view and the daemon (another client edits
  the queue); the daemon validates, and the TUI refreshes on `queue_changed`.
- The status-bar timer adds a wakeup; it must only run while a message is shown, so the
  idle TUI still doesn't redraw.

## Out of scope
- Online metadata lookup (MusicBrainz, Discogs, AcoustID).
- Bulk re-tagging of songs downloaded before this change (can be done with M4).
- Lyrics download.
- Persisting the TUI log across restarts.
- Showing the daemon's own log (tracing output) in the TUI Logs tab.
- Showing cover art in the TUI.
