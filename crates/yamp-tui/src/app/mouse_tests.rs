//! `App` tests: Mouse clicks and wheel on what was drawn.
use super::test_support::*;
use super::*;

#[tokio::test]
async fn clicks_hit_what_was_drawn() {
    use yamp_proto::PlaybackState as S;
    let (mut app, _rx) = owning_app();
    app.store.status = Some(playing_status(S::Playing, false));
    app.store.position_at = Some(app.started);
    app.now = app.started;
    let r = rows(&render(&app, 80, 24));

    // Key faces on row 11, raised or pressed.
    assert!(app.on_term(click(col(&r[11], "⏭"), 11)));
    assert_eq!(app.flash.unwrap().0, Button::Next);
    // ▶ while playing: nothing.
    assert!(!app.on_term(click(col(&r[11], "▶"), 11)));
    // The 4th volume segment = 20 %; `+` = +5.
    let seg = col(&r[8], "VOL ") + 4 + 3;
    app.on_term(click(seg, 8));
    assert_eq!(app.store.status.as_ref().unwrap().volume, 20);
    app.on_term(click(col(&r[9], "+"), 9));
    assert_eq!(app.store.status.as_ref().unwrap().volume, 25);
    // The middle of the progress bar: about half of 10 s.
    let bar = col(&r[8], "●");
    let end = col(&r[8], " 0:00 /");
    app.on_term(click(bar + (end - bar) / 2, 8));
    let pos = app.store.status.as_ref().unwrap().position_ms;
    assert!((4_500..=5_500).contains(&pos), "{pos}");
    // Nav pane button.
    app.on_term(click(col(&r[1], "Logs"), 1));
    assert_eq!(app.view, View::Logs);
    // Under the help overlay, clicks are ignored.
    app.view = View::NowPlaying;
    render(&app, 80, 24);
    app.help = true;
    assert!(!app.on_term(click(col(&r[1], "Library"), 1)));
    assert_eq!(app.view, View::NowPlaying);

    // Compact buttons are clickable too.
    app.help = false;
    app.flash = None;
    let r = rows(&render(&app, 80, 20));
    app.on_term(click(col(&r[7], "⏮"), 7));
    assert_eq!(app.flash.unwrap().0, Button::Prev);
}

#[tokio::test]
async fn mouse_on_the_queue() {
    use yamp_proto::PlaybackState as S;
    let (mut app, _rx) = owning_app();
    app.store.status = Some(playing_status(S::Playing, false));
    app.store.queue = yamp_proto::Queue {
        playlist: None,
        current: Some(0),
        songs: (1..=5).map(song).collect(),
    };
    app.queue_view.sync(&app.store.queue);
    let r = rows(&render(&app, 80, 30));
    let (y, line) = row_with(&r, "song 3").unwrap();
    let x = col(line, "song 3");
    assert!(app.on_term(click(x, y as u16)));
    assert_eq!(app.queue_view.cursor(), Some(2));
    // Wheel: 3 rows per notch, clamped like the keys.
    app.on_term(wheel(true, x, y as u16));
    assert_eq!(app.queue_view.cursor(), Some(4));
    app.on_term(wheel(false, x, y as u16));
    assert_eq!(app.queue_view.cursor(), Some(1));
    // Double-click = `Enter` = jump (logged as a command error: no daemon).
    render(&app, 80, 30);
    app.on_term(click(x, y as u16));
    app.on_term(click(x, y as u16));
    assert_eq!(app.queue_view.cursor(), Some(2));
    // Under a popup the queue doesn't react.
    app.modals.push_unique(Modal::Song);
    render(&app, 80, 30);
    let (y1, l1) = row_with(&r, "song 1").unwrap();
    assert!(!app.on_term(click(col(l1, "song 1"), y1 as u16)));
    assert_eq!(app.queue_view.cursor(), Some(2));
}

