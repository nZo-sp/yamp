//! Recorder methods (spec 047): the `recorder.*` handlers on top of
//! [`yamp_recorder::Recorder`], wire mapping, and the event sink that turns recorder events
//! into `recorder_state` / `recorder_level`.
//!
//! The recorder's calls block (file I/O, joining the capture thread), so they run on the
//! blocking pool.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use tokio::sync::broadcast;
use yamp_proto::{self as proto, ApiError, ErrorCode};
use yamp_recorder::{
    Error as RecError, RecState, Recorder, RecorderEvent, SaveJob, Session, SessionState, Status,
    TrackMeta,
};

use crate::dispatch::{Dispatcher, Push};

type ApiResult<T> = Result<T, ApiError>;

/// Sends recorder events to the clients.
pub fn event_sink(events: broadcast::Sender<Push>) -> yamp_recorder::recorder::EventSink {
    std::sync::Arc::new(move |ev| {
        let ev = match ev {
            RecorderEvent::State(s) => proto::Event::RecorderState(Box::new(status_dto(s))),
            RecorderEvent::Level(l) => proto::Event::RecorderLevel {
                left: yamp_audio::spectrum::level(l.left),
                right: yamp_audio::spectrum::level(l.right),
                elapsed_ms: l.elapsed_ms,
                bytes: l.bytes,
                dropped_frames: l.dropped_frames,
            },
        };
        let _ = events.send(Push::Event(ev));
    })
}

