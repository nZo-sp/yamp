use std::sync::Mutex;

use axum::Router;
use axum::extract::{Path as UrlPath, State};
use axum::http::StatusCode;
use axum::routing::get;
use sha2::{Digest, Sha256};

use super::*;
use crate::Provider;
use crate::ytdlp::{SUMS_FILE, YTDLP};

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
        path_bin: MISSING.into(),
        managed_bin: managed_bin.clone(),
        ffmpeg: MISSING.into(),
        js_runtimes: vec![],
        updater: base.map(|b| Updater::with_source(b, ASSET, &managed_bin, Platform::Unix)),
        ffmpeg_installer: None,
    }
}

/// A managed copy printing `v` in `dir/bin`.
fn installed(dir: &Path, v: &str) -> PathBuf {
    std::fs::create_dir_all(dir.join("bin")).unwrap();
    fake(&dir.join("bin"), "yt-dlp", v)
}

#[tokio::test]
async fn auto_prefers_path_and_leaves_the_managed_copy_alone() {
    let (base, dir) = server(Some(&version_script("2026.03.03"))).await;
    let managed = installed(dir.path(), "2025.06.06");
    let mut s = setup(BinarySetting::Auto, dir.path(), Some(&base));
    s.path_bin = fake(dir.path(), "yt-dlp", "2025.01.01");
    let (p, update) = YtDlp::start(s).await;
    assert!(update.is_none());
    let st = p.status();
    assert_eq!(st.source.as_deref(), Some("path"));
    assert_eq!(st.version.as_deref(), Some("2025.01.01"));
    assert_eq!(st.message, None);
    assert!(st.installable.is_empty());
    assert_eq!(
        std::fs::read(managed).unwrap(),
        version_script("2025.06.06")
    );
}

#[tokio::test]
async fn missing_ytdlp_is_installable_and_never_downloaded() {
    for setting in [BinarySetting::Auto, BinarySetting::Managed] {
        let (base, dir) = server(Some(&version_script("2026.03.03"))).await;
        let (p, update) = YtDlp::start(setup(setting, dir.path(), Some(&base))).await;
        assert!(update.is_none(), "{setting:?}");
        assert!(!p.available());
        let st = p.status();
        assert_eq!(st.source, None);
        assert_eq!(st.message.as_deref(), Some("yt-dlp not installed"));
        assert_eq!(st.installable, [YTDLP]);
        assert!(!managed_path(dir.path(), Platform::Unix).exists());
    }
}

#[tokio::test]
async fn managed_setting_without_a_copy_uses_path_and_never_downloads() {
    let (base, dir) = server(Some(&version_script("2026.03.03"))).await;
    let mut s = setup(BinarySetting::Managed, dir.path(), Some(&base));
    s.path_bin = fake(dir.path(), "yt-dlp", "2025.01.01");
    let (p, update) = YtDlp::start(s).await;
    assert!(update.is_none());
    let st = p.status();
    assert_eq!(st.source.as_deref(), Some("path"));
    assert!(st.installable.is_empty());
    assert!(!managed_path(dir.path(), Platform::Unix).exists());
}

#[tokio::test]
async fn selected_managed_copy_is_updated_in_the_background() {
    for setting in [BinarySetting::Auto, BinarySetting::Managed] {
        let (base, dir) = server(Some(&version_script("2026.03.03"))).await;
        installed(dir.path(), "2025.06.06");
        let (p, update) = YtDlp::start(setup(setting, dir.path(), Some(&base))).await;
        assert_eq!(p.status().version.as_deref(), Some("2025.06.06"));
        update.unwrap().await.unwrap();
        let st = p.status();
        assert_eq!(st.source.as_deref(), Some("managed"), "{setting:?}");
        assert_eq!(st.version.as_deref(), Some("2026.03.03"));
        assert_eq!(st.message, None);
    }
}

