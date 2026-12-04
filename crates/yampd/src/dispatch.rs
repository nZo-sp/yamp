//! The dispatcher (D2): runs every [`Method`] against the player actor, the library and
//! the settings, and converts results to `yamp-proto` DTOs. REST and WebSocket are thin
//! adapters over [`Dispatcher::dispatch`].

use std::path::Path;
use std::sync::{Arc, Weak};

use serde::Serialize;
use serde_json::Value;
use tokio::sync::broadcast;
use yamp_library::{Library, LibraryHandle, MetaEdit, SongId, SongQuery, SongSort, TagExpr};
use yamp_player::{Command, PlayerError, PlayerHandle, PlayerState, QueueError, Source};
use yamp_proto::{self as proto, ApiError, ErrorCode, Method};
use yamp_provider::lyrics::Lrclib;
use yamp_provider::{JobId, ProviderManager};

use crate::settings::{SettingsPatch, SettingsStore};

/// Default result count of `providers.search` (providers clamp it to their own maximum).
pub const DEFAULT_SEARCH: u32 = 10;
/// Default and maximum page size of `library.songs`.
pub const DEFAULT_PAGE: u32 = 100;
pub const MAX_PAGE: u32 = 1000;
const EVENT_CAPACITY: usize = 256;

#[path = "lyrics.rs"]
mod lyrics;
/// Delay between the `daemon.shutdown` reply and the shutdown itself.
const SHUTDOWN_REPLY_GRACE: std::time::Duration = std::time::Duration::from_millis(100);

/// Cloneable handle to the daemon services.
#[derive(Clone)]
pub struct Dispatcher(Arc<Inner>);

struct Inner {
    player: PlayerHandle,
    library: LibraryHandle,
    settings: SettingsStore,
    providers: ProviderManager,
    lyrics: Lrclib,
    /// Every event for clients: library/song events from here, player events through the
    /// bridge task.
    events: broadcast::Sender<Push>,
    /// One scan at a time.
    scan_lock: tokio::sync::Mutex<()>,
    /// Fired by `daemon.shutdown` (see [`Dispatcher::shutdown_requested`]).
    shutdown: tokio::sync::Notify,
    /// `downloads.add` `enqueue` positions of unfinished jobs (M6); the download bridge
    /// takes them.
    pending_enqueue: std::sync::Mutex<std::collections::HashMap<JobId, proto::EnqueuePosition>>,
}

/// What subscribers receive.
#[derive(Debug, Clone, PartialEq)]
#[allow(clippy::large_enum_variant)] // `Resync` is rare; boxing every event buys nothing
pub enum Push {
    Event(proto::Event),
    /// Events were lost upstream: subscribers should send a fresh snapshot.
    Resync,
}

type ApiResult<T> = Result<T, ApiError>;

impl Dispatcher {
    /// Must be called inside a tokio runtime: spawns the task that turns player events into
    /// proto events (it ends when the player actor does) and the one that reacts to
    /// download events (it ends with the dispatcher). Points `providers` at the configured
    /// download folder.
    pub fn new(
        player: PlayerHandle,
        library: LibraryHandle,
        settings: SettingsStore,
        providers: ProviderManager,
        lyrics: Lrclib,
    ) -> Self {
        let (events, _) = broadcast::channel(EVENT_CAPACITY);
        providers.set_dest_dir(settings.config().downloads_dir());
        let downloads = providers.subscribe();
        let player_events = player.subscribe();
        let bridge_library = library.clone();
        let bridge_events = events.clone();
        let this = Self(Arc::new(Inner {
            player,
            library,
            settings,
            providers,
            lyrics,
            events,
            scan_lock: tokio::sync::Mutex::new(()),
            shutdown: tokio::sync::Notify::new(),
            pending_enqueue: Default::default(),
        }));
        tokio::spawn(download_bridge(downloads, Arc::downgrade(&this.0)));
        let (auto, worker) = lyrics::AutoFetch::new(Arc::downgrade(&this.0));
        tokio::spawn(worker);
        tokio::spawn(bridge(player_events, bridge_library, bridge_events, auto));
        this
    }

    pub fn player(&self) -> &PlayerHandle {
        &self.0.player
    }

    #[cfg(test)]
    pub fn library(&self) -> &LibraryHandle {
        &self.0.library
    }

    pub fn settings(&self) -> &SettingsStore {
        &self.0.settings
    }

    pub fn providers(&self) -> &ProviderManager {
        &self.0.providers
    }

    /// Resolves once `daemon.shutdown` was called (also if it was called before this).
    pub async fn shutdown_requested(&self) {
        self.0.shutdown.notified().await;
    }

    /// All client events, player events included.
    pub fn subscribe(&self) -> broadcast::Receiver<Push> {
        self.0.events.subscribe()
    }

    pub(crate) fn emit(&self, ev: proto::Event) {
        // No subscribers is fine.
        let _ = self.0.events.send(Push::Event(ev));
    }