impl Dispatcher {
    async fn rec<T: Send + 'static>(
        &self,
        f: impl FnOnce(&Recorder) -> yamp_recorder::Result<T> + Send + 'static,
    ) -> ApiResult<T> {
        let r = self.recorder().clone();
        tokio::task::spawn_blocking(move || f(&r))
            .await
            .map_err(|e| ApiError::internal(e.to_string()))?
            .map_err(rec_err)
    }

    pub(crate) fn recorder_status(&self) -> proto::RecorderStatus {
        status_dto(self.recorder().status())
    }

    /// The source `recorder.start` uses without one: the saved source if it still exists,
    /// else the backend default.
    fn default_source(
        saved: Option<String>,
        r: &Recorder,
    ) -> yamp_recorder::Result<Option<String>> {
        let sources = r.sources()?;
        Ok(saved
            .filter(|s| sources.iter().any(|x| &x.id == s))
            .or_else(|| r.default_source()))
    }

    pub(crate) async fn recorder_sources(&self) -> ApiResult<Vec<proto::RecorderSource>> {
        let saved = self.settings().config().recorder.source;
        self.rec(move |r| {
            let default = Self::default_source(saved, r)?;
            Ok(r.sources()?
                .into_iter()
                .map(|s| proto::RecorderSource {
                    default: default.as_deref() == Some(s.id.as_str()),
                    id: s.id,
                    name: s.name,
                    kind: match s.kind {
                        yamp_audio::capture::SourceKind::Loopback => {
                            proto::RecorderSourceKind::Loopback
                        }
                        yamp_audio::capture::SourceKind::Input => proto::RecorderSourceKind::Input,
                    },
                })
                .collect())
        })
        .await
    }

    pub(crate) async fn recorder_start(
        &self,
        source: Option<String>,
    ) -> ApiResult<proto::RecorderStatus> {
        let saved = self.settings().config().recorder.source;
        // The preview plays through the output a loopback would record.
        if self.player_state().await?.preview.is_some()
            && self.recorder().status().state == RecState::Idle
        {
            self.send(yamp_player::Command::PreviewStop).await?;
        }
        let status = self
            .rec(move |r| {
                let source = match source {
                    Some(s) => Some(s),
                    None => Self::default_source(saved, r)?,
                };
                r.start(source.as_deref())
            })
            .await?;
        if let Some(src) = &status.source
            && let Err(e) = self.settings().remember_recorder_source(src)
        {
            tracing::warn!("saving the recorder source: {e:#}");
        }
        Ok(status_dto(status))
    }

    pub(crate) async fn recorder_pause(&self, pause: bool) -> ApiResult<proto::RecorderStatus> {
        let s = self
            .rec(move |r| if pause { r.pause() } else { r.resume() })
            .await?;
        Ok(status_dto(s))
    }

    pub(crate) async fn recorder_stop(&self) -> ApiResult<proto::RecordingSession> {
        Ok(session_dto(self.rec(Recorder::stop).await?))
    }

    pub(crate) async fn recorder_sessions(&self) -> ApiResult<Vec<proto::RecordingSession>> {
        let list = self
            .rec(|r| {
                let mut list = r.store().list()?;
                // The running one with its live length.
                for s in &mut list {
                    if s.state == SessionState::Recording
                        && r.active_session().as_deref() == Some(s.id.as_str())
                    {
                        *s = r.session(&s.id)?;
                    }
                }
                Ok(list)
            })
            .await?;
        Ok(list.into_iter().map(session_dto).collect())
    }

    pub(crate) async fn recorder_session(&self, id: String) -> ApiResult<proto::RecordingSession> {
        Ok(session_dto(self.rec(move |r| r.session(&id)).await?))
    }

    pub(crate) async fn recorder_update(
        &self,
        id: String,
        name: Option<String>,
        segments: Option<Vec<proto::Segment>>,
        shared: Option<proto::SegmentMeta>,
    ) -> ApiResult<proto::RecordingSession> {
        let r = self.recorder().clone();
        let session = tokio::task::spawn_blocking(move || -> ApiResult<Session> {
            r.check_not_busy(&id).map_err(rec_err)?;
            let mut s = r.session(&id).map_err(rec_err)?;
            if let Some(name) = name {
                let name = name.trim();
                if name.is_empty() {
                    return Err(ApiError::invalid_params("name must not be empty"));
                }
                s.name = name.to_owned();
            }
            if let Some(segments) = segments {
                check_segments(&segments, s.duration_ms)?;
                s.segments = segments.into_iter().map(segment_from).collect();
            }
            if let Some(shared) = shared {
                s.shared = meta_from(shared);
            }
            r.save_session(&s).map_err(rec_err)?;
            Ok(s)
        })
        .await
        .map_err(|e| ApiError::internal(e.to_string()))??;
        Ok(session_dto(session))
    }

    pub(crate) async fn recorder_waveform(
        &self,
        id: String,
        from_ms: u64,
        to_ms: Option<u64>,
        buckets: u32,
    ) -> ApiResult<proto::Waveform> {
        let max = yamp_recorder::waveform::MAX_BUCKETS;
        if buckets == 0 || buckets as usize > max {
            return Err(ApiError::invalid_params(format!(
                "buckets must be 1..={max}"
            )));
        }
        if to_ms.is_some_and(|t| t < from_ms) {
            return Err(ApiError::invalid_params("to_ms must not be before from_ms"));
        }
        let w = self
            .rec(move |r| r.waveform(&id, from_ms, to_ms, buckets as usize))
            .await?;
        Ok(proto::Waveform {
            from_ms: w.from_ms,
            to_ms: w.to_ms,
            duration_ms: w.duration_ms,
            channels: w
                .channels
                .into_iter()
                .map(|c| proto::WaveChannel {
                    min: c.min,
                    max: c.max,
                })
                .collect(),
        })
    }

    pub(crate) async fn recorder_detect_gaps(
        &self,
        id: String,
        threshold_db: Option<f32>,
        min_gap_ms: Option<u64>,
    ) -> ApiResult<Vec<proto::Segment>> {
        use yamp_recorder::gaps::{DEFAULT_MIN_GAP_MS, DEFAULT_THRESHOLD_DB};
        let threshold_db = threshold_db.unwrap_or(DEFAULT_THRESHOLD_DB);
        if !(-120.0..=0.0).contains(&threshold_db) {
            return Err(ApiError::invalid_params("threshold_db must be -120..=0"));
        }
        let min_gap_ms = min_gap_ms.unwrap_or(DEFAULT_MIN_GAP_MS);
        if !(10..=600_000).contains(&min_gap_ms) {
            return Err(ApiError::invalid_params("min_gap_ms must be 10..=600000"));
        }
        let segs = self
            .rec(move |r| r.detect_gaps(&id, threshold_db, min_gap_ms))
            .await?;
        Ok(segs.into_iter().map(segment_dto).collect())
    }

    /// Starts saving session `id` in the background (see [`Self::run_save`]).
    pub(crate) async fn recorder_save(&self, id: String) -> ApiResult<()> {
        let job = self.rec(move |r| r.begin_save(&id)).await?;
        let cfg = self.settings().config();
        let dir = cfg.library_path.join(&cfg.recorder.subdir);
        let this = self.clone();
        tokio::spawn(async move { this.run_save(job, cfg.library_path, dir).await });
        Ok(())
    }

    /// Exports the segments in order (`recorder_save_progress` after each), stopping at
    /// the first error; rescans the library, sets the yamp tags of the new songs, marks the
    /// session saved if all went well, and ends with `recorder_saved`.
    async fn run_save(&self, job: SaveJob, root: PathBuf, dir: PathBuf) {
        let id = job.session().id.clone();
        let total = job.session().segments.len();
        let job = Arc::new(job);
        let progress = |done: usize| {
            self.emit(proto::Event::RecorderSaveProgress {
                id: id.clone(),
                done: done as u32,
                total: total as u32,
            });
        };
        progress(0);
        let mut written: Vec<(PathBuf, TrackMeta)> = Vec::new();
        let mut error = None;
        for i in 0..total {
            let (j, d) = (job.clone(), dir.clone());
            let r = tokio::task::spawn_blocking(move || j.export(i, &d))
                .await
                .map_err(|e| e.to_string())
                .and_then(|r| r.map_err(|e| e.to_string()));
            match r {
                Ok(file) => written.push(file),
                Err(e) => {
                    let title = job
                        .session()
                        .track_meta(i)
                        .map(|m| m.title)
                        .unwrap_or_default();
                    error = Some(format!("segment {} \"{title}\": {e}", i + 1));
                    break;
                }
            }
            progress(i + 1);
        }

        let mut song_ids = Vec::new();
        if !written.is_empty() {
            if let Err(e) = self.rescan().await {
                error.get_or_insert(format!("adding the files to the library: {e}"));
            }
            for (path, meta) in written {
                let Some(rel) = rel_path(&root, &path) else {
                    continue;
                };
                let tags = meta.tags;
                let r = self
                    .lib(move |lib| {
                        let Some(song) = lib.song_by_path(&rel)? else {
                            return Ok(None);
                        };
                        if !tags.is_empty() {
                            lib.set_tags(song.id, &tags)?;
                        }
                        Ok(Some(song.id.0))
                    })
                    .await;
                match r {
                    Ok(Some(song)) => song_ids.push(song),
                    Ok(None) => {
                        error.get_or_insert(format!("{} is not in the library", path.display()));
                    }
                    Err(e) => {
                        error.get_or_insert(format!("tagging {}: {}", path.display(), e.message));
                    }
                }
            }
            self.emit(proto::Event::LibraryChanged {});
        }
        if error.is_none() {
            let j = job.clone();
            match tokio::task::spawn_blocking(move || j.mark_saved()).await {
                Ok(Ok(())) => {}
                Ok(Err(e)) => error = Some(format!("marking the session saved: {e}")),
                Err(e) => error = Some(e.to_string()),
            }
        }
        if let Some(e) = &error {
            tracing::warn!(session = %id, "recorder save: {e}");
        }
        drop(job); // the session is no longer busy
        self.emit(proto::Event::RecorderSaved {
            id,
            song_ids,
            error,
        });
    }

    /// Plays `[from_ms, to_ms)` of the stopped session `id` through the player.
    pub(crate) async fn recorder_preview(
        &self,
        id: String,
        from_ms: u64,
        to_ms: Option<u64>,
    ) -> ApiResult<()> {
        if self.recorder().status().state != RecState::Idle {
            return Err(ApiError::new(
                ErrorCode::AlreadyRecording,
                "no preview while recording",
            ));
        }
        let (session, path) = self
            .rec(move |r| Ok((r.session(&id)?, r.store().wav_path(&id))))
            .await?;
        if session.state != SessionState::Stopped {
            return Err(rec_err(RecError::SessionBusy(session.id)));
        }
        let to = to_ms.unwrap_or(session.duration_ms);
        if from_ms >= session.duration_ms || to <= from_ms {
            return Err(ApiError::invalid_params(format!(
                "need from_ms < to_ms and from_ms < {} (the duration)",
                session.duration_ms
            )));
        }
        let to_ms = to_ms.filter(|&t| t < session.duration_ms);
        self.send(yamp_player::Command::Preview {
            path,
            from_ms,
            to_ms,
        })
        .await
    }

    /// Ends a preview of session `id`'s audio (before the file goes away).
    async fn stop_preview_of(&self, id: &str) -> ApiResult<()> {
        let path = self.recorder().store().wav_path(id);
        if self.player_state().await?.preview.as_deref() == Some(path.as_path()) {
            self.send(yamp_player::Command::PreviewStop).await?;
        }
        Ok(())
    }

    pub(crate) async fn recorder_delete(&self, id: String) -> ApiResult<()> {
        self.stop_preview_of(&id).await?;
        self.rec(move |r| r.delete(&id)).await
    }
}

