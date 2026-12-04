use std::time::Duration;

use super::*;
use crate::Provider;

fn fake_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/fake-yt-dlp")
}

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

/// A temp dest dir whose `fake.sh` is `script`.
fn dest(script: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("fake.sh"), script).unwrap();
    dir
}

async fn run_fake(
    dir: &Path,
    id: &str,
    ffmpeg: bool,
) -> (Result<Download, Error>, watch::Receiver<Progress>) {
    let (tx, rx) = watch::channel(Progress::default());
    let ffmpeg = if ffmpeg {
        Ffmpeg::OnPath
    } else {
        Ffmpeg::Missing
    };
    let r = download(&fake_bin(), &ffmpeg, &RemoteTrack::from_id(id), dir, &tx).await;
    (r, rx)
}

fn s(v: &[OsString]) -> Vec<&str> {
    v.iter().map(|a| a.to_str().unwrap()).collect()
}

#[test]
fn args_follow_d11() {
    let with = args("abc", Path::new("/m/dl"), &Ffmpeg::OnPath);
    let with = s(&with);
    let i = with.iter().position(|a| *a == "-f").unwrap();
    assert_eq!(
        &with[i..i + 5],
        [
            "-f",
            "bestaudio[ext=m4a]/bestaudio",
            "-x",
            "--audio-format",
            "m4a>m4a/mp3"
        ]
    );
    assert!(with.windows(2).any(|w| w == ["-P", "/m/dl"]));
    assert!(with.windows(2).any(|w| w == ["-o", OUTPUT_TEMPLATE]));
    assert!(with.contains(&"--ignore-config"));
    assert!(with.contains(&"--embed-metadata"));
    assert_eq!(
        &with[with.len() - 2..],
        ["--", "https://www.youtube.com/watch?v=abc"]
    );

    let without = args("abc", Path::new("/m/dl"), &Ffmpeg::Missing);
    let without = s(&without);
    assert!(
        without
            .windows(2)
            .any(|w| w == ["-f", "bestaudio[ext=m4a]"])
    );
    assert!(!without.contains(&"-x"));
    assert!(!without.contains(&"--embed-metadata"));
    assert!(!without.contains(&"--ffmpeg-location"));

    let managed = args(
        "abc",
        Path::new("/m/dl"),
        &Ffmpeg::Managed("/data/bin".into()),
    );
    let managed = s(&managed);
    assert!(
        managed
            .windows(2)
            .any(|w| w == ["--ffmpeg-location", "/data/bin"])
    );
    assert!(managed.contains(&"-x"));
    assert!(managed.contains(&"--embed-metadata"));
}

#[test]
fn only_plain_video_ids_are_accepted() {
    assert!(valid_id("Ml14kGHCBg0"));
    assert!(valid_id("a-b_c"));
    let long = "a".repeat(65);
    for bad in ["", "a b", "https://evil", "x;y", long.as_str()] {
        assert!(!valid_id(bad), "{bad}");
    }
}

#[tokio::test]
async fn bad_id_fails_without_running() {
    let (tx, _rx) = watch::channel(Progress::default());
    let dir = tempfile::tempdir().unwrap();
    let r = download(
        Path::new("/nonexistent"),
        &Ffmpeg::OnPath,
        &RemoteTrack::from_id("--exec rm"),
        dir.path(),
        &tx,
    )
    .await;
    assert!(matches!(r, Err(Error::Failed(m)) if m.starts_with("invalid video id")));
}

/// A fake run: the recorded progress, then yt-dlp's file `name` and the `meta` line (if any).
fn success_script(name: &str, meta: Option<&str>) -> String {
    let meta = meta.map_or(String::new(), |m| format!("echo 'yamp-meta {m}'\n"));
    format!(
        "grep -v '^yamp-file' '{}'\n\
         touch \"$DEST/{name}\"\n\
         echo \"yamp-file $DEST/{name}\"\n{meta}",
        fixture("download_m4a.stdout").display()
    )
}

