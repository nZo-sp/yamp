//! Agent discoverability (D7): `GET /` and `/llms.txt` (Markdown) and `GET /openapi.json`
//! (OpenAPI 3.0), both generated from [`ROUTES`].

use std::fmt::Write;

use serde_json::{Map, Value, json};
use yamp_proto::METHOD_NAMES;

use super::routes::{In, Param, ROUTES, Route, Ty};

/// The Markdown index for `base` (e.g. `http://127.0.0.1:7373`).
pub fn markdown(base: &str, agent_instruction: &str) -> String {
    let mut md = String::new();
    let w = &mut md;
    let _ = writeln!(
        w,
        "# yamp\n\n\
         > yampd is a local music player daemon. Control playback, the queue, song tags and \
         lyrics, and download music through the configured providers (`GET /providers`), \
         over plain HTTP on this machine. No authentication.\n\n\
         Base URL: {base}\n\n\
         - Requests and responses are JSON. Bodies are optional where every field is optional.\n\
         - Errors: HTTP 4xx/5xx with `{{\"error\": {{\"code\": \"...\", \"message\": \"...\"}}}}`. \
         Codes: `invalid_request`, `invalid_params`, `unknown_method`, `not_found`, `no_match`, \
         `empty_library`, `forbidden`, `unavailable`, `provider_failed` (502), `internal`.\n\
         - Tag expressions: `,` = AND, `|` = OR, and OR binds tighter: `rock|metal,live` = \
          (rock OR metal) AND live. Tags are trimmed and lowercased.\n\
          - Player commands return the new status; queue commands return the queue.\n\
         - OpenAPI 3 document: {base}/openapi.json\n"
    );
    let instruction = if agent_instruction.trim().is_empty() {
        "## Agent download rules (MANDATORY)\n\n\
         These rules are required, not suggestions. Follow every one of them on every \
         download. A download is not finished until its song is tagged and its lyrics \
         lookup has run.\n\n\
         1. **Tag every downloaded song.** When `download_finished` gives the song's library \
         `id` (or the job is `done` in `GET /downloads`), add every tag that applies with \
         `POST /library/songs/{{id}}/tags/{{tag}}`: genre, language, mood or vibe, decade or \
         year, and any category the user asked for. Never skip this step.\n\
         2. **Tags are bare words, with no prefix.** Write `alt-rock`, `italian`, `chill`, `90s`. \
         Never write `genre:alt-rock`, `language:italian`, `#italian` or `mood:chill`. Use \
         lowercase, and join words with `-` (`hip-hop`, `alt-rock`, `lo-fi`). Before you add a \
         tag, check `GET /library/tags` and reuse a tag that already exists \
         (for example `alt-rock`, not a new `alternative-rock`).\n\
         3. **Fetch lyrics for every downloaded song.** Call \
         `POST /library/songs/{{id}}/lyrics/fetch` once the song is in the library. It stores \
         timed (LRC) lyrics when they exist and plain lyrics otherwise. A `not_found` or \
         `instrumental` result is fine; do not write lyrics yourself.\n\
         4. **The one-hour minimum applies only to a requested genre or mood.** It applies \
         when the user asks for music of a specific genre or mood (for example \"play some \
         italian alt-rock\") without naming exact songs. Then first list the matching songs \
         with `GET /library/songs?tags=...` (use `limit` and `offset` to get every page) and add up \
         their `duration_ms`; a missing duration counts as zero. If the total is less than \
         3,600,000 ms (one hour), search a provider and download enough new songs to reach one \
         hour, following rules 1 to 3 for each one. If the user asks for specific songs, \
         artists or albums, download only those."
    } else {
        agent_instruction
    };
    let _ = writeln!(w, "{instruction}\n");
    let mut section = "";
    for r in ROUTES {
        let s = title(section_of(r));
        if s != section {
            section = s;
            let _ = writeln!(w, "## {s}\n");
        }
        let _ = writeln!(w, "### `{} {}`\n\n{}\n", r.verb.as_str(), r.path, r.summary);
        if !r.params.is_empty() {
            for p in r.params {
                let req = if p.required { "required" } else { "optional" };
                let _ = writeln!(
                    w,
                    "- `{}` ({}, {}, {}): {}",
                    p.name,
                    loc_name(p.loc),
                    ty_name(p.ty),
                    req,
                    p.doc
                );
            }
            let _ = writeln!(w);
        }
        let _ = writeln!(w, "```sh\n{}\n```\n", curl(base, r));
    }
    let ws = base.replacen("http", "ws", 1);
    let _ = writeln!(
        w,
        "## WebSocket\n\n\
         `{ws}/ws` gives realtime state. On connect the server sends a `snapshot` event \
         (full status and queue), then every event as `{{\"event\": \"<name>\", \"data\": {{...}}}}`: \
         `snapshot`, `status_changed`, `track_changed`, `position` (every 500 ms while playing), \
         `queue_changed`, `volume_changed`, `loop_changed`, `library_changed`, `song_updated`, \
         `download_progress` (a job), `download_finished` (`{{job, song}}`, after the library \
         rescan), `download_failed` (a job), `error`. A client that falls behind gets a new `snapshot`.\n\n\
         Requests: `{{\"id\": 1, \"method\": \"player.play\", \"params\": {{...}}}}` → \
         `{{\"id\": 1, \"result\": ...}}` or `{{\"id\": 1, \"error\": {{...}}}}`. Responses may \
         arrive out of order. Params are the same fields as the HTTP path, query and body \
         params. Methods (one per endpoint above):\n"
    );
    for name in METHOD_NAMES {
        let routes: Vec<String> = ROUTES
            .iter()
            .filter(|r| r.method == *name)
            .map(|r| format!("`{} {}`", r.verb.as_str(), r.path))
            .collect();
        let _ = if routes.is_empty() {
            writeln!(w, "- `{name}`")
        } else {
            writeln!(w, "- `{name}`: {}", routes.join(" or "))
        };
    }
    let _ = writeln!(
        w,
        "\nWebSocket only:\n\n\
         - `spectrum.subscribe` `{{\"fps\": 0..={max}}}`: while playing, this connection gets \
         `spectrum` events `{{\"bands\": [{bands} × 0..=255], \"peaks\": [left, right]}}` \
         (levels over -70..0 dBFS, bands log-spaced 40 Hz–16 kHz, peaks the channels' sample \
         peaks) at `fps` per second; `0` turns them off. Other clients get none.",
        max = yamp_proto::SPECTRUM_MAX_FPS,
        bands = yamp_proto::SPECTRUM_BANDS,
    );
    md
}

