//! Playlists (spec 050): the `playlists.*` methods and the queue's link to a playlist
//! (D3, D4, D8). A child module of `dispatch` so it can use the dispatcher's internals.
//!
//! The link lives in memory next to the queue. Every queue DTO carries it through
//! [`Dispatcher::queue_link`]; when only the link changes (the queue doesn't), the
//! method that changed it sends `queue_changed` itself.

use yamp_library::{PlaylistId, SongId};
use yamp_player::{Command, EnqueuePosition, Source};
use yamp_proto::{self as proto, ApiError};

use super::{ApiResult, Dispatcher, songs_dto};

/// The playlist the queue was opened from or last saved to.
#[derive(Debug, Clone)]
pub(crate) struct Link {
    id: PlaylistId,
    name: String,
    /// The playlist's stored song ids, to compute `dirty` without the DB.
    ids: Vec<SongId>,
}

pub(crate) fn info_dto(i: yamp_library::PlaylistInfo) -> proto::PlaylistInfo {
    proto::PlaylistInfo {
        id: i.id.0,
        name: i.name,
        songs: i.songs,
        duration_ms: i.duration_ms,
        updated_ms: i.updated_ms.max(0) as u64,
    }
}

impl Dispatcher {
    /// The link as clients see it for a queue holding `queue`.
    pub(crate) fn queue_link(&self, queue: &[SongId]) -> Option<proto::QueueLink> {
        let link = self.0.link.lock().unwrap();
        link.as_ref().map(|l| proto::QueueLink {
            id: l.id.0,
            name: l.name.clone(),
            dirty: l.ids != queue,
        })
    }

    fn set_link(&self, link: Option<Link>) -> Option<Link> {
        std::mem::replace(&mut *self.0.link.lock().unwrap(), link)
    }

    /// Sends `queue_changed` for the current queue (after a link-only change).
    async fn emit_queue(&self) -> ApiResult<proto::Queue> {
        let q = self.queue().await?;
        self.emit(proto::Event::QueueChanged(q.clone()));
        Ok(q)
    }

    pub(crate) async fn playlist_infos(&self) -> ApiResult<Vec<proto::PlaylistInfo>> {
        let list = self.lib(|lib| lib.playlists()).await?;
        Ok(list.into_iter().map(info_dto).collect())
    }

    async fn emit_playlists(&self) -> ApiResult<()> {
        let list = self.playlist_infos().await?;
        self.emit(proto::Event::PlaylistsChanged(list));
        Ok(())
    }

    pub(crate) async fn playlist_get(&self, id: proto::PlaylistId) -> ApiResult<proto::Playlist> {
        self.lib(move |lib| {
            let (info, ids) = lib.playlist(PlaylistId(id))?;
            Ok(proto::Playlist {
                info: info_dto(info),
                songs: songs_dto(lib, &ids)?,
            })
        })
        .await
    }

    /// D6: replaces the queue, links it and plays the first playable song.
    pub(crate) async fn playlist_open(&self, id: proto::PlaylistId) -> ApiResult<proto::Queue> {
        let (info, ids) = self.lib(move |lib| lib.playlist(PlaylistId(id))).await?;
        if ids.is_empty() {
            return Err(ApiError::invalid_params("the playlist is empty"));
        }
        let before = self.player_state().await?.songs;
        // Linked before `Replace`, so the bridged `queue_changed` carries the link.
        let old = self.set_link(Some(Link {
            id: info.id,
            name: info.name,
            ids: ids.clone(),
        }));
        if let Err(e) = self.send(Command::Replace(ids.clone())).await {
            self.set_link(old);
            return Err(e);
        }
        if before == ids {
            // Same songs: the player sent no `queue_changed`, but the link changed.
            return self.emit_queue().await;
        }
        self.queue().await
    }

    /// D6: adds the playlist's songs (missing ones too, D9) to the end; the link stays.
    pub(crate) async fn playlist_append(&self, id: proto::PlaylistId) -> ApiResult<proto::Queue> {
        let (_, ids) = self.lib(move |lib| lib.playlist(PlaylistId(id))).await?;
        if ids.is_empty() {
            return Err(ApiError::invalid_params("the playlist is empty"));
        }
        self.send(Command::Enqueue {
            source: Source::Songs(ids),
            position: EnqueuePosition::End,
        })
        .await?;
        self.queue().await
    }

