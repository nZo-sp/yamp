use std::net::SocketAddr;

use anyhow::{Context, Result, ensure};
use reqwest::{Client, Method, RequestBuilder, Url};
use rmcp::model::{Tool, ToolAnnotations};
use serde_json::{Map, Value, json};
use yampd::api_routes::{In, ROUTES, Route, Verb};

const EXPOSED: &[&str] = &[
    "status",
    "player.play",
    "player.play_songs",
    "player.pause",
    "player.stop",
    "player.next",
    "player.prev",
    "player.seek",
    "player.volume",
    "player.loop",
    "player.jump",
    "queue.get",
    "queue.add",
    "queue.clear",
    "queue.remove",
    "queue.move",
    "queue.shuffle",
    "library.songs",
    "library.song",
    "library.tags",
    "library.set_tags",
    "library.fetch_lyrics",
    "playlists.list",
    "playlists.get",
    "playlists.open",
    "playlists.append",
    "playlists.save",
    "playlists.rename",
    "providers.list",
    "providers.search",
    "downloads.list",
    "downloads.add",
];

pub fn exposed() -> impl Iterator<Item = &'static Route> {
    ROUTES.iter().filter(|route| {
        EXPOSED.contains(&route.method)
            && (route.method != "queue.remove" || route.verb == Verb::Post)
    })
}

pub fn name(route: &Route) -> String {
    route.method.replace('.', "_")
}

pub fn tool(route: &Route) -> Tool {
    let properties: Map<String, Value> = route
        .params
        .iter()
        .map(|param| {
            let mut schema = param.ty.schema();
            schema["description"] = json!(param.doc);
            (param.name.to_owned(), schema)
        })
        .collect();
    let required: Vec<_> = route
        .params
        .iter()
        .filter(|p| p.required)
        .map(|p| p.name)
        .collect();
    let schema = json!({"type": "object", "properties": properties, "required": required,
                        "additionalProperties": false});
    Tool::new(
        name(route),
        route.summary,
        schema.as_object().unwrap().clone(),
    )
    .with_annotations(
        ToolAnnotations::new()
            .read_only(route.verb == Verb::Get)
            .open_world(matches!(
                route.method,
                "providers.search" | "downloads.add" | "library.fetch_lyrics"
            )),
    )
}

pub fn validate(route: &Route, args: &Map<String, Value>) -> Result<()> {
    for arg in args.keys() {
        ensure!(
            route.params.iter().any(|param| param.name == arg),
            "unknown argument {arg}"
        );
    }
    for param in route.params {
        if param.required {
            ensure!(
                args.get(param.name).is_some_and(|v| !v.is_null()),
                "missing argument {}",
                param.name
            );
        }
    }
    yamp_proto::Method::from_parts(route.method, Value::Object(args.clone()))?;
    Ok(())
}

pub fn request(
    http: &Client,
    addr: SocketAddr,
    route: &Route,
    args: &Map<String, Value>,
) -> Result<RequestBuilder> {
    let mut url = Url::parse(&format!("http://{addr}/"))?;
    {
        let mut segments = url
            .path_segments_mut()
            .expect("HTTP URL accepts path segments");
        for segment in route.path.trim_start_matches('/').split('/') {
            if let Some(key) = segment
                .strip_prefix('{')
                .and_then(|part| part.strip_suffix('}'))
            {
                let value = scalar(
                    args.get(key)
                        .with_context(|| format!("missing path parameter {key}"))?,
                );
                ensure!(
                    !matches!(value.as_str(), "" | "." | ".."),
                    "invalid path parameter {key}"
                );
                segments.push(&value);
            } else {
                segments.push(segment);
            }
        }
    }
    let mut body = Map::new();
    for param in route.params {
        let Some(value) = args.get(param.name).filter(|v| !v.is_null()) else {
            continue;
        };
        match param.loc {
            In::Path => {}
            In::Query => {
                url.query_pairs_mut()
                    .append_pair(param.name, &scalar(value));
            }
            In::Body => {
                body.insert(param.name.into(), value.clone());
            }
        }
    }
    let method = Method::from_bytes(route.verb.as_str().as_bytes())?;
    let request = http.request(method, url);
    Ok(if body.is_empty() {
        request
    } else {
        request.json(&body)
    })
}

fn scalar(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Array(values) => values.iter().map(scalar).collect::<Vec<_>>().join(","),
        _ => value.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allowlist_resolves_to_unique_tools() {
        let tools: std::collections::BTreeSet<_> = exposed().map(name).collect();
        assert_eq!(tools.len(), EXPOSED.len());
        assert_eq!(tools.len(), exposed().count());
    }

    #[test]
    fn separates_and_encodes_request_arguments() {
        let route = exposed().find(|r| r.method == "providers.search").unwrap();
        let args = json!({"name":"test", "q":"rock | a&b", "limit":2});
        let args = args.as_object().unwrap();
        validate(route, args).unwrap();
        let request = request(
            &Client::new(),
            "127.0.0.1:7373".parse().unwrap(),
            route,
            args,
        )
        .unwrap()
        .build()
        .unwrap();
        assert_eq!(request.url().path(), "/providers/test/search");
        assert_eq!(request.url().query(), Some("q=rock+%7C+a%26b&limit=2"));
    }
}