/// The OpenAPI 3.0 document for `base`.
pub fn openapi(base: &str) -> Value {
    let mut paths = Map::new();
    for r in ROUTES {
        let entry = paths
            .entry(r.path)
            .or_insert_with(|| Value::Object(Map::new()));
        entry[r.verb.as_str().to_lowercase()] = operation(r);
    }
    json!({
        "openapi": "3.0.3",
        "info": {
            "title": "yampd",
            "version": env!("CARGO_PKG_VERSION"),
            "description": "Local music player daemon. Tag expressions: `,` = AND, `|` = OR \
                            (binds tighter). The WebSocket at /ws carries the same methods \
                            (see x-ws-method) plus realtime events; see /llms.txt.",
        },
        "servers": [{"url": base}],
        "externalDocs": {"url": format!("{base}/llms.txt")},
        "paths": paths,
        "components": {"schemas": {"Error": {
            "type": "object",
            "required": ["error"],
            "properties": {"error": {
                "type": "object",
                "required": ["code", "message"],
                "properties": {
                    "code": {"type": "string"},
                    "message": {"type": "string"},
                },
            }},
        }}},
    })
}

fn operation(r: &Route) -> Value {
    let parameters: Vec<Value> = r
        .params
        .iter()
        .filter(|p| p.loc != In::Body)
        .map(|p| {
            json!({
                "name": p.name,
                "in": loc_name(p.loc),
                "required": p.required,
                "description": p.doc,
                "schema": schema(p.ty),
            })
        })
        .collect();
    let mut op = json!({
        "operationId": r.method.replace('.', "_"),
        "summary": r.summary,
        "x-ws-method": r.method,
        "parameters": parameters,
        "responses": {
            "200": {
                "description": "Success",
                "content": {"application/json": {"schema": {}}},
            },
            "default": {
                "description": "Error",
                "content": {"application/json": {"schema": {"$ref": "#/components/schemas/Error"}}},
            },
        },
    });
    let body: Vec<&Param> = r.params.iter().filter(|p| p.loc == In::Body).collect();
    if !body.is_empty() {
        let properties: Map<String, Value> = body
            .iter()
            .map(|p| {
                let mut s = schema(p.ty);
                s["description"] = p.doc.into();
                (p.name.to_owned(), s)
            })
            .collect();
        let required: Vec<&str> = body.iter().filter(|p| p.required).map(|p| p.name).collect();
        let mut schema = json!({"type": "object", "properties": properties});
        if !required.is_empty() {
            schema["required"] = json!(required);
        }
        let mut content = json!({"schema": schema});
        if let Some(ex) = r
            .example
            .and_then(|e| serde_json::from_str::<Value>(e).ok())
        {
            content["example"] = ex;
        }
        op["requestBody"] = json!({
            "required": !required.is_empty(),
            "content": {"application/json": content},
        });
    }
    op
}

