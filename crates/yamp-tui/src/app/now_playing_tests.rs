//! `App` tests: Now playing view: animation, boombox, small equalizer, spectrum subscription.
use super::test_support::*;
use super::*;
use std::time::Duration;

#[tokio::test]
async fn animates_only_while_playing_or_paused() {
    use yamp_proto::PlaybackState as S;
    let (mut app, _rx) = owning_app();
    assert!(!app.animating(), "no status yet");
    for (state, on) in [(S::Playing, true), (S::Paused, true), (S::Stopped, false)] {
        app.store.status = Some(yamp_proto::Status {
            state,
            current: None,
            song: None,
            position_ms: 0,
            duration_ms: None,
            volume: 50,
            loop_on: false,
        });
        assert_eq!(app.animating(), on, "{state:?}");
    }
}

#[tokio::test]
async fn now_playing_animates_while_playing() {
    let (mut app, _rx) = owning_app();
    let song = yamp_proto::Song {
        id: 1,
        path: "a.mp3".into(),
        title: "A rather long song title that cannot fit".into(),
        artist: Some("Artist".into()),
        album: None,
        duration_ms: Some(10_000),
        year: None,
        genre: None,
        missing: false,
        play_count: 0,
        last_played: None,
        tags: vec![],
    };
    app.store.status = Some(yamp_proto::Status {
        state: yamp_proto::PlaybackState::Playing,
        current: Some(0),
        song: Some(song),
        position_ms: 0,
        duration_ms: Some(10_000),
        volume: 50,
        loop_on: false,
    });
    app.store.position_at = Some(app.started);
    let render = |app: &App| {
        let mut t = ratatui::Terminal::new(ratatui::backend::TestBackend::new(50, 10)).unwrap();
        t.draw(|f| views::draw(f, app)).unwrap();
        let buf = t.backend().buffer().clone();
        (0..10)
            .map(|y| (0..50).map(|x| buf[(x, y)].symbol()).collect::<String>())
            .collect::<Vec<_>>()
    };
    app.now = app.started;
    let a = render(&app);
    assert!(a[1].contains("Now playing ♪"), "{}", a[1]);
    assert!(a[4].contains("A rather long"), "{}", a[4]);
    assert!(a[6].contains("0:00 / 0:10"), "{}", a[6]);
    app.now = app.started + Duration::from_millis(5000);
    let b = render(&app);
    // The title scrolled, the equalizer moved, the position advanced.
    assert!(!b[4].contains("A rather long"), "{}", b[4]);
    let tail = |s: &str| s.chars().rev().take(15).collect::<String>();
    assert_ne!(tail(&a[4]), tail(&b[4]));
    assert!(b[6].contains("0:05 / 0:10"), "{}", b[6]);
}

#[tokio::test]
async fn small_equalizer_draws_the_live_spectrum() {
    use yamp_proto::PlaybackState as S;
    let (mut app, _rx) = owning_app();
    app.store.status = Some(playing_status(S::Playing, false));
    app.now = app.started;
    // The equalizer: rows 5-6 of the panel (columns 54-77 at 80 wide).
    let eq = |app: &App| -> Vec<String> {
        let r = rows(&render(app, 80, 24));
        r[5..7]
            .iter()
            .map(|l| l.chars().skip(54).take(24).collect())
            .collect()
    };
    let full = "⣿".repeat(24);
    // No frame yet: empty bars.
    assert_eq!(eq(&app), [" ".repeat(24), " ".repeat(24)]);
    app.store.spectrum.push(&[255; 64], None, app.now);
    assert_eq!(eq(&app), [full.clone(), full.clone()]);
    // Frames stopped coming: back to flat on the frame tick.
    app.now += crate::state::SPECTRUM_STALE;
    assert_eq!(eq(&app)[1], " ".repeat(24));
    // An older daemon: the fake animation instead.
    app.store.spectrum.push(&[255; 64], None, app.now);
    app.store.spectrum.unsupported = true;
    let fake = eq(&app);
    assert_ne!(fake, [full.clone(), full]);
    assert!(!fake[1].contains(' '), "{fake:?}");
}

#[tokio::test]
async fn boombox_holds_keys_by_state() {
    use yamp_proto::PlaybackState as S;
    let (mut app, _rx) = owning_app();
    app.store.status = Some(playing_status(S::Playing, true));
    app.store.position_at = Some(app.started);
    app.now = app.started;
    let buf = render(&app, 80, 24);
    let r = rows(&buf);
    // Box: rows 3-13 (under the nav pane); keys on rows 10-12.
    assert!(r[3].contains("Now playing"), "{}", r[3]);
    assert!(r[5].contains("song 1"), "{}", r[5]);
    assert!(r[8].contains("0:00 / 0:10"), "{}", r[8]);
    assert!(r[8].contains("VOL ■■■■■■■■■■■■■□□□□□□□"), "{}", r[8]);
    assert!(r[9].contains("65%"), "{}", r[9]);
    // The mode row: EQ with its matched profile, LOUD, repeat.
    assert!(
        r[7].contains("EQ ON · default   LOUD off   ↻ REPEAT on"),
        "{}",
        r[7]
    );
    // 80 columns: 8-cell keys with the keyboard key in the face.
    for face in ["⏮ p", "⏹ s", "▶ ␣", "⏸ ␣", "⏭ n", "↻ L", "EQ E", "LOUD O"] {
        assert!(r[11].contains(face), "{face}");
    }
    assert!(r[14].contains("Queue"), "{}", r[14]);
    // Faces on row 11; a pressed key's top edge (row 10) is dark.
    let face = |sym: &str| buf[(col(&r[11], sym), 10)].fg == ratatui::style::Color::DarkGray;
    // Playing + loop: ▶ and ↻ pressed, the rest raised.
    assert!(face("▶"));
    assert!(face("↻"));
    assert!(!face("⏸"));
    assert!(!face("⏭"));

    app.store.status = Some(playing_status(S::Paused, false));
    let buf = render(&app, 80, 24);
    let r = rows(&buf);
    let face = |sym: &str| buf[(col(&r[11], sym), 10)].fg == ratatui::style::Color::DarkGray;
    assert!(!face("▶"));
    assert!(face("⏸"));
    assert!(!face("↻"));
}

