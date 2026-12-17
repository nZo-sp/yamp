//! `ExternalProvider` against the `yamp-provider-example` bin.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use tempfile::TempDir;
use tokio::sync::watch;
use yamp_provider::{
    Error, Event, ExternalConfig, ExternalProvider, Progress, Provider, ProviderManager,
    RemoteTrack,
};

const BIN: &str = env!("CARGO_BIN_EXE_yamp-provider-example");
const SONG: &str = "Artist - Song One.mp3";

struct Fixture {
    lib: TempDir,
    data: TempDir,
    dest: TempDir,
}

impl Fixture {
    fn new() -> Self {
        let lib = tempfile::tempdir().unwrap();
        std::fs::write(lib.path().join(SONG), vec![7u8; 300_000]).unwrap();
        Self {
            lib,
            data: tempfile::tempdir().unwrap(),
            dest: tempfile::tempdir().unwrap(),
        }
    }

    /// The folder a download runs in (what the manager would create for the job).
    fn work_dir(&self) -> PathBuf {
        let dir = self.data.path().join("work");
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// A provider running the example with `extra` hook args.
    fn provider(&self, extra: &[&str]) -> ExternalProvider {
        let mut args = vec!["--dir".to_string(), self.lib.path().display().to_string()];
        args.extend(extra.iter().map(|s| s.to_string()));
        let mut config =
            ExternalConfig::new("ex", BIN, args, self.data.path().join("providers/ex"));
        config.info_timeout = Duration::from_millis(500);
        config.search_timeout = Duration::from_millis(500);
        config.cancel_grace = Duration::from_millis(300);
        ExternalProvider::new(config)
    }

    async fn download(&self, p: &ExternalProvider) -> Result<yamp_provider::Download, Error> {
        let (tx, _rx) = watch::channel(Progress::default());
        p.download(&RemoteTrack::from_id(SONG), &self.work_dir(), &tx)
            .await
    }

    fn work_gone(&self) -> bool {
        !self.data.path().join("work").exists()
    }
}

fn message(r: Result<impl std::fmt::Debug, Error>) -> String {
    match r {
        Err(Error::Failed(m)) => m,
        other => panic!("expected Failed, got {other:?}"),
    }
}

async fn wait_until(what: &str, mut cond: impl FnMut() -> bool) {
    let start = Instant::now();
    while !cond() {
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "timed out: {what}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test]
async fn info_sets_availability() {
    let f = Fixture::new();
    let p = f.provider(&[]);
    assert!(!p.available());
    p.refresh().await;
    assert!(p.available(), "{:?}", p.status());
    assert!(p.status().version.is_some());
    assert!(f.data.path().join("providers/ex").is_dir());
}

#[tokio::test]
async fn protocol_mismatch_is_unavailable() {
    let f = Fixture::new();
    let p = f.provider(&["--fault", "protocol"]);
    p.refresh().await;
    assert!(!p.available());
    assert!(p.status().message.unwrap().contains("protocol 2"));
}

#[tokio::test]
async fn missing_command_is_unavailable() {
    let f = Fixture::new();
    let mut config = f.provider(&[]).config().clone();
    config.command = f.data.path().join("does-not-exist");
    let p = ExternalProvider::new(config);
    p.refresh().await;
    assert!(!p.available());
    assert!(p.status().message.unwrap().contains("cannot run"));
}

#[tokio::test]
async fn search_maps_tracks() {
    let f = Fixture::new();
    let p = f.provider(&["--fault", "garbage"]); // non-JSON lines are ignored
    let tracks = p.search("song", 5).await.unwrap();
    assert_eq!(tracks.len(), 1);
    assert_eq!(tracks[0].id, SONG);
    assert_eq!(tracks[0].title, "Song One");
    assert_eq!(tracks[0].uploader.as_deref(), Some("Artist"));
}

#[tokio::test]
async fn download_returns_the_file_in_the_work_dir() {
    let f = Fixture::new();
    let p = f.provider(&[]);
    let (tx, rx) = watch::channel(Progress::default());
    let work = f.work_dir();
    let d = p
        .download(&RemoteTrack::from_id(SONG), &work, &tx)
        .await
        .unwrap();
    assert_eq!(d.path, work.join(SONG));
    assert_eq!(std::fs::read(&d.path).unwrap().len(), 300_000);
    assert_eq!(rx.borrow().percent, Some(100.0));
    let meta = d.meta.unwrap();
    assert_eq!(meta.title, "Song One");
    assert_eq!(meta.artist.as_deref(), Some("Artist"));
}

/// Through the manager: the file is moved into the downloads folder (with a suffix if the
/// name is taken) and the work folders are removed.
#[tokio::test]
async fn manager_moves_the_file_with_a_suffix_on_conflict() {
    let f = Fixture::new();
    let p = Arc::new(f.provider(&[]));
    p.refresh().await;
    let work_root = f.data.path().join("jobs");
    let m = ProviderManager::new(vec![p], f.dest.path().to_owned(), work_root.clone());
    let mut rx = m.subscribe();
    std::fs::write(f.dest.path().join(SONG), "taken").unwrap();
    m.download("ex", SONG).unwrap();
    let j = final_job(&mut rx).await.unwrap();
    let path = f.dest.path().join("Artist - Song One (2).mp3");
    assert_eq!(j.path.as_ref(), Some(&path));
    assert_eq!(std::fs::read(&path).unwrap().len(), 300_000);
    assert_eq!(std::fs::read(f.dest.path().join(SONG)).unwrap(), b"taken");
    assert!(std::fs::read_dir(&work_root).unwrap().next().is_none());
}

#[tokio::test]
async fn manager_refuses_a_result_outside_the_work_dir() {
    let f = Fixture::new();
    let p = Arc::new(f.provider(&["--fault", "outside"]));
    p.refresh().await;
    let work_root = f.data.path().join("jobs");
    let m = ProviderManager::new(vec![p], f.dest.path().to_owned(), work_root.clone());
    let mut rx = m.subscribe();
    m.download("ex", SONG).unwrap();
    let e = final_job(&mut rx).await.unwrap_err();
    assert!(e.contains("not inside the work folder"), "{e}");
    assert!(f.lib.path().join(SONG).is_file(), "the source must stay");
    assert!(std::fs::read_dir(f.dest.path()).unwrap().next().is_none());
    assert!(std::fs::read_dir(&work_root).unwrap().next().is_none());
}

/// The finished job (`Ok`) or the failed job's error.
async fn final_job(
    rx: &mut tokio::sync::broadcast::Receiver<Event>,
) -> Result<yamp_provider::DownloadJob, String> {
    loop {
        let ev = tokio::time::timeout(Duration::from_secs(5), rx.recv())
            .await
            .expect("event timeout")
            .expect("event");
        match ev {
            Event::Finished(j) => return Ok(j),
            Event::Failed(j) => return Err(j.error.unwrap()),
            _ => {}
        }
    }
}

#[tokio::test]
async fn failures_report_a_message() {
    let f = Fixture::new();
    let m = message(f.provider(&["--fault", "error"]).search("x", 1).await);
    assert_eq!(m, "ex: simulated failure");
    let m = message(f.provider(&["--fault", "exit"]).search("x", 1).await);
    assert_eq!(m, "ex: example: simulated crash");
    let m = message(f.provider(&["--fault", "noresult"]).search("x", 1).await);
    assert_eq!(m, "ex: exited without a result");
    // A failed download removes its work folder.
    let m = message(f.download(&f.provider(&["--fault", "error"])).await);
    assert_eq!(m, "ex: simulated failure");
    assert!(f.work_gone());
}

#[cfg(unix)]
#[tokio::test]
async fn nonzero_exit_without_stderr_reports_the_code() {
    use std::os::unix::fs::PermissionsExt;
    let f = Fixture::new();
    let script = f.data.path().join("fail.sh");
    std::fs::write(&script, "#!/bin/sh\nexit 4\n").unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut config = f.provider(&[]).config().clone();
    config.command = script;
    let m = message(ExternalProvider::new(config).search("x", 1).await);
    assert_eq!(m, "ex: exited with code 4");
}

#[tokio::test]
async fn search_times_out() {
    let f = Fixture::new();
    let p = f.provider(&["--fault", "hang"]);
    let start = Instant::now();
    let m = message(p.search("x", 1).await);
    assert!(m.contains("timed out"), "{m}");
    assert!(start.elapsed() < Duration::from_secs(3));
}

/// Cancelling a download that honours stdin EOF: the process stops and the work folder
/// is removed.
#[tokio::test]
async fn cancel_closes_stdin() {
    let f = Fixture::new();
    let p = std::sync::Arc::new(f.provider(&["--delay-ms", "100"]));
    let (tx, mut rx) = watch::channel(Progress::default());
    let work = f.work_dir();
    let task = tokio::spawn({
        let p = p.clone();
        async move { p.download(&RemoteTrack::from_id(SONG), &work, &tx).await }
    });
    rx.changed().await.unwrap(); // the first chunk is copied
    task.abort();
    let start = Instant::now();
    wait_until("work folder removed", || f.work_gone()).await;
    // Before the grace period ends: the example stopped on its own.
    assert!(start.elapsed() < Duration::from_millis(300));
}

/// Cancelling a provider that ignores stdin: it is killed after the grace period.
#[tokio::test]
async fn cancel_kills_after_grace() {
    let f = Fixture::new();
    let p = std::sync::Arc::new(f.provider(&["--fault", "hang"]));
    let work = f.work_dir();
    let task = tokio::spawn({
        let p = p.clone();
        async move {
            let (tx, _rx) = watch::channel(Progress::default());
            p.download(&RemoteTrack::from_id(SONG), &work, &tx).await
        }
    });
    tokio::time::sleep(Duration::from_millis(200)).await;
    let start = Instant::now();
    task.abort();
    // Removed only once the process is gone, after the grace period.
    wait_until("work folder removed", || f.work_gone()).await;
    assert!(start.elapsed() >= Duration::from_millis(250));
}

/// Cancelling also stops what the provider started: its process group on Unix, its job
/// on Windows (spec 044 E10).
#[tokio::test]
async fn cancel_kills_the_providers_children() {
    let f = Fixture::new();
    let p = Arc::new(f.provider(&["--fault", "grandchild"]));
    let beat = f.data.path().join("providers/ex/heartbeat");
    let work = f.work_dir();
    let task = tokio::spawn({
        let p = p.clone();
        async move {
            let (tx, _rx) = watch::channel(Progress::default());
            p.download(&RemoteTrack::from_id(SONG), &work, &tx).await
        }
    });
    let read = || std::fs::read(&beat).unwrap_or_default();
    let first = {
        wait_until("grandchild started", || !read().is_empty()).await;
        read()
    };
    wait_until("grandchild beating", || read() != first).await;
    task.abort();
    wait_until("work folder removed", || f.work_gone()).await;
    let last = read();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(read(), last, "the grandchild still runs");
}

#[tokio::test]
async fn update_runs_info_afterwards() {
    let f = Fixture::new();
    let p = f.provider(&[]);
    assert!(!p.available());
    let (tx, _rx) = watch::channel(Progress::default());
    p.update(&tx).await.unwrap();
    assert!(p.available());

    let p = f.provider(&["--fault", "error"]);
    let m = message(p.update(&tx).await);
    assert_eq!(m, "ex: simulated failure");
    assert!(!p.available());
    assert_eq!(p.status().message.as_deref(), Some("ex: simulated failure"));
}
