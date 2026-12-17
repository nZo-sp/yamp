//! [`ProviderManager`]: the provider registry and the download job queue.
//!
//! Jobs run as tokio tasks, at most [`MAX_CONCURRENT`] at a time (FIFO via a fair
//! semaphore). Job state lives in memory only; finished jobs beyond [`MAX_FINISHED`] are
//! dropped oldest first. Each download runs in its own work folder under `work_root`
//! (outside the library); only the finished file is moved into `dest_dir`. Providers can also update themselves (one update per provider at a
//! time, see [`ProviderManager::update`]).

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use tokio::sync::{Semaphore, broadcast, watch};
use tokio::task::AbortHandle;

use crate::{Download, Error, Progress, Provider, RemoteTrack, TrackMeta};

/// Downloads running at the same time.
pub const MAX_CONCURRENT: usize = 2;
/// Finished (done/failed) jobs kept in the list.
pub const MAX_FINISHED: usize = 100;
/// Search results remembered so a download by id gets the track's metadata.
const TRACK_CACHE: usize = 500;
/// Minimum gap between two progress events of one job.
const PROGRESS_EVERY: Duration = Duration::from_millis(250);
const EVENT_CAPACITY: usize = 256;

pub type JobId = u64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobState {
    Queued,
    Running,
    Done,
    Failed,
}

impl JobState {
    pub fn is_finished(self) -> bool {
        matches!(self, Self::Done | Self::Failed)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct DownloadJob {
    pub id: JobId,
    pub provider: String,
    pub track: RemoteTrack,
    pub state: JobState,
    pub progress: Progress,
    /// Set when `state == Done`.
    pub path: Option<PathBuf>,
    /// Metadata the provider resolved (only when `state == Done`, and not always).
    pub meta: Option<TrackMeta>,
    /// Set when `state == Failed`.
    pub error: Option<String>,
}

/// A job changed. Each carries the job's full state.
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    /// Queued, started, or progressed (progress is throttled to one event per 250 ms).
    Updated(DownloadJob),
    Finished(DownloadJob),
    Failed(DownloadJob),
    /// A provider's update started, progressed (throttled like downloads), finished or
    /// failed. Carries the provider's new state.
    ProviderChanged(ProviderInfo),
}

#[derive(Debug, Clone, PartialEq)]
pub struct ProviderInfo {
    pub name: String,
    pub available: bool,
    pub status: crate::ProviderStatus,
    /// The running or last failed update; cleared when one succeeds.
    pub update: Option<Update>,
}

/// A provider self-update ([`ProviderManager::update`]).
#[derive(Debug, Clone, PartialEq)]
pub struct Update {
    pub running: bool,
    pub progress: Progress,
    /// Why it failed (`cancelled` after shutdown); `None` while running.
    pub error: Option<String>,
}

/// Cloneable handle; all clones share the registry and jobs.
#[derive(Clone)]
pub struct ProviderManager {
    inner: Arc<Inner>,
}

struct Inner {
    providers: Vec<Arc<dyn Provider>>,
    state: Mutex<State>,
    permits: Arc<Semaphore>,
    events: broadcast::Sender<Event>,
    work_root: PathBuf,
}

struct State {
    jobs: Vec<Job>,
    next_id: JobId,
    dest_dir: PathBuf,
    tracks: VecDeque<(String, RemoteTrack)>,
    /// Per provider name: the running or last failed update.
    updates: Vec<(String, Update, Option<AbortHandle>)>,
    shut_down: bool,
}

struct Job {
    info: DownloadJob,
    task: Option<AbortHandle>,
}

impl ProviderManager {
    /// `dest_dir`: where finished downloads go (created on demand). `work_root`: where each
    /// download gets its own work folder; keep it outside the library.
    pub fn new(providers: Vec<Arc<dyn Provider>>, dest_dir: PathBuf, work_root: PathBuf) -> Self {
        Self {
            inner: Arc::new(Inner {
                providers,
                state: Mutex::new(State {
                    jobs: Vec::new(),
                    next_id: 1,
                    dest_dir,
                    tracks: VecDeque::new(),
                    updates: Vec::new(),
                    shut_down: false,
                }),
                permits: Arc::new(Semaphore::new(MAX_CONCURRENT)),
                events: broadcast::channel(EVENT_CAPACITY).0,
                work_root,
            }),
        }
    }

