use std::collections::HashMap;
use std::io::{Cursor, Write};
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::extract::{Path as UrlPath, State};
use axum::http::StatusCode;
use axum::routing::get;

use super::*;

pub(crate) const TAR_ASSET: &str = "ffmpeg-master-latest-linux64-gpl.tar.xz";
const ZIP_ASSET: &str = "ffmpeg-master-latest-win64-gpl.zip";
pub(crate) const ROOT: &str = "ffmpeg-master-latest-linux64-gpl";
const FFMPEG: &[u8] = b"#!/bin/sh\necho ffmpeg version test\n";

/// File name → (status, body). Missing files are 404.
type Files = Arc<Mutex<HashMap<String, (StatusCode, Vec<u8>)>>>;

async fn serve(
    State(files): State<Files>,
    UrlPath(file): UrlPath<String>,
) -> (StatusCode, Vec<u8>) {
    files
        .lock()
        .unwrap()
        .get(&file)
        .cloned()
        .unwrap_or((StatusCode::NOT_FOUND, vec![]))
}

fn hex(data: &[u8]) -> String {
    Sha256::digest(data)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Serves `archive` as `asset` with a matching checksum manifest; returns the base URL.
pub(crate) async fn server(asset: &str, archive: Vec<u8>) -> (String, Files) {
    let sums = format!("{}  other.zip\n{}  {asset}\n", hex(b"x"), hex(&archive));
    let files: Files = Arc::new(Mutex::new(HashMap::from([
        (
            FFMPEG_SUMS_FILE.to_owned(),
            (StatusCode::OK, sums.into_bytes()),
        ),
        (asset.to_owned(), (StatusCode::OK, archive)),
    ])));
    let app = Router::new()
        .route("/dl/{file}", get(serve))
        .with_state(files.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (format!("http://{addr}/dl"), files)
}

pub(crate) fn tar_xz(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut tar = tar::Builder::new(Vec::new());
    for (path, data) in entries {
        let mut h = tar::Header::new_gnu();
        h.set_size(data.len() as u64);
        h.set_mode(0o644);
        h.set_cksum();
        tar.append_data(&mut h, path, *data).unwrap();
    }
    let tar = tar.into_inner().unwrap();
    let mut xz = lzma_rust2::XzWriter::new(Vec::new(), lzma_rust2::XzOptions::default()).unwrap();
    xz.write_all(&tar).unwrap();
    xz.finish().unwrap()
}

fn zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let opts = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    for (path, data) in entries {
        zip.start_file(*path, opts).unwrap();
        zip.write_all(data).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

/// A Linux-style archive with everything the installer needs (and some noise).
fn full_tar() -> Vec<u8> {
    tar_xz(&[
        (&format!("{ROOT}/LICENSE.txt"), b"GPL"),
        (&format!("{ROOT}/doc/ffmpeg"), b"not this one"),
        (&format!("{ROOT}/bin/ffplay"), b"player"),
        (&format!("{ROOT}/bin/ffprobe"), b"#!/bin/sh\necho ffprobe\n"),
        (&format!("{ROOT}/bin/ffmpeg"), FFMPEG),
    ])
}

fn entries(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .map(|d| {
            d.map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    names
}

#[test]
fn assets_per_platform() {
    assert_eq!(ffmpeg_asset("linux", "x86_64"), Some(TAR_ASSET));
    assert_eq!(
        ffmpeg_asset("linux", "aarch64"),
        Some("ffmpeg-master-latest-linuxarm64-gpl.tar.xz")
    );
    assert_eq!(ffmpeg_asset("windows", "x86_64"), Some(ZIP_ASSET));
    assert_eq!(
        ffmpeg_asset("windows", "aarch64"),
        Some("ffmpeg-master-latest-winarm64-gpl.zip")
    );
    assert_eq!(ffmpeg_asset("macos", "aarch64"), None);
    assert_eq!(ffmpeg_asset("linux", "riscv64"), None);
}

#[tokio::test]
async fn installs_ffmpeg_ffprobe_and_licence_from_tar_xz() {
    let archive = full_tar();
    let len = archive.len() as u64;
    let (base, _) = server(TAR_ASSET, archive).await;
    let dir = tempfile::tempdir().unwrap();
    let bin = dir.path().join("bin");
    let inst = FfmpegInstaller::with_source(&base, TAR_ASSET, &bin, Platform::Unix);
    let (tx, rx) = watch::channel(Progress::default());
    inst.install(&tx).await.unwrap();

    assert_eq!(entries(&bin), ["ffmpeg", "ffmpeg-LICENSE.txt", "ffprobe"]);
    assert_eq!(std::fs::read(inst.ffmpeg_path()).unwrap(), FFMPEG);
    assert_eq!(std::fs::read(bin.join(FFMPEG_LICENSE)).unwrap(), b"GPL");
    let p = rx.borrow().clone();
    assert_eq!(p.downloaded_bytes, Some(len));
    assert_eq!(p.total_bytes, Some(len));
    assert_eq!(p.percent, Some(100.0));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = |n: &str| std::fs::metadata(bin.join(n)).unwrap().permissions().mode();
        assert_eq!(mode("ffmpeg") & 0o111, 0o111);
        assert_eq!(mode("ffprobe") & 0o111, 0o111);
    }
}

#[tokio::test]
async fn installs_exe_files_from_zip() {
    let root = "ffmpeg-master-latest-win64-gpl";
    let archive = zip(&[
        (&format!("{root}/LICENSE.txt"), b"GPL"),
        (&format!("{root}/bin/ffmpeg.exe"), b"MZ ffmpeg"),
        (&format!("{root}/bin/ffprobe.exe"), b"MZ ffprobe"),
    ]);
    let (base, _) = server(ZIP_ASSET, archive).await;
    let dir = tempfile::tempdir().unwrap();
    let inst = FfmpegInstaller::with_source(&base, ZIP_ASSET, dir.path(), Platform::Windows);
    let (tx, _rx) = watch::channel(Progress::default());
    inst.install(&tx).await.unwrap();
    assert_eq!(inst.ffmpeg_path(), dir.path().join("ffmpeg.exe"));
    assert_eq!(
        entries(dir.path()),
        ["ffmpeg-LICENSE.txt", "ffmpeg.exe", "ffprobe.exe"]
    );
    assert_eq!(std::fs::read(inst.ffmpeg_path()).unwrap(), b"MZ ffmpeg");
}

#[tokio::test]
async fn checksum_mismatch_installs_nothing() {
    let (base, files) = server(TAR_ASSET, full_tar()).await;
    files.lock().unwrap().insert(
        FFMPEG_SUMS_FILE.into(),
        (
            StatusCode::OK,
            format!("{}  {TAR_ASSET}\n", hex(b"nope")).into_bytes(),
        ),
    );
    let dir = tempfile::tempdir().unwrap();
    let inst = FfmpegInstaller::with_source(&base, TAR_ASSET, dir.path(), Platform::Unix);
    let (tx, _rx) = watch::channel(Progress::default());
    let err = inst.install(&tx).await.unwrap_err();
    assert!(
        matches!(&err, Error::Failed(m) if m.contains("checksum mismatch")),
        "{err:?}"
    );
    assert!(entries(dir.path()).is_empty(), "{:?}", entries(dir.path()));
}

#[tokio::test]
async fn archive_without_ffprobe_keeps_the_existing_copy() {
    let archive = tar_xz(&[(&format!("{ROOT}/bin/ffmpeg"), b"new")]);
    let (base, _) = server(TAR_ASSET, archive).await;
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("ffmpeg"), b"old").unwrap();
    let inst = FfmpegInstaller::with_source(&base, TAR_ASSET, dir.path(), Platform::Unix);
    let (tx, _rx) = watch::channel(Progress::default());
    let err = inst.install(&tx).await.unwrap_err();
    assert!(
        matches!(&err, Error::Failed(m) if m.contains("no bin/ffprobe")),
        "{err:?}"
    );
    assert_eq!(entries(dir.path()), ["ffmpeg"], "no parts left");
    assert_eq!(std::fs::read(dir.path().join("ffmpeg")).unwrap(), b"old");
}

#[tokio::test]
async fn http_errors_and_unknown_assets_fail() {
    let (base, files) = server(TAR_ASSET, full_tar()).await;
    let dir = tempfile::tempdir().unwrap();
    let (tx, _rx) = watch::channel(Progress::default());

    let other = FfmpegInstaller::with_source(&base, "nope.tar.xz", dir.path(), Platform::Unix);
    let err = other.install(&tx).await.unwrap_err();
    assert!(
        matches!(&err, Error::Failed(m) if m.contains("not in checksums.sha256")),
        "{err:?}"
    );

    files.lock().unwrap().insert(
        TAR_ASSET.into(),
        (StatusCode::INTERNAL_SERVER_ERROR, vec![]),
    );
    let inst = FfmpegInstaller::with_source(&base, TAR_ASSET, dir.path(), Platform::Unix);
    let err = inst.install(&tx).await.unwrap_err();
    assert!(
        matches!(&err, Error::Failed(m) if m.contains("HTTP 500")),
        "{err:?}"
    );
    assert!(entries(dir.path()).is_empty());
}

#[tokio::test]
async fn corrupt_archive_is_an_error() {
    let (base, _) = server(TAR_ASSET, b"not an xz file".to_vec()).await;
    let dir = tempfile::tempdir().unwrap();
    let inst = FfmpegInstaller::with_source(&base, TAR_ASSET, dir.path(), Platform::Unix);
    let (tx, _rx) = watch::channel(Progress::default());
    let err = inst.install(&tx).await.unwrap_err();
    assert!(
        matches!(&err, Error::Failed(m) if m.contains("bad archive")),
        "{err:?}"
    );
    assert!(entries(dir.path()).is_empty());
}
