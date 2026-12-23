# Module: yamp-proto

`player.play_songs {songs}` validates library IDs and replaces the queue with
those songs in order before starting playback.

## Purpose
Wire types shared by the daemon and its clients (D2): methods, result DTOs, events,
WebSocket envelopes and errors. Serde + serde_json only, no I/O, no dependency on other
yamp crates (the TUI links it without SQLite or audio).

## Main files
- `crates/yamp-proto/src/method.rs`: `Method`, `METHOD_NAMES`.
- `crates/yamp-proto/src/dto.rs`: `Song` (incl. `year`, `genre`, `play_count`,
  `last_played` unix seconds; `#[serde(default)]` so older daemons parse), `SongDeleteResult`
  (`{deleted, failed, renamed}` for best-effort bulk deletion; `renamed: [SongDeleteRenamed {id, path, reason}]` lists deleted songs whose file went to `*.yamp-deleted` instead of the trash, default empty), `SongSort`
  (`default` = artist|`recent`|`most_played`|`title`), `SongDetail`, `SongEdit` (`{song, file_written, warning?}`), `Lyrics` (`text`, `format`, `source`:
  `user`|`lrclib`, default `user`; `needs_sync`, default `false`), `LyricsFormat`, `LyricsSource`, `LyricsFetch`
  (`{result: FetchResult, detail}`; `found`|`not_found`|`instrumental`|`kept`), `SongPage`,
  `TagCount`, `ScanReport`/`ScanError`, `PlaybackState`, `EnqueuePosition`, `Status`,
  `Queue`, `Snapshot` (`audio` and `eq` default when absent), `AudioStatus` (`devices: [AudioDevice {id, name}]`, `requested`
  = stored id or legacy name, `active: AudioOutput`), `AudioOutput` (tag `kind`: `device {id, name}` |
  `default {name?}` | `null`), `Settings` (`lyrics_auto_fetch` defaults to `true` when absent; spec 044 E11: `providers` and `providers_started: [ProviderEntry]`, `providers_editable`, `providers_restart`, all defaulting to empty/false), `ProviderEntry` (`name`, `command`, `args` default `[]`, `auto_update` default `true`), `DaemonInfo` (+ `DAEMON_NAME = "yamp"`), `ProviderInfo` (`name`, `available`; optional `version`, `message`, `update: ProviderUpdate { running, progress, error }`, omitted when empty), `RemoteTrack`, `DownloadJob`
   (`DownloadState`, `DownloadProgress`); EQ (spec 038): `EQ_BAND_COUNT`, `EQ_BAND_FREQS`, `EqBandType`
   (`peaking`|`low_shelf`|`high_shelf`), `EqBand {type, gain_db, q}`, `EqCurve {preamp_db,
   bands: [EqBand; 10]}`, `EqTarget` (tag `kind`: `default` | `tag {tag}` | `song {id}` |
   `genre {genre}`, spec 039), `EqProfile {target, curve, song?}` (`song` for song
   targets), `EqPreset {genre, curve, overridden}`, `EqState {enabled, loudness,
   genre_presets, profiles, presets, active, preview, headroom_db}` (`headroom_db`: the
   EQ's automatic level change in dB, can be > 0, spec 045; `genre_presets`
   defaults to `true`, `presets` to empty; `active` may be a genre target, which older
   clients can't parse); recorder (spec 047): `RecorderSource {id, name, kind:
   loopback|input, default}`, `RecorderStatus {state: idle|recording|paused, session_id?,
   source?, source_name?, sample_rate, channels, elapsed_ms, limit_ms, bytes,
   dropped_frames, message?}` (all `#[serde(default)]`), `RecordingSession {id, name,
   source, source_name, created_ms, duration_ms, sample_rate, channels, state:
   recording|stopped, saved, segments, shared}`, `Segment {start_ms, end_ms, title?,
   overrides}`, `SegmentMeta {artist?, album?, album_artist?, year?, genre?, tags}`,
   `Waveform {from_ms, to_ms, duration_ms, channels: [WaveChannel {min, max}]}` (u8: 0 = -1,
   128 = 0, 255 = +1); `Snapshot.recorder` (default idle); `SongId = i64`.
   Playlists (spec 050): `PlaylistId = i64`, `PlaylistInfo {id, name, songs (entries),
   duration_ms, updated_ms}`, `Playlist {info, songs}`, `QueueLink {id, name, dirty}`;
   `Queue.playlist: Option<QueueLink>` and `Snapshot.playlists` (sorted by name) default
   when absent and are left out when `None`/empty.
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
  `queue.{get,add,clear,remove,move}`, `playlists.{list,get,open,append,save,rename,delete}`
  (`id` required except `list`/`save`; `save.name` optional, `rename.name` required), `library.{songs,song,set_tags,add_tag,remove_tag,set_lyrics,fetch_lyrics,mark_lyrics_synced,update_song,delete_song,delete_songs,reset_plays,tags,rescan}`,
   `settings.{get,set}` (including the daemon `agent_instruction`), `providers.{list,search,update}`,
   `downloads.{list,add}`, `daemon.{info,shutdown}`, `recorder.{sources,status,start,pause,
   resume,stop,sessions,session,update,waveform,detect_gaps,preview,preview_stop,save,delete}` (`start.source`, `update.{name,
   segments,shared}`, `waveform.{from_ms,to_ms}`, `detect_gaps.{threshold_db (f32),min_gap_ms}`
   optional; `waveform.buckets` required), `eq.{get,save,delete,reorder,set,preview}`
  (`eq.preview` WebSocket only, `curve: null` ends it),
  `spectrum.subscribe` (WebSocket only: `Method::ws_only`; `fps` 0..=`SPECTRUM_MAX_FPS` (30)). Defaults: `queue.add` position `end`, `library.songs` `sort` `default` (left out when serialized; `played` optional bool), `set_lyrics` format `plain`; `downloads.add`
  `enqueue` is optional (none = don't queue).
- WS request `{"id", "method", "params"}` (`Request::parse` returns the error `Response`
  on failure, with the id when readable). Response `{"id", "result"}` or
  `{"id", "error": {"code", "message"}}`; `id` is `null` for unreadable requests.
- Event `{"event": "<snake_case>", "data": {...}}`. `ServerMessage` (untagged) parses either.
- HTTP error body: `ErrorBody` = `{"error": {"code", "message"}}`; status from
  `ErrorCode::http_status()` (400 invalid_request/params, 403 forbidden, 404
  unknown_method/not_found, 409 empty_library, 422 no_match, 500 internal, 502
  provider_failed, 503 unavailable; recorder: 409 already_recording / not_recording /
  session_busy, 404 no_such_source; playlists: 409 name_taken).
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
- `EqCurve`, `EqState` and so `Method`, `Request`, `Snapshot` and `Event` hold `f32`:
  `PartialEq` only. Curve ranges are checked by the daemon, not by serde (a wrong band
  count fails to parse).
- `Event::PlaylistsChanged` (`playlists_changed`) carries the full `[PlaylistInfo]`; a
  link or dirty change goes through `queue_changed`.
- `Event::EqChanged` (`eq_changed`, boxed `EqState`) is broadcast after every `eq.*`
  change and when `active`, `headroom_db` or a song profile's song changes.
- `Event::Spectrum {bands, peaks}` (`SPECTRUM_BANDS` = 64 × `u8`; band *i* covers
  `40 · 400^(i/64)` to `40 · 400^((i+1)/64)` Hz; `peaks: Option<[u8; 2]>` = left/right
  sample peaks on the same scale, left out when `None`, `None` from older daemons) goes only to the WS connection that
  subscribed; never broadcast, never in a snapshot.
- `DownloadJob.path` is library-relative (`/`-separated) when inside the library, else
  absolute.
- Recorder events: `recorder_state` (boxed `RecorderStatus`, on start/pause/resume/stop,
  `message` when it stopped by itself) and `recorder_level {left, right, elapsed_ms, bytes,
  dropped_frames}` (~20 Hz while recording or paused; `left`/`right` on the spectrum u8
  scale, -70..0 dBFS), `recorder_preview {position_ms}` (preview playhead, `null` at the
  end), `recorder_save_progress {id, done, total}` and `recorder_saved {id,
  song_ids, error?}` (end of `recorder.save`; `error` names the failing segment).
- `provider_changed` carries the provider's current `ProviderInfo`, including update
  progress or the last update error.

`settings.set` `output_device` is a double option read by `nullable`: absent = unchanged,
`null` = `Some(None)` (system default). `settings.get`/`settings.set` include the daemon-wide `agent_instruction` text. The empty
value restores the built-in `/llms.txt` instruction; no per-client instruction is carried
on the wire. `Settings.reserve_db` (f32, defaults to 6.0 when an older daemon omits it) and
`settings.set reserve_db` carry the EQ level reserve; `Settings` is `PartialEq` only (no `Eq`).
`settings.set providers` (optional) replaces the whole saved `[[providers]]` list; the
daemon refuses it with `forbidden` unless `providers_editable`.
