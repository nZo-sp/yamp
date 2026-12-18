---
status: done
spec: docs/specs/050-playlists.md
depends_on: []
---
# Plan 050 part 1: Playlists in the daemon

## Scope
Storage, wire types, the queue link and dirty state, the `playlists.*` methods,
the REST routes and the events (spec D1–D10, *Data*, *Wire*). The TUI is
[part 2](050-playlists-part2.md).

## Files / modules touched
- `crates/yamp-library/src/db.rs`: migration 8 (`playlists`, `playlist_songs`).
- `crates/yamp-library/src/playlists.rs` (new): playlist types and queries.
- `crates/yamp-library/src/lib.rs`: `Error::{NameTaken, PlaylistNotFound, InvalidPlaylist}`.
- `crates/yamp-proto/src/{dto,method,event,error}.rs` (+ `tests.rs`): `PlaylistInfo`,
  `Playlist`, `QueueLink`, `Queue.playlist`, `Snapshot.playlists`, the `playlists.*`
  methods, `Event::PlaylistsChanged`, `ErrorCode::NameTaken` (409).
- `crates/yamp-player/src/{queue,actor}.rs`: `Command::Replace(ids)`, which replaces the
  queue and plays the first playable song with a single `QueueChanged`.
- `crates/yampd/src/playlists.rs` (new) + `dispatch.rs`: the link state (`Link {id, name,
  ids}` in `Inner`), method dispatch, and `Queue.playlist` filled in by `queue_dto`,
  `snapshot` and the player-event `bridge`.
- `crates/yampd/src/http/{routes,index}.rs` (+ tests): routes and the generated docs.
- Docs: `docs/modules/{library,proto,player,yampd,api}.md`, `docs/reference.md`.

## Tasks
- [x] 1. [M] Library: migration 8 (`playlists` with `name` `COLLATE NOCASE UNIQUE`,
  `playlist_songs(playlist_id, pos, song_id)` with cascades on both FKs). Add
  `playlists()`, `playlist(id)` (info + ids in `pos` order), `create_playlist(name, ids)`,
  `set_playlist_songs(id, ids)`, `rename_playlist(id, name)` and `delete_playlist(id)`.
  Names are trimmed and must not be empty. A duplicate name gives `NameTaken`. Unit tests
  cover round trips, the case-insensitive clash, the cascade when a song is deleted,
  duplicate songs and info counts/duration.
- [x] 2. [S] Proto: the DTOs, methods, event and error code from the spec. `Queue.playlist`
  and `Snapshot.playlists` use `#[serde(default)]` and are skipped when empty or `None`.
  Serde tests cover the new shapes, and old JSON without the new fields still parses.
- [x] 3. [S] Player: `Command::Replace(ids)`. Empty ids give `NoMatch`. It sets the queue
  and starts at index 0, skipping unplayable songs the same way `next` does, and emits one
  `QueueChanged`. Queue and actor tests.
- [x] 4. [L] Daemon: `playlists.rs` with `list`, `get`, `open` (Replace + set the link),
  `append` (Enqueue End, link untouched), `save {name?}`, `rename` and `delete`.
  - `dirty` = the queue ids differ from `link.ids`.
  - `queue.clear` and deleting the linked playlist drop the link. A rename updates
    `link.name`.
  - After `delete_song(s)`, re-read `link.ids` and emit `playlists_changed`.
  - Every queue DTO (method replies, snapshot, `queue_changed`) carries the link.
  - Map `NameTaken` to `name_taken`.
  - Dispatch tests cover each method, the D4 link lifetime, dirty → clean after undoing an
    edit, and save as re-linking the queue.
- [x] 5. [S] HTTP: route tests (the `ROUTES` entries and `name_taken` → 409 came with
  task 2, since the index test needs a route for every method).
- [x] 6. [S] One e2e WS test (save as → `playlists_changed`, open → `queue_changed` with
  the link, edit → dirty). Update the module docs, `docs/reference.md` and the
  `CHANGELOG.md` entry, then review this part.

## Review notes
- Task 1: playlist times are stored in ms (matching the wire `updated_ms`). `lib_err`
  maps `NameTaken` to `invalid_params` with a TODO until task 4 maps it to `name_taken`.
- Task 2: `lib_err` now maps `NameTaken` to `name_taken`. The `ROUTES` entries moved here
  from task 5 (`every_route_is_in_both_documents` needs a route per method). Until task 4,
  dispatch answers the `playlists.*` methods with `internal` (TODO in `dispatch.rs`),
  `Queue.playlist` is `None` and `Snapshot.playlists` is empty. The TUI ignores
  `playlists_changed` until part 2.
- Task 3: `Replace` with the same ids as the queue emits no `QueueChanged` (the actor
  only emits on a change), so task 4 must broadcast the new link itself in that case.
  Unplayable songs are skipped by `load_current` (an `error` event each), as for `next`.
- Task 4: opening or appending an empty playlist is `invalid_params` (not the player's
  `no_match`). `playlists.delete` replies `{}` like `library.delete_song`. Whether a song
  deletion touched a playlist is found by comparing `playlists.list` before and after.
- The `mix` branch also adds migrations after 5. Merging it later means renumbering its
  migrations after master's 8.
- Review: the diff matches spec D1–D10, *Data* and *Wire*. Link-only changes (open with
  the same songs, rename, delete, clear of an empty linked queue, save) send
  `queue_changed` from the daemon; everything else rides the bridged player event.
