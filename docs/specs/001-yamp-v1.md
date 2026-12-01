# Spec 001: yamp v1 (player daemon, provider, TUI)

## Goals
- A lightweight, modular audio player written in Rust with low CPU and memory use.
- One daemon (`yampd`) that plays music from a local library. Any client (TUI, GUI, agent)
  can attach to it, control it and get realtime state.
- Agents can control it over plain localhost HTTP and find the available commands on
  their own.
- Per-song metadata (tags, lyrics) is stored in SQLite and can be edited by humans (TUI)
  and agents (HTTP).
- Pluggable download providers. The first one uses `yt-dlp`.
- A TUI client (`yamp`) that exposes every feature.
- An audio pipeline made of nodes, so effects and tuning can be added later without a
  redesign.

## Non-goals (out of scope for v1)
- Effects/EQ nodes (only the pipeline structure and the volume/output node ship in v1).
- Authentication, remote (non-localhost) access, multi-user.
- Persisting the queue across restarts. The queue always starts empty.
- Filesystem watching (the library is rescanned on start, on request, and after downloads).
- Gapless playback, crossfade, ReplayGain.
- Queue reordering or removing single entries (only clear).
- A GUI. Auto-starting the daemon from the TUI.
- Providers other than yt-dlp.

## Decisions
| # | Decision | Why |
|---|---|---|
| D1 | **One daemon process.** Player, library and providers are separate crates, but one `yampd` binary hosts them behind a single HTTP + WebSocket server on one port. | Matches "share the same http/IPC handler", lowest overhead, one port to discover. |
| D2 | **One command layer.** Every operation is a `Method` (enum in `yamp-proto`). REST routes and WebSocket requests are thin adapters over the same dispatcher. | HTTP and WS can never drift apart, and the TUI needs only the WS connection. |
| D3 | **Actor model.** The player task owns the queue and playback state, gets commands over an mpsc channel and publishes `Event`s on a broadcast channel. | No shared mutable state and no locks in hot paths. Events feed every WS client. |
| D4 | **Audio stack:** `symphonia` (decode) → `rubato` (resample to the device rate) → node pipeline → output node (`cpal` via a lock-free SPSC ring buffer). Output is behind a trait, with `CpalOutput` and `NullOutput` (for tests and headless use). | Pure Rust, small, and it gives us the sample-level access the node pipeline needs. |
| D5 | **Song identity:** primary key is the path relative to the library root. A content hash (xxh3 over file size + first/last 1 MiB) is stored too. On rescan, a "new" file whose hash matches a "missing" one is treated as a move and keeps its tags and lyrics. | Renames and moves keep their metadata, and scans stay cheap. |
| D6 | **Tag expressions:** `,` means AND and `\|` means OR. OR binds tighter than AND: `rock\|metal,live` = (rock OR metal) AND live. Tags are trimmed and lowercased, and may not contain `,` or `\|`. | ALL is the default, ANY is available through the syntax, and the parser stays trivial (CNF). |
| D7 | **Agent discoverability:** `GET /` and `GET /llms.txt` return a generated Markdown index of the commands (llms.txt style: purpose, base URL, one line per endpoint, examples). `GET /openapi.json` returns an OpenAPI 3 document. | Covers both LLM agents and schema-driven tools. |
| D8 | **Binding and safety:** `127.0.0.1` only (default port `7373`), no auth. Requests are rejected when the `Host` is not localhost (DNS rebinding) or when an `Origin` header is present and is not localhost (browser CSRF). | The README asks for no protection. These two checks are cheap and block the realistic attack: a web page driving the daemon. |
| D9 | **Storage:** `rusqlite` (bundled). Config is TOML at `$XDG_CONFIG_HOME/yamp/config.toml` and the DB is at `$XDG_DATA_HOME/yamp/library.db`. | Standard paths, no system SQLite dependency. |
| D10 | **Async runtime:** `tokio` with a small worker count, `axum` for HTTP/WS. Decoding runs on its own OS thread; SQLite runs on a dedicated blocking thread. | Mature, and the idle cost is low. |
| D11 | **Downloads:** run the external `yt-dlp` binary as a child process. Prefer `bestaudio[ext=m4a]` (AAC, which symphonia decodes). If there's no m4a and `ffmpeg` is present, extract to mp3. Otherwise the job fails with a clear error. | Avoids Opus/WebM, which symphonia can't decode. |