    /// Runs one method and returns its JSON result.
    pub async fn dispatch(&self, method: Method) -> ApiResult<Value> {
        match method {
            Method::Status {} => json(self.status().await?),
            Method::Play { tags: None } => self.player_cmd(Command::Play).await,
            Method::Play { tags: Some(t) } => {
                self.player_cmd(Command::PlayTags(parse_tags(&t)?)).await
            }
            Method::Pause {} => self.player_cmd(Command::Pause).await,
            Method::Toggle {} => self.player_cmd(Command::Toggle).await,
            Method::Stop {} => self.player_cmd(Command::Stop).await,
            Method::Next {} => self.player_cmd(Command::Next).await,
            Method::Prev {} => self.player_cmd(Command::Prev).await,
            Method::Seek { position_ms } => {
                self.send(Command::Seek(position_ms)).await?;
                // The engine applies the seek asynchronously; report the target, not a
                // position read before the seek landed.
                let mut st = self.status().await?;
                if st.state != proto::PlaybackState::Stopped {
                    st.position_ms = st.duration_ms.map_or(position_ms, |d| position_ms.min(d));
                }
                json(st)
            }
            Method::Volume { volume } => {
                if volume > 100 {
                    return Err(ApiError::invalid_params("volume must be 0..=100"));
                }
                let out = self.player_cmd(Command::SetVolume(volume)).await?;
                self.0.settings.note_volume(volume);
                Ok(out)
            }
            Method::Loop { enabled } => self.player_cmd(Command::SetLoop(enabled)).await,
            Method::Jump { index } => self.player_cmd(Command::Jump(index)).await,
            Method::QueueGet {} => json(self.queue().await?),
            Method::QueueAdd {
                songs,
                tags,
                position,
            } => {
                let source = match (songs, tags) {
                    (Some(ids), None) => Source::Songs(self.playable(ids).await?),
                    (None, Some(t)) => Source::Tags(parse_tags(&t)?),
                    _ => {
                        return Err(ApiError::invalid_params(
                            "give exactly one of `songs` or `tags`",
                        ));
                    }
                };
                let position = player_position(position);
                self.send(Command::Enqueue { source, position }).await?;
                json(self.queue().await?)
            }
            Method::QueueClear {} => {
                self.send(Command::Clear).await?;
                json(self.queue().await?)
            }
            Method::QueueRemove { index, indices } => {
                let cmd = match (index, indices) {
                    (Some(i), None) => Command::Remove(i),
                    (None, Some(is)) if !is.is_empty() => Command::RemoveMany(is),
                    (None, Some(_)) => {
                        return Err(ApiError::invalid_params("`indices` is empty"));
                    }
                    _ => {
                        return Err(ApiError::invalid_params(
                            "give exactly one of `index` or `indices`",
                        ));
                    }
                };
                self.send(cmd).await?;
                json(self.queue().await?)
            }
            Method::QueueMove { from, to } => {
                self.send(Command::Move { from, to }).await?;
                json(self.queue().await?)
            }
            Method::QueueShuffle {} => {
                self.send(Command::Shuffle).await?;
                json(self.queue().await?)
            }
            Method::Songs {
                q,
                tags,
                sort,
                played,
                limit,
                offset,
            } => {
                let expr = tags
                    .as_deref()
                    .filter(|t| !t.trim().is_empty())
                    .map(parse_tags)
                    .transpose()?;
                let limit = limit.unwrap_or(DEFAULT_PAGE).min(MAX_PAGE);
                let offset = offset.unwrap_or(0);
                let page = self
                    .lib(move |lib| {
                        let query = SongQuery {
                            text: q.as_deref(),
                            tags: expr.as_ref(),
                            played,
                            sort: match sort {
                                proto::SongSort::Default => SongSort::Default,
                                proto::SongSort::Recent => SongSort::Recent,
                                proto::SongSort::MostPlayed => SongSort::MostPlayed,
                            },
                            limit,
                            offset,
                        };
                        let (songs, total) = lib.search_songs(&query)?;
                        let songs = songs
                            .into_iter()
                            .map(|s| song_dto(lib, s))
                            .collect::<yamp_library::Result<_>>()?;
                        Ok(proto::SongPage { songs, total })
                    })
                    .await?;
                json(page)
            }
            Method::Song { id } => json(self.song_detail(SongId(id)).await?),
            Method::SetTags { id, tags } => {
                self.edit_song(id, move |lib, id| lib.set_tags(id, &tags).map(drop))
                    .await
            }
            Method::AddTag { id, tag } => {
                self.edit_song(id, move |lib, id| lib.add_tag(id, &tag).map(drop))
                    .await
            }
            Method::RemoveTag { id, tag } => {
                self.edit_song(id, move |lib, id| lib.remove_tag(id, &tag).map(drop))
                    .await
            }
            Method::FetchLyrics { id } => json(self.fetch_lyrics(SongId(id)).await?),
            Method::MarkLyricsSynced { id } => {
                let song = self
                    .lib(move |lib| {
                        let id = SongId(id);
                        Ok(match lib.mark_lyrics_synced(id)? {
                            true => Some(song_dto(lib, lib.song(id)?)?),
                            false => None,
                        })
                    })
                    .await?;
                if let Some(song) = song {
                    self.emit(proto::Event::SongUpdated(song));
                }
                json(self.song_detail(SongId(id)).await?)
            }
            Method::ResetPlays { id } => {
                let (song, removed) = self
                    .lib(move |lib| {
                        let id = SongId(id);
                        let removed = lib.reset_plays(id)?;
                        Ok((song_dto(lib, lib.song(id)?)?, removed))
                    })
                    .await?;
                if removed {
                    self.emit(proto::Event::SongUpdated(song.clone()));
                }
                json(song)
            }
            Method::SetLyrics { id, text, format } => {
                let format = match format {
                    proto::LyricsFormat::Plain => yamp_library::LyricsFormat::Plain,
                    proto::LyricsFormat::Lrc => yamp_library::LyricsFormat::Lrc,
                };
                self.edit_song(id, move |lib, id| {
                    lib.set_lyrics(id, &text, format, yamp_library::LyricsSource::User)
                })
                .await?;
                json(self.song_detail(SongId(id)).await?)
            }
            Method::UpdateSong {
                id,
                title,
                artist,
                album,
                year,
                genre,
            } => {
                let edit = MetaEdit {
                    title,
                    artist,
                    album,
                    year,
                    genre,
                }
                .normalized()
                .map_err(lib_err)?;
                if edit.is_empty() {
                    return Err(ApiError::invalid_params("nothing to change"));
                }
                json(self.update_song(SongId(id), edit).await?)
            }
            Method::DeleteSong { id } => {
                let result = self.delete_songs(vec![SongId(id)]).await?;
                if let Some(failure) = result.failed.first() {
                    let code = if failure.error == "song not found" {
                        ErrorCode::NotFound
                    } else {
                        ErrorCode::Internal
                    };
                    return Err(ApiError::new(code, failure.error.clone()));
                }
                json(serde_json::json!({}))
            }
            Method::DeleteSongs { ids } => json(
                self.delete_songs(ids.into_iter().map(SongId).collect())
                    .await?,
            ),
            Method::Tags {} => {
                let tags = self.lib(|lib| lib.all_tags()).await?;
                let tags: Vec<_> = tags
                    .into_iter()
                    .map(|(tag, count)| proto::TagCount { tag, count })
                    .collect();
                json(tags)
            }
            Method::Rescan {} => json(self.rescan().await?),
            Method::SettingsGet {} => json(self.0.settings.get()),
            Method::SettingsSet {
                library_path,
                downloads_subdir,
                volume,
                lyrics_auto_fetch,
                output_device,
                agent_instruction,
            } => {
                let patch = SettingsPatch {
                    library_path,
                    downloads_subdir,
                    volume,
                    lyrics_auto_fetch,
                    output_device,
                    agent_instruction,
                };
                json(self.update_settings(patch).await?)
            }
            Method::AudioDevices {} => json(self.audio_status()?),
            Method::AudioSetDevice { name } => {
                let devices = yamp_audio::output::cpal_devices()
                    .map_err(|e| ApiError::internal(e.to_string()))?;
                if let Some(name) = &name
                    && !devices.iter().any(|d| d == name)
                {
                    return Err(ApiError::invalid_params("unknown output device"));
                }
                let settings = self
                    .0
                    .settings
                    .update(SettingsPatch {
                        output_device: Some(name),
                        ..Default::default()
                    })?
                    .settings;
                let status = self.audio_status()?;
                self.emit(proto::Event::AudioDevicesChanged(status.clone()));
                let _ = settings;
                json(status)
            }
            Method::Providers {} => {
                let list: Vec<_> = self
                    .0
                    .providers
                    .providers()
                    .into_iter()
                    .map(provider_dto)
                    .collect();
                json(list)
            }
            Method::ProviderInstall { name, component } => {
                let info = self
                    .0
                    .providers
                    .install(&name, &component)
                    .map_err(provider_err)?;
                json(provider_dto(info))
            }
            Method::ProviderInstallCancel { name } => {
                let info = self
                    .0
                    .providers
                    .cancel_install(&name)
                    .map_err(provider_err)?;
                json(provider_dto(info))
            }
            Method::ProviderSearch { name, q, limit } => {
                if q.trim().is_empty() {
                    return Err(ApiError::invalid_params("empty search query"));
                }
                let limit = limit.unwrap_or(DEFAULT_SEARCH).max(1) as usize;
                let tracks = self
                    .0
                    .providers
                    .search(&name, &q, limit)
                    .await
                    .map_err(provider_err)?;
                json(tracks.into_iter().map(track_dto).collect::<Vec<_>>())
            }
            Method::Downloads {} => {
                let jobs: Vec<_> = self
                    .0
                    .providers
                    .jobs()
                    .into_iter()
                    .map(|j| self.job_dto(j))
                    .collect();
                json(jobs)
            }
            Method::DownloadAdd {
                provider,
                id,
                enqueue,
            } => {
                if id.trim().is_empty() {
                    return Err(ApiError::invalid_params("empty track id"));
                }
                let job = self
                    .0
                    .providers
                    .download(&provider, &id)
                    .map_err(provider_err)?;
                if let Some(pos) = enqueue {
                    if job.state == yamp_provider::JobState::Done {
                        // Reused done job: its song is (normally) in the library already.
                        let dto = self.job_dto(job.clone());
                        let song = match self.download_song(&dto).await {
                            Some(s) => Some(s),
                            None => {
                                self.rescan().await?;
                                self.download_song(&dto).await
                            }
                        };
                        let song = song.ok_or_else(|| {
                            ApiError::internal("downloaded file is not in the library")
                        })?;
                        self.enqueue_download(song.id, pos).await?;
                    } else {
                        self.pending().insert(job.id, pos);
                    }
                }
                json(self.job_dto(job))
            }
            Method::DaemonInfo {} => json(proto::DaemonInfo {
                name: proto::DAEMON_NAME.into(),
                version: env!("CARGO_PKG_VERSION").into(),
                pid: std::process::id(),
            }),
            Method::DaemonShutdown {} => {
                // Give the reply a moment to reach the caller before the server stops.
                let this = self.clone();
                tokio::spawn(async move {
                    tokio::time::sleep(SHUTDOWN_REPLY_GRACE).await;
                    this.0.shutdown.notify_one();
                });
                Ok(serde_json::json!({}))
            }
            // Handled per connection by the WebSocket server; reaching here means REST.
            Method::SpectrumSubscribe { fps } => {
                check_spectrum_fps(fps)?;
                Err(ApiError::new(ErrorCode::InvalidRequest, "websocket only"))
            }
        }
    }

