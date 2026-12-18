//! The Playlists view (spec 050 D11).
use super::test_support::{
    key, owning_app, playing_status, playlist, render, row_with, rows, song,
};
use super::*;

/// An app on the Playlists view with two playlists, the queue linked to `road`.
fn playlists_app() -> (App, UnboundedReceiver<ClientMsg<Tag>>) {
    let (mut app, rx) = owning_app();
    app.store.status = Some(playing_status(yamp_proto::PlaybackState::Stopped, false));
    app.store.queue = yamp_proto::Queue {
        current: Some(0),
        songs: vec![song(1), song(2)],
        playlist: Some(yamp_proto::QueueLink {
            id: 2,
            name: "road".into(),
            dirty: false,
        }),
    };
    app.queue_view.sync(&app.store.queue);
    app.store.playlists = vec![playlist(1, "mix"), playlist(2, "road")];
    app.playlists.sync(&app.store.playlists);
    app.switch_view(View::Playlists);
    (app, rx)
}

#[tokio::test]
async fn playlists_view_lists_playlists_beside_the_queue() {
    let (mut app, _rx) = playlists_app();
    assert_eq!(app.pane(), Pane::Playlists, "default focus");
    // Wide: the table beside the queue pane.
    let r = rows(&render(&app, 120, 20));
    let (hy, header) = row_with(&r, "Name").unwrap();
    assert!(
        header.contains("Songs") && header.contains("Time") && header.contains("Edited"),
        "{header}"
    );
    let title = &r[hy - 2];
    assert!(title.contains("Playlists (2)") && title.contains("Queue (2)"), "{r:#?}");
    let (_, mix) = row_with(&r, "mix").unwrap();
    assert!(mix.contains(" 2     2:05 ") && !mix.contains('●'), "{mix}");
    let (_, road) = row_with(&r, "road").unwrap();
    assert!(road.contains("● road"), "{road}");
    // `↓` moves, `/` filters by name.
    app.on_key(key(KeyCode::Down));
    assert_eq!(app.playlists.selected().unwrap().name, "road");
    app.on_key(key(KeyCode::Char('/')));
    app.on_key(key(KeyCode::Char('m')));
    let r = rows(&render(&app, 120, 20));
    assert!(row_with(&r, "1/2").is_some(), "{r:?}");
    assert!(
        row_with(&r, "road").is_none_or(|(_, l)| l.contains("Queue")),
        "{r:?}"
    );
    // A `playlists_changed` event relists it.
    app.on_client(ClientMsg::Event(Event::PlaylistsChanged(vec![playlist(
        3, "new",
    )])));
    assert_eq!(app.playlists.list.len(), 1);
    // Narrow: stacked, playlists on top.
    let r = rows(&render(&app, 90, 30));
    let (py, _) = row_with(&r, "Playlists (1)").unwrap();
    let (qy, _) = row_with(&r, "Queue (2)").unwrap();
    assert!(py < qy, "{r:?}");
}

#[tokio::test]
async fn no_playlists_text() {
    let (mut app, _rx) = playlists_app();
    app.store.playlists.clear();
    app.playlists.sync(&app.store.playlists);
    let r = rows(&render(&app, 120, 20));
    assert!(row_with(&r, "no playlists").is_some(), "{r:?}");
}