## Architecture
```
crates/
  yamp-proto     Method/params/results, Event, DTOs (serde). Shared by daemon and TUI.
  yamp-library   SQLite schema, scanner, tag expressions, song/tag/lyrics queries.
  yamp-audio     Decoder, resampler, AudioNode trait + Pipeline, VolumeOutput node, outputs.
  yamp-player    Queue (pure logic) + Player actor driving yamp-audio.
  yamp-provider  Provider trait, ProviderManager (download jobs), yt-dlp provider.
  yampd          Binary: config, wiring, dispatcher, HTTP/WS server, agent index.
  yamp-tui       Binary `yamp`: ratatui client over WebSocket.
```
Data flow: client → (REST | WS request) → dispatcher → service (player actor / library /
provider manager / settings) → result. Services emit `Event`s → broadcast → all WS clients.

### Audio pipeline (expansion point)
```rust
pub trait AudioNode: Send {
    fn configure(&mut self, spec: StreamSpec);        // sample rate, channels
    fn process(&mut self, buf: &mut [f32]);            // interleaved, in place
    fn reset(&mut self) {}                             // on seek/track change
}
```
The decode thread runs `decoder → resampler → [nodes...]` and then pushes samples into the
ring buffer. The **last node is the output**: it applies the volume (an atomic gain, so
changes take effect at once) inside the cpal callback. v1 ships an empty node list. Future
effects are added as nodes, configured through new methods.

## Behavior

### Library
- Scans the configured library folder recursively for `mp3, flac, ogg, wav, m4a, aac`.
- Reads title/artist/album/duration with `lofty`. If there is no title, it uses the file name.
- Reconcile on scan: new → insert. A new file whose hash matches a missing one → move (keeps
  its metadata). Missing → flagged `missing` (excluded from playback, metadata kept).
- Lyrics: one text per song, `format` = `plain` | `lrc`.
- Changing `library_path` in settings saves the config and triggers a full rescan.

### Queue and playback
State: `queue: Vec<SongId>`, `current: Option<usize>`, `status: Playing|Paused|Stopped`,
`loop: bool`, `volume: 0..=100`, `position_ms`.

| Command | Behavior |
|---|---|
| `play` | Queue empty → queue = whole library (non-missing), shuffled, then play index 0. Paused → resume. Stopped with a queue → play `current` (or index 0). Playing → no-op. |
| `play <tags>` | Queue = songs matching the expression, shuffled, then play index 0. If the queue isn't empty, **it is replaced**. No match → error, state unchanged. |
| `pause` / `toggle` | Pause / flip between play and pause. |
| `stop` | Stop output and reset the position to 0. The queue and `current` are kept. |
| `next` | Go to `current+1`. At the end: if loop is on → index 0, else → Stopped with `current` = none. |
| `prev` | If position > 3 s → restart the current song, else `current-1` (with loop on, index 0 wraps to the last). |
| `seek <ms>` | Jump to an absolute position in the current song (clamped). |
| `volume <0-100>` | Set the output volume (perceptual curve). |
| `loop [on\|off]` | Set the loop mode, or toggle it if no value is given. |
| `clear` | Stop and empty the queue. |
| `enqueue {songs \| tags, position}` | `position` = `next` (insert after current), `end` (append), `now` (insert after current and jump to it at once). Tag matches are shuffled. If the queue is empty, all three positions behave like "set the queue and play". |

At the end of a track the player advances as with `next`.

### Events (WS push)
`snapshot` (full state, sent on connect), `status_changed`, `track_changed`, `position`
(every 500 ms, **only while playing**), `queue_changed`, `volume_changed`, `loop_changed`,
`library_changed`, `song_updated`, `download_progress`, `download_finished`,
`download_failed`, `error`.

