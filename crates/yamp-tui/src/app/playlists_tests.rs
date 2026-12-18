//! The Playlists view (spec 050 D11).
use super::test_support::{
    click, col, key, owning_app, playing_status, playlist, render, row_with, rows, sent, song,
    wheel,
};
use super::*;

/// An app on the Playlists view with two playlists, the queue linked to `road`.
fn playlists_app() -> (App, UnboundedReceiver<ClientMsg<Tag>>) {
    let (app, rx) = owning_app();
    (setup(app), rx)
}

/// [`playlists_app`] whose requests are captured instead of sent.
fn capturing_app() -> (App, UnboundedReceiver<(Method, Tag)>) {
    let (client, rx) = Client::capture();
    let mut app = App::new(client, None);
    app.store.conn = Conn::Connected;
    (setup(app), rx)
}

fn setup(mut app: App) -> App {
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
    app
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
    assert!(
        title.contains("Playlists (2)") && title.contains("Queue (2)"),
        "{r:#?}"
    );
    let (_, mix) = row_with(&r, "mix").unwrap();
    assert!(mix.contains(" 2     2:05 ") && !mix.contains('●'), "{mix}");
    assert!(row_with(&r, "● road").is_some(), "{r:#?}");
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

fn toast(app: &App) -> &str {
    app.notice.as_ref().map_or("", |n| n.text.as_str())
}

#[tokio::test]
async fn open_append_rename_and_delete() {
    let (mut app, mut rx) = capturing_app();
    sent(&mut rx);
    // `⏎` opens the playlist under the cursor, `a` appends it.
    app.on_key(key(KeyCode::Enter));
    app.on_key(key(KeyCode::Char('a')));
    let got: Vec<_> = std::iter::from_fn(|| rx.try_recv().ok()).collect();
    assert_eq!(
        got,
        vec![
            (
                Method::PlaylistsOpen { id: 1 },
                Tag::Playlist("opened \"mix\"".into())
            ),
            (
                Method::PlaylistsAppend { id: 1 },
                Tag::Playlist("added \"mix\" to the queue".into())
            ),
        ]
    );
    app.on_reply(
        Tag::Playlist("opened \"mix\"".into()),
        Ok(serde_json::Value::Null),
    );
    assert_eq!(toast(&app), "opened \"mix\"");

    // `r` opens the name modal with the name; an unchanged name just closes it.
    app.on_key(key(KeyCode::Char('r')));
    assert_eq!(app.modals.top(), Some(Modal::Name));
    assert_eq!(app.hint_context(), "Prompts");
    let r = rows(&render(&app, 120, 20));
    assert!(row_with(&r, "Rename playlist").is_some(), "{r:?}");
    assert!(row_with(&r, "name: mix").is_some(), "{r:?}");
    app.on_key(key(KeyCode::Enter));
    assert!(app.modals.is_empty());
    assert!(sent(&mut rx).is_empty());
    // Typed keys edit it (not the global keys); `⏎` renames.
    app.on_key(key(KeyCode::Char('r')));
    for c in " 2".chars() {
        app.on_key(key(KeyCode::Char(c)));
    }
    app.on_key(key(KeyCode::Enter));
    assert!(app.modals.is_empty());
    assert_eq!(
        sent(&mut rx),
        vec![Method::PlaylistsRename {
            id: 1,
            name: "mix 2".into()
        }]
    );
    // A taken name is an error toast.
    let taken = yamp_proto::ApiError::new(ErrorCode::NameTaken, "taken");
    app.on_reply(Tag::Playlist("renamed".into()), Err(taken));
    assert_eq!(toast(&app), "name taken");
    // `Esc` cancels.
    app.on_key(key(KeyCode::Char('r')));
    app.on_key(key(KeyCode::Esc));
    assert!(app.modals.is_empty());
    assert!(sent(&mut rx).is_empty());

    // `Del` asks first; only `y` deletes.
    app.on_key(key(KeyCode::Down));
    app.on_key(key(KeyCode::Delete));
    let r = rows(&render(&app, 120, 20));
    assert!(
        row_with(&r, "Delete playlist \"road\"? [y/N]").is_some(),
        "{r:?}"
    );
    app.on_key(key(KeyCode::Char('n')));
    assert!(sent(&mut rx).is_empty());
    app.on_key(key(KeyCode::Delete));
    app.on_key(key(KeyCode::Char('y')));
    assert_eq!(sent(&mut rx), vec![Method::PlaylistsDelete { id: 2 }]);
    app.on_reply(
        Tag::Playlist("deleted \"road\"".into()),
        Ok(serde_json::Value::Null),
    );
    assert_eq!(toast(&app), "deleted \"road\"");
    // Other errors name the request.
    let gone = yamp_proto::ApiError::new(ErrorCode::NotFound, "no such playlist");
    app.on_reply(Tag::Playlist("x".into()), Err(gone));
    assert_eq!(toast(&app), "playlists: no such playlist");
}

#[tokio::test]
async fn no_playlist_no_action() {
    let (mut app, mut rx) = capturing_app();
    app.store.playlists.clear();
    app.playlists.sync(&app.store.playlists);
    sent(&mut rx);
    for k in [
        KeyCode::Enter,
        KeyCode::Char('a'),
        KeyCode::Char('r'),
        KeyCode::Delete,
    ] {
        app.on_key(key(k));
    }
    assert!(sent(&mut rx).is_empty());
    assert!(app.modals.is_empty() && app.delete_prompt.is_none());
}

#[tokio::test]
async fn queue_title_names_the_linked_playlist() {
    let (mut app, _rx) = playlists_app();
    let r = rows(&render(&app, 120, 20));
    assert!(row_with(&r, "Queue (2) · road ").is_some(), "{r:?}");
    assert!(row_with(&r, "modified").is_none(), "{r:?}");
    app.store.queue.playlist.as_mut().unwrap().dirty = true;
    let r = rows(&render(&app, 120, 20));
    assert!(
        row_with(&r, "Queue (2) · road • modified ").is_some(),
        "{r:?}"
    );
    // Unlinked: the plain title.
    app.store.queue.playlist = None;
    let r = rows(&render(&app, 120, 20));
    assert!(row_with(&r, " Queue (2) ─").is_some(), "{r:?}");
}

#[tokio::test]
async fn queue_saves_to_its_playlist_or_as_a_new_one() {
    let (mut app, mut rx) = capturing_app();
    // From the queue pane of any view (here Now playing).
    app.switch_view(View::NowPlaying);
    sent(&mut rx);
    assert_eq!(app.pane(), Pane::Queue);
    // Linked: `w` overwrites the playlist at once.
    app.on_key(key(KeyCode::Char('w')));
    let got: Vec<_> = std::iter::from_fn(|| rx.try_recv().ok()).collect();
    assert_eq!(
        got,
        vec![(
            Method::PlaylistsSave { name: None },
            Tag::Playlist("saved \"road\"".into())
        )]
    );
    app.on_reply(
        Tag::Playlist("saved \"road\"".into()),
        Ok(serde_json::Value::Null),
    );
    assert_eq!(toast(&app), "saved \"road\"");
    // `W` asks for a new name (empty at first).
    app.on_key(key(KeyCode::Char('W')));
    assert_eq!(app.modals.top(), Some(Modal::Name));
    let r = rows(&render(&app, 120, 20));
    assert!(row_with(&r, "Save the queue as").is_some(), "{r:?}");
    assert_eq!(app.name_prompt.as_ref().unwrap().prompt.text, "");
    // A blank name does nothing.
    app.on_key(key(KeyCode::Char(' ')));
    app.on_key(key(KeyCode::Enter));
    assert_eq!(app.modals.top(), Some(Modal::Name));
    for c in "trip".chars() {
        app.on_key(key(KeyCode::Char(c)));
    }
    app.on_key(key(KeyCode::Enter));
    assert!(app.modals.is_empty());
    let got: Vec<_> = std::iter::from_fn(|| rx.try_recv().ok()).collect();
    assert_eq!(
        got,
        vec![(
            Method::PlaylistsSave {
                name: Some("trip".into())
            },
            Tag::Playlist("saved \"trip\"".into())
        )]
    );
    let taken = yamp_proto::ApiError::new(ErrorCode::NameTaken, "taken");
    app.on_reply(Tag::Playlist("saved \"trip\"".into()), Err(taken));
    assert_eq!(toast(&app), "name taken");
    // Unlinked: `w` asks for a name too.
    app.store.queue.playlist = None;
    app.on_key(key(KeyCode::Char('w')));
    assert_eq!(app.modals.top(), Some(Modal::Name));
    app.on_key(key(KeyCode::Esc));
    assert!(app.modals.is_empty());
    // An empty queue has nothing to save.
    app.store.queue.songs.clear();
    app.queue_view.sync(&app.store.queue);
    for c in ['w', 'W'] {
        app.on_key(key(KeyCode::Char(c)));
        assert!(app.modals.is_empty());
        assert_eq!(toast(&app), "nothing to save: the queue is empty");
    }
    assert!(sent(&mut rx).is_empty());
}

#[tokio::test]
async fn mouse_selects_opens_and_reaches_the_view() {
    let (mut app, mut rx) = capturing_app();
    app.switch_view(View::NowPlaying);
    sent(&mut rx);
    // The nav button opens the view.
    let r = rows(&render(&app, 120, 20));
    app.on_term(click(col(&r[1], "Playlists"), 1));
    assert_eq!(app.view, View::Playlists);
    // A click selects a row, a second one on it opens the playlist.
    let r = rows(&render(&app, 120, 20));
    let (y, l) = row_with(&r, "● road").unwrap();
    let x = col(l, "● road") + 2;
    app.on_term(click(x, y as u16));
    assert_eq!(app.playlists.selected().unwrap().name, "road");
    assert_eq!(app.pane(), Pane::Playlists);
    assert!(sent(&mut rx).is_empty());
    app.on_term(click(x, y as u16));
    assert_eq!(sent(&mut rx), vec![Method::PlaylistsOpen { id: 2 }]);
    // The wheel scrolls the list.
    app.on_term(wheel(false, x, y as u16));
    assert_eq!(app.playlists.selected().unwrap().name, "mix");
}
