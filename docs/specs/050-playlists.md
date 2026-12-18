# Spec 050: Playlists

## Goal
Let the user keep named, ordered song lists and load them into the queue. Editing
happens in the queue: open a playlist into the queue, change the queue, save it back.

## Decisions
- **D1 Storage**: playlists live in the library DB (new migration), not in files.
  `.m3u` import/export is out of scope.
- **D2 Queue-centred editing**: a playlist is never edited in place. The user opens it
  into the queue (replacing it), edits the queue with the existing queue commands, and
  saves. There is no separate playlist editor.
- **D3 Link in the daemon**: the daemon remembers which playlist the queue was opened
  from (`link`). Every client sees the link and whether the queue differs from the saved
  playlist (`dirty`). The link is held in memory alongside the queue, which is not kept
  across restarts, so after a restart the queue and its link both start empty.
- **D4 Link lifetime**: opening a playlist links the queue to it. Adding, removing,
  moving or shuffling songs keeps the link (that's editing). `queue.clear`, opening
  another playlist, and deleting the linked playlist drop the link. Appending a playlist
  (`a`) never changes the link.
- **D5 No unsaved-changes prompt**: opening a playlist always replaces the queue without
  asking, even when the queue is linked and dirty. Opening is a deliberate action in its
  own view.
- **D6 Open vs append**: *open* replaces the queue, links it, and starts playing the
  first playable song. *Append* adds the playlist's songs to the end of the queue and
  does not link it.
- **D7 Save / save as**: when the queue is linked, *save* overwrites that playlist with
  the whole queue (played entries included, in queue order). *Save as* asks for a name
  and creates a new playlist, and the queue becomes linked to the new playlist. When the
  queue is unlinked, *save* behaves like *save as*. Saving an empty queue is rejected.
- **D8 Dirty**: `dirty` is computed by comparing the queue's song id list with the
  linked playlist's stored list. If the user edits the queue back to the saved order,
  it is clean again.
- **D9 Missing and deleted songs**: songs flagged `missing` by a rescan stay in
  playlists and show as `(missing)`, as they already do in the queue. Opening a playlist
  puts them in the queue too, and playback skips them as it already does. Songs deleted
  through yamp (`library.delete_song(s)`) leave every playlist (DB cascade). A playlist
  may contain the same song more than once.
- **D10 Names**: trimmed and non-empty. Names are unique without regard to case. A taken
  name fails with a new error code `name_taken` (HTTP 409).
- **D11 TUI placement**: a new **Playlists** view, after Library in the nav. It uses the
  Library layout: the playlists pane (60 %) beside the queue pane, stacked under 100
  columns.

## Behaviour

### Data
- `playlists(id, name, created_at, updated_at)`, with `name` unique (`COLLATE NOCASE`).
- `playlist_songs(playlist_id → playlists ON DELETE CASCADE, pos, song_id → songs ON
  DELETE CASCADE)`, with PK `(playlist_id, pos)`. After a cascade the positions are
  renumbered, or simply read in `pos` order with gaps allowed.

### Wire (proto)
- DTOs: `PlaylistInfo {id, name, songs: usize, duration_ms, updated_ms}` and
  `Playlist {info: PlaylistInfo, songs: [Song]}`.
- `Queue` gains `playlist: Option<QueueLink {id, name, dirty}>`. It is left out when
  `None` and defaults to `None`, so older clients still parse it.
- Methods (REST routes in brackets):
  - `playlists.list` (`GET /playlists`) → `[PlaylistInfo]`, sorted by name.
  - `playlists.get {id}` (`GET /playlists/{id}`) → `Playlist`.
  - `playlists.open {id}` (`POST /playlists/{id}/open`) → `Queue` (D6).
  - `playlists.append {id}` (`POST /playlists/{id}/append`) → `Queue`.
  - `playlists.save {name?}` (`POST /playlists/save`): with no `name`, overwrites the
    linked playlist, and fails with `invalid_params` when unlinked. With a `name`, does
    *save as* (D7). Returns `PlaylistInfo`.
  - `playlists.rename {id, name}` (`POST /playlists/{id}/rename`) → `PlaylistInfo`.
  - `playlists.delete {id}` (`DELETE /playlists/{id}`).
  - Unknown id → `not_found`.
- Events: `playlists_changed` (the full `[PlaylistInfo]`) after a save, rename, delete,
  or song deletion that touched a playlist. A link or dirty change is sent through the
  existing `queue_changed`. `Snapshot` gains `playlists` (default empty).

### TUI
- **Playlists view**: a table with the columns Name, Songs, Time, Edited (`fmt_ago`),
  plus a filter row (`/`). The linked playlist is marked `●`. Keys: `⏎` open, `a`
  append, `r` rename (name modal), `Del` delete (confirm `Delete playlist "X"?`).
- **Queue pane (every view)**: the title shows ` Queue · <name> ` when linked and adds
  ` • modified ` when dirty. `w` (write) saves (opens the name modal when unlinked) and
  `W` does *save as* (name modal, empty at first). `s` (global stop) and `S` (shuffle)
  are taken. Result toasts: `saved "X"`, or the error
  (`name taken`).
- **Name modal**: one text field. `⏎` confirms and `Esc` cancels. It is shared by save
  as and rename.

## Risks
- `dirty` needs the playlist's stored ids. The daemon keeps them in memory with the link,
  so comparing doesn't hit the DB on every queue change.
- A rescan that changes a song's identity (new `rel_path`) makes a new song id, so the
  old entry turns `missing`. This is the same limitation the queue and plays already
  have.

## Out of scope
- `.m3u`/`.pls` import and export, and folders of playlists.
- Smart or dynamic playlists (tag expressions already cover this).
- Editing a playlist without opening it, and adding songs to a playlist straight from
  the Library.
- Keeping the queue or link across daemon restarts.
- A quick playlist picker popup reachable from any view (possible follow-up).
