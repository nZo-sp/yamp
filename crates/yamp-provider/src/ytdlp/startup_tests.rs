use std::sync::Mutex;

use axum::Router;
use axum::extract::{Path as UrlPath, State};
use axum::http::StatusCode;
use axum::routing::get;
use sha2::{Digest, Sha256};

use super::*;
use crate::Provider;
use crate::ytdlp::SUMS_FILE;

const ASSET: &str = "yt-dlp_linux";

/// The release the fake server publishes; `None` → HTTP 500 for everything.
type Stub = Arc<Mutex<Option<Vec<u8>>>>;

async fn serve(State(stub): State<Stub>, UrlPath(file): UrlPath<String>) -> (StatusCode, Vec<u8>) {
    let Some(binary) = stub.lock().unwrap().clone() else {
        return (StatusCode::INTERNAL_SERVER_ERROR, vec![]);
    };
    if file == SUMS_FILE {
        let hash: String = Sha256::digest(&binary)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        (StatusCode::OK, format!("{hash}  {ASSET}\n").into_bytes())
    } else if file == ASSET {
        (StatusCode::OK, binary)
    } else {
        (StatusCode::NOT_FOUND, vec![])
    }
}

/// A fake release server publishing `release`, and a temp dir for executables.
async fn server(release: Option<&[u8]>) -> (String, tempfile::TempDir) {
    let stub: Stub = Arc::new(Mutex::new(release.map(<[u8]>::to_vec)));
    let app = Router::new()
        .route("/dl/{file}", get(serve))
        .with_state(stub);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (format!("http://{addr}/dl"), tempfile::tempdir().unwrap())
}

fn version_script(v: &str) -> Vec<u8> {
    format!("#!/bin/sh\necho {v}\n").into_bytes()
}

/// An executable script in `dir` printing `v`.
fn fake(dir: &Path, name: &str, v: &str) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let path = dir.join(name);
    std::fs::write(&path, version_script(v)).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path
}

const MISSING: &str = "/nonexistent/cmd";

/// Nothing usable; managed copy in `dir/bin`, updater pointing at `base` if given.
fn setup(setting: BinarySetting, dir: &Path, base: Option<&str>) -> Setup {
    let managed_bin = managed_path(dir, Platform::Unix);
    Setup {
        setting,
        platform: Platform::Unix,
        path_bin: MISSING.into(),
        managed_bin: managed_bin.clone(),
        ffmpeg: MISSING.into(),
        js_runtimes: vec![],
        updater: base.map(|b| Updater::with_source(b, ASSET, &managed_bin, Platform::Unix)),
    }
}

#[tokio::test]
async fn unix_auto_uses_path_and_never_downloads() {
    let (base, dir) = server(Some(&version_script("managed"))).await;
    let mut s = setup(BinarySetting::Auto, dir.path(), Some(&base));
    s.path_bin = fake(dir.path(), "yt-dlp", "2025.01.01");
    let (p, update) = YtDlp::start(s).await;
    assert!(update.is_none());
    assert!(p.available());
    let st = p.status();
    assert_eq!(st.source.as_deref(), Some("path"));
    assert_eq!(st.version.as_deref(), Some("2025.01.01"));
    assert_eq!(st.message, None);
    assert!(!managed_path(dir.path(), Platform::Unix).exists());
}

#[tokio::test]
async fn unix_auto_without_path_installs_and_switches_to_managed() {
    let (base, dir) = server(Some(&version_script("2026.03.03"))).await;
    let s = setup(BinarySetting::Auto, dir.path(), Some(&base));
    let (p, update) = YtDlp::start(s).await;
    assert!(!p.available());
    assert_eq!(p.status().message.as_deref(), Some("downloading yt-dlp"));
    update.unwrap().await.unwrap();
    assert!(p.available());
    let st = p.status();
    assert_eq!(st.source.as_deref(), Some("managed"));
    assert_eq!(st.version.as_deref(), Some("2026.03.03"));
    assert_eq!(st.message, None);
    assert_eq!(p.executable().0, managed_path(dir.path(), Platform::Unix));
}