    pub fn providers(&self) -> Vec<ProviderInfo> {
        self.inner
            .providers
            .iter()
            .map(|p| self.inner.info(p.as_ref()))
            .collect()
    }

    /// Starts updating `provider` in the background (spec 044) and returns its state. A
    /// running update of the same provider is returned as is. Must be called inside a
    /// tokio runtime.
    pub fn update(&self, provider: &str) -> Result<ProviderInfo, Error> {
        let p = self.inner.find(provider)?;
        let mut st = self.inner.lock();
        if st.shut_down {
            return Err(Error::Unavailable(provider.to_owned()));
        }
        if st
            .updates
            .iter()
            .any(|(n, u, _)| n == provider && u.running)
        {
            drop(st);
            return Ok(self.inner.info(p.as_ref()));
        }
        st.updates.retain(|(n, _, _)| n != provider);
        let task = tokio::spawn(run_update(self.inner.clone(), p.clone()));
        let update = Update {
            running: true,
            progress: Progress::default(),
            error: None,
        };
        st.updates
            .push((provider.to_owned(), update, Some(task.abort_handle())));
        drop(st);
        tracing::info!(provider, "update started");
        let info = self.inner.info(p.as_ref());
        self.inner.emit(Event::ProviderChanged(info.clone()));
        Ok(info)
    }

    /// Emits `ProviderChanged` for `provider`, for a state change made outside the manager
    /// (e.g. an external provider's first `info`). Unknown names are ignored.
    pub fn notify_changed(&self, provider: &str) {
        if let Ok(p) = self.inner.find(provider) {
            self.inner
                .emit(Event::ProviderChanged(self.inner.info(p.as_ref())));
        }
    }

    pub fn subscribe(&self) -> broadcast::Receiver<Event> {
        self.inner.events.subscribe()
    }

    /// New downloads go here; jobs already started keep their folder.
    pub fn set_dest_dir(&self, dir: PathBuf) {
        self.inner.lock().dest_dir = dir;
    }

    pub fn dest_dir(&self) -> PathBuf {
        self.inner.lock().dest_dir.clone()
    }

    /// All jobs, oldest first.
    pub fn jobs(&self) -> Vec<DownloadJob> {
        self.inner
            .lock()
            .jobs
            .iter()
            .map(|j| j.info.clone())
            .collect()
    }

    pub async fn search(
        &self,
        provider: &str,
        query: &str,
        limit: usize,
    ) -> Result<Vec<RemoteTrack>, Error> {
        let p = self.inner.usable(provider)?;
        let tracks = p.search(query, limit).await?;
        let mut st = self.inner.lock();
        for t in &tracks {
            st.tracks.retain(|(n, c)| !(n == provider && c.id == t.id));
            st.tracks.push_back((provider.to_owned(), t.clone()));
        }
        while st.tracks.len() > TRACK_CACHE {
            st.tracks.pop_front();
        }
        Ok(tracks)
    }

    /// Queues a download of `id`. If the same track is already queued or running, or done
    /// and its file still exists, returns that job instead (no event). Must be called
    /// inside a tokio runtime.
    pub fn download(&self, provider: &str, id: &str) -> Result<DownloadJob, Error> {
        let p = self.inner.usable(provider)?;
        let mut st = self.inner.lock();
        if st.shut_down {
            return Err(Error::Unavailable(provider.to_owned()));
        }
        let same = |j: &&Job| j.info.provider == provider && j.info.track.id == id;
        let active = st
            .jobs
            .iter()
            .find(|j| same(j) && !j.info.state.is_finished());
        let done = || {
            st.jobs.iter().rev().find(|j| {
                same(j)
                    && j.info.state == JobState::Done
                    && j.info.path.as_deref().is_some_and(|p| p.is_file())
            })
        };
        if let Some(j) = active.or_else(done) {
            return Ok(j.info.clone());
        }
        let track = st
            .tracks
            .iter()
            .rev()
            .find(|(n, t)| n == provider && t.id == id)
            .map(|(_, t)| t.clone())
            .unwrap_or_else(|| RemoteTrack::from_id(id));
        let info = DownloadJob {
            id: st.next_id,
            provider: provider.to_owned(),
            track,
            state: JobState::Queued,
            progress: Progress::default(),
            path: None,
            meta: None,
            error: None,
        };
        st.next_id += 1;
        let task = tokio::spawn(run_job(
            self.inner.clone(),
            p,
            info.clone(),
            st.dest_dir.clone(),
        ));
        st.jobs.push(Job {
            info: info.clone(),
            task: Some(task.abort_handle()),
        });
        drop(st);
        self.inner.emit(Event::Updated(info.clone()));
        Ok(info)
    }

