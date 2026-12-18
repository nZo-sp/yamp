//! `App` tests: Screen layout: key bar, hints, nav pane, key flash, library section.
use super::test_support::*;
use super::*;
use std::time::Duration;

#[tokio::test]
async fn key_bar_below_and_toast_bottom_right() {
    let (mut app, _rx) = owning_app();
    app.error("next: queue is empty".into());
    let buf = render(&app, 60, 12);
    let r = rows(&buf);
    assert_eq!(
        r[11],
        " ⏎ play  Del remove  A-↑ A-↓ move  S shuffle  Ins * mark    "
    );
    // Keys are highlighted, labels not.
    assert_eq!(buf[(1, 11)].bg, ratatui::style::Color::Cyan);
    assert_eq!(buf[(3, 11)].bg, ratatui::style::Color::Reset);
    // The toast: a red box in the corner, just above the bar.
    let edge = "─".repeat(22);
    assert!(r[8].ends_with(&format!("╭{edge}╮")), "{}", r[8]);
    assert!(r[9].ends_with("│ next: queue is empty │"), "{}", r[9]);
    assert!(r[10].ends_with(&format!("╰{edge}╯")), "{}", r[10]);
    assert_eq!(buf[(59, 9)].fg, ratatui::style::Color::Red);
    // Long text wraps; the box stays inside the screen.
    app.info("saved \"a song\" in the library only (file not written: read-only)".into());
    let r = rows(&render(&app, 40, 12));
    assert!(
        r[8].ends_with("│ saved \"a song\" in the library only │"),
        "{r:#?}"
    );
    assert!(
        r[9].ends_with("│ (file not written: read-only)      │"),
        "{r:#?}"
    );
    // Expired: gone.
    app.expire_notice(tokio::time::Instant::now() + crate::notice::INFO_TTL);
    let r = rows(&render(&app, 40, 12));
    assert!(!r.iter().any(|l| l.contains("saved")));
}

#[tokio::test]
async fn key_bar_clicks_press_keys() {
    let (mut app, _rx) = owning_app();
    app.store.status = Some(playing_status(yamp_proto::PlaybackState::Stopped, false));
    app.store.queue = yamp_proto::Queue {
        playlist: None,
        current: Some(0),
        songs: vec![song(1), song(2)],
    };
    app.queue_view.sync(&app.store.queue);
    let r = rows(&render(&app, 100, 30));
    let bar = r.last().unwrap();
    assert!(
        bar.starts_with(" ⏎ play  Del remove  A-↑ A-↓ move"),
        "{bar}"
    );
    let y = (r.len() - 1) as u16;
    // A key token presses that key; a label presses the entry's first key.
    app.on_term(click(col(bar, "Del"), y));
    assert_eq!(app.logs.texts().last(), Some(&"queue: remove \"song 1\""));
    app.on_term(click(col(bar, "A-↓"), y));
    assert_eq!(
        app.logs.texts().last(),
        Some(&"queue: move \"song 1\" to #2")
    );
    app.on_term(click(col(bar, "mark"), y));
    assert_eq!(app.queue_view.pane.marked(), [1]);
    app.on_term(click(col(bar, "? help"), y));
    assert!(app.help);
    // A popup's keys replace the pane's, on the popup's layer.
    app.help = false;
    app.open_song(1);
    app.song.set_detail(detail(1));
    let r = rows(&render(&app, 100, 30));
    let bar = r.last().unwrap();
    assert!(bar.starts_with(" ⏎ play  t d tag +/-"), "{bar}");
    app.on_term(click(col(bar, "close"), y));
    assert!(app.modals.is_empty());
}

#[tokio::test]
async fn hint_context_follows_view_and_filter_row() {
    let (mut app, _rx) = owning_app();
    assert_eq!(app.hint_context(), "Queue");
    app.on_key(alt(KeyCode::Char('2')));
    assert_eq!(app.hint_context(), "Library");
    app.on_key(key(KeyCode::Char('/')));
    assert_eq!(app.hint_context(), "Filter");
}

