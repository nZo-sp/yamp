# Spec 018: delete songs

Status: **agreed** (2026-12-03).

## Goal

Provide a deliberate, irreversible way to remove songs from both the library database and
the library folder, including missing database rows ("ghosts"), from the API and TUI.

## Decisions

| # | Decision | Why |
|---|---|---|
| D1 | Deletion is a hard delete. A present file is removed from disk before its database row. | The user explicitly chose hard deletion; the operation is not recoverable by yamp. |
| D2 | A missing song deletes its database row without a file operation. | This cleans up ghost rows. |
| D3 | Existing files may be deleted only when their resolved path is inside the resolved library root. Symlinks and `..` paths resolving outside the root are rejected. | Prevent a corrupted or manipulated `rel_path` from deleting an unrelated file. |
| D4 | Bulk deletion is best-effort. Each song is processed independently and the result reports deleted and failed ids. | One bad file should not prevent selected songs from being cleaned up. |
| D5 | Queue entries for each target song are removed before its file is deleted. If the song is playing, normal queue removal advances to the next song or stops. | Playback must not keep referring to a file that has just been deleted. Duplicate queue entries are all removed. |
| D6 | Tags, lyrics, lyrics checks, and plays disappear with the cascaded song row. Empty directories remain. | This follows the existing schema cascades and the user's clarification. |
| D7 | The API exposes one-song and bulk operations: `DELETE /library/songs/{id}` and `POST /library/songs/delete` with `{"ids":[...]}`. WebSocket methods are `library.delete_song` and `library.delete_songs`. | The single route is convenient for agents; bulk is one request for TUI selection. |
| D8 | The TUI uses `Del` on Library items and `D` in the song modal. Both require a `[y/N]` confirmation, defaulting to no. A selection is deleted as one bulk request. | The Library matches the queue's destructive key while the modal keeps `Del` available for removing tags. |

## API / behavior

### Single deletion

`library.delete_song {id}` / `DELETE /library/songs/{id}`:

1. Resolve the song. An unknown id returns `not_found`.
2. Remove all queue entries for the id.
3. If the row is not marked missing, resolve and validate its path and remove the file.
4. Delete the database row; foreign-key cascades remove related data.
5. Emit `library_changed`.

The successful response is an empty object. A filesystem or path-safety failure leaves the
row in place and returns an error; if queue removal already happened, the queue remains
changed.

### Bulk deletion

`library.delete_songs {ids}` / `POST /library/songs/delete` accepts a non-empty list.
Duplicates collapse. Each id is attempted independently. The response is:

```json
{
  "deleted": [1, 2],
  "failed": [{"id": 3, "error": "…"}]
}
```

Unknown ids are individual failures. Successful rows are deleted and emit one
`library_changed` event if at least one row was removed. The request itself succeeds even
when some ids fail.

### Path safety and concurrency

The daemon uses the configured library root, canonicalized for comparison. A present target
must canonicalize under that root; a symlink to outside the root is rejected. Directory
cleanup is never attempted. Deletion is serialized with rescans so a scan cannot re-add a
file between the filesystem and database steps.

## TUI

- Library: `Del` deletes the marked songs when the selection is non-empty, otherwise the
  highlighted song.
- Song modal: `D` deletes the displayed song.
- Confirmation displays the count and uses `y`/`Enter` to proceed, `n`/`Esc` to cancel;
  default is no.
- On success, the library reloads, the modal closes if its song was deleted, and failures
  are shown in the notice/log. The selection is cleared when the request is submitted.

## Risks

- A process or user can change a file between validation and removal; such races can still
  produce an individual failure or leave a deleted file with an undeleted row.
- A database failure after a successful file removal leaves a missing row that can be
  retried, but the file cannot be recovered.
- Queue and deletion are coordinated in the daemon but are not one transaction; a failed
  deletion can leave the song out of the queue.

## Out of scope

- Trash, restore, soft delete, or a library-only removal.
- Automatic removal of empty directories.
- Purging all missing songs as a separate operation.
