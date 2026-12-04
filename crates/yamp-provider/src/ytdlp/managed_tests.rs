use std::sync::{Arc, Mutex};

use axum::Router;
use axum::extract::{Path as UrlPath, State};
use axum::http::StatusCode;
use axum::routing::get;

use super::*;
use crate::Provider;

const ASSET: &str = "yt-dlp_linux";

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn sha(data: &[u8]) -> [u8; 32] {
    Sha256::digest(data).into()
}

/// A fake release: what the server publishes, and what it was asked for.
#[derive(Default)]
struct Release {
    binary: Vec<u8>,
    /// Overrides the manifest (default: the correct hash of `binary`).
    sums: Option<String>,
    binary_status: Option<StatusCode>,
    sums_status: Option<StatusCode>,
    requests: Vec<String>,
}

type Stub = Arc<Mutex<Release>>;

async fn serve(State(stub): State<Stub>, UrlPath(file): UrlPath<String>) -> (StatusCode, Vec<u8>) {
    let mut r = stub.lock().unwrap();
    r.requests.push(file.clone());
    if file == SUMS_FILE {
        if let Some(s) = r.sums_status {
            return (s, vec![]);
        }
        let sums = r.sums.clone().unwrap_or_else(|| {
            format!(
                "{}  yt-dlp\n{}  {ASSET}\n",
                hex(&sha(b"other")),
                hex(&sha(&r.binary))
            )
        });
        (StatusCode::OK, sums.into_bytes())
    } else if file == ASSET {
        (r.binary_status.unwrap_or(StatusCode::OK), r.binary.clone())
    } else {
        (StatusCode::NOT_FOUND, vec![])
    }
}

async fn setup(binary: &[u8]) -> (Stub, tempfile::TempDir, Updater) {
    let stub: Stub = Arc::new(Mutex::new(Release {
        binary: binary.to_vec(),
        ..Release::default()
    }));
    let app = Router::new()
        .route("/dl/{file}", get(serve))
        .with_state(stub.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let dir = tempfile::tempdir().unwrap();
    let dest = managed_path(dir.path(), Platform::Unix);
    let up = Updater::with_source(format!("http://{addr}/dl/"), ASSET, dest, Platform::Unix);
    (stub, dir, up)
}

fn bin_dir_entries(up: &Updater) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(up.dest().parent().unwrap())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

#[test]
fn asset_names() {
    let cases = [
        ("linux", "x86_64", false, Some("yt-dlp_linux")),
        ("linux", "aarch64", false, Some("yt-dlp_linux_aarch64")),
        ("linux", "arm", false, None),
        ("linux", "x86_64", true, Some("yt-dlp_musllinux")),
        ("linux", "riscv64", false, None),
        ("macos", "aarch64", false, Some("yt-dlp_macos")),
        ("macos", "x86_64", false, Some("yt-dlp_macos")),
        ("windows", "x86_64", false, Some("yt-dlp.exe")),
        ("windows", "aarch64", false, Some("yt-dlp_arm64.exe")),
        ("freebsd", "x86_64", false, None),
    ];
    for (os, arch, musl, want) in cases {
        assert_eq!(asset_name(os, arch, musl), want, "{os} {arch} musl={musl}");
    }
}

#[test]
fn sums_parsing() {
    let h = sha(b"x");
    let text = format!(
        "{}  yt-dlp_linux_aarch64\n\n{} *yt-dlp_linux\nbad line\n",
        hex(&sha(b"y")),
        hex(&h)
    );
    assert_eq!(parse_sums(&text, "yt-dlp_linux"), Some(h));
    assert_eq!(parse_sums(&text, "yt-dlp_linux_aarch64"), Some(sha(b"y")));
    assert_eq!(parse_sums(&text, "yt-dlp"), None);
    assert_eq!(parse_sums("abc  yt-dlp_linux", "yt-dlp_linux"), None);
    let upper = format!("{}  yt-dlp_linux", hex(&h).to_uppercase());
    assert_eq!(parse_sums(&upper, "yt-dlp_linux"), Some(h));
}

#[tokio::test]
async fn installs_then_up_to_date_then_updates() {
    let (stub, _dir, up) = setup(b"release-1").await;
    assert_eq!(up.ensure_latest().await, Ok(UpdateOutcome::Installed));
    assert_eq!(std::fs::read(up.dest()).unwrap(), b"release-1");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(up.dest()).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o755);
    }

    stub.lock().unwrap().requests.clear();
    assert_eq!(up.ensure_latest().await, Ok(UpdateOutcome::UpToDate));
    assert_eq!(
        stub.lock().unwrap().requests,
        [SUMS_FILE],
        "no binary fetch"
    );

    stub.lock().unwrap().binary = b"release-2".to_vec();
    assert_eq!(up.ensure_latest().await, Ok(UpdateOutcome::Updated));
    assert_eq!(std::fs::read(up.dest()).unwrap(), b"release-2");
    assert_eq!(bin_dir_entries(&up), ["yt-dlp"], "no temp files left");
}

