//! The REST route table: one entry per endpoint, mapped onto a [`yamp_proto::Method`] name.
//! The router, the Markdown index and the OpenAPI document are all built from [`ROUTES`].

use serde_json::{Value, json};

/// HTTP verb of a route.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verb {
    Get,
    Post,
    Put,
    Patch,
    Delete,
}

impl Verb {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Get => "GET",
            Self::Post => "POST",
            Self::Put => "PUT",
            Self::Patch => "PATCH",
            Self::Delete => "DELETE",
        }
    }
}

/// Where a param comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum In {
    Path,
    Query,
    /// A field of the JSON body object.
    Body,
}

/// Param type. Path and query strings are converted to it; body fields are plain JSON.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ty {
    Int,
    /// A JSON number (may have a fraction).
    Num,
    Bool,
    Str,
    IntList,
    StrList,
    /// A JSON object (body fields only).
    Object,
    /// A JSON array of objects (body fields only).
    ObjList,
}

impl Ty {
    pub fn schema(self) -> Value {
        match self {
            Self::Int => json!({"type": "integer"}),
            Self::Num => json!({"type": "number"}),
            Self::Bool => json!({"type": "boolean"}),
            Self::Str => json!({"type": "string"}),
            Self::IntList => json!({"type": "array", "items": {"type": "integer"}}),
            Self::StrList => json!({"type": "array", "items": {"type": "string"}}),
            Self::Object => json!({"type": "object"}),
            Self::ObjList => json!({"type": "array", "items": {"type": "object"}}),
        }
    }
}

#[derive(Debug)]
pub struct Param {
    pub name: &'static str,
    pub loc: In,
    pub ty: Ty,
    pub required: bool,
    pub doc: &'static str,
}

#[derive(Debug)]
pub struct Route {
    pub verb: Verb,
    /// axum syntax: `/library/songs/{id}`.
    pub path: &'static str,
    /// The `yamp_proto::Method` name (also the WebSocket method).
    pub method: &'static str,
    pub summary: &'static str,
    pub params: &'static [Param],
    /// Example JSON body, for the docs.
    pub example: Option<&'static str>,
}

const fn p(name: &'static str, loc: In, ty: Ty, required: bool, doc: &'static str) -> Param {
    Param {
        name,
        loc,
        ty,
        required,
        doc,
    }
}

const ID: Param = p("id", In::Path, Ty::Int, true, "Song id.");
const PLAYLIST_ID: Param = p("id", In::Path, Ty::Int, true, "Playlist id.");
const TAG: Param = p("tag", In::Path, Ty::Str, true, "Tag (trimmed, lowercased).");

