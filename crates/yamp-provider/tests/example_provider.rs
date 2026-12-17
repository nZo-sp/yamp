//! Runs the `yamp-provider-example` bin and checks its output against the contract.

use std::path::Path;
use std::process::{Command, Stdio};

use serde::de::DeserializeOwned;
use yamp_provider::contract::{
    DownloadResult, InfoResult, Line, PROTOCOL, SearchResult, UpdateResult,
};

const BIN: &str = env!("CARGO_BIN_EXE_yamp-provider-example");

struct Run {
    code: Option<i32>,
    stdout: String,
}

/// Runs the bin with stdin held open (closing it means "abort").
fn run(dir: Option<&Path>, args: &[&str], fault: Option<&str>) -> Run {
    let mut cmd = Command::new(BIN);
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .env_remove("YAMP_EXAMPLE_DIR");
    if let Some(dir) = dir {
        cmd.arg("--dir").arg(dir);
    }
    if let Some(fault) = fault {
        cmd.args(["--fault", fault]);
    }
    cmd.args(args);
    let mut child = cmd.spawn().unwrap();
    let stdin = child.stdin.take();
    let out = child.wait_with_output().unwrap();
    drop(stdin);
    Run {
        code: out.status.code(),
        stdout: String::from_utf8(out.stdout).unwrap(),
    }
}

/// The parsed lines; panics on a line that isn't valid.
fn lines<R: DeserializeOwned>(out: &str) -> Vec<Line<R>> {
    out.lines()
        .map(|l| Line::parse(l).unwrap_or_else(|| panic!("bad line: {l}")))
        .collect()
}

fn result<R: DeserializeOwned>(run: &Run) -> R {
    assert_eq!(run.code, Some(0), "{}", run.stdout);
    match lines(&run.stdout).pop() {
        Some(Line::Result(r)) => r,
        other => panic!("no result: {}", other.is_some()),
    }
}

fn library() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("sub")).unwrap();
    std::fs::write(dir.path().join("Artist - Song One.mp3"), vec![1u8; 200_000]).unwrap();
    std::fs::write(dir.path().join("sub/Other Song.ogg"), b"x").unwrap();
    std::fs::write(dir.path().join(".hidden song.mp3"), b"x").unwrap();
    dir
}

#[test]
fn info_reports_availability() {
    let lib = library();
    let info: InfoResult = result(&run(Some(lib.path()), &["info"], None));
    assert_eq!(info.protocol, PROTOCOL);
    assert!(info.available);
    assert!(info.version.is_some());

    let info: InfoResult = result(&run(None, &["info"], None));
    assert!(!info.available);
    assert!(info.message.unwrap().contains("--dir"));

    // The env var works too.
    let out = Command::new(BIN)
        .arg("info")
        .env("YAMP_EXAMPLE_DIR", lib.path())
        .output()
        .unwrap();
    let info: InfoResult = result(&Run {
        code: out.status.code(),
        stdout: String::from_utf8(out.stdout).unwrap(),
    });
    assert!(info.available);

    let info: InfoResult = result(&run(Some(lib.path()), &["info"], Some("protocol")));
    assert_eq!(info.protocol, 2);
}

#[test]
fn search_matches_file_names() {
    let lib = library();
    let found: SearchResult = result(&run(
        Some(lib.path()),
        &["search", "--limit", "10", "--", "SONG"],
        None,
    ));
    let ids: Vec<_> = found.tracks.iter().map(|t| t.id.as_str()).collect();
    assert_eq!(ids, ["Artist - Song One.mp3", "sub/Other Song.ogg"]);
    assert_eq!(found.tracks[0].title, "Song One");
    assert_eq!(found.tracks[0].artist.as_deref(), Some("Artist"));
    assert_eq!(found.tracks[1].artist, None);

    let found: SearchResult = result(&run(
        Some(lib.path()),
        &["search", "--limit", "1", "--", "song"],
        None,
    ));
    assert_eq!(found.tracks.len(), 1);
    let found: SearchResult = result(&run(
        Some(lib.path()),
        &["search", "--limit", "5", "--", "other song"],
        None,
    ));
    assert_eq!(found.tracks.len(), 1);
}

#[test]
fn download_copies_with_progress() {
    let lib = library();
    let work = tempfile::tempdir().unwrap();
    let work_arg = work.path().to_str().unwrap();
    let out = run(
        Some(lib.path()),
        &[
            "download",
            "--work-dir",
            work_arg,
            "--",
            "Artist - Song One.mp3",
        ],
        None,
    );
    let all = lines::<DownloadResult>(&out.stdout);
    assert!(all.len() >= 2, "progress lines expected");
    assert!(matches!(&all[all.len() - 2], Line::Progress(p) if p.percent == Some(100.0)));
    let done: DownloadResult = result(&out);
    assert_eq!(done.path, work.path().join("Artist - Song One.mp3"));
    assert_eq!(std::fs::read(&done.path).unwrap().len(), 200_000);
    let meta = done.meta.unwrap();
    assert_eq!(
        (meta.title.as_str(), meta.artist.as_deref()),
        ("Song One", Some("Artist"))
    );

    for bad in ["../x", "/etc/passwd", ""] {
        let out = run(
            Some(lib.path()),
            &["download", "--work-dir", work_arg, "--", bad],
            None,
        );
        assert_eq!(out.code, Some(1));
        assert!(matches!(
            lines::<DownloadResult>(&out.stdout)[..],
            [Line::Error { .. }]
        ));
    }
}

#[test]
fn update_is_a_no_op() {
    let up: UpdateResult = result(&run(None, &["update"], None));
    assert!(!up.updated);
}

#[test]
fn faults() {
    let out = run(None, &["update"], Some("error"));
    assert_eq!(out.code, Some(1));
    assert_eq!(
        lines::<UpdateResult>(&out.stdout),
        [Line::Error {
            message: "simulated failure".into()
        }]
    );
    assert_eq!(run(None, &["update"], Some("exit")).code, Some(3));
    let out = run(None, &["update"], Some("noresult"));
    assert_eq!((out.code, out.stdout.as_str()), (Some(0), ""));
    let out = run(None, &["update"], Some("garbage"));
    assert!(out.stdout.starts_with("this is not json\n"));
}