#[tokio::test]
async fn nav_pane_sections_and_connection_state() {
    let (mut app, _rx) = owning_app();
    let buf = render(&app, 80, 10);
    let r = rows(&buf);
    assert!(r[0].starts_with("╭ yamp "), "{}", r[0]);
    assert_eq!(buf[(2, 0)].fg, ratatui::style::Color::Green);
    assert!(!r[0].contains("retry"), "{}", r[0]);
    // 80 columns: the labels lose their padding so all of them fit.
    assert!(
        r[1].contains("│Now playing│Library│Playlists│Download│Recorder│EQ│Logs│Settings "),
        "{}",
        r[1]
    );
    let wide = rows(&render(&app, 100, 10));
    assert!(
        wide[1].contains(
            " Now playing │ Library │ Playlists │ Download │ Recorder │ EQ │ Logs │ Settings "
        ),
        "{}",
        wide[1]
    );
    // The active section is highlighted.
    let x = col(&r[1], "Now playing");
    assert!(
        buf[(x, 1)]
            .modifier
            .contains(ratatui::style::Modifier::REVERSED)
    );
    assert!(
        !buf[(col(&r[1], "Library"), 1)]
            .modifier
            .contains(ratatui::style::Modifier::REVERSED)
    );

    // Alt+N opens a section, Alt+←/→ step (wrapping), even over a popup or prompt.
    app.on_key(alt(KeyCode::Char('4')));
    assert_eq!(app.view, View::Download);
    app.on_key(alt(KeyCode::Right));
    assert_eq!(app.view, View::Recorder);
    app.on_key(alt(KeyCode::Right));
    assert_eq!(app.view, View::Eq);
    app.on_key(alt(KeyCode::Right));
    assert_eq!(app.view, View::Logs);
    app.on_key(alt(KeyCode::Right));
    assert_eq!(app.view, View::Settings);
    app.on_key(alt(KeyCode::Right));
    assert_eq!(app.view, View::NowPlaying);
    app.on_key(alt(KeyCode::Left));
    assert_eq!(app.view, View::Settings);
    app.on_key(alt(KeyCode::Char('9')));
    assert_eq!(app.view, View::Settings, "no 9th section");
    app.open_song(1);
    app.on_key(alt(KeyCode::Char('2')));
    assert_eq!((app.view, app.modals.len()), (View::Library, 0));
    app.on_key(key(KeyCode::Char('t')));
    app.on_key(alt(KeyCode::Char('1')));
    assert_eq!(app.view, View::NowPlaying);
    // Plain ←/→ still seek (no song: nothing), they don't switch.
    app.on_key(key(KeyCode::Right));
    assert_eq!(app.view, View::NowPlaying);

    // Disconnected: red title, retry text on the right.
    app.on_client(ClientMsg::Disconnected {
        error: "refused".into(),
        retry_in: Duration::from_millis(1500),
    });
    let buf = render(&app, 80, 10);
    let r = rows(&buf);
    assert!(r[0].contains(" disconnected · retry in 2s ╮"), "{}", r[0]);
    assert_eq!(buf[(2, 0)].fg, ratatui::style::Color::Red);
    app.store.conn = Conn::Connecting;
    let buf = render(&app, 80, 10);
    assert!(rows(&buf)[0].contains(" connecting… ╮"));
    assert_eq!(buf[(2, 0)].fg, ratatui::style::Color::Yellow);
}

#[tokio::test]
async fn keys_flash_briefly() {
    use yamp_proto::PlaybackState as S;
    let (mut app, _rx) = owning_app();
    app.store.status = Some(playing_status(S::Stopped, false));
    app.on_key(key(KeyCode::Char('n')));
    let (b, at) = app.flash.unwrap();
    assert_eq!(b, Button::Next);
    app.now = at;
    assert!(app.flashing(Button::Next) && !app.flashing(Button::Prev));
    assert!(app.animating(), "a pending flash needs frames");
    app.now = at + FLASH;
    assert!(!app.flashing(Button::Next));
    assert!(!app.animating(), "stopped, flash over");
    // Space flashes the key it switches to.
    app.on_key(key(KeyCode::Char(' ')));
    assert_eq!(app.flash.unwrap().0, Button::Play);
    app.store.status = Some(playing_status(S::Playing, false));
    app.on_key(key(KeyCode::Char(' ')));
    assert_eq!(app.flash.unwrap().0, Button::Pause);
}

#[tokio::test]
async fn short_terminal_gets_one_line_buttons() {
    use yamp_proto::PlaybackState as S;
    let (mut app, _rx) = owning_app();
    app.store.status = Some(playing_status(S::Playing, false));
    let r = rows(&render(&app, 80, 20));
    assert!(
        r[7].contains(" ⏮ p   ⏹ s   ▶ ␣   ⏸ ␣   ⏭ n   ↻ L   EQ E   LOUD O "),
        "{}",
        r[7]
    );
    assert!(r[7].contains("vol  65%"), "{}", r[7]);
    assert!(r[9].contains("Queue"), "{}", r[9]);
}

