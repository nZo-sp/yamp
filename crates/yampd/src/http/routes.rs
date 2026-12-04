//! The REST route table: one entry per endpoint, mapped onto a [`yamp_proto::Method`] name.
//! The router, the Markdown index and the OpenAPI document are all built from [`ROUTES`].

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
    Bool,
    Str,
    IntList,
    StrList,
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
                "`default` (artist, album, title), `recent` (last played first) or `most_played`.",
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
        summary: "Hard-delete a song's file and library row.",
        params: &[ID],
        example: None,
    },
    Route {
        verb: Verb::Post,
        path: "/library/songs/delete",
        method: "library.delete_songs",
        summary: "Best-effort hard-delete of songs; returns deleted ids and per-id failures.",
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
                "Preferred output device name, or null for the system default.",
            ),
            p(
                "agent_instruction",
                In::Body,
                Ty::Str,
                false,
                "Replaces the built-in agent workflow instructions in /llms.txt; empty restores the default.",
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
        summary: "Select an output device, or pass null to use the system default.",
        params: &[p(
            "name",
            In::Body,
            Ty::Str,
            false,
            "Output device name; null or omitted selects the system default.",
        )],
        example: Some(r#"{"name": "USB DAC"}"#),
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
        summary: "Download providers and whether each can work (e.g. `yt-dlp` installed).",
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
            p(
                "name",
                In::Path,
                Ty::Str,
                true,
                "Provider name, e.g. `ytdlp`.",
            ),
            p("q", In::Query, Ty::Str, true, "Search text."),
            p(
                "limit",
                In::Query,
                Ty::Int,
                false,
                "Max results (default 10; yt-dlp allows up to 50).",
            ),
        ],
        example: None,
    },
    Route {
        verb: Verb::Post,
        path: "/providers/{name}/install",
        method: "providers.install",
        summary: "Install a missing dependency the provider lists in `installable` (yt-dlp: \
                  `ytdlp`, the managed yt-dlp release, or `ffmpeg`, from yt-dlp's FFmpeg \
                  builds; both into the data folder). Runs in the background and returns the \
                  provider; watch `provider_changed` events or poll `GET /providers`.",
        params: &[
            p(
                "name",
                In::Path,
                Ty::Str,
                true,
                "Provider name, e.g. `ytdlp`.",
            ),
            p(
                "component",
                In::Body,
                Ty::Str,
                true,
                "What to install: `ytdlp` or `ffmpeg` (see `installable`).",
            ),
        ],
        example: Some(r#"{"component": "ffmpeg"}"#),
    },
    Route {
        verb: Verb::Delete,
        path: "/providers/{name}/install",
        method: "providers.install_cancel",
        summary: "Cancel the provider's running install (partial files are removed).",
        params: &[p(
            "name",
            In::Path,
            Ty::Str,
            true,
            "Provider name, e.g. `ytdlp`.",
        )],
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
        example: Some(r#"{"provider": "ytdlp", "id": "dQw4w9WgXcQ", "enqueue": "next"}"#),
    },
];