#[tokio::test]
async fn failed_update_keeps_the_installed_managed_copy() {
    let (base, dir) = server(None).await;
    let s = setup(BinarySetting::Managed, dir.path(), Some(&base));
    let managed = installed(dir.path(), "2025.06.06");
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
async fn install_selects_the_managed_copy() {
    use tokio::sync::watch;
    let (base, dir) = server(Some(&version_script("2026.03.03"))).await;
    let (p, _) = YtDlp::start(setup(BinarySetting::Auto, dir.path(), Some(&base))).await;
    let (tx, rx) = watch::channel(Default::default());
    p.install(YTDLP, &tx).await.unwrap();
    assert_eq!(rx.borrow().percent, Some(100.0));
    assert!(p.available());
    let st = p.status();
    assert_eq!(st.source.as_deref(), Some("managed"));
    assert_eq!(st.version.as_deref(), Some("2026.03.03"));
    assert_eq!(st.message, None);
    assert!(st.installable.is_empty());
    assert_eq!(p.executable().0, managed_path(dir.path(), Platform::Unix));
    assert!(matches!(
        p.install(YTDLP, &tx).await,
        Err(crate::Error::Invalid(m)) if m.contains("already available")
    ));
}

#[tokio::test]
async fn failed_install_stays_unavailable() {
    use tokio::sync::watch;
    let (tx, _rx) = watch::channel(Default::default());
    // Server error: nothing is written.
    let (base, dir) = server(None).await;
    let (p, _) = YtDlp::start(setup(BinarySetting::Auto, dir.path(), Some(&base))).await;
    let err = p.install(YTDLP, &tx).await.unwrap_err();
    assert!(
        matches!(&err, crate::Error::Failed(m) if m.contains("HTTP 500")),
        "{err:?}"
    );
    assert!(!p.available());
    assert_eq!(p.status().installable, [YTDLP]);
    assert!(!managed_path(dir.path(), Platform::Unix).exists());

    // A verified download that doesn't run is not selected.
    let (base, dir) = server(Some(b"not an executable")).await;
    let (p, _) = YtDlp::start(setup(BinarySetting::Auto, dir.path(), Some(&base))).await;
    let err = p.install(YTDLP, &tx).await.unwrap_err();
    assert!(
        matches!(&err, crate::Error::Failed(m) if m.contains("does not run")),
        "{err:?}"
    );
    assert!(!p.available());
    assert_eq!(p.status().installable, [YTDLP]);
}

#[tokio::test]
async fn path_setting_cannot_install_ytdlp() {
    use tokio::sync::watch;
    let (base, dir) = server(Some(&version_script("2026.03.03"))).await;
    let (p, _) = YtDlp::start(setup(BinarySetting::Path, dir.path(), Some(&base))).await;
    let (tx, _rx) = watch::channel(Default::default());
    assert!(matches!(
        p.install(YTDLP, &tx).await,
        Err(crate::Error::Invalid(_))
    ));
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
    let st = p.status();
    assert_eq!(st.message.as_deref(), Some("yt-dlp not found on PATH"));
    assert!(st.installable.is_empty());
}

#[tokio::test]
async fn managed_without_platform_build_reports_it() {
    let dir = tempfile::tempdir().unwrap();
    let (p, update) = YtDlp::start(setup(BinarySetting::Managed, dir.path(), None)).await;
    assert!(update.is_none());
    let st = p.status();
    assert!(
        st.message
            .unwrap()
            .contains("no managed build for this platform")
    );
    assert!(st.installable.is_empty());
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

mod ffmpeg {
    use super::*;
    use crate::ytdlp::ffmpeg::tests::{ROOT, TAR_ASSET, server as release, tar_xz};
    use crate::ytdlp::{FFMPEG, Ffmpeg, FfmpegInstaller};
    use tokio::sync::watch;

    fn with_installer(dir: &Path, base: &str) -> Setup {
        let mut s = setup(BinarySetting::Path, dir, None);
        s.ffmpeg_installer = Some(FfmpegInstaller::with_source(
            base,
            TAR_ASSET,
            dir.join("bin"),
            Platform::Unix,
        ));
        s
    }

    #[tokio::test]
    async fn managed_copy_is_used_only_without_a_path_ffmpeg() {
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        fake(&bin, "ffmpeg", "ffmpeg version managed");

        let (p, _) = YtDlp::start(with_installer(dir.path(), "http://127.0.0.1:9")).await;
        assert_eq!(p.ffmpeg(), Ffmpeg::Managed(bin.clone()));
        assert_eq!(p.status().ffmpeg, Some(true));
        assert!(p.status().installable.is_empty());

        let mut s = with_installer(dir.path(), "http://127.0.0.1:9");
        s.ffmpeg = fake(dir.path(), "system-ffmpeg", "ffmpeg version path");
        let (p, _) = YtDlp::start(s).await;
        assert_eq!(p.ffmpeg(), Ffmpeg::OnPath);
    }

    #[tokio::test]
    async fn install_switches_to_the_managed_ffmpeg() {
        let archive = tar_xz(&[
            (&format!("{ROOT}/bin/ffprobe"), b"#!/bin/sh\necho ffprobe\n"),
            (
                &format!("{ROOT}/bin/ffmpeg"),
                b"#!/bin/sh\necho ffmpeg version 7\n",
            ),
        ]);
        let (base, _) = release(TAR_ASSET, archive).await;
        let dir = tempfile::tempdir().unwrap();
        let (p, _) = YtDlp::start(with_installer(dir.path(), &base)).await;
        assert_eq!(p.ffmpeg(), Ffmpeg::Missing);
        assert_eq!(p.status().installable, [FFMPEG]);
        assert!(matches!(
            p.install("ffprobe", &watch::channel(Default::default()).0)
                .await,
            Err(crate::Error::Invalid(_))
        ));

        let (tx, _rx) = watch::channel(Default::default());
        p.install(FFMPEG, &tx).await.unwrap();
        assert_eq!(p.ffmpeg(), Ffmpeg::Managed(dir.path().join("bin")));
        let st = p.status();
        assert_eq!(st.ffmpeg, Some(true));
        assert!(st.installable.is_empty());
        assert!(matches!(
            p.install(FFMPEG, &tx).await,
            Err(crate::Error::Invalid(m)) if m.contains("already available")
        ));
    }

    #[tokio::test]
    async fn no_build_means_nothing_installable() {
        let dir = tempfile::tempdir().unwrap();
        let (p, _) = YtDlp::start(setup(BinarySetting::Path, dir.path(), None)).await;
        assert!(p.status().installable.is_empty());
        let (tx, _rx) = watch::channel(Default::default());
        assert!(matches!(
            p.install(FFMPEG, &tx).await,
            Err(crate::Error::Invalid(m)) if m.contains("package manager")
        ));
    }
}
