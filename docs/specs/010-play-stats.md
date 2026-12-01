# Spec 010: Play stats

Status: **agreed** (2026-12-01; roadmap interview + follow-up answers).

Touches `yamp-library`, `yamp-player`, `yamp-proto`, `yampd`, `yamp-tui`.

## Problem
The daemon forgets what was played. There is no way to find the songs played lately, the
favourites, or the songs never heard since they were added.

## Goals
1. Every real listen of a song is recorded with its time.
2. The Library (TUI and API) can sort by recently played or most played, and show only
   songs never played.
3. Play count and last played are visible on songs and in the song popup; a song's stats
   can be reset.

## Decisions
| # | Decision | Why |
|---|---|---|
| P1 | **What counts:** a play counts once the song has been **actually played** for 50 % of its duration or 4 minutes, whichever comes first (only 4 minutes when the duration is unknown). Played time = wall time spent in `Playing` since the track was loaded or restarted; pause/stop don't count, seeking doesn't add time. Counted at most once per load; a reload or restart (`prev` restart, `jump` to it, loop wrapping to it) starts a new count. | Roadmap answer (50 % / 4 min) + user choice (time actually played). |
| P2 | **Where it is decided:** the player actor accumulates the played time (checked on each 500 ms position tick and when leaving `Playing`) and emits a new player event `Played { song }` once. The daemon's event bridge records it in the library and emits `song_updated` with the new counts. The actor writes nothing. | The actor knows the playing time; the daemon owns side effects and client events. |
| P3 | **Storage:** history table `plays(id INTEGER PK, song_id → songs ON DELETE CASCADE, played_at INTEGER seconds)`, index `(song_id, played_at)` (migration). `play_count` = row count, `last_played` = max `played_at`; both exposed through the `songs_v` view, so every song read has them. Missing songs keep their plays; a move keeps them (same id). | User choice: history, so per-period stats stay possible later. |
| P4 | **Library calls:** `record_play(id) -> Song`, `reset_plays(id) -> bool` (had any). `SongQuery` gains `sort: SongSort { Default, Recent, MostPlayed }` and `played: Option<bool>` (`Some(false)` = never played, `Some(true)` = played at least once). `Recent` = last played desc, never-played songs last in the default order; `MostPlayed` = count desc, then last played desc, then the default order. | Ties must be stable for paging. |
| P5 | **API:** `Song` DTO gains `play_count: u64` and `last_played: Option<i64>` (unix seconds), both `#[serde(default)]`. `library.songs` gains `sort` (`default` \| `recent` \| `most_played`; unknown → `invalid_params`) and `played` (bool), also as HTTP query params. New method `library.reset_plays {id}` (`POST /library/songs/{id}/plays/reset`) → `Song`; emits `song_updated` when it removed plays; `not_found` for an unknown id. Agent index lists both. | User choice: stats in the API. Old clients ignore the new fields. |
| P6 | **TUI Library:** columns `Plays` (blank for 0) and `Last` (relative: `5m`, `3h`, `12d`, blank if never). `o` cycles the sort default → recent → most played → default; `u` toggles "never played only". The filter line shows `sort: recent` / `most played` and `never played` when set. Changing either goes back to page 1. `x` clears text, tags and never-played, not the sort. | User choice: sort key + filter key. |
| P7 | **TUI song popup:** detail shows `plays: 12 · last: 3h ago` (`plays: 0` when never). `X` resets the stats after a footer confirm `Reset play stats? [y/N]` (only `y` resets). Status bar: `play stats reset`. | User choice: show + reset. Reset can't be undone, so it asks. |
| P8 | **Live update:** `song_updated` (from a counted play or a reset) patches the Library page, search hits, finder and queue rows as today; the shown Library page isn't re-sorted until the next fetch. | Re-sorting under the cursor would make rows jump. |

## Behaviour notes
- Plays made while no client is connected are recorded the same way (the actor runs always).
- A daemon restart mid-song loses that song's played time so far (it is in memory only).
- The finder's line is unchanged (no stats in the match text).

## Risks
- Wall-clock time drifts from audio time on underruns; a few hundred ms do not matter at
  these thresholds.
- `MostPlayed` sorting computes a count per song; with the index this stays fast for
  libraries of tens of thousands of songs.

## Out of scope
- Smart shuffle or weighting by plays (declined).
- Skip counting, per-period top lists, a Stats tab, totals by artist.
- Importing play counts from other players or file tags.
