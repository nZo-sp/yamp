//! [`ProviderManager`]: the provider registry and the download job queue.
//!
//! Jobs run as tokio tasks, at most [`MAX_CONCURRENT`] at a time (FIFO via a fair
//! semaphore). Job state lives in memory only; finished jobs beyond [`MAX_FINISHED`] are
//! dropped oldest first. Providers can also install a dependency on request (one install
//! per provider at a time, see [`ProviderManager::install`]).

use std::collections::VecDeque;
use std::path::PathBuf;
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
    /// When failed for lack of a component ([`Error::Needs`]): that component.
    pub needs: Option<String>,
}

/// A job changed. Each carries the job's full state.
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    /// Queued, started, or progressed (progress is throttled to one event per 250 ms).
    Updated(DownloadJob),
    Finished(DownloadJob),
    Failed(DownloadJob),
    /// A provider's install started, progressed (throttled like downloads), finished,
    /// failed or was cancelled. Carries the provider's new state.
    ProviderChanged(ProviderInfo),
}

#[derive(Debug, Clone, PartialEq)]
pub struct ProviderInfo {
    pub name: String,
    pub available: bool,
    pub status: crate::ProviderStatus,
    /// The running or last failed install; cleared when one succeeds.
    pub install: Option<Install>,
}

/// A dependency install ([`ProviderManager::install`]).
#[derive(Debug, Clone, PartialEq)]
pub struct Install {
    pub component: String,
    pub running: bool,
    pub progress: Progress,
    /// Why it failed (`cancelled` if cancelled); `None` while running.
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
}

struct State {
    jobs: Vec<Job>,
    next_id: JobId,
    dest_dir: PathBuf,
    tracks: VecDeque<(String, RemoteTrack)>,
    /// Per provider name: the running or last failed install.
    installs: Vec<(String, Install, Option<AbortHandle>)>,
    shut_down: bool,
}

struct Job {
    info: DownloadJob,
    task: Option<AbortHandle>,
}

