use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use tokio::sync::oneshot;

use super::*;
use crate::{BoxFuture, Download, TrackMeta};

/// Downloads block until the test releases them via `release`, then write `<id>.m4a`
/// (plus a leftover `<id>.temp.m4a`) into the work folder. Id `outside` returns a file
/// outside the work folder, id `nofile` a path that doesn't exist.
#[derive(Default)]
struct Fake {
    available: bool,
    gates: Mutex<HashMap<String, oneshot::Receiver<Result<(), Error>>>>,
    running: AtomicUsize,
    max_running: AtomicUsize,
    dropped: AtomicUsize,
    updates_started: AtomicUsize,
}

impl Fake {
    fn new(available: bool) -> Arc<Self> {
        Arc::new(Self {
            available,
            ..Default::default()
        })
    }

    /// Registers a gate for `id`; send on it to end the download.
    fn gate(&self, id: &str) -> oneshot::Sender<Result<(), Error>> {
        let (tx, rx) = oneshot::channel();
        self.gates.lock().unwrap().insert(id.to_owned(), rx);
        tx
    }
}

struct RunGuard<'a>(&'a Fake);
impl Drop for RunGuard<'_> {
    fn drop(&mut self) {
        self.0.running.fetch_sub(1, Ordering::SeqCst);
        self.0.dropped.fetch_add(1, Ordering::SeqCst);
    }
}

impl Provider for Fake {
    fn name(&self) -> &str {
        "fake"
    }
    fn available(&self) -> bool {
        self.available
    }
    /// Blocks on the gate `update`.
    fn update<'a>(
        &'a self,
        progress: &'a watch::Sender<Progress>,
    ) -> BoxFuture<'a, Result<(), Error>> {
        Box::pin(async move {
            self.updates_started.fetch_add(1, Ordering::SeqCst);
            let gate = self.gates.lock().unwrap().remove("update");
            let n = self.running.fetch_add(1, Ordering::SeqCst) + 1;
            self.max_running.fetch_max(n, Ordering::SeqCst);
            let _guard = RunGuard(self);
            progress.send_replace(Progress {
                percent: Some(50.0),
                ..Default::default()
            });
            if let Some(g) = gate {
                g.await
                    .unwrap_or(Err(Error::Failed("gate dropped".into())))?;
            }
            Ok(())
        })
    }
    fn search<'a>(
        &'a self,
        query: &'a str,
        limit: usize,
    ) -> BoxFuture<'a, Result<Vec<RemoteTrack>, Error>> {
        Box::pin(async move {
            Ok((0..limit)
                .map(|i| RemoteTrack {
                    id: format!("{query}{i}"),
                    title: format!("Title {i}"),
                    uploader: Some("Up".into()),
                    duration_ms: Some(1000),
                    url: None,
                })
                .collect())
        })
    }
    fn download<'a>(
        &'a self,
        track: &'a RemoteTrack,
        work_dir: &'a Path,
        progress: &'a watch::Sender<Progress>,
    ) -> BoxFuture<'a, Result<Download, Error>> {
        Box::pin(async move {
            let gate = self.gates.lock().unwrap().remove(&track.id);
            let n = self.running.fetch_add(1, Ordering::SeqCst) + 1;
            self.max_running.fetch_max(n, Ordering::SeqCst);
            let _guard = RunGuard(self);
            progress.send_replace(Progress {
                percent: Some(50.0),
                ..Default::default()
            });
            if let Some(g) = gate {
                g.await
                    .unwrap_or(Err(Error::Failed("gate dropped".into())))?;
            }
            std::fs::write(work_dir.join(format!("{}.temp.m4a", track.id)), "tmp").unwrap();
            let path = match track.id.as_str() {
                "outside" => {
                    let p = work_dir.parent().unwrap().with_extension("outside.m4a");
                    std::fs::write(&p, "audio").unwrap();
                    p
                }
                "nofile" => work_dir.join("nofile.m4a"),
                id => {
                    let p = work_dir.join(format!("{id}.m4a"));
                    std::fs::write(&p, "audio").unwrap();
                    p
                }
            };
            Ok(Download {
                path,
                meta: Some(TrackMeta {
                    title: track.title.clone(),
                    ..TrackMeta::default()
                }),
            })
        })
    }
}

struct Dirs {
    _tmp: tempfile::TempDir,
    dest: PathBuf,
    work: PathBuf,
}

impl Dirs {
    fn work_empty(&self) -> bool {
        std::fs::read_dir(&self.work).map_or(true, |mut d| d.next().is_none())
    }
}