### HTTP API (v1 surface)
```
GET  /  /llms.txt  /openapi.json
GET  /status
POST /player/{play|pause|toggle|stop|next|prev}     play body: {"tags"?: "rock,chill"}
POST /player/seek {"position_ms"}   /player/volume {"volume"}   /player/loop {"enabled"?}
GET  /queue        POST /queue {"songs"?:[id]|"tags"?, "position":"next|end|now"}   DELETE /queue
GET  /library/songs?q=&tags=&limit=&offset=     GET /library/songs/{id}
PUT  /library/songs/{id}/tags {"tags":[..]}     POST/DELETE /library/songs/{id}/tags/{tag}
PUT  /library/songs/{id}/lyrics {"text","format"}   GET /library/tags   POST /library/rescan
GET  /settings     PUT /settings
GET  /providers    GET /providers/{name}/search?q=&limit=
POST /downloads {"provider","id"}   GET /downloads
GET  /ws           (WebSocket)
```
Errors use `{"error": {"code", "message"}}` with the right 4xx/5xx status.

### WebSocket protocol
- Client → server: `{"id": 1, "method": "player.play", "params": {...}}`.
- Server → client: `{"id": 1, "result": ...}` or `{"id": 1, "error": {...}}`. Events have
  no id: `{"event": "track_changed", "data": {...}}`.
- Method names mirror the REST routes (`queue.add`, `library.set_tags`, ...).

### Providers
- `Provider` trait: `name()`, `search(query, limit) -> Vec<RemoteTrack>`,
  `download(track, dest_dir, progress_tx) -> PathBuf`.
- `ProviderManager`: registry, download job queue (at most 2 at a time), job state in memory.
- yt-dlp: found on `PATH` at startup. If it is missing, the provider is listed as
  `available: false`. Search uses `ytsearchN:<q>` with `-J --flat-playlist`. Downloads go
  to `<library>/downloads/` (configurable), named `%(uploader)s - %(title)s [%(id)s].%(ext)s`.
  Progress comes from `--newline --progress-template`. When a download finishes, the file
  is added to the library and `download_finished` + `library_changed` are emitted.

### TUI (`yamp`)
- Connects to `ws://127.0.0.1:7373/ws` (`--addr` to override) and reconnects with backoff.
- Views: **Now playing + queue**, **Library** (search, tag filter, enqueue next/end/now,
  play tags), **Song detail** (edit tags; edit lyrics in `$EDITOR`; view lyrics),
  **Search/Download** (provider search, download, progress list).
- Global keys: `space` toggle, `n`/`p` next/prev, `+`/`-` volume, `←`/`→` seek ±5 s,
  `L` loop, `s` stop, `Tab` switch view, `/` search, `?` help, `q` quit (the daemon keeps running).

## Resource targets
- Idle (paused/stopped): ~0% CPU, no timers firing (position ticks stop and the cpal
  stream is paused).
- Playing: < 2% of one core on a modern CPU, RSS < 30 MB for the daemon.
- Release profile: `lto = "thin"`, `codegen-units = 1`, `strip = true`.

## Risks
- **Format support:** symphonia has no Opus decoder. Mitigated by D11, and the scanner
  skips `.opus/.webm`.
- **cpal device changes** (Bluetooth or PipeWire sink switches) can kill the stream. v1
  re-opens the default device on a stream error and logs it.
- **yt-dlp output changes** may break progress/JSON parsing. Parsing is kept tolerant, with
  fixture tests.
- **No auth by design:** any local process can control the daemon. This is accepted. D8
  only limits browser-based attacks.
- **Large libraries:** the first scan hashes 2 MiB per file. That's acceptable, and later
  scans skip files whose mtime and size haven't changed.

## Assumptions (confirmed with spec approval)
- `play <tags>` replaces a non-empty queue.
- `stop` keeps the queue. `prev` restarts the song when more than 3 s in.
- Default port 7373.