    /// A download job as clients see it (path relative to the library root when inside it).
    fn job_dto(&self, j: yamp_provider::DownloadJob) -> proto::DownloadJob {
        let root = self.0.settings.config().library_path;
        job_dto(j, &root)
    }

    // ---- player ----

    async fn send(&self, cmd: Command) -> ApiResult<()> {
        self.0.player.send(cmd).await.map_err(player_err)
    }

    /// Runs a player command and returns the new status.
    async fn player_cmd(&self, cmd: Command) -> ApiResult<Value> {
        self.send(cmd).await?;
        json(self.status().await?)
    }

    async fn player_state(&self) -> ApiResult<PlayerState> {
        self.0.player.state().await.map_err(player_err)
    }

    pub async fn status(&self) -> ApiResult<proto::Status> {
        let st = self.player_state().await?;
        let song = match st.song {
            Some(id) => self.lib(move |lib| songs_dto(lib, &[id])).await?.pop(),
            None => None,
        };
        Ok(status_dto(&st, song))
    }

    pub async fn queue(&self) -> ApiResult<proto::Queue> {
        let st = self.player_state().await?;
        self.queue_dto(st.songs, st.current).await
    }

    pub async fn queue_dto(
        &self,
        ids: Vec<SongId>,
        current: Option<usize>,
    ) -> ApiResult<proto::Queue> {
        let songs = self.lib(move |lib| songs_dto(lib, &ids)).await?;
        Ok(proto::Queue { current, songs })
    }