    /// Cancels every queued and running job and update (their futures are dropped, which
    /// kills child processes) and refuses new ones. No events are emitted for them.
    pub fn shutdown(&self) {
        let mut st = self.inner.lock();
        st.shut_down = true;
        self.inner.permits.close();
        for (_, update, task) in &mut st.updates {
            if let Some(task) = task.take() {
                task.abort();
            }
            if update.running {
                update.running = false;
                update.error = Some("cancelled".into());
            }
        }
        for j in &mut st.jobs {
            if let Some(task) = j.task.take() {
                task.abort();
            }
            if !j.info.state.is_finished() {
                j.info.state = JobState::Failed;
                j.info.error = Some("cancelled".into());
            }
        }
    }
}

impl Inner {
    fn lock(&self) -> MutexGuard<'_, State> {
        // A panic while holding the lock leaves plain data behind; keep going.
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn emit(&self, ev: Event) {
        // No subscribers is fine.
        let _ = self.events.send(ev);
    }

    fn find(&self, name: &str) -> Result<Arc<dyn Provider>, Error> {
        self.providers
            .iter()
            .find(|p| p.name() == name)
            .cloned()
            .ok_or_else(|| Error::UnknownProvider(name.to_owned()))
    }

    fn info(&self, p: &dyn Provider) -> ProviderInfo {
        let name = p.name().to_owned();
        let update = self
            .lock()
            .updates
            .iter()
            .find(|(n, _, _)| *n == name)
            .map(|(_, u, _)| u.clone());
        ProviderInfo {
            name,
            available: p.available(),
            status: p.status(),
            update,
        }
    }

    /// Applies `f` to `provider`'s running update; `false` if there is none (shut down).
    fn with_update(&self, provider: &str, f: impl FnOnce(&mut Update)) -> bool {
        let mut st = self.lock();
        match st
            .updates
            .iter_mut()
            .find(|(n, u, _)| n == provider && u.running)
        {
            Some((_, update, _)) => {
                f(update);
                true
            }
            None => false,
        }
    }

    fn usable(&self, name: &str) -> Result<Arc<dyn Provider>, Error> {
        let p = self.find(name)?;
        if !p.available() {
            return Err(Error::Unavailable(name.to_owned()));
        }
        Ok(p)
    }

    /// Applies `f` to job `id` and returns the new state (`None` if the job is gone).
    fn update(&self, id: JobId, f: impl FnOnce(&mut DownloadJob)) -> Option<DownloadJob> {
        let mut st = self.lock();
        let job = st.jobs.iter_mut().find(|j| j.info.id == id)?;
        f(&mut job.info);
        Some(job.info.clone())
    }

