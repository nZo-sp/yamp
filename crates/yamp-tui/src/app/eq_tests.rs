//! `App` tests: The EQ view and its controller, through `App`.
use super::test_support::*;
use super::*;

#[tokio::test]
async fn eq_keys_are_held_by_the_eq_state() {
    use ratatui::style::Color;
    use yamp_proto::PlaybackState as S;
    let (mut app, _rx) = owning_app();
    app.store.status = Some(playing_status(S::Playing, false));
    let faces = |app: &App| {
        let buf = render(app, 120, 24);
        let r = rows(&buf);
        // Faces on row 11; a pressed key's top edge (row 10) is dark.
        let pressed = |name: &str| buf[(col(&r[11], name), 10)].fg == Color::DarkGray;
        (pressed("EQ E"), pressed("LOUD O"))
    };
    // A fresh store: EQ on, loudness off.
    assert_eq!(faces(&app), (true, false));
    app.store.eq.enabled = false;
    app.store.eq.loudness = true;
    assert_eq!(faces(&app), (false, true));
}

#[tokio::test]
async fn eq_view_layout_wide_and_narrow() {
    let (mut app, _rx) = owning_app();
    app.store.status = Some(playing_status(yamp_proto::PlaybackState::Playing, false));
    let mut eq = yamp_proto::EqState::default();
    eq.profiles.push(yamp_proto::EqProfile {
        target: yamp_proto::EqTarget::Tag {
            tag: "dance".into(),
        },
        curve: {
            let mut c = yamp_proto::EqCurve::default();
            c.bands[0].gain_db = 12.0;
            c
        },
        song: None,
    });
    eq.active = yamp_proto::EqTarget::Tag {
        tag: "dance".into(),
    };
    eq.loudness = true;
    eq.headroom_db = -2.5;
    app.store.apply(Event::EqChanged(Box::new(eq)));
    app.switch_view(View::Eq);
    app.sync_views();
    assert_eq!(app.wanted_spectrum_fps(), app.settings.spectrum_fps);

    let r = rows(&render(&app, 100, 30));
    if std::env::var("SHOW").is_ok() {
        println!("{}", r.join("\n"));
    }
    assert!(row_with(&r, " Profiles ").is_some());
    assert!(row_with(&r, " EQ · #dance · LOUD ").is_some());
    assert!(row_with(&r, "▶✓ #dance").is_some(), "edited + active");
    assert!(row_with(&r, " pre ").is_some_and(|(_, l)| l.contains("16k")));
    assert!(row_with(&r, "headroom -2.5 dB").is_some());
    assert!(row_with(&r, " Spectrum (after EQ) ").is_some());
    assert!(row_with(&r, " 50 ").is_some_and(|(_, l)| l.contains("10k")));
    // The response line (spec 040): cyan braille cells under the spectrum title, at
    // least one per column (the line spans the whole axis).
    let buf = render(&app, 100, 30);
    let (top, _) = row_with(&r, " Spectrum (after EQ) ").unwrap();
    let cyan: Vec<(u16, u16)> = (top as u16 + 1..30)
        .flat_map(|y| (0..100).map(move |x| (x, y)))
        .filter(|&p| buf[p].fg == ratatui::style::Color::LightCyan)
        .collect();
    assert!(cyan.iter().all(|&p| {
        ('\u{2801}'..='\u{28ff}').contains(&buf[p].symbol().chars().next().unwrap())
    }));
    assert_eq!(
        cyan.iter()
            .map(|p| p.0)
            .collect::<std::collections::BTreeSet<_>>()
            .len(),
        98
    );

    let r = rows(&render(&app, 70, 30));
    if std::env::var("SHOW").is_ok() {
        println!("{}", r.join("\n"));
    }
    assert!(row_with(&r, " Profiles ").is_none(), "picker instead");
    // Landing focuses the picker on the active profile.
    assert!(row_with(&r, " profile:  #dance   ↑↓ ⏎").is_some());
    app.on_key(key(KeyCode::Tab));
    let r = rows(&render(&app, 70, 30));
    assert!(row_with(&r, " ▶ #dance   ✓ #dance").is_some());
}

