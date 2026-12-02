---
status: done
spec: docs/specs/010-play-stats.md
depends_on: [docs/plans/archive/013-mouse-lists-finder.md]
---
# Plan 014: Play stats

## Scope
Spec 010: P1–P8.

## Files / modules touched
- `crates/yamp-library/src/db.rs`: migration (`plays`, `songs_v` columns), `Song` fields,
  `record_play`, `reset_plays`, `SongQuery { sort, played }`.
- `crates/yamp-player/src/actor.rs` (+ a small pure helper): played-time accumulator,
  `Event::Played`.
- `crates/yamp-proto/src/{dto,method}.rs`: `Song.play_count/last_played`, `library.songs`
  `sort`/`played`, `library.reset_plays`.
- `crates/yampd/src/{dispatch,http/routes,http/index}.rs`: bridge records plays, new
  params and method, routes, agent index.
- `crates/yamp-tui/src/views/{library,song,help}.rs`, `app.rs`: columns, `o`/`u`, stats
  line, `X` reset.
- Docs: `docs/modules/{library,player,proto,api,tui}.md`, README, AGENTS index.

## Tasks
- [x] 1. [M] Library: migration `plays` + `songs_v` `play_count`/`last_played`, `Song` fields, `record_play`, `reset_plays`, `SongQuery` `sort`/`played` with stable ordering (P3, P4) + tests.
- [x] 2. [M] Player: `counts(played, duration)` rule, accumulate time in `Playing` per load/restart, emit `Event::Played { song }` once (P1, P2) + tests.
- [x] 3. [M] Proto + daemon: DTO fields, `library.songs` `sort`/`played`, `library.reset_plays`, bridge `Played` → `record_play` + `song_updated`, HTTP routes and agent index (P2, P5) + tests.
- [x] 4. [M] TUI Library: `Plays`/`Last` columns, `o` sort cycle, `u` never-played, filter line, `x` (P6, P8) + tests.
- [x] 5. [S] TUI song popup: stats line, `X` with `[y/N]` confirm → `library.reset_plays` (P7) + tests.
- [x] 6. [S] Help, module docs, README, AGENTS index.

## Review notes
Reviewed against spec 010 (P1–P8): all covered; workspace tests and clippy clean.
Known limits:
- A daemon restart mid-song loses that song's played time (in memory only, per spec).
- An older daemon rejects `library.songs` with a non-default `sort` or `played`
  (`invalid_params`, shown in the status bar); the default page still works.
- Each counted play of the current song also refetches its lyrics and an open song popup
  (one `library.song` each), as for any `song_updated`.
- The bridge's `Played` → `record_play` path is tested through the `record_play` helper,
  not with a real 15 s playback.