    fn finish(&self, id: JobId, result: Result<Download, Error>) {
        let job = {
            let mut st = self.lock();
            let Some(job) = st.jobs.iter_mut().find(|j| j.info.id == id) else {
                return;
            };
            job.task = None;
            match result {
                Ok(d) => {
                    job.info.state = JobState::Done;
                    job.info.path = Some(d.path);
                    job.info.meta = d.meta;
                }
                Err(e) => {
                    job.info.state = JobState::Failed;
                    job.info.error = Some(e.to_string());
                }
            }
            let info = job.info.clone();
            prune(&mut st.jobs);
            info
        };
        match job.state {
            JobState::Done => {
                tracing::info!(id, path = ?job.path, "download finished");
                self.emit(Event::Finished(job));
            }
            _ => {
                tracing::warn!(id, error = ?job.error, "download failed");
                self.emit(Event::Failed(job));
            }
        }
    }
}

/// Drops the oldest finished jobs beyond [`MAX_FINISHED`].
fn prune(jobs: &mut Vec<Job>) {
    let mut excess = jobs
        .iter()
        .filter(|j| j.info.state.is_finished())
        .count()
        .saturating_sub(MAX_FINISHED);
    jobs.retain(|j| {
        if excess > 0 && j.info.state.is_finished() {
            excess -= 1;
            false
        } else {
            true
        }
    });
}

async fn run_job(inner: Arc<Inner>, provider: Arc<dyn Provider>, job: DownloadJob, dir: PathBuf) {
    let Ok(_permit) = inner.permits.clone().acquire_owned().await else {
        return; // shut down
    };
    let id = job.id;
    if let Some(j) = inner.update(id, |j| j.state = JobState::Running) {
        inner.emit(Event::Updated(j));
    }
    if let Err(e) = std::fs::create_dir_all(&dir) {
        let msg = format!("cannot create {}: {e}", dir.display());
        inner.finish(id, Err(Error::Failed(msg)));
        return;
    }
    let work_dir = match crate::workdir::create(&inner.work_root, provider.name()) {
        Ok(d) => d,
        Err(e) => {
            let msg = format!(
                "cannot create a work folder in {}: {e}",
                inner.work_root.display()
            );
            inner.finish(id, Err(Error::Failed(msg)));
            return;
        }
    };
    // Declared before `download`, so a cancelled download is dropped first.
    let cleanup = crate::workdir::RemoveOnDrop(work_dir.clone());
    let (tx, mut rx) = watch::channel(Progress::default());
    let download = provider.download(&job.track, &work_dir, &tx);
    tokio::pin!(download);
    let mut last_emit: Option<Instant> = None;
    let result = loop {
        tokio::select! {
            r = &mut download => break r,
            // `tx` lives in this scope, so `changed` never errors.
            Ok(()) = rx.changed() => {
                let p = rx.borrow_and_update().clone();
                let Some(j) = inner.update(id, |j| j.progress = p) else { continue };
                if last_emit.is_none_or(|t| t.elapsed() >= PROGRESS_EVERY) {
                    last_emit = Some(Instant::now());
                    inner.emit(Event::Updated(j));
                }
            }
        }
    };
    let result = result.and_then(|d| take_result(provider.name(), &work_dir, &dir, d));
    drop(cleanup);
    // Keep the last reported progress on the finished job.
    let p = rx.borrow().clone();
    inner.update(id, |j| j.progress = p);
    inner.finish(id, result);
}

/// Moves the provider's file (which must be inside `work_dir`) into `dest_dir`.
fn take_result(
    provider: &str,
    work_dir: &Path,
    dest_dir: &Path,
    d: Download,
) -> Result<Download, Error> {
    let fail = |msg: String| Error::Failed(format!("{provider}: {msg}"));
    let file = crate::workdir::check_inside(work_dir, &d.path).map_err(fail)?;
    let path = crate::workdir::move_unique(&file, dest_dir)
        .map_err(|e| fail(format!("cannot move the download: {e}")))?;
    Ok(Download { path, ..d })
}

async fn run_update(inner: Arc<Inner>, provider: Arc<dyn Provider>) {
    let name = provider.name().to_owned();
    let (tx, mut rx) = watch::channel(Progress::default());
    let update = provider.update(&tx);
    tokio::pin!(update);
    let mut last_emit: Option<Instant> = None;
    let result = loop {
        tokio::select! {
            r = &mut update => break r,
            Ok(()) = rx.changed() => {
                let p = rx.borrow_and_update().clone();
                if inner.with_update(&name, |u| u.progress = p)
                    && last_emit.is_none_or(|t| t.elapsed() >= PROGRESS_EVERY)
                {
                    last_emit = Some(Instant::now());
                    inner.emit(Event::ProviderChanged(inner.info(provider.as_ref())));
                }
            }
        }
    };
    {
        let mut st = inner.lock();
        let Some(pos) = st
            .updates
            .iter()
            .position(|(n, u, _)| *n == name && u.running)
        else {
            return; // shut down meanwhile
        };
        match &result {
            Ok(()) => {
                st.updates.remove(pos);
            }
            Err(e) => {
                let (_, update, task) = &mut st.updates[pos];
                // Keep the last reported progress on the failed update.
                update.progress = rx.borrow().clone();
                update.running = false;
                update.error = Some(e.to_string());
                *task = None;
            }
        }
    }
    match result {
        Ok(()) => tracing::info!(provider = %name, "update finished"),
        Err(e) => tracing::warn!(provider = %name, "update failed: {e}"),
    }
    inner.emit(Event::ProviderChanged(inner.info(provider.as_ref())));
}

#[cfg(test)]
#[path = "manager_tests.rs"]
mod tests;
