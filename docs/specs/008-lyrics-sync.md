# Spec 008: Lyrics with mismatched timing, gap tags, needs-sync flag

Status: **agreed** (2026-12-01).

Touches `yamp-provider`, `yamp-library`, `yamp-proto`, `yampd`, `yamp-tui`.

## Problem
Many songs are downloaded from YouTube videos. The video often has an intro, an outro or a
skit, so it is longer than the studio track. LRCLIB hits must be within ±2 s of the song's
duration (spec 005, L2), so these songs get no lyrics at all. Even when the user gets
timed lyrics for them, the stamps are off by the intro length (and sometimes by more in the
middle), and the only way to fix them is to retime every line by hand.

## Goals
1. When no hit matches the duration, timed lyrics for a different duration are still
   stored, flagged **needs sync**.
2. Lyrics that need sync are not highlighted in the player until the user fixes them.
3. The user can shift the timing of the rest of the song from any point with one tag
   line, instead of retiming every line.
4. Editing the lyrics marks them as synced. One key marks them synced without editing.

## Decisions
| # | Decision | Why |
|---|---|---|
| S1 | **Fallback hit.** In `best_hit`, the order becomes: synced within ±2 s → plain within ±2 s → **synced with any duration, closest duration first** (`needs_sync = true`) → instrumental within ±2 s. The fallback applies only when the artist is known (a title-only search stays strict, as in L2). Plain lyrics with a wrong duration are still rejected (no timing to fix, and a high chance of a wrong song). | User request. Closest duration is the most likely to be the same recording. |
| S2 | **`LyricsResult::Found` gains `needs_sync: bool`.** `/api/get` hits are always `false` (LRCLIB matches the duration itself). | |
| S3 | **Storage:** a new column `lyrics.needs_sync INTEGER NOT NULL DEFAULT 0` (migration; existing rows → 0). `set_lyrics` takes the flag; `library.set_lyrics` (user text) always writes `0`. A new library call `mark_lyrics_synced(id)` sets it to 0 and keeps text and source. | The flag belongs to the lyrics, not to the check. |
| S4 | **API:** `Lyrics` DTO gains `needs_sync: bool` (`#[serde(default)]` = false). New method `library.mark_lyrics_synced {id}` (`POST /library/songs/{id}/lyrics/synced`) → `SongDetail`; `lyrics_missing` error when the song has no lyrics; emits `song_updated` when the flag changed. `FetchResult` is unchanged; the flag is read from `detail.lyrics`. | Small, explicit; no new event. |
| S5 | **Gap tags** (TUI `lrc.rs`): a line whose first bracket is `[+T]` or `[-T]` shifts every stamp on **later** lines by ±T. Tags add up. `T` = `mm:ss`, `mm:ss.f{1,3}` or `hh:mm:ss(.f{1,3})`; seconds may be one digit (`[+00:00:5.00]` works). Text after the tag on the same line is ignored. The shift is applied in text order, before sorting; `[offset:]` still applies to the whole song on top; results below 0 clamp to 0. The daemon stores the text as given (it never parses LRC). | User choice: "shift all later lines". |
| S6 | **Needs-sync display:** when the current song's lyrics are `lrc` with `needs_sync`, the lyrics panel still shows and scrolls with playback (the would-be current line stays in the middle row) but **no line is highlighted** (all dim), and the panel's top border shows `needs sync`. Seeing where the stamps land helps to work out the gap. | User: "until it's fixed it just does not highlight". |
| S7 | **Clearing the flag:** saving edited lyrics from `$EDITOR` goes through `library.set_lyrics`, so it clears the flag (and the source becomes `user`, so `F` never overwrites the fix). `S` in the song modal sends `library.mark_lyrics_synced` (only when the lyrics need sync; else a status-bar note). Status bar: `marked as synced`. | User choice: any manual edit clears it, plus one key. |
| S8 | **Song modal:** the lyrics header shows `· needs sync` after the source. `fetch_message` says `lyrics found (timed, needs sync)` for flagged fetches. The help overlay lists `S`. | |

## Behaviour notes
- Songs already checked as `not_found` are not auto-fetched again (L5 still holds); `F` in
  the song modal fetches them with the new fallback.
- A manual `F` on flagged `lrclib` lyrics replaces them (L7) and may clear the flag if a
  better hit exists now.
- Gap tags work on any `lrc` lyrics, flagged or not.

## Risks
- Closest-duration synced hit can be a different version (live, remix) with different
  lines; the user can delete the lyrics or press `F` after fixing metadata.
- Gap tags are not standard LRC: other players will ignore or show those lines. Lyrics are
  never written into files (spec 005), so this only matters if the user copies them out.

## Out of scope
- An in-TUI timing editor (nudging lines with keys, "tap to sync").
- Detecting the intro length automatically (audio fingerprinting).
- Marking lyrics as needs-sync by hand.
- Retrying old `not_found` checks automatically.