    pub async fn snapshot(&self) -> ApiResult<proto::Snapshot> {
        let st = self.player_state().await?;
        let (ids, current, song) = (st.songs.clone(), st.current, st.current);
        let songs = self.lib(move |lib| songs_dto(lib, &ids)).await?;
        let song = song.and_then(|i| songs.get(i).cloned());
        Ok(proto::Snapshot {
            status: status_dto(&st, song),
            queue: proto::Queue { current, songs },
            audio: self.audio_status()?,
        })
    }

    fn audio_status(&self) -> ApiResult<proto::AudioStatus> {
        let devices =
            yamp_audio::output::cpal_devices().map_err(|e| ApiError::internal(e.to_string()))?;
        let requested = self.0.settings.config().output_device;
        let active = requested
            .as_ref()
            .filter(|name| devices.iter().any(|d| d == *name))
            .map(|name| proto::AudioOutput::Device { name: name.clone() })
            .unwrap_or_else(|| {
                devices.first().map_or(proto::AudioOutput::Null, |name| {
                    proto::AudioOutput::Device { name: name.clone() }
                })
            });
        Ok(proto::AudioStatus {
            devices,
            requested,
            active,
        })
    }

    /// Checks that every id is a known, non-missing song.
    fn pending(
        &self,
    ) -> std::sync::MutexGuard<'_, std::collections::HashMap<JobId, proto::EnqueuePosition>> {
        self.0
            .pending_enqueue
            .lock()
            .unwrap_or_else(|e| e.into_inner())
    }

    /// The library song of a finished download job (`None` if not there or on error).
    async fn download_song(&self, job: &proto::DownloadJob) -> Option<proto::Song> {
        let rel = job.path.clone()?;
        self.lib(move |lib| match lib.song_by_path(&rel)? {
            Some(s) => song_dto(lib, s).map(Some),
            None => Ok(None),
        })
        .await
        .unwrap_or_else(|e| {
            tracing::error!("song lookup after download: {e:?}");
            None
        })
    }

    async fn enqueue_download(&self, id: i64, pos: proto::EnqueuePosition) -> ApiResult<()> {
        self.send(Command::Enqueue {
            source: Source::Songs(vec![SongId(id)]),
            position: player_position(pos),
        })
        .await
    }

    async fn playable(&self, ids: Vec<i64>) -> ApiResult<Vec<SongId>> {
        let missing = self
            .lib({
                let ids = ids.clone();
                move |lib| {
                    for &id in &ids {
                        if lib.song(SongId(id))?.missing {
                            return Ok(Some(id));
                        }
                    }
                    Ok(None)
                }
            })
            .await?;
        match missing {
            Some(id) => Err(ApiError::invalid_params(format!(
                "song {id} is missing from disk"
            ))),
            None => Ok(ids.into_iter().map(SongId).collect()),
        }
    }

    // ---- library ----

    async fn lib<T: Send + 'static>(
        &self,
        f: impl FnOnce(&mut Library) -> yamp_library::Result<T> + Send + 'static,
    ) -> ApiResult<T> {
        self.0.library.call(f).await.map_err(lib_err)
    }

    async fn song_detail(&self, id: SongId) -> ApiResult<proto::SongDetail> {
        self.lib(move |lib| {
            let song = song_dto(lib, lib.song(id)?)?;
            let lyrics = lib.lyrics(id)?.map(|l| proto::Lyrics {
                text: l.text,
                format: match l.format {
                    yamp_library::LyricsFormat::Plain => proto::LyricsFormat::Plain,
                    yamp_library::LyricsFormat::Lrc => proto::LyricsFormat::Lrc,
                },
                source: match l.source {
                    yamp_library::LyricsSource::User => proto::LyricsSource::User,
                    yamp_library::LyricsSource::Lrclib => proto::LyricsSource::Lrclib,
                },
                needs_sync: l.needs_sync,
            });
            Ok(proto::SongDetail { song, lyrics })
        })
        .await
    }

    /// Applies an edit, emits `song_updated` and returns the song.
    async fn edit_song(
        &self,
        id: i64,
        edit: impl FnOnce(&mut Library, SongId) -> yamp_library::Result<()> + Send + 'static,
    ) -> ApiResult<Value> {
        let song = self
            .lib(move |lib| {
                let id = SongId(id);
                edit(lib, id)?;
                song_dto(lib, lib.song(id)?)
            })
            .await?;
        self.emit(proto::Event::SongUpdated(song.clone()));
        json(song)
    }

    /// `library.update_song`: writes the edit into the file (blocking thread), then records
    /// it in the DB, as file values or, if the write failed, as overrides.
    async fn update_song(&self, id: SongId, edit: MetaEdit) -> ApiResult<proto::SongEdit> {
        let song = self.lib(move |lib| lib.song(id)).await?;
        let path = self.0.settings.config().library_path.join(&song.rel_path);
        let to_write = edit.clone();
        let write = tokio::task::spawn_blocking(move || {
            if song.missing {
                Err("the file is missing".to_string())
            } else {
                yamp_library::write_meta(&path, &to_write).map_err(|e| e.to_string())
            }
        })
        .await
        .map_err(|e| ApiError::new(ErrorCode::Internal, e.to_string()))?;
        let (written, warning) = match write {
            Ok(state) => (Some(state), None),
            Err(e) => {
                tracing::warn!(song = %id, "metadata kept in the library only: {e}");
                (None, Some(e))
            }
        };
        let song = self
            .lib(move |lib| {
                let s = lib.apply_edit(id, &edit, written)?;
                song_dto(lib, s)
            })
            .await?;
        self.emit(proto::Event::SongUpdated(song.clone()));
        Ok(proto::SongEdit {
            song,
            file_written: written.is_some(),
            warning,
        })
    }

    async fn delete_songs(&self, ids: Vec<SongId>) -> ApiResult<proto::SongDeleteResult> {
        let mut ids = ids;
        ids.sort_unstable_by_key(|id| id.0);
        ids.dedup();
        if ids.is_empty() {
            return Err(ApiError::invalid_params("`ids` is empty"));
        }

        let _one_at_a_time = self.0.scan_lock.lock().await;
        let targets = self
            .lib({
                let ids = ids.clone();
                move |lib| {
                    Ok(ids
                        .into_iter()
                        .map(|id| match lib.song(id) {
                            Ok(song) => Ok((id, song.missing, song.rel_path)),
                            Err(yamp_library::Error::SongNotFound(_)) => {
                                Err((id, "song not found".to_string()))
                            }
                            Err(e) => Err((id, e.to_string())),
                        })
                        .collect::<Vec<_>>())
                }
            })
            .await?;

        let present = targets
            .iter()
            .filter_map(|target| target.as_ref().ok().map(|(id, _, _)| *id))
            .collect::<Vec<_>>();
        if !present.is_empty() {
            self.send(Command::RemoveSongs(present)).await?;
        }

        let root = self.0.settings.config().library_path;
        let file_results = tokio::task::spawn_blocking(move || {
            targets
                .into_iter()
                .map(|target| match target {
                    Err(failure) => Err(failure),
                    Ok((id, true, _)) => Ok(id),
                    Ok((id, false, rel_path)) => delete_song_file(&root, &rel_path)
                        .map(|()| id)
                        .map_err(|e| (id, e)),
                })
                .collect::<Vec<_>>()
        })
        .await
        .map_err(|e| ApiError::internal(format!("delete task failed: {e}")))?;

        let mut result = proto::SongDeleteResult {
            deleted: Vec::new(),
            failed: Vec::new(),
        };
        for file_result in file_results {
            let id = match file_result {
                Ok(id) => id,
                Err((id, error)) => {
                    result
                        .failed
                        .push(proto::SongDeleteFailure { id: id.0, error });
                    continue;
                }
            };
            match self.lib(move |lib| lib.delete_songs(&[id])).await {
                Ok(()) => result.deleted.push(id.0),
                Err(e) => result.failed.push(proto::SongDeleteFailure {
                    id: id.0,
                    error: e.to_string(),
                }),
            }
        }
        if !result.deleted.is_empty() {
            self.emit(proto::Event::LibraryChanged {});
        }
        Ok(result)
    }

    /// Rescans the library folder on a separate DB connection (so the library thread
    /// stays responsive) and emits `library_changed` if anything changed.
    pub async fn rescan(&self) -> ApiResult<proto::ScanReport> {
        let _one_at_a_time = self.0.scan_lock.lock().await;
        let cfg = self.0.settings.config();
        let (db, root) = (cfg.db_path, cfg.library_path);
        let report = tokio::task::spawn_blocking(move || {
            let mut lib = Library::open(&db)?;
            yamp_library::scan(&mut lib, &root)
        })
        .await
        .map_err(|e| ApiError::internal(format!("scan task failed: {e}")))?
        .map_err(lib_err)?;
        if report.changed() {
            self.emit(proto::Event::LibraryChanged {});
        }
        Ok(proto::ScanReport {
            added: report.added as u64,
            updated: report.updated as u64,
            moved: report.moved as u64,
            missing: report.missing as u64,
            unchanged: report.unchanged as u64,
            errors: report
                .errors
                .into_iter()
                .map(|(path, message)| proto::ScanError { path, message })
                .collect(),
        })
    }

    // ---- settings ----

    async fn update_settings(&self, patch: SettingsPatch) -> ApiResult<proto::Settings> {
        let applied = self.0.settings.update(patch)?;
        // Cheap; covers both library_path and downloads_subdir changes.
        self.0
            .providers
            .set_dest_dir(self.0.settings.config().downloads_dir());
        if let Some(v) = applied.volume {
            self.send(Command::SetVolume(v)).await?;
        }
        if let Some(root) = applied.library_path {
            self.send(Command::SetLibraryRoot(root)).await?;
            // The reply doesn't wait for the scan; `library_changed` tells clients.
            let this = self.clone();
            tokio::spawn(async move {
                if let Err(e) = this.rescan().await {
                    tracing::error!("rescan after library_path change: {e}");
                }
            });
        }
        Ok(applied.settings)
    }
}