#[tokio::test]
async fn eq_editor_previews_saves_and_ends_the_preview() {
    let (client, mut rx) = Client::capture();
    let mut app = App::new(client, None);
    app.store.conn = Conn::Connected;
    app.store.status = Some(playing_status(yamp_proto::PlaybackState::Playing, false));
    app.switch_view(View::Eq);
    app.sync_views();
    sent(&mut rx);
    assert_eq!(app.pane(), Pane::EqProfiles);
    app.on_key(key(KeyCode::Tab));
    // The first change previews at once; a fast second one waits for the throttle.
    app.on_key(key(KeyCode::Right));
    app.on_key(key(KeyCode::Up));
    app.on_key(key(KeyCode::Up));
    let mut curve = yamp_proto::EqCurve::default();
    curve.bands[0].gain_db = 0.5;
    assert_eq!(sent(&mut rx), [Method::EqPreview { curve: Some(curve) }]);
    assert!(app.eq.due().is_some());
    // Leaving the view ends the preview and keeps the edits.
    app.switch_view(View::Logs);
    assert_eq!(sent(&mut rx), [Method::EqPreview { curve: None }]);
    assert_eq!(app.eq.view.curve.bands[0].gain_db, 1.0);
    // Back: the edits play again (here after the throttle); Enter saves over the
    // default, which drops the waiting preview.
    app.switch_view(View::Eq);
    assert!(app.eq.due().is_some());
    app.on_key(key(KeyCode::Tab));
    curve.bands[0].gain_db = 1.0;
    app.on_key(key(KeyCode::Enter));
    assert_eq!(app.eq.due(), None);
    assert_eq!(
        sent(&mut rx),
        [Method::EqSave {
            target: yamp_proto::EqTarget::Default,
            curve
        }]
    );
    // Saved (the daemon ended the preview): leaving sends nothing.
    let mut eq = app.store.eq.clone();
    eq.profiles[0].curve = curve;
    app.on_reply(
        Tag::EqSave(yamp_proto::EqTarget::Default),
        Ok(serde_json::to_value(&eq).unwrap()),
    );
    assert!(!app.eq.view.dirty());
    app.switch_view(View::Logs);
    assert_eq!(sent(&mut rx), []);
    // The reply's headroom isn't trusted (part 1 review); `eq_changed` sets it.
    let mut stale = eq.clone();
    stale.headroom_db = -4.0;
    app.store.eq.headroom_db = -1.0;
    app.on_reply(
        Tag::EqSave(yamp_proto::EqTarget::Default),
        Ok(serde_json::to_value(&stale).unwrap()),
    );
    assert_eq!(app.store.eq.headroom_db, -1.0);
    // `T`: the prompt asks for the tags, Enter saves to the tag and edits it.
    app.switch_view(View::Eq);
    app.on_key(key(KeyCode::Tab));
    app.on_key(key(KeyCode::Char('T')));
    assert_eq!(app.path().target(), LayerId::EqPrompt);
    assert_eq!(app.hint_context(), "Prompts");
    for c in "Dance".chars() {
        app.on_key(key(KeyCode::Char(c)));
    }
    app.on_key(key(KeyCode::Enter));
    let dance = yamp_proto::EqTarget::Tag {
        tag: "dance".into(),
    };
    assert_eq!(
        sent(&mut rx),
        [
            Method::Tags {},
            Method::EqSave {
                target: dance.clone(),
                curve
            }
        ]
    );
    eq.profiles.push(yamp_proto::EqProfile {
        target: dance.clone(),
        curve,
        song: None,
    });
    app.on_reply(
        Tag::EqSave(dance.clone()),
        Ok(serde_json::to_value(&eq).unwrap()),
    );
    assert_eq!(app.eq.view.edited, Some(dance));
}

