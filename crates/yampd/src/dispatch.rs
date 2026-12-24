//! The dispatcher (D2): runs every [`Method`] against the player actor, the library and
//! the settings, and converts results to `yamp-proto` DTOs. REST and WebSocket are thin
//! adapters over [`Dispatcher::dispatch`].

use std::sync::{Arc, Weak};

use serde::Serialize;
use serde_json::Value;
use tokio::sync::broadcast;
use yamp_audio::{ActiveOutput, DeviceInfo};
use yamp_library::{Library, LibraryHandle, MetaEdit, SongId, SongQuery, SongSort, TagExpr};
use yamp_player::{Command, PlayerError, PlayerHandle, PlayerState, QueueError, Source};
use yamp_proto::{self as proto, ApiError, ErrorCode, Method};
use yamp_provider::lyrics::Lrclib;
use yamp_provider::{JobId, ProviderManager};

use crate::eq::{self, EqRuntime};
use crate::settings::{SettingsPatch, SettingsStore};
use crate::song_file::{self, TrashFn};

/// Default result count of `providers.search` (providers clamp it to their own maximum).
pub const DEFAULT_SEARCH: u32 = 10;
/// Default and maximum page size of `library.songs`.
pub const DEFAULT_PAGE: u32 = 100;
pub const MAX_PAGE: u32 = 1000;
const EVENT_CAPACITY: usize = 256;

#[path = "lyrics.rs"]
mod lyrics;
#[path = "playlists.rs"]
mod playlists;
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
    /// Where deleted song files go; tests swap in a fake.
    trash: std::sync::Mutex<TrashFn>,
    /// Lists openable output devices (cpal); tests swap in a fake.
    devices: std::sync::Mutex<DevicesFn>,
    /// EQ preview and active profile, shared with the player's resolver.
    eq: Arc<EqRuntime>,
    /// The recorder (spec 047); its events go straight to `events`.
    recorder: yamp_recorder::Recorder,
    /// The queue's playlist link (spec 050 D3).
    link: std::sync::Mutex<Option<playlists::Link>>,
}