/// `path` relative to the library root, `/`-separated (as the scanner stores it).
fn rel_path(root: &Path, path: &Path) -> Option<String> {
    let rel = path.strip_prefix(root).ok()?;
    let parts: Option<Vec<&str>> = rel.components().map(|c| c.as_os_str().to_str()).collect();
    Some(parts?.join("/"))
}

/// Segments must be inside the recording, non-empty, in order and not overlapping.
fn check_segments(segments: &[proto::Segment], duration_ms: u64) -> ApiResult<()> {
    let mut prev_end = 0;
    for (i, s) in segments.iter().enumerate() {
        let n = i + 1;
        if s.start_ms >= s.end_ms {
            return Err(ApiError::invalid_params(format!(
                "segment {n}: start_ms must be before end_ms"
            )));
        }
        if s.end_ms > duration_ms {
            return Err(ApiError::invalid_params(format!(
                "segment {n}: ends after the recording ({duration_ms} ms)"
            )));
        }
        if i > 0 && s.start_ms < prev_end {
            return Err(ApiError::invalid_params(format!(
                "segment {n}: overlaps or comes before segment {i}"
            )));
        }
        prev_end = s.end_ms;
    }
    Ok(())
}

pub fn rec_err(e: RecError) -> ApiError {
    let code = match &e {
        RecError::AlreadyRecording => ErrorCode::AlreadyRecording,
        RecError::NotRecording => ErrorCode::NotRecording,
        RecError::NoSuchSource(_) => ErrorCode::NoSuchSource,
        RecError::SessionBusy(_) => ErrorCode::SessionBusy,
        RecError::NoSuchSession(_) => ErrorCode::NotFound,
        RecError::Capture(_) => ErrorCode::Unavailable,
        RecError::Export(_) => ErrorCode::Internal,
        RecError::NoSegments(_) => ErrorCode::InvalidParams,
        RecError::Io(_) | RecError::Json(_) => ErrorCode::Internal,
    };
    let message = match &e {
        RecError::NoSuchSource(s) if s.is_empty() => "no recording source found".to_owned(),
        _ => e.to_string(),
    };
    ApiError::new(code, message)
}