fn manager(fake: &Arc<Fake>) -> (ProviderManager, Dirs) {
    let tmp = tempfile::tempdir().unwrap();
    let dest = tmp.path().join("dest");
    let work = tmp.path().join("work");
    let m = ProviderManager::new(
        vec![fake.clone() as Arc<dyn Provider>],
        dest.clone(),
        work.clone(),
    );
    (
        m,
        Dirs {
            _tmp: tmp,
            dest,
            work,
        },
    )
}

async fn next_event(rx: &mut broadcast::Receiver<Event>) -> Event {
    tokio::time::timeout(Duration::from_secs(2), rx.recv())
        .await
        .expect("event timeout")
        .expect("event")
}

/// Skips `Updated` events until a finished/failed one.
async fn next_final(rx: &mut broadcast::Receiver<Event>) -> Event {
    loop {
        match next_event(rx).await {
            Event::Updated(_) => {}
            e => return e,
        }
    }
}

async fn settle() {
    for _ in 0..20 {
        tokio::task::yield_now().await;
    }
}

#[tokio::test]
async fn lists_providers_and_checks_names() {
    let fake = Fake::new(true);
    let (m, _) = manager(&fake);
    assert_eq!(
        m.providers(),
        vec![ProviderInfo {
            name: "fake".into(),
            available: true,
            status: Default::default(),
            update: None,
        }]
    );
    assert_eq!(
        m.search("nope", "q", 1).await,
        Err(Error::UnknownProvider("nope".into()))
    );
    assert_eq!(
        m.download("nope", "x").unwrap_err(),
        Error::UnknownProvider("nope".into())
    );
}

#[tokio::test]
async fn unavailable_provider_refuses_work() {
    let fake = Fake::new(false);
    let (m, _) = manager(&fake);
    assert!(!m.providers()[0].available);
    assert_eq!(
        m.search("fake", "q", 1).await,
        Err(Error::Unavailable("fake".into()))
    );
    assert_eq!(
        m.download("fake", "x").unwrap_err(),
        Error::Unavailable("fake".into())
    );
}

#[tokio::test]
async fn download_uses_search_metadata_and_emits_events() {
    let fake = Fake::new(true);
    let (m, dir) = manager(&fake);
    let mut rx = m.subscribe();
    let found = m.search("fake", "q", 2).await.unwrap();
    assert_eq!(found.len(), 2);

    let gate = fake.gate("q1");
    let job = m.download("fake", "q1").unwrap();
    assert_eq!(job.state, JobState::Queued);
    assert_eq!(job.track.title, "Title 1");

    let Event::Updated(j) = next_event(&mut rx).await else {
        panic!()
    };
    assert_eq!(j.state, JobState::Queued);
    let Event::Updated(j) = next_event(&mut rx).await else {
        panic!()
    };
    assert_eq!(j.state, JobState::Running);
    let Event::Updated(j) = next_event(&mut rx).await else {
        panic!()
    };
    assert_eq!(j.progress.percent, Some(50.0));

    gate.send(Ok(())).unwrap();
    let Event::Finished(j) = next_final(&mut rx).await else {
        panic!()
    };
    assert_eq!(j.state, JobState::Done);
    assert_eq!(j.path, Some(dir.dest.join("q1.m4a")));
    assert_eq!(j.meta.as_ref().unwrap().title, "Title 1");
    assert_eq!(j.progress.percent, Some(50.0));
    let names: Vec<_> = std::fs::read_dir(&dir.dest)
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(names, ["q1.m4a"], "only the finished file reaches dest");
    assert!(
        dir.work_empty(),
        "the work folder and its leftovers are removed"
    );
    assert_eq!(m.jobs(), vec![j]);
}

#[tokio::test]
async fn download_without_search_uses_the_id_as_title() {
    let fake = Fake::new(true);
    let (m, _) = manager(&fake);
    let job = m.download("fake", "abc").unwrap();
    assert_eq!(job.track, RemoteTrack::from_id("abc"));
}

#[tokio::test]
async fn failure_emits_failed_with_the_error() {
    let fake = Fake::new(true);
    let (m, _) = manager(&fake);
    let mut rx = m.subscribe();
    let gate = fake.gate("x");
    m.download("fake", "x").unwrap();
    gate.send(Err(Error::Failed("boom".into()))).unwrap();
    let Event::Failed(j) = next_final(&mut rx).await else {
        panic!()
    };
    assert_eq!(j.state, JobState::Failed);
    assert_eq!(j.error.as_deref(), Some("boom"));
    assert_eq!(j.path, None);
}