    /// D7: `None` overwrites the linked playlist, `Some(name)` saves as a new one. Either
    /// way the queue ends up linked to the saved playlist.
    pub(crate) async fn playlist_save(
        &self,
        name: Option<String>,
    ) -> ApiResult<proto::PlaylistInfo> {
        let ids = self.player_state().await?.songs;
        if ids.is_empty() {
            return Err(ApiError::invalid_params("the queue is empty"));
        }
        let info = match name {
            Some(name) => {
                let ids = ids.clone();
                self.lib(move |lib| lib.create_playlist(&name, &ids))
                    .await?
            }
            None => {
                let Some(id) = self.0.link.lock().unwrap().as_ref().map(|l| l.id) else {
                    return Err(ApiError::invalid_params(
                        "the queue is not linked to a playlist; give a `name`",
                    ));
                };
                let ids = ids.clone();
                self.lib(move |lib| lib.set_playlist_songs(id, &ids))
                    .await?
            }
        };
        self.set_link(Some(Link {
            id: info.id,
            name: info.name.clone(),
            ids,
        }));
        self.emit_playlists().await?;
        self.emit_queue().await?;
        Ok(info_dto(info))
    }

    pub(crate) async fn playlist_rename(
        &self,
        id: proto::PlaylistId,
        name: String,
    ) -> ApiResult<proto::PlaylistInfo> {
        let info = self
            .lib(move |lib| lib.rename_playlist(PlaylistId(id), &name))
            .await?;
        let linked = {
            let mut link = self.0.link.lock().unwrap();
            match link.as_mut().filter(|l| l.id == info.id) {
                Some(l) => {
                    l.name = info.name.clone();
                    true
                }
                None => false,
            }
        };
        self.emit_playlists().await?;
        if linked {
            self.emit_queue().await?;
        }
        Ok(info_dto(info))
    }

    /// D4: deleting the linked playlist drops the link.
    pub(crate) async fn playlist_delete(&self, id: proto::PlaylistId) -> ApiResult<()> {
        let id = PlaylistId(id);
        self.lib(move |lib| lib.delete_playlist(id)).await?;
        let unlinked = {
            let mut link = self.0.link.lock().unwrap();
            let hit = link.as_ref().is_some_and(|l| l.id == id);
            if hit {
                *link = None;
            }
            hit
        };
        self.emit_playlists().await?;
        if unlinked {
            self.emit_queue().await?;
        }
        Ok(())
    }

    /// D4: `queue.clear` drops the link.
    pub(crate) async fn queue_clear(&self) -> ApiResult<proto::Queue> {
        let was_empty = self.player_state().await?.songs.is_empty();
        let old = self.set_link(None);
        self.send(Command::Clear).await?;
        if old.is_some() && was_empty {
            // The player sent nothing (the queue didn't change); the link did.
            return self.emit_queue().await;
        }
        self.queue().await
    }

    /// After a song deletion (`before` = [`Self::playlist_infos`] taken before it): refreshes the link's stored ids (the DB cascade dropped the
    /// songs) and sends `playlists_changed` when a playlist changed.
    pub(crate) async fn playlists_after_delete(
        &self,
        before: Vec<proto::PlaylistInfo>,
    ) -> ApiResult<()> {
        let link_id = self.0.link.lock().unwrap().as_ref().map(|l| l.id);
        if let Some(id) = link_id {
            let (_, ids) = self.lib(move |lib| lib.playlist(id)).await?;
            let mut link = self.0.link.lock().unwrap();
            if let Some(l) = link.as_mut().filter(|l| l.id == id) {
                l.ids = ids;
            }
        }
        let after = self.playlist_infos().await?;
        if after != before {
            self.emit(proto::Event::PlaylistsChanged(after));
            if link_id.is_some() {
                // `dirty` may have changed with the stored ids.
                self.emit_queue().await?;
            }
        }
        Ok(())
    }
}