/// Lists openable output devices; the ids given are always listed.
pub type DevicesFn = fn(&[&str]) -> yamp_audio::Result<Vec<DeviceInfo>>;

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
    /// download folder. `eq` must be the runtime whose resolver the player uses; a task
    /// sends `eq_changed` when it reports a change. The recorder keeps its sessions in
    /// `recordings` and captures through `capture`.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        player: PlayerHandle,
        library: LibraryHandle,
        settings: SettingsStore,
        providers: ProviderManager,
        lyrics: Lrclib,
        eq: Arc<EqRuntime>,
        recordings: std::path::PathBuf,
        capture: Box<dyn yamp_recorder::CaptureBackend>,
    ) -> Self {
        let (events, _) = broadcast::channel(EVENT_CAPACITY);
        let recorder = yamp_recorder::Recorder::new(
            yamp_recorder::SessionStore::new(recordings),
            capture,
            crate::recorder::event_sink(events.clone()),
        );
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
            trash: std::sync::Mutex::new(song_file::os_trash),
            devices: std::sync::Mutex::new(yamp_audio::output::cpal_devices),
            eq,
            recorder,
            link: Default::default(),
        }));
        tokio::spawn(eq_bridge(Arc::downgrade(&this.0)));
        tokio::spawn(download_bridge(downloads, Arc::downgrade(&this.0)));
        let (auto, worker) = lyrics::AutoFetch::new(Arc::downgrade(&this.0));
        tokio::spawn(worker);
        tokio::spawn(bridge(
            player_events,
            bridge_library,
            bridge_events,
            auto,
            Arc::downgrade(&this.0),
        ));
        this
    }

    pub fn player(&self) -> &PlayerHandle {
        &self.0.player
    }

    #[cfg(test)]
    pub fn library(&self) -> &LibraryHandle {
        &self.0.library
    }

    /// Replaces the OS trash used by song delete.
    #[cfg(test)]
    pub fn set_trash(&self, trash: TrashFn) {
        *self.0.trash.lock().unwrap() = trash;
    }

    /// Replaces the output device lister.
    #[cfg(test)]
    pub fn set_devices(&self, devices: DevicesFn) {
        *self.0.devices.lock().unwrap() = devices;
    }

    pub fn settings(&self) -> &SettingsStore {
        &self.0.settings
    }

    pub fn providers(&self) -> &ProviderManager {
        &self.0.providers
    }

    pub fn recorder(&self) -> &yamp_recorder::Recorder {
        &self.0.recorder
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
            Method::PlaySongs { songs } => {
                let songs = self.playable(songs).await?;
                self.player_cmd(Command::Replace(songs)).await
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
            Method::QueueClear {} => json(self.queue_clear().await?),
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
                                proto::SongSort::Title => SongSort::Title,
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
                reserve_db,
                providers,
            } => {
                let patch = SettingsPatch {
                    library_path,
                    downloads_subdir,
                    volume,
                    lyrics_auto_fetch,
                    output_device,
                    agent_instruction,
                    reserve_db,
                    providers,
                };
                json(self.update_settings(patch).await?)
            }
            Method::AudioDevices {} => json(self.audio_status().await?),
            Method::AudioSetDevice { id } => {
                if let Some(id) = &id
                    && !self
                        .audio_status()
                        .await?
                        .devices
                        .iter()
                        .any(|d| d.id == *id)
                {
                    return Err(ApiError::invalid_params("unknown output device"));
                }
                self.update_settings(SettingsPatch {
                    output_device: Some(id),
                    ..Default::default()
                })
                .await?;
                json(self.audio_status().await?)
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
            Method::ProviderUpdate { name } => {
                let info = self.0.providers.update(&name).map_err(provider_err)?;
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
            Method::PlaylistsList {} => json(self.playlist_infos().await?),
            Method::PlaylistsGet { id } => json(self.playlist_get(id).await?),
            Method::PlaylistsOpen { id } => json(self.playlist_open(id).await?),
            Method::PlaylistsAppend { id } => json(self.playlist_append(id).await?),
            Method::PlaylistsSave { name } => json(self.playlist_save(name).await?),
            Method::PlaylistsRename { id, name } => json(self.playlist_rename(id, name).await?),
            Method::PlaylistsDelete { id } => {
                self.playlist_delete(id).await?;
                json(serde_json::json!({}))
            }
            Method::EqGet {} => json(self.eq_state().await?),
            Method::EqSave { target, curve } => {
                let curve = eq::checked_curve(&curve)?;
                let target = eq::lib_target(target);
                self.lib(move |lib| lib.eq_save(&target, &curve).map(drop))
                    .await?;
                self.0.eq.end_preview();
                json(self.eq_refresh().await?)
            }
            Method::EqDelete { target } => {
                let target = eq::lib_target(target);
                if !self.lib(move |lib| lib.eq_delete(&target)).await? {
                    return Err(ApiError::new(ErrorCode::NotFound, "no such EQ profile"));
                }
                json(self.eq_refresh().await?)
            }
            Method::EqReorder { tags } => {
                self.lib(move |lib| lib.eq_reorder(&tags)).await?;
                json(self.eq_refresh().await?)
            }
            Method::EqSet {
                enabled,
                loudness,
                genre_presets,
            } => {
                self.lib(move |lib| lib.eq_set_state(enabled, loudness, genre_presets).map(drop))
                    .await?;
                json(self.eq_refresh().await?)
            }
            // Handled per connection by the WebSocket server; reaching here means REST.
            Method::EqPreview { curve } => {
                curve.as_ref().map(eq::checked_curve).transpose()?;
                Err(ApiError::new(ErrorCode::InvalidRequest, "websocket only"))
            }
            Method::RecorderSources {} => json(self.recorder_sources().await?),
            Method::RecorderStatus {} => json(self.recorder_status()),
            Method::RecorderStart { source } => json(self.recorder_start(source).await?),
            Method::RecorderPause {} => json(self.recorder_pause(true).await?),
            Method::RecorderResume {} => json(self.recorder_pause(false).await?),
            Method::RecorderStop {} => json(self.recorder_stop().await?),
            Method::RecorderSessions {} => json(self.recorder_sessions().await?),
            Method::RecorderSession { id } => json(self.recorder_session(id).await?),
            Method::RecorderUpdate {
                id,
                name,
                segments,
                shared,
            } => json(self.recorder_update(id, name, segments, shared).await?),
            Method::RecorderWaveform {
                id,
                from_ms,
                to_ms,
                buckets,
            } => json(self.recorder_waveform(id, from_ms, to_ms, buckets).await?),
            Method::RecorderDetectGaps {
                id,
                threshold_db,
                min_gap_ms,
            } => json(
                self.recorder_detect_gaps(id, threshold_db, min_gap_ms)
                    .await?,
            ),
            Method::RecorderPreview { id, from_ms, to_ms } => {
                self.recorder_preview(id, from_ms, to_ms).await?;
                json(serde_json::json!({}))
            }
            Method::RecorderPreviewStop {} => {
                self.send(Command::PreviewStop).await?;
                json(serde_json::json!({}))
            }
            Method::RecorderSave { id } => {
                self.recorder_save(id).await?;
                json(serde_json::json!({}))
            }
            Method::RecorderDelete { id } => {
                self.recorder_delete(id).await?;
                json(serde_json::json!({}))
            }
        }
    }

    /// A download job as clients see it (path relative to the library root when inside it).
    fn job_dto(&self, j: yamp_provider::DownloadJob) -> proto::DownloadJob {
        let root = self.0.settings.config().library_path;
        job_dto(j, &root)
    }

    // ---- player ----

    pub(crate) async fn send(&self, cmd: Command) -> ApiResult<()> {
        self.0.player.send(cmd).await.map_err(player_err)
    }

    /// Runs a player command and returns the new status.
    async fn player_cmd(&self, cmd: Command) -> ApiResult<Value> {
        self.send(cmd).await?;
        json(self.status().await?)
    }

    pub(crate) async fn player_state(&self) -> ApiResult<PlayerState> {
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
        let playlist = self.queue_link(&ids);
        let songs = self.lib(move |lib| songs_dto(lib, &ids)).await?;
        Ok(proto::Queue {
            current,
            songs,
            playlist,
        })
    }

    pub async fn snapshot(&self) -> ApiResult<proto::Snapshot> {
        let st = self.player_state().await?;
        let (ids, current, song) = (st.songs.clone(), st.current, st.current);
        let playlist = self.queue_link(&ids);
        let songs = self.lib(move |lib| songs_dto(lib, &ids)).await?;
        let song = song.and_then(|i| songs.get(i).cloned());
        Ok(proto::Snapshot {
            status: status_dto(&st, song),
            queue: proto::Queue {
                current,
                songs,
                playlist,
            },
            audio: self.audio_status().await?,
            eq: self.eq_state().await?,
            recorder: self.recorder_status(),
            playlists: self.playlist_infos().await?,
        })
    }

    // ---- equalizer ----

    /// The clients' view of the EQ.
    pub async fn eq_state(&self) -> ApiResult<proto::EqState> {
        let (state, profiles) = self
            .lib(|lib| {
                let profiles = lib
                    .eq_profiles()?
                    .into_iter()
                    .map(|p| {
                        let song = match p.target {
                            yamp_library::EqTarget::Song(id) => Some(song_dto(lib, lib.song(id)?)?),
                            _ => None,
                        };
                        Ok(proto::EqProfile {
                            target: eq::target_dto(p.target),
                            curve: eq::curve_dto(&p.curve),
                            song,
                        })
                    })
                    .collect::<yamp_library::Result<Vec<_>>>()?;
                let presets = yamp_library::EQ_PRESETS
                    .iter()
                    .map(|p| {
                        Ok(proto::EqPreset {
                            genre: p.id.into(),
                            curve: eq::curve_dto(&p.curve()),
                            overridden: lib.eq_has_tag_profile(p.id)?,
                        })
                    })
                    .collect::<yamp_library::Result<Vec<_>>>()?;
                Ok((lib.eq_state()?, (profiles, presets)))
            })
            .await?;
        let (profiles, presets) = profiles;
        Ok(proto::EqState {
            enabled: state.enabled,
            loudness: state.loudness,
            genre_presets: state.genre_presets,
            profiles,
            presets,
            active: eq::target_dto(self.0.eq.active()),
            preview: self.0.eq.previewing(),
            // `+ 0.0` turns a computed -0.0 into 0.0.
            headroom_db: self.0.player.eq_headroom_db() + 0.0,
        })
    }

    /// After a profile, order, switch or preview change: the player re-resolves the loaded
    /// song's EQ, clients get `eq_changed`, and the caller the new state.
    async fn eq_refresh(&self) -> ApiResult<proto::EqState> {
        self.send(Command::RefreshEq).await?;
        self.0.eq.changed();
        self.eq_state().await
    }

    /// `eq.preview` from WebSocket connection `owner`: play `curve` unsaved (it becomes the
    /// owner), or end the preview (`None`).
    pub async fn eq_preview(
        &self,
        owner: u64,
        curve: Option<proto::EqCurve>,
    ) -> ApiResult<proto::EqState> {
        let curve = curve.as_ref().map(eq::checked_curve).transpose()?;
        self.0.eq.set_preview(owner, curve);
        self.eq_refresh().await
    }

    /// WebSocket connection `owner` closed: its preview ends.
    pub async fn eq_connection_closed(&self, owner: u64) {
        if self.0.eq.end_preview_of(owner)
            && let Err(e) = self.eq_refresh().await
        {
            tracing::warn!("ending the EQ preview: {e}");
        }
    }

    /// The openable devices (probed on the blocking pool), the stored request and what the
    /// engine really has open. The open and requested devices are always listed.
    async fn audio_status(&self) -> ApiResult<proto::AudioStatus> {
        let requested = self.0.settings.config().output_device;
        let active = self.0.player.active_output();
        let keep: Vec<String> = match &active {
            ActiveOutput::Device(d) | ActiveOutput::Default(d) => vec![d.id.clone()],
            ActiveOutput::None => Vec::new(),
        }
        .into_iter()
        .chain(requested.clone())
        .collect();
        let list = *self.0.devices.lock().unwrap_or_else(|e| e.into_inner());
        let devices = tokio::task::spawn_blocking(move || {
            let keep: Vec<&str> = keep.iter().map(String::as_str).collect();
            list(&keep)
        })
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?
        .map_err(|e| ApiError::internal(e.to_string()))?;
        Ok(proto::AudioStatus {
            devices: devices
                .into_iter()
                .map(|d| proto::AudioDevice {
                    id: d.id,
                    name: d.name,
                })
                .collect(),
            requested,
            active: output_dto(active),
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

    pub(crate) async fn lib<T: Send + 'static>(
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
        if self.0.eq.song() == Some(SongId(id)) {
            // Its tags may pick another EQ profile.
            self.send(Command::RefreshEq).await?;
        }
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
        // A song profile shows the song.
        self.0.eq.changed();
        if self.0.eq.song() == Some(id) {
            // Its genre may pick another genre preset (spec 039).
            self.send(Command::RefreshEq).await?;
        }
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
        let trash = *self.0.trash.lock().unwrap();
        let file_results = tokio::task::spawn_blocking(move || {
            targets
                .into_iter()
                .map(|target| match target {
                    Err(failure) => Err(failure),
                    Ok((id, true, _)) => Ok((id, song_file::Removed::Trashed)),
                    Ok((id, false, rel_path)) => song_file::remove(&root, &rel_path, trash)
                        .map(|removed| (id, removed))
                        .map_err(|e| (id, e)),
                })
                .collect::<Vec<_>>()
        })
        .await
        .map_err(|e| ApiError::internal(format!("delete task failed: {e}")))?;

        // To tell whether the deletion touched a playlist (DB cascade).
        let playlists_before = self.playlist_infos().await?;
        let mut result = proto::SongDeleteResult {
            deleted: Vec::new(),
            failed: Vec::new(),
            renamed: Vec::new(),
        };
        for file_result in file_results {
            let (id, removed) = match file_result {
                Ok(ok) => ok,
                Err((id, error)) => {
                    result
                        .failed
                        .push(proto::SongDeleteFailure { id: id.0, error });
                    continue;
                }
            };
            if let song_file::Removed::Renamed { rel_path, reason } = &removed {
                tracing::warn!("song {id}: trash failed ({reason}); renamed to {rel_path}");
            }
            match self.lib(move |lib| lib.delete_songs(&[id])).await {
                Ok(()) => {
                    result.deleted.push(id.0);
                    if let song_file::Removed::Renamed { rel_path, reason } = removed {
                        result.renamed.push(proto::SongDeleteRenamed {
                            id: id.0,
                            path: rel_path,
                            reason,
                        });
                    }
                }
                Err(e) => result.failed.push(proto::SongDeleteFailure {
                    id: id.0,
                    error: e.to_string(),
                }),
            }
        }
        if !result.deleted.is_empty() {
            self.emit(proto::Event::LibraryChanged {});
            // Song profiles go with their songs.
            self.0.eq.changed();
            if let Err(e) = self.playlists_after_delete(playlists_before).await {
                tracing::warn!("refreshing playlists after a song delete: {e}");
            }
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
            // Removed songs take their EQ profiles with them; a new genre in the loaded
            // song's file may pick another genre preset (spec 039).
            self.0.eq.changed();
            if self.0.eq.song().is_some() {
                self.send(Command::RefreshEq).await?;
            }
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
        if let Some(r) = applied.reserve_db {
            self.send(Command::SetReserve(r)).await?;
        }
        if let Some(device) = applied.output_device {
            // Re-opens at once; `audio_output_changed` follows from the player event.
            self.send(Command::SetOutput(device)).await?;
            self.emit(proto::Event::AudioDevicesChanged(
                self.audio_status().await?,
            ));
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

/// Forwards player events as proto events, resolving song ids through the library, hands
/// the songs of `track_changed` to the lyrics auto-fetch (L5), and records counted plays
/// (sent as `song_updated`). Runs until the player
/// actor stops.
async fn bridge(
    mut rx: broadcast::Receiver<yamp_player::Event>,
    library: LibraryHandle,
    tx: broadcast::Sender<Push>,
    auto: lyrics::AutoFetch,
    d: Weak<Inner>,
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
            P::Preview { position_ms } => proto::Event::RecorderPreview { position_ms },
            P::EqHeadroomChanged => {
                if let Some(inner) = d.upgrade() {
                    inner.eq.changed();
                }
                continue;
            }
            P::OutputChanged(_) => {
                let Some(inner) = d.upgrade() else { return };
                match Dispatcher(inner).audio_status().await {
                    Ok(status) => proto::Event::AudioOutputChanged(status),
                    Err(e) => {
                        tracing::warn!("audio status after an output change: {e}");
                        continue;
                    }
                }
            }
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
                let playlist = d
                    .upgrade()
                    .and_then(|inner| Dispatcher(inner).queue_link(&songs));
                match library.call(move |lib| songs_dto(lib, &songs)).await {
                    Ok(songs) => proto::Event::QueueChanged(proto::Queue {
                        current,
                        songs,
                        playlist,
                    }),
                    Err(_) => return,
                }
            }
        };
        let _ = tx.send(Push::Event(out));
    }
}

/// Sends `eq_changed` after [`EqRuntime::changed`] when the state differs from the last
/// one sent. Ends with the dispatcher (checked at each change).
async fn eq_bridge(d: Weak<Inner>) {
    let mut last: Option<proto::EqState> = None;
    loop {
        let Some(rt) = d.upgrade().map(|inner| inner.eq.clone()) else {
            return;
        };
        rt.wait_changed().await;
        drop(rt);
        let Some(inner) = d.upgrade() else { return };
        let this = Dispatcher(inner);
        match this.eq_state().await {
            Ok(state) if last.as_ref() != Some(&state) => {
                this.emit(proto::Event::EqChanged(Box::new(state.clone())));
                last = Some(state);
            }
            Ok(_) => {}
            Err(e) => tracing::warn!("EQ state: {e}"),
        }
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
        E::InvalidTag(..) | E::InvalidEdit(_) | E::InvalidEq(_) | E::InvalidPlaylist(_) => {
            ErrorCode::InvalidParams
        }
        E::NameTaken(_) => ErrorCode::NameTaken,
        E::SongNotFound(_) | E::NoLyrics(_) | E::PlaylistNotFound(_) => ErrorCode::NotFound,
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
        E::Failed(_) => ErrorCode::ProviderFailed,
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
        version: p.status.version,
        message: p.status.message,
        update: p.update.map(|i| proto::ProviderUpdate {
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
        PlayerError::Preview(_) => ApiError::internal(e.to_string()),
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

fn output_dto(active: ActiveOutput) -> proto::AudioOutput {
    match active {
        ActiveOutput::Device(d) => proto::AudioOutput::Device {
            id: d.id,
            name: d.name,
        },
        ActiveOutput::Default(d) => proto::AudioOutput::Default { name: Some(d.name) },
        ActiveOutput::None => proto::AudioOutput::Null,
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
