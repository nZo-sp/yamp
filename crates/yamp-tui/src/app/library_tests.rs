//! `App` tests: Library paging, filters and reloads.
use super::test_support::*;
use super::*;

fn titled(id: i64, title: &str) -> yamp_proto::Song {
    yamp_proto::Song {
        title: title.into(),
        ..song(id)
    }
}

fn songs_page(songs: Vec<yamp_proto::Song>, total: u64) -> Reply {
    Ok(serde_json::to_value(yamp_proto::SongPage { songs, total }).unwrap())
}

#[tokio::test]
async fn library_loads_every_page_filters_and_reloads() {
    let (mut app, _rx) = owning_app();
    app.store.status = Some(playing_status(yamp_proto::PlaybackState::Stopped, false));
    app.switch_view(View::Library);
    // Showing it starts a load; pages chain until `total`.
    assert!(app.sync_views());
    let generation = app.library.generation;
    assert!(app.library.loading);
    assert!(!app.sync_views(), "no second load while fresh");
    app.on_reply(
        Tag::LibraryPage(generation - 1, 0),
        songs_page(vec![titled(9, "stale")], 1),
    );
    assert!(app.library.songs.is_empty(), "stale page dropped");
    app.on_reply(
        Tag::LibraryPage(generation, 0),
        songs_page(vec![titled(1, "Alpha"), titled(2, "Beta")], 3),
    );
    assert!(app.library.loading);
    let r = rows(&render(&app, 100, 30));
    assert!(r.iter().any(|l| l.contains("loading 2/3")), "{r:?}");
    app.on_reply(
        Tag::LibraryPage(generation, 2),
        songs_page(vec![titled(3, "Gamma")], 3),
    );
    assert!(!app.library.loading);
    // `/` then letters go to the filter, not the global keymap.
    app.on_key(key(KeyCode::Char('/')));
    for c in "gam".chars() {
        app.on_key(key(KeyCode::Char(c)));
    }
    assert_eq!(app.library.pane.query(), "gam");
    app.on_key(key(KeyCode::Enter));
    assert_eq!(app.library.song().map(|s| s.id), Some(3));
    app.on_key(key(KeyCode::Char('A')));
    assert!(
        app.logs.texts().contains(&"queue: add 1 song(s) next"),
        "{:?}",
        app.logs.texts()
    );
    // A library change reloads; the old songs and the query stay meanwhile.
    app.store.apply(Event::LibraryChanged {});
    assert!(app.sync_views());
    assert!(app.library.generation > generation);
    assert_eq!(app.library.songs.len(), 3);
    // A daemon-side filter change reloads at once.
    let generation = app.library.generation;
    app.on_key(key(KeyCode::Char('u')));
    assert!(app.library.generation > generation);
    let Method::Songs { played, .. } = app.library.page_method(0) else {
        unreachable!()
    };
    assert_eq!(played, Some(false));
}
