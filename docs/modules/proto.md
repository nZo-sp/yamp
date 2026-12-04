# Module: yamp-proto

## Purpose
Wire types shared by the daemon and its clients (D2): methods, result DTOs, events,
WebSocket envelopes and errors. Serde + serde_json only, no I/O, no dependency on other
yamp crates (the TUI links it without SQLite or audio).

## Main files
- `crates/yamp-proto/src/method.rs`: `Method`, `METHOD_NAMES`.
- `crates/yamp-proto/src/dto.rs`: `Song` (incl. `year`, `genre`, `play_count`,
  `last_played` unix seconds; `#[serde(default)]` so older daemons parse), `SongDeleteResult`
  (`{deleted, failed}` for best-effort bulk deletion), `SongSort`
  (`default`|`recent`|`most_played`), `SongDetail`, `SongEdit` (`{song, file_written, warning?}`), `Lyrics` (`text`, `format`, `source`:
  `user`|`lrclib`, default `user`; `needs_sync`, default `false`), `LyricsFormat`, `LyricsSource`, `LyricsFetch`
  (`{result: FetchResult, detail}`; `found`|`not_found`|`instrumental`|`kept`), `SongPage`,
  `TagCount`, `ScanReport`/`ScanError`, `PlaybackState`, `EnqueuePosition`, `Status`,
  `Queue`, `Snapshot`, `Settings` (`lyrics_auto_fetch` defaults to `true` when absent), `DaemonInfo` (+ `DAEMON_NAME = "yamp"`), `ProviderInfo` (`name`, `available`; optional `source`, `version`, `js_runtime`, `ffmpeg`, `message`, `installable`, `install: ProviderInstall { component, running, progress, error }`, omitted when empty), `RemoteTrack`, `DownloadJob`
   (`DownloadState`, `DownloadProgress`), `ProviderInstall` (`component`, `running`,
   `progress`, `error`); `SongId = i64`.
- `crates/yamp-proto/src/event.rs`: `Event`.
- `crates/yamp-proto/src/envelope.rs`: `Request`, `Response`/`Outcome`, `ServerMessage`.
- `crates/yamp-proto/src/error.rs`: `ApiError`, `ErrorCode` (`http_status()`), `ErrorBody`.

## Wire format
- Method: `{"method": "player.seek", "params": {"position_ms": 9}}` (serde adjacent tag).
  Every variant is a struct variant (`Pause {}`), so `params` is always an object.
  `Method::from_parts(name, params)` treats missing/`null` params as `{}`, returns
  `unknown_method` for names not in `METHOD_NAMES` and `invalid_params` for bad params.
  Unknown param fields are rejected.
- Names mirror REST: `status`, `player.{play,pause,toggle,stop,next,prev,seek,volume,loop,jump}`,
  `queue.{get,add,clear,remove,move}`, `library.{songs,song,set_tags,add_tag,remove_tag,set_lyrics,fetch_lyrics,mark_lyrics_synced,update_song,delete_song,delete_songs,reset_plays,tags,rescan}`,
   `settings.{get,set}` (including the daemon `agent_instruction`), `providers.{list,search,install,install_cancel}`,
   `downloads.{list,add}`, `daemon.{info,shutdown}`,
  `spectrum.subscribe` (WebSocket only: `Method::ws_only`; `fps` 0..=`SPECTRUM_MAX_FPS` (30)). Defaults: `queue.add` position `end`, `library.songs` `sort` `default` (left out when serialized; `played` optional bool), `set_lyrics` format `plain`; `downloads.add`
  `enqueue` is optional (none = don't queue).
- WS request `{"id", "method", "params"}` (`Request::parse` returns the error `Response`
  on failure, with the id when readable). Response `{"id", "result"}` or
  `{"id", "error": {"code", "message"}}`; `id` is `null` for unreadable requests.
- Event `{"event": "<snake_case>", "data": {...}}`. `ServerMessage` (untagged) parses either.
- HTTP error body: `ErrorBody` = `{"error": {"code", "message"}}`; status from
  `ErrorCode::http_status()` (400 invalid_request/params, 403 forbidden, 404
  unknown_method/not_found, 409 empty_library, 422 no_match, 500 internal, 502
  provider_failed, 503 unavailable).
- `Status.loop_on` is `"loop"` on the wire.

## Invariants / gotchas
- Adding a method: add the variant **and** its name to `METHOD_NAMES` (same order); the
  `every_method_round_trips_and_is_named` test checks both.
- `queue.add` "exactly one of songs/tags" and `queue.remove` "exactly one of
  index/indices" (`indices` not empty) are checked by the dispatcher, not by serde.
- Download events: `download_progress` and `download_failed` carry a `DownloadJob`;
  `download_finished` carries `{job, song}` (`song` = the new library song or `null`).
  Payloads are boxed to keep `Event` small. `DownloadProgress.percent` is a float, so
  `Event` is `PartialEq` but not `Eq`.
- `Event::Spectrum {bands}` (`SPECTRUM_BANDS` = 64 × `u8`; band *i* covers
  `40 · 400^(i/64)` to `40 · 400^((i+1)/64)` Hz) goes only to the WS connection that
  subscribed; never broadcast, never in a snapshot.
- `DownloadJob.path` is library-relative (`/`-separated) when inside the library, else
  absolute. `DownloadJob.needs` (omitted unless set): on a failed job, the component whose
  absence caused the failure (`ffmpeg`), so clients can offer to install it.
- `provider_changed` carries the provider's current `ProviderInfo`, including install
  progress or the last install error.

`settings.get`/`settings.set` include the daemon-wide `agent_instruction` text. The empty
value restores the built-in `/llms.txt` instruction; no per-client instruction is carried
on the wire.