fn delete_song_file(root: &Path, rel_path: &str) -> Result<(), String> {
    let root = std::fs::canonicalize(root).map_err(|e| format!("library root: {e}"))?;
    let path = root.join(rel_path);
    let target = std::fs::canonicalize(&path).map_err(|e| format!("song file: {e}"))?;
    if !target.starts_with(&root) {
        return Err("song path is outside the library".into());
    }
    std::fs::remove_file(target).map_err(|e| format!("remove file: {e}"))
}

/// Forwards player events as proto events, resolving song ids through the library, hands
/// the songs of `track_changed` to the lyrics auto-fetch (L5), and records counted plays
/// (sent as `song_updated`). Runs until the player
/// actor stops.
async fn bridge(
    mut rx: broadcast::Receiver<yamp_player::Event>,
    library: LibraryHandle,
    tx: broadcast::Sender<Push>,
    auto: lyrics::AutoFetch,
) {
    use yamp_player::Event as P;
    loop {
        let ev = match rx.recv().await {
            Ok(ev) => ev,
            Err(broadcast::error::RecvError::Lagged(n)) => {
                tracing::warn!("event bridge lagged by {n} player events");
                let _ = tx.send(Push::Resync);
                continue;
            }
            Err(broadcast::error::RecvError::Closed) => return,
        };
        let out = match ev {
            P::StatusChanged(s) => proto::Event::StatusChanged {
                state: state_dto(s),
            },
            P::Position { position_ms } => proto::Event::Position { position_ms },
            P::VolumeChanged(volume) => proto::Event::VolumeChanged { volume },
            P::LoopChanged(enabled) => proto::Event::LoopChanged { enabled },
            P::Error(message) => proto::Event::Error { message },
            P::Played { song } => match library.call(move |lib| record_play(lib, song)).await {
                Ok(song) => proto::Event::SongUpdated(song),
                Err(e) => {
                    tracing::warn!("recording a play of song {song}: {e}");
                    continue;
                }
            },
            P::TrackChanged {
                index,
                song,
                duration_ms,
            } => {
                if let Some(id) = song {
                    auto.request(id);
                }
                let song = match song {
                    Some(id) => match library.call(move |lib| songs_dto(lib, &[id])).await {
                        Ok(mut v) => v.pop(),
                        Err(_) => return,
                    },
                    None => None,
                };
                proto::Event::TrackChanged {
                    index,
                    song,
                    duration_ms,
                }
            }
            P::QueueChanged { songs, current } => {
                match library.call(move |lib| songs_dto(lib, &songs)).await {
                    Ok(songs) => proto::Event::QueueChanged(proto::Queue { current, songs }),
                    Err(_) => return,
                }
            }
        };
        let _ = tx.send(Push::Event(out));
    }
}

