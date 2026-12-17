use std::fmt::Debug;

use super::*;

fn round_trip<R>(line: Line<R>, json: &str)
where
    R: Serialize + DeserializeOwned + PartialEq + Debug,
{
    assert_eq!(line.to_json(), json);
    assert_eq!(Line::<R>::parse(json), Some(line));
}

#[test]
fn info_round_trip() {
    round_trip(
        Line::Result(InfoResult {
            protocol: 1,
            version: Some("1.2".into()),
            available: false,
            message: Some("missing tool".into()),
        }),
        r#"{"type":"result","protocol":1,"version":"1.2","available":false,"message":"missing tool"}"#,
    );
    round_trip(
        Line::Result(InfoResult {
            protocol: 1,
            version: None,
            available: true,
            message: None,
        }),
        r#"{"type":"result","protocol":1,"available":true}"#,
    );
}

#[test]
fn search_round_trip() {
    round_trip(
        Line::Result(SearchResult {
            tracks: vec![
                Track {
                    id: "a/b.mp3".into(),
                    title: "B".into(),
                    artist: Some("A".into()),
                    duration_ms: Some(1000),
                    url: Some("file:///x".into()),
                },
                Track {
                    id: "c".into(),
                    title: "C".into(),
                    artist: None,
                    duration_ms: None,
                    url: None,
                },
            ],
        }),
        r#"{"type":"result","tracks":[{"id":"a/b.mp3","title":"B","artist":"A","duration_ms":1000,"url":"file:///x"},{"id":"c","title":"C"}]}"#,
    );
}

#[test]
fn download_round_trip() {
    round_trip(
        Line::Result(DownloadResult {
            path: "/w/x.m4a".into(),
            meta: Some(Meta {
                title: "T".into(),
                artist: Some("A".into()),
                album: Some("L".into()),
                year: Some(2004),
            }),
        }),
        r#"{"type":"result","path":"/w/x.m4a","meta":{"title":"T","artist":"A","album":"L","year":2004}}"#,
    );
    round_trip(
        Line::Result(DownloadResult {
            path: "x".into(),
            meta: None,
        }),
        r#"{"type":"result","path":"x"}"#,
    );
}

#[test]
fn update_round_trip() {
    round_trip(
        Line::Result(UpdateResult {
            updated: true,
            version: Some("2".into()),
        }),
        r#"{"type":"result","updated":true,"version":"2"}"#,
    );
}

#[test]
fn progress_and_error_round_trip() {
    round_trip::<UpdateResult>(
        Line::Progress(Progress {
            percent: Some(50.0),
            downloaded_bytes: Some(5),
            total_bytes: Some(10),
            speed_bps: Some(1),
            eta_secs: Some(5),
        }),
        r#"{"type":"progress","percent":50.0,"downloaded_bytes":5,"total_bytes":10,"speed_bps":1,"eta_secs":5}"#,
    );
    round_trip::<UpdateResult>(
        Line::Progress(Progress::default()),
        r#"{"type":"progress"}"#,
    );
    round_trip::<SearchResult>(
        Line::Error {
            message: "boom".into(),
        },
        r#"{"type":"error","message":"boom"}"#,
    );
}

#[test]
fn parse_rejects_bad_lines() {
    assert_eq!(Line::<UpdateResult>::parse("not json"), None);
    assert_eq!(Line::<UpdateResult>::parse(r#"{"type":"other"}"#), None);
    assert_eq!(Line::<UpdateResult>::parse(r#"{"type":"result"}"#), None);
    assert_eq!(Line::<UpdateResult>::parse(r#"{"updated":true}"#), None);
    // Unknown fields are ignored (forward compatible).
    assert_eq!(
        Line::<UpdateResult>::parse(r#" {"type":"result","updated":false,"extra":1} "#),
        Some(Line::Result(UpdateResult {
            updated: false,
            version: None
        }))
    );
}