pub static ROUTES: &[Route] = &[
    Route {
        verb: Verb::Get,
        path: "/status",
        method: "status",
        summary: "Player status: state, current song, position, volume, loop.",
        params: &[],
        example: None,
    },
    Route {
        verb: Verb::Post,
        path: "/player/play",
        method: "player.play",
        summary: "Play. Without tags: resume, or shuffle the whole library if the queue is empty. \
                  With tags: replace the queue with the shuffled matches and play.",
        params: &[p(
            "tags",
            In::Body,
            Ty::Str,
            false,
            "Tag expression: `,` = AND, `|` = OR (binds tighter), e.g. `rock|metal,live`.",
        )],
        example: Some(r#"{"tags": "rock,chill"}"#),
    },
    Route {
        verb: Verb::Post,
        path: "/player/play-songs",
        method: "player.play_songs",
        summary: "Replace the queue with the ordered songs and start playback. All song IDs must be playable.",
        params: &[p(
            "songs",
            In::Body,
            Ty::IntList,
            true,
            "Nonempty list of library song IDs, in playback order.",
        )],
        example: Some(r#"{"songs":[1,2]}"#),
    },
    Route {
        verb: Verb::Post,
        path: "/player/pause",
        method: "player.pause",
        summary: "Pause.",
        params: &[],
        example: None,
    },
    Route {
        verb: Verb::Post,
        path: "/player/toggle",
        method: "player.toggle",
        summary: "Toggle between play and pause.",
        params: &[],
        example: None,
    },
    Route {
        verb: Verb::Post,
        path: "/player/stop",
        method: "player.stop",
        summary: "Stop and reset the position to 0 (the queue is kept).",
        params: &[],
        example: None,
    },
    Route {
        verb: Verb::Post,
        path: "/player/next",
        method: "player.next",
        summary: "Next song (wraps to the start if loop is on, else stops at the end).",
        params: &[],
        example: None,
    },
    Route {
        verb: Verb::Post,
        path: "/player/prev",
        method: "player.prev",
        summary: "Restart the song if more than 3 s in, else go to the previous song.",
        params: &[],
        example: None,
    },
    Route {
        verb: Verb::Post,
        path: "/player/seek",
        method: "player.seek",
        summary: "Seek to an absolute position in the current song.",
        params: &[p(
            "position_ms",
            In::Body,
            Ty::Int,
            true,
            "Position in ms (clamped to the song).",
        )],
        example: Some(r#"{"position_ms": 60000}"#),
    },
    Route {
        verb: Verb::Post,
        path: "/player/volume",
        method: "player.volume",
        summary: "Set the volume.",
        params: &[p("volume", In::Body, Ty::Int, true, "0..=100.")],
        example: Some(r#"{"volume": 50}"#),
    },
    Route {
        verb: Verb::Post,
        path: "/player/loop",
        method: "player.loop",
        summary: "Set loop mode, or toggle it without a body.",
        params: &[p("enabled", In::Body, Ty::Bool, false, "Loop on/off.")],
        example: Some(r#"{"enabled": true}"#),
    },
    Route {
        verb: Verb::Post,
        path: "/player/jump",
        method: "player.jump",
        summary: "Play the queue entry at `index`.",
        params: &[p(
            "index",
            In::Body,
            Ty::Int,
            true,
            "Queue index (0-based).",
        )],
        example: Some(r#"{"index": 2}"#),
    },
    Route {
        verb: Verb::Get,
        path: "/queue",
        method: "queue.get",
        summary: "The play queue and the current index.",
        params: &[],
        example: None,
    },
    Route {
        verb: Verb::Post,
        path: "/queue",
        method: "queue.add",
        summary: "Add songs (by id, in order) or tag matches (shuffled) to the queue. \
                  With an empty queue, sets the queue and plays.",
        params: &[
            p(
                "songs",
                In::Body,
                Ty::IntList,
                false,
                "Song ids (give this or `tags`).",
            ),
            p(
                "tags",
                In::Body,
                Ty::Str,
                false,
                "Tag expression (give this or `songs`).",
            ),
            p(
                "position",
                In::Body,
                Ty::Str,
                false,
                "`next` (after the current song), `end` (default) or `now` (after the current song, and play it).",
            ),
        ],
        example: Some(r#"{"tags": "rock", "position": "next"}"#),
    },
    Route {
        verb: Verb::Delete,
        path: "/queue",
        method: "queue.clear",
        summary: "Stop and empty the queue.",
        params: &[],
        example: None,
    },
    Route {
        verb: Verb::Delete,
        path: "/queue/{index}",
        method: "queue.remove",
        summary: "Remove the queue entry at `index`. Removing the current entry plays the next \
                  one (or stops at the end).",
        params: &[p(
            "index",
            In::Path,
            Ty::Int,
            true,
            "Queue index (0-based).",
        )],
        example: None,
    },
    Route {
        verb: Verb::Post,
        path: "/queue/remove",
        method: "queue.remove",
        summary: "Remove several queue entries in one step (duplicates collapse; any index out \
                  of range removes nothing). Removing the current entry plays the first \
                  remaining one after it (or stops at the end).",
        params: &[p(
            "indices",
            In::Body,
            Ty::IntList,
            true,
            "Queue indexes (0-based), not empty.",
        )],
        example: Some(r#"{"indices": [0, 3]}"#),
    },
    Route {
        verb: Verb::Post,
        path: "/queue/move",
        method: "queue.move",
        summary: "Move the queue entry at `from` to `to`; the current song stays current.",
        params: &[
            p(
                "from",
                In::Body,
                Ty::Int,
                true,
                "Index of the entry to move.",
            ),
            p("to", In::Body, Ty::Int, true, "Its new index."),
        ],
        example: Some(r#"{"from": 3, "to": 0}"#),
    },
    Route {
        verb: Verb::Post,
        path: "/queue/shuffle",
        method: "queue.shuffle",
        summary: "Shuffle the queue while keeping the current song at its current index.",
        params: &[],
        example: Some(r#"{}"#),
    },
    Route {
        verb: Verb::Get,
        path: "/playlists",
        method: "playlists.list",
        summary: "Every playlist, sorted by name: `[{id, name, songs, duration_ms, updated_ms}]`.",
        params: &[],
        example: None,
    },
    Route {
        verb: Verb::Get,
        path: "/playlists/{id}",
        method: "playlists.get",
        summary: "One playlist: `{info, songs}`, the songs in order (missing ones flagged).",
        params: &[PLAYLIST_ID],
        example: None,
    },
    Route {
        verb: Verb::Post,
        path: "/playlists/{id}/open",
        method: "playlists.open",
        summary: "Replace the queue with the playlist, link the queue to it and play the first playable song. Returns the queue.",
        params: &[PLAYLIST_ID],
        example: Some(r#"{}"#),
    },
    Route {
        verb: Verb::Post,
        path: "/playlists/{id}/append",
        method: "playlists.append",
        summary: "Add the playlist's songs to the end of the queue (the queue's link is unchanged). Returns the queue.",
        params: &[PLAYLIST_ID],
        example: Some(r#"{}"#),
    },
    Route {
        verb: Verb::Post,
        path: "/playlists/save",
        method: "playlists.save",
        summary: "Save the queue. Without `name`: overwrite the playlist the queue is linked to (`invalid_params` when unlinked). With `name`: save as a new playlist and link the queue to it (`name_taken`, 409, if another playlist has that name). Returns the playlist's info.",
        params: &[p(
            "name",
            In::Body,
            Ty::Str,
            false,
            "Name of a new playlist (trimmed, unique without regard to case).",
        )],
        example: Some(r#"{"name": "Road trip"}"#),
    },
    Route {
        verb: Verb::Post,
        path: "/playlists/{id}/rename",
        method: "playlists.rename",
        summary: "Rename a playlist (`name_taken`, 409, if another playlist has that name). Returns its info.",
        params: &[
            PLAYLIST_ID,
            p("name", In::Body, Ty::Str, true, "The new name (trimmed)."),
        ],
        example: Some(r#"{"name": "Summer"}"#),
    },
    Route {
        verb: Verb::Delete,
        path: "/playlists/{id}",
        method: "playlists.delete",
        summary: "Delete a playlist; a queue linked to it is unlinked.",
        params: &[PLAYLIST_ID],
        example: None,
    },
    Route {
        verb: Verb::Get,
        path: "/library/songs",
        method: "library.songs",
        summary: "Search the library (missing songs included, flagged). Songs carry `play_count` and `last_played` (unix seconds or null). Returns `{songs, total}`.",
        params: &[
            p(
                "q",
                In::Query,
                Ty::Str,
                false,
                "Substring of title, artist, album or path.",
            ),
            p("tags", In::Query, Ty::Str, false, "Tag expression filter."),
            p(
                "sort",
                In::Query,
                Ty::Str,
                false,
                "`default` (artist, album, title), `recent` (last played first), `most_played` or `title`.",
            ),
            p(
                "played",
                In::Query,
                Ty::Bool,
                false,
                "`false`: never played songs only; `true`: played at least once.",
            ),
            p(
                "limit",
                In::Query,
                Ty::Int,
                false,
                "Page size (default 100, max 1000).",
            ),
            p("offset", In::Query, Ty::Int, false, "Songs to skip."),
        ],
        example: None,
    },
    Route {
        verb: Verb::Get,
        path: "/library/songs/{id}",
        method: "library.song",
        summary: "One song with its tags and lyrics.",
        params: &[ID],
        example: None,
    },
    Route {
        verb: Verb::Put,
        path: "/library/songs/{id}/tags",
        method: "library.set_tags",
        summary: "Replace a song's tags.",
        params: &[
            ID,
            p(
                "tags",
                In::Body,
                Ty::StrList,
                true,
                "New tags (no `,` or `|`; trimmed, lowercased).",
            ),
        ],
        example: Some(r#"{"tags": ["rock", "live"]}"#),
    },
    Route {
        verb: Verb::Post,
        path: "/library/songs/{id}/tags/{tag}",
        method: "library.add_tag",
        summary: "Add one tag to a song.",
        params: &[ID, TAG],
        example: None,
    },
    Route {
        verb: Verb::Delete,
        path: "/library/songs/{id}/tags/{tag}",
        method: "library.remove_tag",
        summary: "Remove one tag from a song.",
        params: &[ID, TAG],
        example: None,
    },
    Route {
        verb: Verb::Patch,
        path: "/library/songs/{id}",
        method: "library.update_song",
        summary: "Edit a song's metadata; only the given fields change. Written into the file's tags when possible, else kept in the library only. Returns `{song, file_written, warning}`.",
        params: &[
            ID,
            p(
                "title",
                In::Body,
                Ty::Str,
                false,
                "New title (can't be empty).",
            ),
            p(
                "artist",
                In::Body,
                Ty::Str,
                false,
                "New artist; `\"\"` clears it.",
            ),
            p(
                "album",
                In::Body,
                Ty::Str,
                false,
                "New album; `\"\"` clears it.",
            ),
            p(
                "year",
                In::Body,
                Ty::Int,
                false,
                "New year (1..=9999); `0` clears it.",
            ),
            p(
                "genre",
                In::Body,
                Ty::Str,
                false,
                "New genre; `\"\"` clears it.",
            ),
        ],
        example: Some(r#"{"artist": "Afterhours", "title": "Male di miele", "year": 1997}"#),
    },
    Route {
        verb: Verb::Put,
        path: "/library/songs/{id}/lyrics",
        method: "library.set_lyrics",
        summary: "Set a song's lyrics (blank text deletes them).",
        params: &[
            ID,
            p("text", In::Body, Ty::Str, true, "Lyrics text."),
            p(
                "format",
                In::Body,
                Ty::Str,
                false,
                "`plain` (default) or `lrc`.",
            ),
        ],
        example: Some(r#"{"text": "[00:12.00]First line", "format": "lrc"}"#),
    },
    Route {
        verb: Verb::Post,
        path: "/library/songs/{id}/lyrics/fetch",
        method: "library.fetch_lyrics",
        summary: "Look the lyrics up on lrclib.net now and store them (timed when available); lyrics you wrote are kept. Timed lyrics for a different duration are stored with `needs_sync: true`. Returns `{result: found|not_found|instrumental|kept, detail}`.",
        params: &[ID],
        example: None,
    },
    Route {
        verb: Verb::Delete,
        path: "/library/songs/{id}",
        method: "library.delete_song",
        summary: "Delete a song: its file goes to the OS trash (or is renamed to *.yamp-deleted), the library row is removed.",
        params: &[ID],
        example: None,
    },
    Route {
        verb: Verb::Post,
        path: "/library/songs/delete",
        method: "library.delete_songs",
        summary: "Best-effort delete of songs (files to the OS trash, else renamed to *.yamp-deleted); returns deleted ids, per-id failures, and `renamed` files.",
        params: &[p("ids", In::Body, Ty::IntList, true, "Song ids.")],
        example: Some(r#"{"ids": [1, 2]}"#),
    },
    Route {
        verb: Verb::Post,
        path: "/library/songs/{id}/lyrics/synced",
        method: "library.mark_lyrics_synced",
        summary: "Clear the lyrics' `needs_sync` flag (text and source kept). Returns the song detail.",
        params: &[ID],
        example: None,
    },
    Route {
        verb: Verb::Post,
        path: "/library/songs/{id}/plays/reset",
        method: "library.reset_plays",
        summary: "Delete the song's play history (`play_count` back to 0). Returns the song.",
        params: &[ID],
        example: None,
    },
    Route {
        verb: Verb::Get,
        path: "/library/tags",
        method: "library.tags",
        summary: "Every tag in use with its song count.",
        params: &[],
        example: None,
    },
    Route {
        verb: Verb::Post,
        path: "/library/rescan",
        method: "library.rescan",
        summary: "Rescan the library folder; returns the scan report.",
        params: &[],
        example: None,
    },
    Route {
        verb: Verb::Get,
        path: "/settings",
        method: "settings.get",
        summary: "Daemon settings.",
        params: &[],
        example: None,
    },
    Route {
        verb: Verb::Put,
        path: "/settings",
        method: "settings.set",
        summary: "Change settings (only the given fields). A new library_path triggers a rescan.",
        params: &[
            p(
                "library_path",
                In::Body,
                Ty::Str,
                false,
                "Absolute path of the music folder.",
            ),
            p(
                "downloads_subdir",
                In::Body,
                Ty::Str,
                false,
                "Download folder, relative to library_path.",
            ),
            p("volume", In::Body, Ty::Int, false, "Volume, 0..=100."),
            p(
                "lyrics_auto_fetch",
                In::Body,
                Ty::Bool,
                false,
                "Look up lyrics on lrclib.net the first time a song without lyrics plays.",
            ),
            p(
                "output_device",
                In::Body,
                Ty::Str,
                false,
                "Output device id from /audio/devices, or null for the system default. Applied at once.",
            ),
            p(
                "agent_instruction",
                In::Body,
                Ty::Str,
                false,
                "Replaces the built-in agent workflow instructions in /llms.txt; empty restores the default.",
            ),
            p(
                "reserve_db",
                In::Body,
                Ty::Num,
                false,
                "EQ level reserve in dB, 0..=12 (default 6): everything plays this much quieter so EQ boosts keep a flat curve's loudness; 0 = off. Applied at once.",
            ),
            p(
                "providers",
                In::Body,
                Ty::ObjList,
                false,
                "Replaces every [[providers]] entry ({name, command, args?, auto_update?}). Saved to config.toml and applied at the next daemon start. 403 forbidden unless the daemon listens on a loopback address (providers_editable).",
            ),
        ],
        example: Some(r#"{"library_path": "/home/me/Music"}"#),
    },
    Route {
        verb: Verb::Get,
        path: "/audio/devices",
        method: "audio.devices",
        summary: "Available output devices and the requested and active outputs.",
        params: &[],
        example: None,
    },
    Route {
        verb: Verb::Post,
        path: "/audio/device",
        method: "audio.set_device",
        summary: "Switch the output device at once (track, position and pause are kept).",
        params: &[p(
            "id",
            In::Body,
            Ty::Str,
            false,
            "Device id from /audio/devices; null or omitted selects the system default.",
        )],
        example: Some(r#"{"id": "alsa:pipewire"}"#),
    },
    Route {
        verb: Verb::Get,
        path: "/daemon",
        method: "daemon.info",
        summary: "Daemon name (`yamp`), version and pid.",
        params: &[],
        example: None,
    },
    Route {
        verb: Verb::Post,
        path: "/daemon/shutdown",
        method: "daemon.shutdown",
        summary: "Stop the daemon (replies `{}`, then shuts down gracefully).",
        params: &[],
        example: None,
    },
    Route {
        verb: Verb::Get,
        path: "/providers",
        method: "providers.list",
        summary: "Download providers: name, whether each can work, version, message and the \
                  running or last failed update.",
        params: &[],
        example: None,
    },
    Route {
        verb: Verb::Get,
        path: "/providers/{name}/search",
        method: "providers.search",
        summary: "Search a provider. Returns tracks `{id, title, uploader, duration_ms, url}`; \
                  pass an `id` to `POST /downloads`.",
        params: &[
            p("name", In::Path, Ty::Str, true, "Provider name."),
            p("q", In::Query, Ty::Str, true, "Search text."),
            p(
                "limit",
                In::Query,
                Ty::Int,
                false,
                "Max results (default 10; the provider may cap it).",
            ),
        ],
        example: None,
    },
    Route {
        verb: Verb::Post,
        path: "/providers/{name}/update",
        method: "providers.update",
        summary: "Start the provider's self-update in the background (a running one is \
                  returned as is) and return the provider; watch `provider_changed` events \
                  or poll `GET /providers`. Updates can't be cancelled.",
        params: &[p("name", In::Path, Ty::Str, true, "Provider name.")],
        example: None,
    },
    Route {
        verb: Verb::Get,
        path: "/downloads",
        method: "downloads.list",
        summary: "Download jobs (queued, running and the last 100 finished), oldest first.",
        params: &[],
        example: None,
    },
    Route {
        verb: Verb::Post,
        path: "/downloads",
        method: "downloads.add",
        summary: "Queue a download (2 run at once). The file lands in the downloads folder and is \
                  added to the library; watch `download_*` events or poll `GET /downloads`. \
                  A track already queued, running, or done (file still present) returns that job.",
        params: &[
            p("provider", In::Body, Ty::Str, true, "Provider name."),
            p("id", In::Body, Ty::Str, true, "Track id from a search."),
            p(
                "enqueue",
                In::Body,
                Ty::Str,
                false,
                "`now`, `next` or `end`: add the song to the queue there once downloaded.",
            ),
        ],
        example: Some(r#"{"provider": "example", "id": "a1B2c3D4e5F", "enqueue": "next"}"#),
    },
    Route {
        verb: Verb::Get,
        path: "/eq",
        method: "eq.get",
        summary: "Equalizer state: switches, profiles, the active profile and the auto headroom.",
        params: &[],
        example: None,
    },
    Route {
        verb: Verb::Put,
        path: "/eq",
        method: "eq.set",
        summary: "Turn the EQ curve, the loudness contour or the genre presets on or off (only the given switches).",
        params: &[
            p("enabled", In::Body, Ty::Bool, false, "EQ curve on/off."),
            p(
                "loudness",
                In::Body,
                Ty::Bool,
                false,
                "Loudness contour (bass/treble boost as the volume goes down).",
            ),
            p(
                "genre_presets",
                In::Body,
                Ty::Bool,
                false,
                "Built-in genre presets for songs without a custom profile.",
            ),
        ],
        example: Some(r#"{"loudness": true}"#),
    },
    Route {
        verb: Verb::Post,
        path: "/eq/save",
        method: "eq.save",
        summary: "Create or replace a profile; ends a preview.",
        params: &[
            p(
                "target",
                In::Body,
                Ty::Object,
                true,
                "`{\"kind\": \"default\"}`, `{\"kind\": \"tag\", \"tag\": \"dance\"}` or `{\"kind\": \"song\", \"id\": 42}`.",
            ),
            p(
                "curve",
                In::Body,
                Ty::Object,
                true,
                "`{preamp_db, bands: [10 × {type: peaking|low_shelf|high_shelf, gain_db, q}]}`; \
                 bands at 31..16k Hz, gain and preamp -12..12 dB in 0.5 dB steps, q 0.3..8.",
            ),
        ],
        example: Some(
            r#"{"target": {"kind": "tag", "tag": "dance"}, "curve": {"preamp_db": 0, "bands": [{"type": "low_shelf", "gain_db": 4, "q": 0.7}, {"type": "peaking", "gain_db": 0, "q": 1.41}, {"type": "peaking", "gain_db": 0, "q": 1.41}, {"type": "peaking", "gain_db": 0, "q": 1.41}, {"type": "peaking", "gain_db": 0, "q": 1.41}, {"type": "peaking", "gain_db": 0, "q": 1.41}, {"type": "peaking", "gain_db": 0, "q": 1.41}, {"type": "peaking", "gain_db": 0, "q": 1.41}, {"type": "peaking", "gain_db": 0, "q": 1.41}, {"type": "peaking", "gain_db": 0, "q": 1.41}]}}"#,
        ),
    },
    Route {
        verb: Verb::Post,
        path: "/eq/delete",
        method: "eq.delete",
        summary: "Delete a tag or song profile (the default can't be deleted).",
        params: &[p(
            "target",
            In::Body,
            Ty::Object,
            true,
            "`{\"kind\": \"tag\", \"tag\": \"dance\"}` or `{\"kind\": \"song\", \"id\": 42}`.",
        )],
        example: Some(r#"{"target": {"kind": "tag", "tag": "dance"}}"#),
    },
    Route {
        verb: Verb::Post,
        path: "/eq/reorder",
        method: "eq.reorder",
        summary: "Set the tag profile priority (first match wins); list every tag profile once.",
        params: &[p(
            "tags",
            In::Body,
            Ty::StrList,
            true,
            "Every tag profile, highest priority first.",
        )],
        example: Some(r#"{"tags": ["dance", "rock"]}"#),
    },
    Route {
        verb: Verb::Get,
        path: "/recorder/sources",
        method: "recorder.sources",
        summary: "Recordable sources `{id, name, kind: loopback|input, default}`, loopback \
                  first. Loopback records what the computer plays.",
        params: &[],
        example: None,
    },
    Route {
        verb: Verb::Get,
        path: "/recorder",
        method: "recorder.status",
        summary: "Recorder status: `state` (idle|recording|paused), session, source, elapsed, \
                  limit, bytes, dropped frames; when idle, the last stopped session and why it \
                  stopped by itself (`message`).",
        params: &[],
        example: None,
    },
    Route {
        verb: Verb::Post,
        path: "/recorder/start",
        method: "recorder.start",
        summary: "Start recording into a new session (one at a time; max 4 h). Returns the \
                  status; watch `recorder_state` / `recorder_level` events.",
        params: &[p(
            "source",
            In::Body,
            Ty::Str,
            false,
            "Source id from /recorder/sources; default: the last used, else the loopback of \
             the default output.",
        )],
        example: Some(r#"{"source": "pulseaudio:alsa_output.pci.analog-stereo.monitor"}"#),
    },
    Route {
        verb: Verb::Post,
        path: "/recorder/pause",
        method: "recorder.pause",
        summary: "Pause the recording (the file keeps growing on resume, no marker).",
        params: &[],
        example: None,
    },
    Route {
        verb: Verb::Post,
        path: "/recorder/resume",
        method: "recorder.resume",
        summary: "Resume a paused recording.",
        params: &[],
        example: None,
    },
    Route {
        verb: Verb::Post,
        path: "/recorder/stop",
        method: "recorder.stop",
        summary: "Stop the recording; returns its session (one segment covering it all).",
        params: &[],
        example: None,
    },
    Route {
        verb: Verb::Get,
        path: "/recorder/sessions",
        method: "recorder.sessions",
        summary: "Recording sessions, unsaved first, then newest first.",
        params: &[],
        example: None,
    },
    Route {
        verb: Verb::Get,
        path: "/recorder/sessions/{id}",
        method: "recorder.session",
        summary: "One session: name, source, duration, format, segments and shared metadata.",
        params: &[p(
            "id",
            In::Path,
            Ty::Str,
            true,
            "Session id from `GET /recorder/sessions`.",
        )],
        example: None,
    },
    Route {
        verb: Verb::Put,
        path: "/recorder/sessions/{id}",
        method: "recorder.update",
        summary: "Change a stopped session's name, segments or shared metadata (only the given \
                  fields). Segments are sorted, inside the recording and must not overlap.",
        params: &[
            p(
                "id",
                In::Path,
                Ty::Str,
                true,
                "Session id from `GET /recorder/sessions`.",
            ),
            p("name", In::Body, Ty::Str, false, "Session name."),
            p(
                "segments",
                In::Body,
                Ty::ObjList,
                false,
                "`[{start_ms, end_ms, title?, overrides: {artist?, album?, album_artist?, \
                 year?, genre?, tags}}]`.",
            ),
            p(
                "shared",
                In::Body,
                Ty::Object,
                false,
                "Metadata for every segment: `{artist?, album?, album_artist?, year?, genre?, \
                 tags}`.",
            ),
        ],
        example: Some(
            r#"{"name": "Radio show", "segments": [{"start_ms": 1200, "end_ms": 185000, "title": "Intro", "overrides": {}}], "shared": {"artist": "DJ", "tags": ["radio"]}}"#,
        ),
    },
    Route {
        verb: Verb::Get,
        path: "/recorder/sessions/{id}/waveform",
        method: "recorder.waveform",
        summary: "Waveform: per bucket and channel, min and max on the u8 scale (0 = -1, \
                  128 = 0, 255 = +1). Works while recording (the live tail).",
        params: &[
            p(
                "id",
                In::Path,
                Ty::Str,
                true,
                "Session id from `GET /recorder/sessions`.",
            ),
            p(
                "from_ms",
                In::Query,
                Ty::Int,
                false,
                "Range start (default 0).",
            ),
            p(
                "to_ms",
                In::Query,
                Ty::Int,
                false,
                "Range end (default: the end).",
            ),
            p("buckets", In::Query, Ty::Int, true, "Buckets, 1..=4096."),
        ],
        example: None,
    },
    Route {
        verb: Verb::Get,
        path: "/recorder/sessions/{id}/gaps",
        method: "recorder.detect_gaps",
        summary: "Proposed segments `[{start_ms, end_ms}]`: the recording split in the middle \
                  of every quiet run, with silence trimmed at both ends. Apply them with \
                  `PUT /recorder/sessions/{id}`.",
        params: &[
            p(
                "id",
                In::Path,
                Ty::Str,
                true,
                "Session id from `GET /recorder/sessions`.",
            ),
            p(
                "threshold_db",
                In::Query,
                Ty::Num,
                false,
                "Quiet below this RMS level, -120..=0 dBFS (default -50).",
            ),
            p(
                "min_gap_ms",
                In::Query,
                Ty::Int,
                false,
                "Shortest quiet run that splits, 10..=600000 ms (default 1500).",
            ),
        ],
        example: None,
    },
    Route {
        verb: Verb::Post,
        path: "/recorder/sessions/{id}/preview",
        method: "recorder.preview",
        summary: "Play part of the recording through the player (volume and EQ apply). The \
                  queue track pauses and is reloaded paused at its position when the preview \
                  ends (at `to_ms`, on `POST /recorder/preview/stop`, or before any other \
                  player command). `recorder_preview {position_ms}` events drive the \
                  playhead (`null` at the end). Refused while recording.",
        params: &[
            p(
                "id",
                In::Path,
                Ty::Str,
                true,
                "Session id from `GET /recorder/sessions`.",
            ),
            p("from_ms", In::Body, Ty::Int, false, "Start (default 0)."),
            p("to_ms", In::Body, Ty::Int, false, "End (default: the end)."),
        ],
        example: None,
    },
    Route {
        verb: Verb::Post,
        path: "/recorder/preview/stop",
        method: "recorder.preview_stop",
        summary: "End the recorder preview; the queue track is reloaded paused.",
        params: &[],
        example: None,
    },
    Route {
        verb: Verb::Post,
        path: "/recorder/sessions/{id}/save",
        method: "recorder.save",
        summary: "Save every segment as a tagged FLAC in `<library>/<recorder.subdir>/<artist>/\
                  <album>/<NN> <title>.flac`, add them to the library with their yamp tags and \
                  mark the session saved. Runs in the background: `recorder_save_progress`, \
                  then `recorder_saved {id, song_ids, error?}`.",
        params: &[p(
            "id",
            In::Path,
            Ty::Str,
            true,
            "Session id from `GET /recorder/sessions`.",
        )],
        example: None,
    },
    Route {
        verb: Verb::Delete,
        path: "/recorder/sessions/{id}",
        method: "recorder.delete",
        summary: "Delete a session and its audio (not while it is being recorded).",
        params: &[p(
            "id",
            In::Path,
            Ty::Str,
            true,
            "Session id from `GET /recorder/sessions`.",
        )],
        example: None,
    },
];