/// Forwards download events to clients. A finished download first gets the provider's
/// resolved metadata written into its tags (a failure is logged), then triggers a rescan
/// (which emits `library_changed`), then `download_finished` with the new song. Holds only
/// a weak reference, so it ends with the dispatcher.
async fn download_bridge(mut rx: broadcast::Receiver<yamp_provider::Event>, d: Weak<Inner>) {
    use yamp_provider::Event as E;
    loop {
        let ev = match rx.recv().await {
            Ok(ev) => ev,
            Err(broadcast::error::RecvError::Lagged(n)) => {
                // Progress events are superseded by later ones; finish/fail events still
                // show up in `downloads.list`.
                tracing::warn!("download bridge lagged by {n} events");
                continue;
            }
            Err(broadcast::error::RecvError::Closed) => return,
        };
        let Some(inner) = d.upgrade() else { return };
        let this = Dispatcher(inner);
        match ev {
            E::Updated(j) => this.emit(proto::Event::DownloadProgress(Box::new(this.job_dto(j)))),
            E::ProviderChanged(p) => {
                this.emit(proto::Event::ProviderChanged(Box::new(provider_dto(p))));
            }
            E::Failed(j) => {
                this.pending().remove(&j.id);
                this.emit(proto::Event::DownloadFailed(Box::new(this.job_dto(j))));
            }
            E::Finished(j) => {
                // Spawned so a long scan doesn't hold up later download events.
                tokio::spawn(async move {
                    if let (Some(path), Some(meta)) = (j.path.clone(), j.meta.clone()) {
                        write_download_meta(path, meta).await;
                    }
                    if let Err(e) = this.rescan().await {
                        tracing::error!("rescan after download: {e}");
                    }
                    let job = this.job_dto(j);
                    let song = this.download_song(&job).await;
                    let pos = this.pending().remove(&job.id);
                    match (pos, &song) {
                        (Some(pos), Some(s)) => {
                            if let Err(e) = this.enqueue_download(s.id, pos).await {
                                tracing::warn!(job = job.id, "enqueue after download: {e}");
                            }
                        }
                        (Some(_), None) => {
                            tracing::warn!(
                                job = job.id,
                                "download not in the library, not enqueued"
                            );
                        }
                        (None, _) => {}
                    }
                    this.emit(proto::Event::DownloadFinished {
                        job: Box::new(job),
                        song,
                    });
                });
            }
        }
    }
}

