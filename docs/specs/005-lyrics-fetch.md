# Spec 005: Lyrics fetching (LRCLIB) and rolling synced lyrics

Status: **agreed** (2026-12-01).

Touches `yamp-provider`, `yamp-library`, `yamp-proto`, `yampd`, `yamp-tui`.

## Problem
Lyrics can only be typed by hand (`$EDITOR` in the song modal). Most songs have none, and
the player never shows timed (LRC) lyrics while a song plays.

## Goals
1. The first time a song without lyrics plays, the daemon looks its lyrics up once,
   without the user doing anything.
2. Timed lyrics roll in the Now playing view, in sync with playback.
3. Plain lyrics (no timing) are stored and shown in the song modal only.
4. A song is checked automatically at most once; the user can ask again on demand.
5. Lyrics the user wrote are never overwritten.

## Decisions
| # | Decision | Why |
|---|---|---|
| L1 | **Source: LRCLIB** (`https://lrclib.net/api`), free, no API key. One concrete `Lrclib` client in `yamp-provider` (`lyrics/`), no trait. | User choice. |
| L2 | **Lookup:** `GET /api/get?artist_name&track_name&album_name&duration` (duration in whole seconds; album omitted when unknown). On 404, `GET /api/search?track_name&artist_name` and pick the best hit: duration within ±2 s of the song (when both are known), synced lyrics preferred over plain, then the first hit. A song without an artist goes straight to search by title, and a hit must then match the duration. Results: `Found { text, synced }`, `Instrumental`, `NotFound`. Timeout 10 s; `User-Agent: yamp/<version>`. | LRCLIB's exact lookup is strict; search catches small title differences. Duration guards against wrong versions. |
| L3 | **HTTP client: `reqwest`** (no default features; `rustls-tls`, `json`), used only by `yamp-provider`. | Async on the existing tokio runtime; rustls avoids a system OpenSSL dependency. |
| L4 | **Storage:** `lyrics` gets a `source` column (`user` \| `lrclib`, existing rows → `user`). New table `lyrics_checks(song_id PK, checked_at, result IN ('found','not_found','instrumental'))`, cascade on song delete. Lyrics and the check stay with the song id, so moves and renames keep them. `library.set_lyrics` always writes `source = user`. | "Never checked" must survive restarts; the source decides what may be overwritten. |
| L5 | **Auto-fetch trigger:** when the player starts a song (`track_changed` with a song) that has no lyrics and no `lyrics_checks` row, and `lyrics_auto_fetch` is on, the daemon fetches in the background. One fetch at a time; a song already being fetched is not queued twice. Editing title/artist/album does **not** clear the check. | User choice: check once, never auto-retry. |
| L6 | **Outcome:** `Found` → lyrics stored (`lrc` if synced, else `plain`; `source = lrclib`), check `found`, `song_updated` emitted. `NotFound` / `Instrumental` → check stored, nothing else. Network error, timeout or HTTP 5xx/429 → **nothing stored** (logged at `warn`), so the next play tries again. | Only real answers count as "checked". |
| L7 | **Manual fetch:** new method `library.fetch_lyrics {id}` (`POST /library/songs/{id}/lyrics/fetch`), ignores the check marker and the setting, waits for the result. Overwrite rules: no lyrics → store; existing `lrclib` lyrics → replace with the new hit (so timed lyrics replace fetched plain ones); existing `user` lyrics → keep them, no request. Returns `LyricsFetch { result: found \| not_found \| instrumental \| kept, detail: SongDetail }`. A network/HTTP failure → `provider_failed` (502). Emits `song_updated` when lyrics changed. | User choice: manual retry key; timed may replace fetched plain; hand-written is never overwritten. |
| L8 | **Setting `lyrics_auto_fetch`** (bool, default `true`): config field, `settings.get` / `settings.set`. Off = no automatic requests; manual fetch still works. | User choice: each fetch sends artist/title/album/duration to lrclib.net. |
| L9 | **Rolling lyrics in Now playing:** when the current song has `lrc` lyrics, the area under the player box splits: lyrics panel left, queue right (each about half). Narrower than 80 columns → stacked, lyrics on top (about a third of the height). The current line is highlighted and kept in the middle of the panel; it follows the smooth position (`position_now`, frame tick). Lines before the first timestamp show with nothing highlighted. The compact layout (short terminals) shows no lyrics. Plain lyrics or none → queue only, as today. | User choice (split with queue). |
| L10 | **LRC parsing in the TUI** (`lrc.rs`): `[mm:ss]`, `[mm:ss.xx]`, `[mm:ss.xxx]`, several stamps on one line, `[offset:±ms]`; other `[tag:…]` lines and lines without a stamp are ignored; lines sorted by time. Empty text lines are kept as blank lines. | Only the TUI needs timing; the daemon stores the text as given. |
| L11 | **TUI data flow:** on `track_changed` (and on `song_updated` for the current song) the TUI requests `library.song` for the current id and keeps its lyrics; an auto-fetch that finds lyrics while the song plays makes them appear. Song modal: `F` runs `library.fetch_lyrics` and shows the result in the status bar ("lyrics found (timed)", "no lyrics found", "instrumental", "kept your lyrics"); the lyrics header shows the source (`lrclib` / `yours`). | |

## API summary
- New method `library.fetch_lyrics {id}` → `LyricsFetch`.
- `Lyrics` DTO gains `source: "user" | "lrclib"` (`#[serde(default)]` = `user`).
- `Settings` and `settings.set` gain `lyrics_auto_fetch`.
- No new event: changes go out as `song_updated`.
- Agent index (`GET /`) and README list the new method and setting.

## Risks
- LRCLIB down or slow: auto-fetch just logs and retries on a later play; manual fetch
  reports `provider_failed`.
- Wrong match (cover, live version): the duration check reduces it; the user can edit or
  delete the lyrics (deleting keeps the check, so it isn't fetched again).
- Wrong metadata from YouTube downloads gives misses; fixing the metadata and pressing `F`
  covers it.
- `reqwest` + rustls adds build time and binary size.

## Out of scope
- Other lyrics sources, a provider trait for them.
- Reading lyrics embedded in file tags or `.lrc` sidecar files; writing lyrics into files.
- Bulk fetch for the whole library; fetching on download finish.
- Word-level (enhanced LRC) timing, translations.
- Showing plain lyrics in the player; editing the timing.