impl ProviderManager {
    /// `dest_dir`: where downloads go (created on demand).
    pub fn new(providers: Vec<Arc<dyn Provider>>, dest_dir: PathBuf) -> Self {
        Self {
            inner: Arc::new(Inner {
                providers,
                state: Mutex::new(State {
                    jobs: Vec::new(),
                    next_id: 1,
                    dest_dir,
                    tracks: VecDeque::new(),
                    installs: Vec::new(),
                    shut_down: false,
                }),
                permits: Arc::new(Semaphore::new(MAX_CONCURRENT)),
                events: broadcast::channel(EVENT_CAPACITY).0,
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

    /// Starts installing `component` for `provider` in the background (spec 023, M8) and
    /// returns the provider's state. A running install of the same provider is returned as
    /// is. `component` must be in the provider's `installable` list. Must be called inside
    /// a tokio runtime.
    pub fn install(&self, provider: &str, component: &str) -> Result<ProviderInfo, Error> {
        let p = self.inner.find(provider)?;
        {
            let mut st = self.inner.lock();
            if st.shut_down {
                return Err(Error::Unavailable(provider.to_owned()));
            }
            let running = st
                .installs
                .iter()
                .any(|(n, i, _)| n == provider && i.running);
            if !running {
                if !p.status().installable.iter().any(|c| c == component) {
                    return Err(Error::Invalid(format!(
                        "{provider}: {component} can't be installed"
                    )));
                }
                st.installs.retain(|(n, _, _)| n != provider);
                let task = tokio::spawn(run_install(
                    self.inner.clone(),
                    p.clone(),
                    component.to_owned(),
                ));
                let install = Install {
                    component: component.to_owned(),
                    running: true,
                    progress: Progress::default(),
                    error: None,
                };
                st.installs
                    .push((provider.to_owned(), install, Some(task.abort_handle())));
                drop(st);
                tracing::info!(provider, component, "install started");
                let info = self.inner.info(p.as_ref());
                self.inner.emit(Event::ProviderChanged(info.clone()));
                return Ok(info);
            }
        }
        Ok(self.inner.info(p.as_ref()))
    }

    /// Cancels `provider`'s running install (its future is dropped, which removes partial
    /// files); the install is then failed with `cancelled`. No-op if none is running.
    pub fn cancel_install(&self, provider: &str) -> Result<ProviderInfo, Error> {
        let p = self.inner.find(provider)?;
        let cancelled = {
            let mut st = self.inner.lock();
            match st
                .installs
                .iter_mut()
                .find(|(n, i, _)| n == provider && i.running)
            {
                Some((_, install, task)) => {
                    if let Some(t) = task.take() {
                        t.abort();
                    }
                    install.running = false;
                    install.error = Some("cancelled".into());
                    true
                }
                None => false,
            }
        };
        let info = self.inner.info(p.as_ref());
        if cancelled {
            tracing::info!(provider, "install cancelled");
            self.inner.emit(Event::ProviderChanged(info.clone()));
        }
        Ok(info)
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
            needs: None,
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

    /// Cancels every queued and running job (their download futures are dropped, which
    /// kills child processes) and refuses new ones. No events are emitted for them.
    pub fn shutdown(&self) {
        let mut st = self.inner.lock();
        st.shut_down = true;
        self.inner.permits.close();
        for (_, install, task) in &mut st.installs {
            if let Some(task) = task.take() {
                task.abort();
            }
            if install.running {
                install.running = false;
                install.error = Some("cancelled".into());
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
        let install = self
            .lock()
            .installs
            .iter()
            .find(|(n, _, _)| *n == name)
            .map(|(_, i, _)| i.clone());
        ProviderInfo {
            name,
            available: p.available(),
            status: p.status(),
            install,
        }
    }

    /// Applies `f` to `provider`'s running install; `false` if there is none (cancelled).
    fn update_install(&self, provider: &str, f: impl FnOnce(&mut Install)) -> bool {
        let mut st = self.lock();
        match st
            .installs
            .iter_mut()
            .find(|(n, i, _)| n == provider && i.running)
        {
            Some((_, install, _)) => {
                f(install);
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
                    if let Error::Needs { component, .. } = e {
                        job.info.needs = Some(component);
                    }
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
    let (tx, mut rx) = watch::channel(Progress::default());
    let download = provider.download(&job.track, &dir, &tx);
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
    // Keep the last reported progress on the finished job.
    let p = rx.borrow().clone();
    inner.update(id, |j| j.progress = p);
    inner.finish(id, result);
}

async fn run_install(inner: Arc<Inner>, provider: Arc<dyn Provider>, component: String) {
    let name = provider.name().to_owned();
    let (tx, mut rx) = watch::channel(Progress::default());
    let install = provider.install(&component, &tx);
    tokio::pin!(install);
    let mut last_emit: Option<Instant> = None;
    let result = loop {
        tokio::select! {
            r = &mut install => break r,
            Ok(()) = rx.changed() => {
                let p = rx.borrow_and_update().clone();
                if inner.update_install(&name, |i| i.progress = p)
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
            .installs
            .iter()
            .position(|(n, i, _)| *n == name && i.running)
        else {
            return; // cancelled meanwhile
        };
        match &result {
            Ok(()) => {
                st.installs.remove(pos);
            }
            Err(e) => {
                let (_, install, task) = &mut st.installs[pos];
                install.running = false;
                install.error = Some(e.to_string());
                *task = None;
            }
        }
    }
    match result {
        Ok(()) => tracing::info!(provider = %name, component, "install finished"),
        Err(e) => tracing::warn!(provider = %name, component, "install failed: {e}"),
    }
    inner.emit(Event::ProviderChanged(inner.info(provider.as_ref())));
}

#[cfg(test)]
#[path = "manager_tests.rs"]
mod tests;