/// Writes a download's resolved metadata into its file (only the known fields).
async fn write_download_meta(path: std::path::PathBuf, meta: yamp_provider::TrackMeta) {
    let edit = MetaEdit {
        title: Some(meta.title),
        artist: meta.artist,
        album: meta.album,
        year: meta.year,
        genre: None,
    };
    let edit = match edit.normalized() {
        Ok(e) => e,
        Err(e) => {
            tracing::warn!(file = %path.display(), "bad download metadata: {e}");
            return;
        }
    };
    let shown = path.clone();
    match tokio::task::spawn_blocking(move || yamp_library::write_meta(&path, &edit)).await {
        Ok(Ok(_)) => tracing::debug!(file = %shown.display(), "download tags written"),
        Ok(Err(e)) => tracing::warn!(file = %shown.display(), "cannot write download tags: {e}"),
        Err(e) => tracing::warn!(file = %shown.display(), "tag writer panicked: {e}"),
    }
}

fn player_position(p: proto::EnqueuePosition) -> yamp_player::EnqueuePosition {
    match p {
        proto::EnqueuePosition::Next => yamp_player::EnqueuePosition::Next,
        proto::EnqueuePosition::End => yamp_player::EnqueuePosition::End,
        proto::EnqueuePosition::Now => yamp_player::EnqueuePosition::Now,
    }
}

fn json(v: impl Serialize) -> ApiResult<Value> {
    serde_json::to_value(v).map_err(|e| ApiError::internal(e.to_string()))
}

fn parse_tags(s: &str) -> ApiResult<TagExpr> {
    TagExpr::parse(s).map_err(|e| ApiError::invalid_params(e.to_string()))
}

/// `spectrum.subscribe` rate check (0 = off).
pub fn check_spectrum_fps(fps: u32) -> Result<(), ApiError> {
    if fps > proto::SPECTRUM_MAX_FPS {
        return Err(ApiError::invalid_params(format!(
            "fps must be 0..={}",
            proto::SPECTRUM_MAX_FPS
        )));
    }
    Ok(())
}

pub fn lib_err(e: yamp_library::Error) -> ApiError {
    use yamp_library::Error as E;
    let code = match &e {
        E::InvalidTag(..) | E::InvalidEdit(_) => ErrorCode::InvalidParams,
        E::SongNotFound(_) | E::NoLyrics(_) => ErrorCode::NotFound,
        E::Closed => ErrorCode::Unavailable,
        E::Db(_) | E::Io(..) | E::Meta(..) | E::SchemaTooNew(..) => ErrorCode::Internal,
    };
    ApiError::new(code, e.to_string())
}

fn provider_err(e: yamp_provider::Error) -> ApiError {
    use yamp_provider::Error as E;
    let code = match &e {
        E::UnknownProvider(_) => ErrorCode::NotFound,
        E::Unavailable(_) => ErrorCode::Unavailable,
        E::Invalid(_) => ErrorCode::InvalidParams,
        E::Failed(_) | E::Needs { .. } => ErrorCode::ProviderFailed,
    };
    ApiError::new(code, e.to_string())
}