#[tokio::test]
async fn library_section_has_mini_player_library_and_queue() {
    use yamp_proto::PlaybackState as S;
    let (mut app, _rx) = owning_app();
    app.store.status = Some(playing_status(S::Playing, false));
    app.store.position_at = Some(app.started);
    app.now = app.started;
    app.store.queue = yamp_proto::Queue {
        playlist: None,
        current: Some(0),
        songs: vec![song(1), song(2)],
    };
    app.queue_view.sync(&app.store.queue);
    app.switch_view(View::Library);
    app.library.set_songs(vec![song(7)]);
    assert_eq!(app.pane(), Pane::Library, "default focus");
    // Wide: one mini player row, then library and queue side by side.
    let r = rows(&render(&app, 120, 20));
    assert!(
        r[3].contains("song 1") && r[3].contains("vol  65%"),
        "{r:?}"
    );
    assert!(r[3].contains("●") && r[3].contains("0:00 / 0:10"), "{r:?}");
    assert!(
        r[4].contains("Library (1)") && r[4].contains("Queue (2)"),
        "{r:?}"
    );
    // The transport symbols are buttons.
    assert!(app.on_term(click(col(&r[3], "⏭"), 3)));
    assert_eq!(app.flash.unwrap().0, Button::Next);
    // `Tab` focuses the queue: its keys work here too.
    app.on_key(key(KeyCode::Tab));
    assert_eq!(app.pane(), Pane::Queue);
    assert_eq!(app.hint_context(), "Queue");
    app.on_key(alt(KeyCode::Down));
    assert!(
        app.logs
            .texts()
            .iter()
            .any(|t| t.starts_with("queue: move")),
        "{:?}",
        app.logs.texts()
    );
    // A click in the library pane focuses it again.
    let (y, l) = row_with(&r, "song 7").unwrap();
    app.on_term(click(col(l, "song 7"), y as u16));
    assert_eq!(app.pane(), Pane::Library);
    // Narrow: stacked, library on top.
    let r = rows(&render(&app, 90, 30));
    let (ly, _) = row_with(&r, "Library (1)").unwrap();
    let (qy, _) = row_with(&r, "Queue (2)").unwrap();
    assert!(ly < qy, "{r:?}");
}

#[tokio::test]
async fn mini_player_shows_rec_badge_while_recording() {
    use yamp_proto::{PlaybackState as S, RecorderState};
    let (mut app, _rx) = owning_app();
    app.store.status = Some(playing_status(S::Playing, false));
    app.store.recorder.state = RecorderState::Recording;
    app.store.recorder.elapsed_ms = 61_000;
    let shown = |v: &View| !matches!(v, View::NowPlaying | View::Recorder);
    for view in View::ALL.iter().copied().filter(shown) {
        app.switch_view(view);
        for (w, h) in [(120, 40), (80, 24), (60, 16)] {
            let r = rows(&render(&app, w, h));
            assert!(r[3].contains("● REC 1:01"), "{view:?} {w}x{h}: {r:#?}");
            assert!(r[3].contains("vol  65%"), "{view:?} {w}x{h}: {r:#?}");
        }
    }
    // A click on the badge opens the Recorder view.
    app.switch_view(View::Library);
    let r = rows(&render(&app, 120, 40));
    app.on_term(click(col(&r[3], "● REC"), 3));
    assert_eq!(app.view, View::Recorder);
    // Idle: no badge.
    app.store.recorder.state = RecorderState::Idle;
    app.switch_view(View::Library);
    let r = rows(&render(&app, 120, 40));
    assert!(!r[3].contains("REC"), "{r:#?}");
}

#[tokio::test]
async fn mini_player_on_every_view_but_now_playing_and_recorder() {
    use yamp_proto::PlaybackState as S;
    let (mut app, _rx) = owning_app();
    app.store.status = Some(playing_status(S::Playing, false));
    for view in View::ALL.iter().copied() {
        app.switch_view(view);
        for (w, h) in [(120, 40), (80, 24), (60, 16)] {
            let r = rows(&render(&app, w, h));
            // Row 3 is the first row under the nav pane.
            let mini = r[3].contains("vol  65%");
            let expected = !matches!(view, View::NowPlaying | View::Recorder);
            assert_eq!(mini, expected, "{view:?} {w}x{h}: {r:#?}");
        }
    }
}
