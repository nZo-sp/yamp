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
) -> (Result<PathBuf, Error>, watch::Receiver<Progress>) {
    let (tx, rx) = watch::channel(Progress::default());
    let r = download(&fake_bin(), ffmpeg, &RemoteTrack::from_id(id), dir, &tx).await;
    (r, rx)
}

fn s(v: &[OsString]) -> Vec<&str> {
    v.iter().map(|a| a.to_str().unwrap()).collect()
}

#[test]
fn args_follow_d11() {
    let with = args("abc", Path::new("/m/dl"), true);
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
    assert_eq!(
        &with[with.len() - 2..],
        ["--", "https://www.youtube.com/watch?v=abc"]
    );

    let without = args("abc", Path::new("/m/dl"), false);
    let without = s(&without);
    assert!(
        without
            .windows(2)
            .any(|w| w == ["-f", "bestaudio[ext=m4a]"])
    );
    assert!(!without.contains(&"-x"));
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
    let r = download(
        Path::new("/nonexistent"),
        true,
        &RemoteTrack::from_id("--exec rm"),
        Path::new("/tmp"),
        &tx,
    )
    .await;
    assert!(matches!(r, Err(Error::Failed(m)) if m.starts_with("invalid video id")));
}

#[tokio::test]
async fn success_reports_progress_and_the_file() {
    let script = format!(
        "grep -v '^yamp-file' '{}'\n\
         touch \"$DEST/Up - T [abc].m4a\"\n\
         echo \"yamp-file $DEST/Up - T [abc].m4a\"\n",
        fixture("download_m4a.stdout").display()
    );
    let dir = dest(&script);
    let (r, rx) = run_fake(dir.path(), "abc", true).await;
    assert_eq!(r.unwrap(), dir.path().join("Up - T [abc].m4a"));
    assert_eq!(rx.borrow().percent, Some(100.0));
    let args = std::fs::read_to_string(dir.path().join("args.txt")).unwrap();
    assert!(args.ends_with("--\nhttps://www.youtube.com/watch?v=abc\n"));
}

#[tokio::test]
async fn missing_m4a_without_ffmpeg_gives_a_clear_error() {
    let script = "echo 'ERROR: [youtube] abc: Requested format is not available. Use --list-formats' >&2\n\
                  touch \"$DEST/x [abc].m4a.part\"\nexit 1\n";
    let dir = dest(script);
    let (r, _) = run_fake(dir.path(), "abc", false).await;
    let Err(Error::Failed(m)) = r else { panic!() };
    assert!(m.contains("ffmpeg"), "{m}");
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
    let fut = download(&bin, true, &track, dir.path(), &tx);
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
    let path = download(
        &p.bin,
        p.ffmpeg,
        &RemoteTrack::from_id("Ml14kGHCBg0"),
        dir.path(),
        &tx,
    )
    .await
    .unwrap();
    println!("{} ({:?})", path.display(), *rx.borrow());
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