fn schema(ty: Ty) -> Value {
    match ty {
        Ty::Int => json!({"type": "integer"}),
        Ty::Num => json!({"type": "number"}),
        Ty::Bool => json!({"type": "boolean"}),
        Ty::Str => json!({"type": "string"}),
        Ty::IntList => json!({"type": "array", "items": {"type": "integer"}}),
        Ty::StrList => json!({"type": "array", "items": {"type": "string"}}),
        Ty::Object => json!({"type": "object"}),
        Ty::ObjList => json!({"type": "array", "items": {"type": "object"}}),
    }
}

fn curl(base: &str, r: &Route) -> String {
    let path = r
        .path
        .replace("{id}", "1")
        .replace("{tag}", "rock")
        .replace("{name}", "example");
    let mut cmd = String::from("curl -s");
    if r.verb.as_str() != "GET" {
        let _ = write!(cmd, " -X {}", r.verb.as_str());
    }
    let query: Vec<String> = r
        .params
        .iter()
        .filter(|p| p.loc == In::Query)
        .map(|p| match (p.name, p.ty) {
            ("tags", _) => "tags=rock".to_owned(),
            ("sort", _) => "sort=recent".to_owned(),
            (name, Ty::Bool) => format!("{name}=false"),
            (name, Ty::Int) => format!("{name}=10"),
            (name, _) => format!("{name}=love"),
        })
        .collect();
    let _ = write!(cmd, " '{base}{path}");
    if !query.is_empty() {
        let _ = write!(cmd, "?{}", query.join("&"));
    }
    cmd.push('\'');
    if let Some(ex) = r.example {
        let _ = write!(cmd, " -d '{ex}'");
    }
    cmd
}

/// `/library/songs/{id}` → `library`.
fn section_of(r: &Route) -> &'static str {
    r.path
        .trim_start_matches('/')
        .split('/')
        .next()
        .unwrap_or("")
}

fn title(section: &'static str) -> &'static str {
    match section {
        "status" | "player" => "Player",
        "queue" => "Queue",
        "library" => "Library",
        "settings" => "Settings",
        "providers" | "downloads" => "Downloads",
        "eq" => "Equalizer",
        "recorder" => "Recorder",
        other => other,
    }
}

fn loc_name(l: In) -> &'static str {
    match l {
        In::Path => "path",
        In::Query => "query",
        In::Body => "body",
    }
}