fn status_dto(s: Status) -> proto::RecorderStatus {
    proto::RecorderStatus {
        state: match s.state {
            RecState::Idle => proto::RecorderState::Idle,
            RecState::Recording => proto::RecorderState::Recording,
            RecState::Paused => proto::RecorderState::Paused,
        },
        session_id: s.session_id,
        source: s.source,
        source_name: s.source_name,
        sample_rate: s.sample_rate,
        channels: s.channels,
        elapsed_ms: s.elapsed_ms,
        limit_ms: s.limit_ms,
        bytes: s.bytes,
        dropped_frames: s.dropped_frames,
        message: s.message,
    }
}

fn session_dto(s: Session) -> proto::RecordingSession {
    proto::RecordingSession {
        id: s.id,
        name: s.name,
        source: s.source,
        source_name: s.source_name,
        created_ms: s.created_ms,
        duration_ms: s.duration_ms,
        sample_rate: s.sample_rate,
        channels: s.channels,
        state: match s.state {
            SessionState::Recording => proto::RecordingState::Recording,
            SessionState::Stopped => proto::RecordingState::Stopped,
        },
        saved: s.saved,
        segments: s.segments.into_iter().map(segment_dto).collect(),
        shared: meta_dto(s.shared),
    }
}

fn segment_dto(g: yamp_recorder::Segment) -> proto::Segment {
    proto::Segment {
        start_ms: g.start_ms,
        end_ms: g.end_ms,
        title: g.title,
        overrides: meta_dto(g.overrides),
    }
}

fn meta_dto(m: yamp_recorder::SegmentMeta) -> proto::SegmentMeta {
    proto::SegmentMeta {
        artist: m.artist,
        album: m.album,
        album_artist: m.album_artist,
        year: m.year,
        genre: m.genre,
        tags: m.tags,
    }
}

fn meta_from(m: proto::SegmentMeta) -> yamp_recorder::SegmentMeta {
    let clean = |v: Option<String>| v.map(|s| s.trim().to_owned()).filter(|s| !s.is_empty());
    yamp_recorder::SegmentMeta {
        artist: clean(m.artist),
        album: clean(m.album),
        album_artist: clean(m.album_artist),
        year: m.year,
        genre: clean(m.genre),
        tags: m
            .tags
            .into_iter()
            .map(|t| t.trim().to_owned())
            .filter(|t| !t.is_empty())
            .collect(),
    }
}

fn segment_from(s: proto::Segment) -> yamp_recorder::Segment {
    yamp_recorder::Segment {
        start_ms: s.start_ms,
        end_ms: s.end_ms,
        title: s
            .title
            .map(|t| t.trim().to_owned())
            .filter(|t| !t.is_empty()),
        overrides: meta_from(s.overrides),
    }
}