#[tokio::test]
async fn failures_keep_the_previous_copy() {
    let (stub, _dir, up) = setup(b"good").await;
    up.ensure_latest().await.unwrap();
    stub.lock().unwrap().binary = b"new".to_vec();

    // Corrupted download: the manifest lists a different hash.
    stub.lock().unwrap().sums = Some(format!("{}  {ASSET}\n", hex(&sha(b"expected"))));
    let err = up.ensure_latest().await.unwrap_err();
    assert!(
        matches!(&err, Error::Failed(m) if m.contains("checksum mismatch")),
        "{err:?}"
    );

    // Asset missing from the manifest.
    stub.lock().unwrap().sums = Some(format!("{}  yt-dlp\n", hex(&sha(b"new"))));
    let err = up.ensure_latest().await.unwrap_err();
    assert!(
        matches!(&err, Error::Failed(m) if m.contains("not in SHA2-256SUMS")),
        "{err:?}"
    );

    // HTTP errors on the manifest and on the binary.
    stub.lock().unwrap().sums = None;
    stub.lock().unwrap().binary_status = Some(StatusCode::INTERNAL_SERVER_ERROR);
    let err = up.ensure_latest().await.unwrap_err();
    assert!(
        matches!(&err, Error::Failed(m) if m.contains("HTTP 500")),
        "{err:?}"
    );
    stub.lock().unwrap().sums_status = Some(StatusCode::NOT_FOUND);
    assert!(up.ensure_latest().await.is_err());

    assert_eq!(std::fs::read(up.dest()).unwrap(), b"good");
    assert_eq!(bin_dir_entries(&up), ["yt-dlp"], "no temp files left");
}

#[cfg(unix)]
#[tokio::test]
async fn failed_update_leaves_a_working_executable() {
    let script = b"#!/bin/sh\necho 2026.01.01\n";
    let (stub, _dir, up) = setup(script).await;
    up.ensure_latest().await.unwrap();
    stub.lock().unwrap().binary = b"#!/bin/sh\necho 2026.02.02\n".to_vec();
    stub.lock().unwrap().sums = Some(format!("{}  {ASSET}\n", hex(&sha(b"nope"))));
    assert!(up.ensure_latest().await.is_err());
    let p = super::super::YtDlp::detect_with(up.dest(), "/nonexistent/ffmpeg").await;
    assert_eq!(p.version().as_deref(), Some("2026.01.01"));
}

#[tokio::test]
async fn unreachable_server_is_an_error() {
    let dir = tempfile::tempdir().unwrap();
    let dest = managed_path(dir.path(), Platform::Unix);
    // Port 9 (discard) on loopback: nothing listens there.
    let up = Updater::with_source("http://127.0.0.1:9", ASSET, &dest, Platform::Unix);
    assert!(up.ensure_latest().await.is_err());
    assert!(!dest.exists());
}

#[tokio::test]
async fn windows_replace_moves_the_old_copy_aside() {
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("yt-dlp.exe");
    let tmp = dir.path().join("new.part");
    std::fs::write(&dest, "old").unwrap();
    std::fs::write(old_path(&dest), "stale").unwrap();
    std::fs::write(&tmp, "new").unwrap();
    replace(&tmp, &dest, Platform::Windows).await.unwrap();
    assert_eq!(std::fs::read_to_string(&dest).unwrap(), "new");
    assert!(!tmp.exists());
    assert!(!old_path(&dest).exists());
    assert_eq!(old_path(&dest), dir.path().join("yt-dlp.exe.old"));

    // First install: nothing to move aside.
    let fresh = dir.path().join("fresh.exe");
    std::fs::write(&tmp, "x").unwrap();
    replace(&tmp, &fresh, Platform::Windows).await.unwrap();
    assert_eq!(std::fs::read_to_string(&fresh).unwrap(), "x");
}

