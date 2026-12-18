//! `App` tests: The song modal: opening, key priority, metadata form.
use super::test_support::*;
use super::*;

#[tokio::test]
async fn song_modal_opens_from_each_view_and_esc_closes() {
    let (mut app, _rx) = owning_app();
    // Now playing: the queue cursor's entry.
    app.store.queue = yamp_proto::Queue {
        playlist: None,
        current: Some(0),
        songs: vec![song(1), song(2)],
    };
    app.queue_view.sync(&app.store.queue);
    app.on_key(key(KeyCode::Char('i')));
    assert_eq!(
        (app.modals.as_slice(), app.song.id),
        (&[Modal::Song][..], Some(1))
    );
    assert!(app.sync_views(), "the detail is fetched");
    assert!(app.song.loading);
    app.on_key(key(KeyCode::Esc));
    assert!(app.modals.is_empty());
    assert_eq!(app.view, View::NowPlaying);

    // Library: the selected row.
    app.on_key(alt(KeyCode::Char('2')));
    app.library.set_songs(vec![song(5)]);
    app.on_key(key(KeyCode::Char('i')));
    assert_eq!((app.modals.len(), app.song.id), (1, Some(5)));
    app.on_key(key(KeyCode::Esc));
    assert_eq!((app.modals.len(), app.view), (0, View::Library));

    // Download: a job finished while connected.
    app.on_key(alt(KeyCode::Char('4')));
    assert_eq!(app.view, View::Download);
    let job = yamp_proto::DownloadJob {
        id: 1,
        provider: "example".into(),
        track: yamp_proto::RemoteTrack {
            id: "x".into(),
            title: "x".into(),
            uploader: None,
            duration_ms: None,
            url: None,
        },
        state: yamp_proto::DownloadState::Done,
        progress: Default::default(),
        path: None,
        error: None,
    };
    app.store.set_downloads(vec![job.clone()]);
    app.store.apply(Event::DownloadFinished {
        job: Box::new(job),
        song: Some(song(9)),
    });
    app.downloads.sync(&app.store);
    app.on_key(key(KeyCode::Tab));
    app.on_key(key(KeyCode::Char('i')));
    assert_eq!((app.modals.len(), app.song.id), (1, Some(9)));
    assert_eq!(app.hint_context(), "Song");
    // Switching views closes the modal.
    app.on_key(alt(KeyCode::Right));
    assert_eq!((app.modals.len(), app.view), (0, View::Recorder));
}

#[tokio::test]
async fn modal_gets_keys_before_the_view_and_global_map() {
    let (mut app, _rx) = owning_app();
    app.view = View::Library;
    app.library.set_songs(vec![song(1), song(2)]);
    app.on_key(key(KeyCode::Char('i')));
    app.song.set_detail(detail(1));
    // `↓` moves the tag selection, not the library row.
    app.on_key(key(KeyCode::Down));
    assert_eq!(app.library.song().map(|s| s.id), Some(1));
    // The tag prompt takes every key, including `q` and `Esc`.
    app.on_key(key(KeyCode::Char('t')));
    assert_eq!(app.hint_context(), "Prompts");
    app.on_key(key(KeyCode::Char('q')));
    assert!(!app.quit.exiting());
    app.on_key(key(KeyCode::Esc));
    assert_eq!(app.modals.len(), 1, "Esc closed the prompt, not the modal");
    // Keys the modal ignores reach the global map.
    app.on_key(key(KeyCode::Char('?')));
    assert!(app.help);
    app.on_key(key(KeyCode::Char('x')));
    app.on_key(key(KeyCode::Esc));
    assert!(app.modals.is_empty());

    let mut t = ratatui::Terminal::new(ratatui::backend::TestBackend::new(60, 12)).unwrap();
    app.store.status = Some(yamp_proto::Status {
        state: yamp_proto::PlaybackState::Stopped,
        current: None,
        song: None,
        position_ms: 0,
        duration_ms: None,
        volume: 50,
        loop_on: false,
    });
    app.on_key(key(KeyCode::Char('i')));
    t.draw(|f| views::draw(f, &app)).unwrap();
    let buf = t.backend().buffer();
    let row: String = (0..60).map(|x| buf[(x, 4)].symbol()).collect();
    assert!(row.contains("Song (Esc closes)"), "{row}");
}

#[tokio::test]
async fn metadata_form_in_the_song_modal() {
    let (mut app, _rx) = owning_app();
    app.open_song(1);
    app.song.set_detail(detail(1));
    app.on_key(key(KeyCode::Char('E')));
    assert_eq!(app.hint_context(), "Song form");
    // Every key goes to the form; Esc closes the form, not the modal.
    app.on_key(key(KeyCode::Char('q')));
    assert!(!app.quit.exiting());
    app.on_key(key(KeyCode::Esc));
    assert!(app.song.form.is_none());
    assert_eq!(app.modals.len(), 1);

    // An empty title is rejected locally and the form stays open.
    app.on_key(key(KeyCode::Char('E')));
    app.on_key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
    app.on_key(key(KeyCode::Enter));
    assert!(app.song.form.is_some());
    assert_eq!(
        app.notice.as_ref().map(|n| (n.level, n.text.as_str())),
        Some((Level::Error, "the title can't be empty"))
    );
    app.on_key(key(KeyCode::Char('X')));
    app.on_key(key(KeyCode::Enter));
    assert!(app.song.form.is_none());

    // The file couldn't be written: an info warning, also logged.
    let edit = yamp_proto::SongEdit {
        song: song(1),
        file_written: false,
        warning: Some("read-only file".into()),
    };
    app.on_reply(Tag::SongEdit, Ok(serde_json::to_value(edit).unwrap()));
    let text = "saved \"song 1\" in the library only (file not written: read-only file)";
    assert_eq!(
        app.notice.as_ref().map(|n| (n.level, n.text.as_str())),
        Some((Level::Info, text))
    );
    assert_eq!(app.logs.texts().last(), Some(&text));

    // `song_updated` for the open song refetches it.
    app.song.loaded_for = Some((app.store.library_rev, app.connects));
    app.on_client(ClientMsg::Event(Event::SongUpdated(song(1))));
    assert!(app.sync_views());
    assert!(app.song.loading);

    // Play stats reset (spec 010, P7).
    app.on_reply(Tag::PlaysReset, Ok(serde_json::to_value(song(1)).unwrap()));
    assert_eq!(
        app.notice.as_ref().map(|n| (n.level, n.text.as_str())),
        Some((Level::Info, "play stats reset"))
    );
    app.on_reply(
        Tag::PlaysReset,
        Err(yamp_proto::ApiError::new(
            ErrorCode::NotFound,
            "no such song",
        )),
    );
    assert_eq!(
        app.notice.as_ref().map(|n| (n.level, n.text.as_str())),
        Some((Level::Error, "play stats: no such song"))
    );
}
