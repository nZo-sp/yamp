# Intent: delete a song (library + disk)

Status: **parked** (2026-12-02). Not specced yet; start with the interview, then spec + plan.

## Idea
Remove a song from the library and delete its file from disk, from the API and the TUI.
Today no API deletes a song: a song whose file is gone stays forever as a `missing` row,
and cleaning one up means editing the DB by hand (done for two ghost rows on 2026-12-02).

## Already agreed (user, 2026-12-02)
- A delete removes both the library row and the file on disk.

## Proposed approach (not yet agreed)
- API: `library.delete_song` → `DELETE /library/songs/{id}`. Deletes the file first, then the
  row (its tags, lyrics, lyrics checks and plays go with it: all `ON DELETE CASCADE`).
  Emits `library_changed` (or a dedicated `song_deleted` event).
- A `missing` song has no file: the delete just drops the row (the same call cleans up ghosts).
- Only files inside the library folder can be deleted (check the resolved path stays under
  the root, so a symlink or `..` path can't delete a file elsewhere).
- Player/queue: the song is removed from the queue; if it is playing, playback skips to the
  next song (or stops).
- Download jobs pointing at the file: a later `downloads.add` of the same track should
  download again instead of returning the old `done` job (it already checks "file still
  present").
- TUI: a key on the Library list (`D`? `d` is free there) and in the song popup, always with
  a confirm dialog (`[y/N]`, default no, like the quit prompt), since it can't be undone.

## Still open
- Trash instead of hard delete? (XDG trash `~/.local/share/Trash`, or a yamp `.trash/`
  folder; restore path?) Or hard delete, maybe with a setting.
- Bulk delete: several selected songs, or every `missing` song at once ("purge missing")?
- Library-only removal (keep the file) as a separate option? It would come back on the next
  rescan unless an ignore list is added.
- Empty folders left behind: remove them?
- Play history: lost with the row (cascade), or kept for stats?