#[tokio::test]
async fn at_most_two_run_at_once_in_fifo_order() {
    let fake = Fake::new(true);
    let (m, _) = manager(&fake);
    let mut rx = m.subscribe();
    let gates: Vec<_> = ["a", "b", "c"].iter().map(|id| fake.gate(id)).collect();
    for id in ["a", "b", "c"] {
        m.download("fake", id).unwrap();
    }
    settle().await;
    let states: Vec<_> = m.jobs().iter().map(|j| j.state).collect();
    assert_eq!(
        states,
        vec![JobState::Running, JobState::Running, JobState::Queued]
    );

    let mut gates = gates.into_iter();
    gates.next().unwrap().send(Ok(())).unwrap();
    assert!(matches!(next_final(&mut rx).await, Event::Finished(j) if j.track.id == "a"));
    settle().await;
    assert_eq!(m.jobs()[2].state, JobState::Running);
    for g in gates {
        g.send(Ok(())).unwrap();
    }
    next_final(&mut rx).await;
    next_final(&mut rx).await;
    assert_eq!(fake.max_running.load(Ordering::SeqCst), MAX_CONCURRENT);
}

#[tokio::test]
async fn same_track_while_active_returns_the_existing_job() {
    let fake = Fake::new(true);
    let (m, _) = manager(&fake);
    let mut rx = m.subscribe();
    let gate = fake.gate("x");
    let a = m.download("fake", "x").unwrap();
    let b = m.download("fake", "x").unwrap();
    assert_eq!(a.id, b.id);
    assert_eq!(m.jobs().len(), 1);
    gate.send(Ok(())).unwrap();
    let Event::Finished(done) = next_final(&mut rx).await else {
        panic!()
    };
    std::fs::remove_file(done.path.unwrap()).unwrap();
    // Finished, but its file is gone: a new request makes a new job.
    let c = m.download("fake", "x").unwrap();
    assert_ne!(c.id, a.id);
}

#[tokio::test]
async fn done_job_with_its_file_is_reused() {
    let fake = Fake::new(true);
    let (m, _) = manager(&fake);
    let mut rx = m.subscribe();
    let id = "dedup-done";
    let a = m.download("fake", id).unwrap();
    let Event::Finished(done) = next_final(&mut rx).await else {
        panic!()
    };
    assert_eq!(done.id, a.id);
    let path = done.path.clone().unwrap();
    assert!(path.is_file());

    let b = m.download("fake", id).unwrap();
    assert_eq!(b, done, "the done job, unchanged");
    settle().await;
    assert!(rx.try_recv().is_err(), "no event for a reused job");
    assert_eq!(m.jobs().len(), 1);

    // File deleted: download again.
    std::fs::remove_file(&path).unwrap();
    let c = m.download("fake", id).unwrap();
    assert_ne!(c.id, a.id);
    assert_eq!(c.state, JobState::Queued);
    // The newest done job wins once it has a file again.
    let Event::Finished(done2) = next_final(&mut rx).await else {
        panic!()
    };
    assert_eq!(done2.path.as_ref(), Some(&path));
    assert_eq!(m.download("fake", id).unwrap().id, done2.id);
}

#[tokio::test]
async fn a_taken_name_gets_a_suffix() {
    let fake = Fake::new(true);
    let (m, dir) = manager(&fake);
    let mut rx = m.subscribe();
    std::fs::create_dir_all(&dir.dest).unwrap();
    std::fs::write(dir.dest.join("x.m4a"), "mine").unwrap();
    m.download("fake", "x").unwrap();
    let Event::Finished(j) = next_final(&mut rx).await else {
        panic!()
    };
    assert_eq!(j.path, Some(dir.dest.join("x (2).m4a")));
    assert_eq!(
        std::fs::read_to_string(dir.dest.join("x.m4a")).unwrap(),
        "mine"
    );
}

#[tokio::test]
async fn a_result_outside_the_work_folder_or_missing_fails() {
    for (id, want) in [
        ("outside", "fake: result path is not inside the work folder"),
        ("nofile", "fake: result path is not inside the work folder"),
    ] {
        let fake = Fake::new(true);
        let (m, dir) = manager(&fake);
        let mut rx = m.subscribe();
        m.download("fake", id).unwrap();
        let Event::Failed(j) = next_final(&mut rx).await else {
            panic!()
        };
        let err = j.error.unwrap();
        assert!(err.starts_with(want), "{id}: {err}");
        assert!(!dir.dest.exists() || std::fs::read_dir(&dir.dest).unwrap().next().is_none());
        assert!(dir.work_empty());
    }
}

#[tokio::test]
async fn failed_and_cancelled_downloads_remove_their_work_folder() {
    let fake = Fake::new(true);
    let (m, dir) = manager(&fake);
    let mut rx = m.subscribe();
    let gate = fake.gate("x");
    m.download("fake", "x").unwrap();
    gate.send(Err(Error::Failed("boom".into()))).unwrap();
    next_final(&mut rx).await;
    assert!(dir.work_empty());

    let _gate = fake.gate("y");
    m.download("fake", "y").unwrap();
    settle().await;
    assert!(!dir.work_empty(), "a running download has its folder");
    m.shutdown();
    settle().await;
    assert!(dir.work_empty());
}