#[tokio::test]
async fn success_resolves_meta_and_renames() {
    let meta = r#"{"title": "Muse - Uprising (Official Video)", "uploader": "MuseVEVO", "channel": "Muse", "artist": null, "artists": null, "track": null, "album": null, "release_year": null, "upload_date": "20090907"}"#;
    let dir = dest(&success_script(
        "MuseVEVO - Muse - Uprising (Official Video) [abc].m4a",
        Some(meta),
    ));
    let (r, rx) = run_fake(dir.path(), "abc", true).await;
    let d = r.unwrap();
    assert_eq!(d.path, dir.path().join("Muse - Uprising [abc].m4a"));
    assert!(d.path.is_file());
    assert_eq!(
        d.meta,
        Some(TrackMeta {
            title: "Uprising".into(),
            artist: Some("Muse".into()),
            album: None,
            year: Some(2009),
        })
    );
    assert_eq!(rx.borrow().percent, Some(100.0));
    let args = std::fs::read_to_string(dir.path().join("args.txt")).unwrap();
    assert!(args.contains("--embed-metadata\n"));
    assert!(args.contains(&format!("{}\n", progress::META_TEMPLATE)));
    assert!(args.ends_with("--\nhttps://www.youtube.com/watch?v=abc\n"));
}

#[tokio::test]
async fn without_usable_meta_the_name_is_kept() {
    for meta in [None, Some("not json"), Some("[1, 2]")] {
        let dir = dest(&success_script("Up - T [abc].m4a", meta));
        let (r, _) = run_fake(dir.path(), "abc", true).await;
        let d = r.unwrap();
        assert_eq!(d.path, dir.path().join("Up - T [abc].m4a"), "{meta:?}");
        assert_eq!(d.meta, None);
    }
}

#[tokio::test]
async fn an_existing_target_keeps_yt_dlps_name() {
    let meta = r#"{"title": "A - B"}"#;
    let dir = dest(&success_script("Up - A - B [abc].m4a", Some(meta)));
    std::fs::write(dir.path().join("A - B [abc].m4a"), "other").unwrap();
    let (r, _) = run_fake(dir.path(), "abc", true).await;
    let d = r.unwrap();
    assert_eq!(d.path, dir.path().join("Up - A - B [abc].m4a"));
    assert_eq!(d.meta.unwrap().artist.as_deref(), Some("A"));
    assert_eq!(
        std::fs::read_to_string(dir.path().join("A - B [abc].m4a")).unwrap(),
        "other"
    );
}

#[cfg(unix)]
#[test]
fn file_names_are_safe() {
    let m = |artist: Option<&str>, title: &str| TrackMeta {
        title: title.into(),
        artist: artist.map(Into::into),
        ..TrackMeta::default()
    };
    assert_eq!(
        file_name(&m(Some("AC/DC"), "T.N.T."), "x1", "m4a"),
        "AC_DC - T.N.T. [x1].m4a"
    );
    assert_eq!(
        file_name(&m(None, "..hidden"), "x1", "mp3"),
        "hidden [x1].mp3"
    );
    assert_eq!(file_name(&m(None, "a\nb\0c"), "x1", "m4a"), "abc [x1].m4a");
    assert_eq!(file_name(&m(None, " . "), "x1", "m4a"), "[x1].m4a");
    assert_eq!(file_name(&m(None, "t"), "x1", ""), "t [x1]");

    // Long multibyte names are cut on a char boundary, keeping the id and extension.
    let long = "è".repeat(200);
    let name = file_name(&m(Some("A"), &long), "Ml14kGHCBg0", "m4a");
    assert!(name.ends_with(" [Ml14kGHCBg0].m4a"), "{name}");
    let stem = name.strip_suffix(" [Ml14kGHCBg0].m4a").unwrap();
    assert!(
        stem.len() <= MAX_STEM && stem.len() >= MAX_STEM - 1,
        "{}",
        stem.len()
    );
    assert!(name.len() < 255);
}