#[tokio::test]
async fn managed_setting_falls_back_to_path_when_download_fails() {
    let (base, dir) = server(None).await;
    let mut s = setup(BinarySetting::Managed, dir.path(), Some(&base));
    s.path_bin = fake(dir.path(), "yt-dlp", "2025.01.01");
    let (p, update) = YtDlp::start(s).await;
    assert_eq!(p.status().source.as_deref(), Some("path"));
    update.unwrap().await.unwrap();
    let st = p.status();
    assert!(p.available());
    assert_eq!(st.source.as_deref(), Some("path"));
    let msg = st.message.unwrap();
    assert!(
        msg.contains("HTTP 500") && msg.contains("using yt-dlp from PATH"),
        "{msg}"
    );
}

#[tokio::test]
async fn failed_update_keeps_the_installed_managed_copy() {
    let (base, dir) = server(None).await;
    let s = setup(BinarySetting::Managed, dir.path(), Some(&base));
    std::fs::create_dir_all(dir.path().join("bin")).unwrap();
    let managed = fake(&dir.path().join("bin"), "yt-dlp", "2025.06.06");
    let (p, update) = YtDlp::start(s).await;
    assert_eq!(p.status().source.as_deref(), Some("managed"));
    update.unwrap().await.unwrap();
    let st = p.status();
    assert_eq!(st.source.as_deref(), Some("managed"));
    assert_eq!(st.version.as_deref(), Some("2025.06.06"));
    assert!(st.message.unwrap().contains("keeping the installed copy"));
    assert_eq!(
        std::fs::read(managed).unwrap(),
        version_script("2025.06.06")
    );
}

#[tokio::test]
async fn failed_first_download_without_path_is_unavailable() {
    let (base, dir) = server(None).await;
    let s = setup(BinarySetting::Auto, dir.path(), Some(&base));
    let (p, update) = YtDlp::start(s).await;
    update.unwrap().await.unwrap();
    assert!(!p.available());
    let st = p.status();
    assert_eq!(st.source, None);
    assert!(st.message.unwrap().contains("HTTP 500"));
}

#[tokio::test]
async fn path_setting_ignores_the_managed_copy() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("bin")).unwrap();
    fake(&dir.path().join("bin"), "yt-dlp", "2025.06.06");
    let s = setup(BinarySetting::Path, dir.path(), Some("http://127.0.0.1:9"));
    let (p, update) = YtDlp::start(s).await;
    assert!(update.is_none());
    assert!(!p.available());
    assert_eq!(
        p.status().message.as_deref(),
        Some("yt-dlp not found on PATH")
    );
}

#[tokio::test]
async fn managed_without_platform_build_reports_it() {
    let dir = tempfile::tempdir().unwrap();
    let (p, update) = YtDlp::start(setup(BinarySetting::Managed, dir.path(), None)).await;
    assert!(update.is_none());
    assert!(
        p.status()
            .message
            .unwrap()
            .contains("no managed build for this platform")
    );
}

#[tokio::test]
async fn detects_js_runtime_and_ffmpeg() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = setup(BinarySetting::Path, dir.path(), None);
    s.ffmpeg = fake(dir.path(), "ffmpeg", "ffmpeg version 7");
    s.js_runtimes = vec![
        ("deno".into(), MISSING.into()),
        ("node".into(), fake(dir.path(), "node", "v22")),
        ("bun".into(), fake(dir.path(), "bun", "1.0")),
    ];
    let (p, _) = YtDlp::start(s).await;
    let st = p.status();
    assert_eq!(st.js_runtime.as_deref(), Some("node"));
    assert_eq!(st.ffmpeg, Some(true));
    assert!(p.has_ffmpeg());

    let (none, _) = YtDlp::start(setup(BinarySetting::Path, dir.path(), None)).await;
    assert_eq!(none.status().js_runtime, None);
    assert_eq!(none.status().ffmpeg, Some(false));
}