fn ty_name(t: Ty) -> &'static str {
    match t {
        Ty::Int => "integer",
        Ty::Num => "number",
        Ty::Bool => "boolean",
        Ty::Str => "string",
        Ty::IntList => "integer[]",
        Ty::StrList => "string[]",
        Ty::Object => "object",
        Ty::ObjList => "object[]",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASE: &str = "http://127.0.0.1:7373";

    #[test]
    fn every_route_is_in_both_documents() {
        let md = markdown(BASE, "");
        let api = openapi(BASE);
        for t in [
            "Player",
            "Queue",
            "Library",
            "Settings",
            "Downloads",
            "Recorder",
            "WebSocket",
        ] {
            assert_eq!(md.matches(&format!("\n## {t}\n")).count(), 1, "## {t}");
        }
        assert!(md.contains("## Agent download rules (MANDATORY)"));
        assert!(md.contains("3,600,000 ms"));
        assert!(md.contains("`alt-rock`, `italian`"));
        assert!(md.contains("POST /library/songs/{id}/lyrics/fetch"));
        for r in ROUTES {
            let head = format!("### `{} {}`", r.verb.as_str(), r.path);
            assert!(md.contains(&head), "markdown lacks {head}");
            assert!(md.contains(&format!("- `{}`:", r.method)), "{}", r.method);
            let op = &api["paths"][r.path][r.verb.as_str().to_lowercase()];
            assert_eq!(op["x-ws-method"], r.method, "openapi lacks {}", r.path);
            // Every `{param}` in the path is declared as a path parameter.
            for seg in r.path.split('/').filter(|s| s.starts_with('{')) {
                let name = seg.trim_matches(['{', '}']);
                let declared = op["parameters"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|p| p["name"] == name && p["in"] == "path");
                assert!(declared, "{} {name}", r.path);
            }
        }
        // Every method has a route.
        for name in METHOD_NAMES {
            let routed = ROUTES.iter().any(|r| r.method == *name);
            assert_eq!(routed, !yamp_proto::Method::ws_only(name), "{name}");
        }
        assert!(md.contains("- `spectrum.subscribe` `{\"fps\""));
    }

    #[test]
    fn custom_instruction_replaces_the_default_and_openapi_links_to_it() {
        let md = markdown(BASE, "Follow the user's exact playlist order.");
        assert!(md.contains("Follow the user's exact playlist order."));
        assert!(!md.contains("## Agent download rules"));
        let api = openapi(BASE);
        assert_eq!(api["externalDocs"]["url"], format!("{BASE}/llms.txt"));
    }

    #[test]
    fn examples_are_valid_json_objects() {
        for r in ROUTES {
            if let Some(ex) = r.example {
                let v: Value = serde_json::from_str(ex).unwrap_or_else(|e| panic!("{ex}: {e}"));
                assert!(v.is_object());
                for k in v.as_object().unwrap().keys() {
                    assert!(
                        r.params.iter().any(|p| p.loc == In::Body && p.name == k),
                        "{}: example field {k} is not a body param",
                        r.path
                    );
                }
            }
        }
    }

    #[test]
    fn curl_examples() {
        let seek = ROUTES.iter().find(|r| r.method == "player.seek").unwrap();
        assert_eq!(
            curl(BASE, seek),
            r#"curl -s -X POST 'http://127.0.0.1:7373/player/seek' -d '{"position_ms": 60000}'"#
        );
        let song = ROUTES.iter().find(|r| r.method == "library.song").unwrap();
        assert_eq!(
            curl(BASE, song),
            "curl -s 'http://127.0.0.1:7373/library/songs/1'"
        );
        let songs = ROUTES.iter().find(|r| r.method == "library.songs").unwrap();
        assert_eq!(
            curl(BASE, songs),
            "curl -s 'http://127.0.0.1:7373/library/songs?q=love&tags=rock&sort=recent&played=false&limit=10&offset=10'"
        );
        let search = ROUTES
            .iter()
            .find(|r| r.method == "providers.search")
            .unwrap();
        assert_eq!(
            curl(BASE, search),
            "curl -s 'http://127.0.0.1:7373/providers/example/search?q=love&limit=10'"
        );
    }
}