fn progress_dto(p: yamp_provider::Progress) -> proto::DownloadProgress {
    proto::DownloadProgress {
        percent: p.percent,
        downloaded_bytes: p.downloaded_bytes,
        total_bytes: p.total_bytes,
        speed_bps: p.speed_bps,
        eta_secs: p.eta_secs,
    }
}

fn provider_dto(p: yamp_provider::ProviderInfo) -> proto::ProviderInfo {
    proto::ProviderInfo {
        name: p.name,
        available: p.available,
        source: p.status.source,
        version: p.status.version,
        js_runtime: p.status.js_runtime,
        ffmpeg: p.status.ffmpeg,
        message: p.status.message,
        installable: p.status.installable,
        install: p.install.map(|i| proto::ProviderInstall {
            component: i.component,
            running: i.running,
            progress: progress_dto(i.progress),
            error: i.error,
        }),
    }
}

fn track_dto(t: yamp_provider::RemoteTrack) -> proto::RemoteTrack {
    proto::RemoteTrack {
        id: t.id,
        title: t.title,
        uploader: t.uploader,
        duration_ms: t.duration_ms,
        url: t.url,
    }
}

/// `path` becomes relative to `root` (`/`-separated, like song paths) when inside it.
pub fn job_dto(j: yamp_provider::DownloadJob, root: &std::path::Path) -> proto::DownloadJob {
    use yamp_provider::JobState as S;
    let path = j.path.map(|p| match p.strip_prefix(root) {
        Ok(rel) => rel
            .components()
            .map(|c| c.as_os_str().to_string_lossy())
            .collect::<Vec<_>>()
            .join("/"),
        Err(_) => p.to_string_lossy().into_owned(),
    });
    proto::DownloadJob {
        id: j.id,
        provider: j.provider,
        track: track_dto(j.track),
        state: match j.state {
            S::Queued => proto::DownloadState::Queued,
            S::Running => proto::DownloadState::Running,
            S::Done => proto::DownloadState::Done,
            S::Failed => proto::DownloadState::Failed,
        },
        progress: progress_dto(j.progress),
        path,
        error: j.error,
        needs: j.needs,
    }
}

fn player_err(e: PlayerError) -> ApiError {
    match e {
        PlayerError::Queue(q @ QueueError::NoMatch) => {
            ApiError::new(ErrorCode::NoMatch, q.to_string())
        }
        PlayerError::Queue(q @ QueueError::EmptyLibrary) => {
            ApiError::new(ErrorCode::EmptyLibrary, q.to_string())
        }
        PlayerError::Queue(q @ QueueError::OutOfRange { .. }) => {
            ApiError::invalid_params(q.to_string())
        }
        PlayerError::Library(e) => lib_err(e),
        PlayerError::Closed => ApiError::new(ErrorCode::Unavailable, e.to_string()),
    }
}

fn status_dto(st: &PlayerState, song: Option<proto::Song>) -> proto::Status {
    proto::Status {
        state: state_dto(st.status),
        current: st.current,
        song,
        // Stopped means position 0 (spec); the engine resets it asynchronously.
        position_ms: if st.status == yamp_player::Status::Stopped {
            0
        } else {
            st.position_ms
        },
        duration_ms: st.duration_ms,
        volume: st.volume,
        loop_on: st.loop_on,
    }
}

pub fn state_dto(s: yamp_player::Status) -> proto::PlaybackState {
    match s {
        yamp_player::Status::Playing => proto::PlaybackState::Playing,
        yamp_player::Status::Paused => proto::PlaybackState::Paused,
        yamp_player::Status::Stopped => proto::PlaybackState::Stopped,
    }
}

fn song_dto(lib: &Library, s: yamp_library::Song) -> yamp_library::Result<proto::Song> {
    Ok(proto::Song {
        tags: lib.tags(s.id)?,
        id: s.id.0,
        path: s.rel_path,
        title: s.title,
        artist: s.artist,
        album: s.album,
        duration_ms: s.duration_ms,
        year: s.year,
        genre: s.genre,
        missing: s.missing,
        play_count: s.play_count,
        last_played: s.last_played,
    })
}

/// Records a counted play (spec 010, P2) and returns the song with its new counts.
fn record_play(lib: &Library, id: SongId) -> yamp_library::Result<proto::Song> {
    let song = lib.record_play(id)?;
    song_dto(lib, song)
}

/// Songs for `ids`, same order and length. Songs are never deleted from the DB, but an
/// unknown id still gets a placeholder so queue indexes stay aligned.
pub fn songs_dto(lib: &Library, ids: &[SongId]) -> yamp_library::Result<Vec<proto::Song>> {
    ids.iter()
        .map(|&id| match lib.song(id) {
            Ok(s) => song_dto(lib, s),
            Err(yamp_library::Error::SongNotFound(_)) => Ok(proto::Song {
                id: id.0,
                path: String::new(),
                title: format!("unknown song {id}"),
                artist: None,
                album: None,
                duration_ms: None,
                year: None,
                genre: None,
                missing: true,
                tags: Vec::new(),
                play_count: 0,
                last_played: None,
            }),
            Err(e) => Err(e),
        })
        .collect()
}

#[cfg(test)]
#[path = "dispatch_tests.rs"]
mod tests;