#[cfg(windows)]
#[test]
fn windows_file_names_are_safe() {
    let m = |title: &str| TrackMeta {
        title: title.into(),
        ..TrackMeta::default()
    };
    assert_eq!(
        file_name(&m(r#"a<>:"/\|?*b"#), "x1", "m4a"),
        "a_________b [x1].m4a"
    );
    assert_eq!(file_name(&m(" title. "), "x1", "m4a"), "title [x1].m4a");
    assert_eq!(file_name(&m("CON"), "x1", "m4a"), "_CON [x1].m4a");
    assert_eq!(file_name(&m("com1"), "x1", "m4a"), "_com1 [x1].m4a");
}

#[tokio::test]
async fn missing_m4a_without_ffmpeg_gives_a_clear_error() {
    let script = "echo 'ERROR: [youtube] abc: Requested format is not available. Use --list-formats' >&2\n\
                  touch \"$DEST/x [abc].m4a.part\"\nexit 1\n";
    let dir = dest(script);
    let (r, _) = run_fake(dir.path(), "abc", false).await;
    let Err(Error::Needs { component, message }) = r else {
        panic!("{r:?}")
    };
    assert_eq!(component, super::super::FFMPEG);
    assert!(message.contains("ffmpeg"), "{message}");
    assert!(
        !dir.path().join("x [abc].m4a.part").exists(),
        "partial removed"
    );

    // With ffmpeg present it's just yt-dlp's own message.
    let dir = dest(script);
    let (r, _) = run_fake(dir.path(), "abc", true).await;
    assert_eq!(
        r,
        Err(Error::Failed(
            "yt-dlp: ERROR: [youtube] abc: Requested format is not available. Use --list-formats"
                .into()
        ))
    );
}

#[tokio::test]
async fn success_without_a_file_line_is_an_error() {
    let dir = dest("echo 'yamp-progress finished 1 1 NA NA NA'\n");
    let (r, _) = run_fake(dir.path(), "abc", true).await;
    assert!(matches!(r, Err(Error::Failed(m)) if m.contains("did not report")));

    let dir = dest("echo \"yamp-file $DEST/gone [abc].m4a\"\n");
    let (r, _) = run_fake(dir.path(), "abc", true).await;
    assert!(matches!(r, Err(Error::Failed(m)) if m.contains("does not exist")));
}

#[tokio::test]
async fn dropping_the_download_kills_the_group_and_removes_partials() {
    // A grandchild (like ffmpeg) that would outlive a plain kill of yt-dlp.
    let script = "touch \"$DEST/x [abc].m4a.part\" \"$DEST/x [abc].m4a.ytdl\" \"$DEST/other [zzz].m4a.part\"\n\
                  sleep 30 &\necho $! > \"$DEST/grandchild\"\nwait\n";
    let dir = dest(script);
    let (tx, _rx) = watch::channel(Progress::default());
    let track = RemoteTrack::from_id("abc");
    let bin = fake_bin();
    let fut = download(&bin, &Ffmpeg::OnPath, &track, dir.path(), &tx);
    let pid_file = dir.path().join("grandchild");
    let r = tokio::time::timeout(Duration::from_secs(5), async {
        tokio::pin!(fut);
        loop {
            tokio::select! {
                r = &mut fut => panic!("finished early: {r:?}"),
                _ = tokio::time::sleep(Duration::from_millis(20)) => {
                    if std::fs::read_to_string(&pid_file).is_ok_and(|s| s.ends_with('\n')) {
                        return; // drops `fut`
                    }
                }
            }
        }
    })
    .await;
    r.expect("fake never started");

    let pid = std::fs::read_to_string(&pid_file)
        .unwrap()
        .trim()
        .to_owned();
    let stat = format!("/proc/{pid}/stat");
    let mut gone = false;
    for _ in 0..100 {
        // Gone, or a zombie waiting for its new parent to reap it.
        gone = std::fs::read_to_string(&stat)
            .map(|s| {
                s.rsplit(')')
                    .next()
                    .unwrap_or("")
                    .trim_start()
                    .starts_with('Z')
            })
            .unwrap_or(true);
        if gone {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(gone, "grandchild {pid} still running");
    assert!(!dir.path().join("x [abc].m4a.part").exists());
    assert!(!dir.path().join("x [abc].m4a.ytdl").exists());
    assert!(
        dir.path().join("other [zzz].m4a.part").exists(),
        "other ids untouched"
    );
}

/// Manual check: a real download that decodes afterwards.
/// `cargo test -p yamp-provider real_download -- --ignored --nocapture`
#[tokio::test]
#[ignore = "needs yt-dlp, ffmpeg and network"]
async fn real_download() {
    let p = super::super::YtDlp::detect().await;
    assert!(p.available());
    let dir = tempfile::tempdir().unwrap();
    let (tx, rx) = watch::channel(Progress::default());
    // Rostropovich, Bach cello suite 1 prelude (~2 min).
    let d = download(
        &p.executable().0,
        &p.ffmpeg(),
        &RemoteTrack::from_id("Ml14kGHCBg0"),
        dir.path(),
        &tx,
    )
    .await
    .unwrap();
    println!("{} ({:?}) {:?}", d.path.display(), *rx.borrow(), d.meta);
    let path = d.path;
    let mut dec = yamp_audio::Decoder::open(&path).unwrap();
    println!("{:?}, {:?} ms", dec.spec(), dec.duration_ms());
    let mut buf = Vec::new();
    let mut samples = 0;
    while dec.next_chunk(&mut buf).unwrap() {
        samples += buf.len();
        buf.clear();
    }
    println!("decoded {samples} samples");
    assert!(samples > 0);
}