#[tokio::test]
async fn eq_sliders_follow_clicks_and_drags() {
    let (client, mut rx) = Client::capture();
    let mut app = App::new(client, None);
    app.store.conn = Conn::Connected;
    app.store.status = Some(playing_status(yamp_proto::PlaybackState::Playing, false));
    app.switch_view(View::Eq);
    app.sync_views();
    sent(&mut rx);
    let r = rows(&render(&app, 100, 30));
    if std::env::var("SHOW").is_ok() {
        println!("{}", r.join("\n"));
    }
    // The 1k slider: its label's column; its top row is the `+12` scale row.
    let (labels, line) = row_with(&r, " pre ").unwrap();
    let x = line
        .find(" 1k")
        .map(|b| line[..b + 2].chars().count())
        .unwrap() as u16;
    let (top, _) = row_with(&r, "+12").unwrap();
    let (bottom, _) = row_with(&r, "-12").unwrap();
    assert!(labels > bottom);
    app.on_term(click(x, top as u16));
    assert_eq!(app.eq.view.slider, 6);
    assert_eq!(app.eq.view.curve.bands[5].gain_db, 12.0);
    assert_eq!(app.pane(), Pane::EqEditor);
    // A drag to the bottom row (the throttle holds it back for a frame).
    app.on_term(TermEvent::Mouse(crossterm::event::MouseEvent {
        kind: crossterm::event::MouseEventKind::Drag(crossterm::event::MouseButton::Left),
        column: x,
        row: bottom as u16,
        modifiers: KeyModifiers::NONE,
    }));
    assert_eq!(app.eq.view.curve.bands[5].gain_db, -12.0);
    let mut curve = yamp_proto::EqCurve::default();
    curve.bands[5].gain_db = 12.0;
    assert_eq!(sent(&mut rx), [Method::EqPreview { curve: Some(curve) }]);
    assert!(app.eq.due().is_some());
}

#[tokio::test]
async fn eq_profiles_reorder_and_delete() {
    let (client, mut rx) = Client::capture();
    let mut app = App::new(client, None);
    app.store.conn = Conn::Connected;
    app.store.status = Some(playing_status(yamp_proto::PlaybackState::Playing, false));
    let tag = |t: &str| yamp_proto::EqTarget::Tag { tag: t.into() };
    for t in ["a", "b"] {
        app.store.eq.profiles.push(yamp_proto::EqProfile {
            target: tag(t),
            curve: yamp_proto::EqCurve::default(),
            song: None,
        });
    }
    app.switch_view(View::Eq);
    assert_eq!(app.pane(), Pane::EqProfiles);
    app.sync_views();
    sent(&mut rx);
    app.on_key(key(KeyCode::Down));
    sent(&mut rx);
    // Alt+↓ twice: the first moves `#a` below `#b` at once, the second finds it last.
    app.on_key(alt(KeyCode::Down));
    app.sync_views();
    app.on_key(alt(KeyCode::Down));
    let order: Vec<_> = app
        .store
        .eq
        .profiles
        .iter()
        .map(|p| p.target.clone())
        .collect();
    assert_eq!(order, [yamp_proto::EqTarget::Default, tag("b"), tag("a")]);
    assert_eq!(
        sent(&mut rx),
        [Method::EqReorder {
            tags: vec!["b".into(), "a".into()]
        }]
    );
    // Del asks; `y` sends `eq.delete`.
    app.on_key(key(KeyCode::Delete));
    assert_eq!(app.path().target(), LayerId::Overlay(Overlay::Delete));
    let buf = render(&app, 100, 30);
    assert!(
        rows(&buf)
            .iter()
            .any(|r| r.contains("Delete the EQ profile #a?"))
    );
    app.on_key(key(KeyCode::Char('y')));
    assert_eq!(app.delete_prompt, None);
    assert_eq!(sent(&mut rx), [Method::EqDelete { target: tag("a") }]);
}