#[tokio::test]
async fn shutdown_drops_running_downloads_and_refuses_new_ones() {
    let fake = Fake::new(true);
    let (m, _) = manager(&fake);
    let _g1 = fake.gate("a");
    let _g2 = fake.gate("b");
    let _g3 = fake.gate("c");
    for id in ["a", "b", "c"] {
        m.download("fake", id).unwrap();
    }
    settle().await;
    assert_eq!(fake.running.load(Ordering::SeqCst), 2);
    m.shutdown();
    settle().await;
    assert_eq!(fake.running.load(Ordering::SeqCst), 0);
    assert_eq!(fake.dropped.load(Ordering::SeqCst), 2);
    assert!(m.jobs().iter().all(|j| j.state == JobState::Failed));
    assert!(m.download("fake", "d").is_err());
}

#[test]
fn prune_keeps_active_and_newest_finished() {
    let job = |id, state| Job {
        info: DownloadJob {
            id,
            provider: "fake".into(),
            track: RemoteTrack::from_id("x"),
            state,
            progress: Progress::default(),
            path: None,
            meta: None,
            error: None,
        },
        task: None,
    };
    let mut jobs = vec![job(0, JobState::Running)];
    jobs.extend((1..=MAX_FINISHED as u64 + 2).map(|i| job(i, JobState::Done)));
    prune(&mut jobs);
    assert_eq!(jobs.len(), MAX_FINISHED + 1);
    assert_eq!(jobs[0].info.id, 0);
    assert_eq!(jobs[1].info.id, 3);
}

/// The next `ProviderChanged` event (download events are skipped).
async fn next_changed(rx: &mut broadcast::Receiver<Event>) -> ProviderInfo {
    loop {
        if let Event::ProviderChanged(info) = next_event(rx).await {
            return info;
        }
    }
}

#[tokio::test]
async fn update_checks_the_provider_name() {
    let fake = Fake::new(true);
    let (m, _) = manager(&fake);
    assert_eq!(
        m.update("nope").unwrap_err(),
        Error::UnknownProvider("nope".into())
    );
    assert_eq!(fake.updates_started.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn update_reports_progress_and_success() {
    // Unavailable providers can update (that may make them available).
    let fake = Fake::new(false);
    let gate = fake.gate("update");
    let (m, _) = manager(&fake);
    let mut rx = m.subscribe();
    let info = m.update("fake").unwrap();
    assert!(info.update.unwrap().running);
    assert!(next_changed(&mut rx).await.update.unwrap().running);
    let progressed = next_changed(&mut rx).await.update.unwrap();
    assert_eq!(progressed.progress.percent, Some(50.0));

    // A second request while running returns the same update.
    let again = m.update("fake").unwrap();
    assert_eq!(again.update.unwrap().progress.percent, Some(50.0));
    settle().await;
    assert_eq!(fake.updates_started.load(Ordering::SeqCst), 1);

    gate.send(Ok(())).unwrap();
    let done = next_changed(&mut rx).await;
    assert_eq!(done.update, None);
    assert_eq!(m.providers()[0].update, None);
}

#[tokio::test]
async fn failed_update_is_kept_until_the_next_one() {
    let fake = Fake::new(true);
    let gate = fake.gate("update");
    let (m, _) = manager(&fake);
    let mut rx = m.subscribe();
    m.update("fake").unwrap();
    gate.send(Err(Error::Failed("boom".into()))).unwrap();
    let failed = loop {
        let u = next_changed(&mut rx).await.update.unwrap();
        if !u.running {
            break u;
        }
    };
    assert_eq!(failed.error.as_deref(), Some("boom"));
    assert_eq!(failed.progress.percent, Some(50.0));
    assert_eq!(m.providers()[0].update, Some(failed));

    // Retrying replaces the failed entry (no gate: succeeds at once).
    m.update("fake").unwrap();
    loop {
        if next_changed(&mut rx).await.update.is_none() {
            break;
        }
    }
    assert_eq!(fake.updates_started.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn shutdown_cancels_updates() {
    let fake = Fake::new(true);
    let _gate = fake.gate("update");
    let (m, _) = manager(&fake);
    m.update("fake").unwrap();
    settle().await;
    m.shutdown();
    settle().await;
    assert_eq!(fake.dropped.load(Ordering::SeqCst), 1);
    assert_eq!(fake.running.load(Ordering::SeqCst), 0);
    let update = m.providers()[0].update.clone().unwrap();
    assert!(!update.running);
    assert_eq!(update.error.as_deref(), Some("cancelled"));
    assert_eq!(
        m.update("fake").unwrap_err(),
        Error::Unavailable("fake".into())
    );
}