#[tokio::test]
async fn spectrum_subscription_follows_view_layout_and_connection() {
    use ratatui::layout::Rect;
    let (mut app, _rx) = owning_app();
    app.connects = 1;
    app.settings.spectrum_fps = 10;
    let full = Rect::new(0, 3, 80, 30);
    // Nothing drawn yet (0×0 counts as compact): nothing to send.
    app.sync_spectrum();
    assert_eq!(app.spectrum.sent(), None);

    app.main_area.set(full);
    assert_eq!(app.wanted_spectrum_fps(), 10);
    app.sync_spectrum();
    assert_eq!(app.spectrum.sent(), Some((10, 1)));
    app.settings.spectrum_fps = 30;
    app.sync_spectrum();
    assert_eq!(app.spectrum.sent(), Some((30, 1)));
    assert_eq!(app.store.spectrum.fps, 30, "the fall follows the rate");

    // Compact layout or another view: off.
    app.main_area.set(Rect::new(0, 3, 80, 19));
    app.sync_spectrum();
    assert_eq!(app.spectrum.sent(), Some((0, 1)));
    app.main_area.set(full);
    app.switch_view(View::Library);
    assert_eq!(app.wanted_spectrum_fps(), 30);
    app.sync_spectrum();
    assert_eq!(app.spectrum.sent(), Some((30, 1)));
    app.main_area.set(Rect::new(0, 3, 69, 19));
    assert_eq!(app.wanted_spectrum_fps(), 0);
    app.sync_spectrum();
    assert_eq!(app.spectrum.sent(), Some((0, 1)));

    // A reconnect: nothing to turn off, but the rate is sent again once wanted.
    app.on_client(ClientMsg::Connected);
    app.sync_spectrum();
    assert_eq!(app.spectrum.sent(), Some((0, 1)));
    app.main_area.set(full);
    app.switch_view(View::NowPlaying);
    app.sync_spectrum();
    assert_eq!(app.spectrum.sent(), Some((30, 2)));

    // An older daemon: remember it, stop asking until the next connect.
    let old = Err(ApiError::new(ErrorCode::UnknownMethod, "unknown method"));
    app.on_reply(Tag::Spectrum, old);
    assert!(app.store.spectrum.unsupported);
    assert_eq!(app.wanted_spectrum_fps(), 0);
    app.sync_spectrum();
    assert_eq!(app.spectrum.sent(), Some((30, 2)));
    app.on_client(ClientMsg::Connected);
    assert!(!app.store.spectrum.unsupported);
    app.sync_spectrum();
    assert_eq!(app.spectrum.sent(), Some((30, 3)));
}

#[tokio::test]
async fn pane_toggles_lay_out_panes_and_move_focus_off_hidden_ones() {
    use yamp_proto::PlaybackState as S;
    let (mut app, _rx) = owning_app();
    app.store.status = Some(playing_status(S::Playing, false));
    // Default: lyrics | queue, no spectrum pane.
    let r = rows(&render(&app, 100, 40));
    assert!(row_with(&r, " Lyrics").is_some() && row_with(&r, "Queue (").is_some());
    assert!(row_with(&r, " Spectrum").is_none());
    assert_eq!(app.panes(), [Pane::Lyrics, Pane::Queue]);
    // Spectrum on: on top of the others, full width.
    app.settings.toggle(NowPane::Spectrum);
    let r = rows(&render(&app, 100, 40));
    let (sy, srow) = row_with(&r, " Spectrum ").unwrap();
    let (ly, _) = row_with(&r, " Lyrics").unwrap();
    assert!(sy < ly, "{r:#?}");
    assert!(srow.starts_with('╭') && srow.ends_with('╮'), "{srow}");
    // The focused queue hidden: focus moves to the lyrics, back when shown again.
    app.settings.toggle(NowPane::Queue);
    render(&app, 100, 40);
    assert_eq!(
        (app.panes(), app.pane()),
        (&[Pane::Lyrics][..], Pane::Lyrics)
    );
    app.settings.toggle(NowPane::Queue);
    assert_eq!(app.pane(), Pane::Queue);
    app.settings.toggle(NowPane::Queue);
    app.on_key(key(KeyCode::Tab));
    assert_eq!(app.pane(), Pane::Lyrics, "one pane: stays");
    app.settings.toggle(NowPane::Queue);
    // Nothing focusable: Main is the target, Tab does nothing, the box keys still work.
    app.settings.toggle(NowPane::Queue);
    app.settings.toggle(NowPane::Lyrics);
    let r = rows(&render(&app, 100, 40));
    assert!(row_with(&r, " Lyrics").is_none() && row_with(&r, "Queue (").is_none());
    assert_eq!(app.main_path().target(), LayerId::Main);
    assert_eq!(app.hint_context(), "Now playing");
    app.on_key(key(KeyCode::Tab));
    app.on_key(key(KeyCode::Char('2')));
    assert!(app.settings.show_lyrics);
    assert_eq!(app.pane(), Pane::Lyrics);
}