#[tokio::test]
async fn eq_keys_and_clicks_flip_the_switches() {
    let (client, mut rx) = Client::capture();
    let mut app = App::new(client, None);
    app.store.conn = Conn::Connected;
    app.store.status = Some(playing_status(yamp_proto::PlaybackState::Playing, false));
    app.on_key(key(KeyCode::Char('E')));
    assert_eq!(app.flash.unwrap().0, Button::Eq);
    app.on_key(key(KeyCode::Char('O')));
    assert_eq!(app.flash.unwrap().0, Button::Loud);
    assert_eq!(
        sent(&mut rx),
        [
            Method::EqSet {
                enabled: Some(false),
                loudness: None,
                genre_presets: None
            },
            Method::EqSet {
                enabled: None,
                loudness: Some(true),
                genre_presets: None
            },
        ]
    );
    // The state comes back as `eq_changed`; the next press flips from there.
    let mut eq = app.store.eq.clone();
    eq.enabled = false;
    app.store.apply(Event::EqChanged(Box::new(eq)));
    app.on_key(key(KeyCode::Char('E')));
    assert_eq!(
        sent(&mut rx),
        [Method::EqSet {
            enabled: Some(true),
            loudness: None,
            genre_presets: None
        }]
    );
    // A click on the LOUD key.
    let buf = render(&app, 120, 24);
    let r = rows(&buf);
    let y = if r[11].contains("LOUD O") { 11 } else { 12 };
    app.on_term(click(col(&r[y], "LOUD O"), y as u16));
    assert_eq!(app.flash.unwrap().0, Button::Loud);
    assert_eq!(
        sent(&mut rx),
        [Method::EqSet {
            enabled: None,
            loudness: Some(true),
            genre_presets: None
        }]
    );
}

#[tokio::test]
async fn eq_landing_selects_the_active_profile_and_the_cursor_previews() {
    let (client, mut rx) = Client::capture();
    let mut app = App::new(client, None);
    app.store.conn = Conn::Connected;
    app.store.status = Some(playing_status(yamp_proto::PlaybackState::Playing, false));
    let tag = |t: &str| yamp_proto::EqTarget::Tag { tag: t.into() };
    for (t, g) in [("a", 1.0), ("b", 2.0)] {
        let mut curve = yamp_proto::EqCurve::default();
        curve.bands[0].gain_db = g;
        app.store.eq.profiles.push(yamp_proto::EqProfile {
            target: tag(t),
            curve,
            song: None,
        });
    }
    app.store.eq.active = tag("b");
    app.sync_views();
    sent(&mut rx);
    // Landing: Profiles focused, cursor and editor on the active `#b`, nothing previewed.
    app.switch_view(View::Eq);
    assert_eq!(app.pane(), Pane::EqProfiles);
    assert_eq!(app.eq.view.edited, Some(tag("b")));
    assert_eq!(sent(&mut rx), []);
    // ↑ to `#a`: loaded and previewed at once.
    app.on_key(key(KeyCode::Up));
    assert_eq!(app.eq.view.edited, Some(tag("a")));
    assert_eq!(
        sent(&mut rx),
        [Method::EqPreview {
            curve: Some(app.store.eq.profiles[1].curve)
        }]
    );
    // Back on the active one: the preview ends.
    app.on_key(key(KeyCode::Down));
    assert!(app.eq.due().is_none());
    assert_eq!(sent(&mut rx), [Method::EqPreview { curve: None }]);
    // Leaving on another profile, then back: landing goes to the active one again.
    app.on_key(key(KeyCode::Char('g')));
    sent(&mut rx);
    app.switch_view(View::Logs);
    app.focus[View::Eq.index()] = Pane::EqEditor;
    app.switch_view(View::Eq);
    assert_eq!(app.pane(), Pane::EqProfiles);
    assert_eq!(app.eq.view.edited, Some(tag("b")));
    // ⏎ goes edit it.
    app.on_key(key(KeyCode::Enter));
    assert_eq!(app.pane(), Pane::EqEditor);
}