#[tokio::test]
async fn spawn_runs_in_background() {
    let (_stub, _dir, up) = setup(b"bg").await;
    let dest = up.dest().to_owned();
    let handle = up.spawn();
    assert_eq!(handle.await.unwrap(), Ok(UpdateOutcome::Installed));
    assert_eq!(std::fs::read(dest).unwrap(), b"bg");
}

/// Manual check against the real release:
/// `cargo test -p yamp-provider real_managed -- --ignored --nocapture`
#[tokio::test]
#[ignore = "needs network; downloads the real yt-dlp release"]
async fn real_managed_install() {
    let dir = tempfile::tempdir().unwrap();
    let up = Updater::new(dir.path()).expect("supported platform");
    assert_eq!(up.ensure_latest().await, Ok(UpdateOutcome::Installed));
    assert_eq!(up.ensure_latest().await, Ok(UpdateOutcome::UpToDate));
    let p = super::super::YtDlp::detect_with(up.dest(), "/nonexistent/ffmpeg").await;
    println!("{:?}", p.version());
    assert!(p.available());
}

/// A release server that publishes a 1000-byte asset but sends only its first 10 bytes,
/// then stalls with the connection open.
async fn stalling_server() -> String {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        loop {
            let (mut conn, _) = listener.accept().await.unwrap();
            tokio::spawn(async move {
                let mut req = Vec::new();
                let mut buf = [0; 1024];
                loop {
                    while !req.windows(4).any(|w| w == b"\r\n\r\n") {
                        match conn.read(&mut buf).await {
                            Ok(0) | Err(_) => return,
                            Ok(n) => req.extend_from_slice(&buf[..n]),
                        }
                    }
                    let head = String::from_utf8_lossy(&req).into_owned();
                    req.clear();
                    if head.contains(SUMS_FILE) {
                        let body = format!("{}  {ASSET}\n", hex(&sha(&[0; 1000])));
                        let resp = format!(
                            "HTTP/1.1 200 OK\r\ncontent-length: {}\r\n\r\n{body}",
                            body.len()
                        );
                        let _ = conn.write_all(resp.as_bytes()).await;
                    } else {
                        let _ = conn
                            .write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 1000\r\n\r\n")
                            .await;
                        let _ = conn.write_all(&[0; 10]).await;
                        std::future::pending::<()>().await;
                    }
                }
            });
        }
    });
    format!("http://{addr}/dl")
}

#[tokio::test]
async fn reports_progress_and_cancel_removes_the_partial_file() {
    let dir = tempfile::tempdir().unwrap();
    let dest = managed_path(dir.path(), Platform::Unix);
    let up = Updater::with_source(stalling_server().await, ASSET, &dest, Platform::Unix);
    let (tx, mut rx) = watch::channel(Progress::default());
    {
        let install = up.ensure_latest_with(&tx);
        tokio::pin!(install);
        tokio::select! {
            r = &mut install => panic!("finished: {r:?}"),
            p = rx.wait_for(|p| p.downloaded_bytes == Some(10)) => {
                let p = p.unwrap();
                assert_eq!(p.total_bytes, Some(1000));
                assert_eq!(p.percent, Some(1.0));
            }
        }
        assert_eq!(bin_dir_entries(&up).len(), 1, "the .part file exists");
    } // dropped = cancelled
    assert!(
        bin_dir_entries(&up).is_empty(),
        "{:?}",
        bin_dir_entries(&up)
    );
    assert!(!dest.exists());
}

#[tokio::test]
async fn completed_download_reports_full_progress() {
    let (_stub, _dir, up) = setup(b"0123456789").await;
    let (tx, rx) = watch::channel(Progress::default());
    up.ensure_latest_with(&tx).await.unwrap();
    let p = rx.borrow().clone();
    assert_eq!(p.downloaded_bytes, Some(10));
    assert_eq!(p.total_bytes, Some(10));
    assert_eq!(p.percent, Some(100.0));
    assert_eq!(bin_dir_entries(&up), ["yt-dlp"]);
}