#[tokio::test]
async fn mouse_on_library_and_logs() {
    let (mut app, _rx) = owning_app();
    app.store.status = Some(playing_status(yamp_proto::PlaybackState::Stopped, false));
    app.switch_view(View::Library);
    app.library.set_songs((1..=4).map(song).collect());
    let r = rows(&render(&app, 100, 30));
    let (y, line) = row_with(&r, "song 4").unwrap();
    let x = col(line, "song 4");
    app.on_term(click(x, y as u16));
    assert_eq!(app.library.pane.selected_item(), Some(3));
    // The header row is not a song.
    let (hy, hl) = row_with(&r, "Title").unwrap();
    app.on_term(click(col(hl, "Title"), hy as u16));
    assert_eq!(app.library.pane.selected_item(), Some(3));
    // Double-click on song 2 = enqueue now.
    let (y2, l2) = row_with(&r, "song 2").unwrap();
    app.on_term(click(col(l2, "song 2"), y2 as u16));
    app.on_term(click(col(l2, "song 2"), y2 as u16));
    assert_eq!(app.library.pane.selected_item(), Some(1));
    assert!(
        app.logs.texts().iter().any(|t| t.starts_with("queue: add")),
        "{:?}",
        app.logs.texts()
    );
    // The wheel moves the cursor.
    app.on_term(wheel(true, x, y as u16));
    assert_eq!(app.library.pane.selected_item(), Some(3));
    app.on_term(wheel(false, x, y as u16));
    assert_eq!(app.library.pane.selected_item(), Some(0));

    // Logs: the wheel moves the cursor back, a click selects, the filter row takes `/`.
    app.switch_view(View::Logs);
    for i in 0..60 {
        app.logs
            .push(crate::notice::Level::Info, format!("entry {i}"));
    }
    let r = rows(&render(&app, 80, 20));
    assert!(row_with(&r, "scrolled").is_none());
    let (ly, ll) = row_with(&r, "entry 59").unwrap();
    app.on_term(wheel(false, col(ll, "entry 59"), ly as u16));
    let r = rows(&render(&app, 80, 20));
    assert!(row_with(&r, "scrolled").is_some());
    let selected = |app: &App| app.logs.pane.selected_item();
    let n = app.logs.texts().len();
    assert_eq!(selected(&app), Some(n - 4), "entry 56");
    let (y58, l58) = row_with(&r, "entry 58").unwrap();
    app.on_term(click(col(l58, "entry 58"), y58 as u16));
    assert_eq!(selected(&app), Some(n - 2));
    let (fy, fl) = row_with(&r, "/ filter").unwrap();
    app.on_term(click(col(fl, "filter"), fy as u16));
    assert!(app.logs.pane.on_filter());
    assert_eq!(app.hint_context(), "Filter");
    // Typed keys go to the query, not the global map (`n` = next, `q` = quit).
    app.on_key(key(KeyCode::Char('q')));
    app.on_key(key(KeyCode::Char('n')));
    assert_eq!(app.logs.pane.query(), "qn");
    assert!(!app.quit.exiting() && app.quit.prompt() == QuitPrompt::Hidden);
}

#[tokio::test]
async fn mouse_in_popups() {
    let (mut app, _rx) = owning_app();
    app.store.status = Some(playing_status(yamp_proto::PlaybackState::Stopped, false));
    app.view = View::Download;
    app.search.query = "x".into();
    app.search.remote_provider = "example".into();
    app.search
        .set_remote(vec![remote("r-one"), remote("r-two")]);
    let r = rows(&render(&app, 100, 30));
    let (y2, l) = row_with(&r, "r-two").unwrap();
    app.on_term(click(col(l, "r-two"), y2 as u16));
    assert_eq!(app.search.pane.selected_item(), Some(1));
    assert_eq!(app.pane(), Pane::Search);
    let (y, l) = row_with(&r, "r-one").unwrap();
    app.on_term(click(col(l, "r-one"), y as u16));
    assert_eq!(app.search.pane.selected_item(), Some(0));
    app.on_term(click(col(l, "r-one"), y as u16));
    assert!(
        app.logs
            .texts()
            .iter()
            .any(|t| t.starts_with("download: request example:r-one")),
        "double-click = Enter"
    );

    // The song popup on top: only its areas react.
    let mut d = detail(1);
    d.song.tags = vec!["a".into(), "b".into(), "c".into()];
    d.lyrics = Some(yamp_proto::Lyrics {
        text: (1..=40).map(|i| format!("line {i}\n")).collect(),
        format: yamp_proto::LyricsFormat::Plain,
        source: yamp_proto::LyricsSource::User,
        needs_sync: false,
    });
    app.song.set_detail(d);
    app.modals.push_unique(Modal::Song);
    let logged = app.logs.texts().len();
    let r = rows(&render(&app, 100, 30));
    let (ty, tl) = row_with(&r, " c ").unwrap();
    let tx = col(tl, " c ") + 1;
    app.on_term(click(tx, ty as u16));
    assert_eq!(app.song.selected_tag, 2);
    // Double-click on a tag doesn't play the song.
    app.on_term(click(tx, ty as u16));
    assert_eq!(app.logs.texts().len(), logged);
    app.on_term(wheel(false, tx, ty as u16));
    assert_eq!(app.song.selected_tag, 0);
    let (ly, ll) = row_with(&r, "line 1 ").unwrap();
    app.on_term(wheel(true, col(ll, "line 1 "), ly as u16));
    assert_eq!(app.song.scroll, 3);
    // The search hits under it don't react.
    app.on_term(click(0, y2 as u16));
    assert_eq!(app.search.pane.selected_item(), Some(0));
}
