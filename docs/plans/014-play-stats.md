---
status: active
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
- [ ] 1. [M] Library: migration `plays` + `songs_v` `play_count`/`last_played`, `Song` fields, `record_play`, `reset_plays`, `SongQuery` `sort`/`played` with stable ordering (P3, P4) + tests.
- [ ] 2. [M] Player: `counts(played, duration)` rule, accumulate time in `Playing` per load/restart, emit `Event::Played { song }` once (P1, P2) + tests.
- [ ] 3. [M] Proto + daemon: DTO fields, `library.songs` `sort`/`played`, `library.reset_plays`, bridge `Played` → `record_play` + `song_updated`, HTTP routes and agent index (P2, P5) + tests.
- [ ] 4. [M] TUI Library: `Plays`/`Last` columns, `o` sort cycle, `u` never-played, filter line, `x` (P6, P8) + tests.
- [ ] 5. [S] TUI song popup: stats line, `X` with `[y/N]` confirm → `library.reset_plays` (P7) + tests.
- [ ] 6. [S] Help, module docs, README, AGENTS index.

## Review notes
