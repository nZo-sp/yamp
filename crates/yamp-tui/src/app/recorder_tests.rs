//! `App` tests: the Recorder view (spec 047 D12): deck layout, deck keys and clicks,
//! sessions fetch, recorder events.
use super::test_support::*;
use super::*;
use ratatui::style::Color;
use yamp_proto::{RecorderState, RecorderStatus};

type Requests = UnboundedReceiver<(Method, Tag)>;

fn recorder_app() -> (App, Requests) {
    let (client, rx) = Client::capture();
    let mut app = App::new(client, None);
    app.store.conn = Conn::Connected;
    app.store.status = Some(playing_status(yamp_proto::PlaybackState::Paused, false));
    app.switch_view(View::Recorder);
    (app, rx)
}

fn recording(state: RecorderState) -> RecorderStatus {
    RecorderStatus {
        state,
        session_id: Some("s1".into()),
        source: Some("mon".into()),
        source_name: Some("Monitor of Speakers".into()),
        sample_rate: 48_000,
        channels: 2,
        elapsed_ms: 3_723_000,
        limit_ms: 4 * 3600 * 1000,
        bytes: 640_000_000,
        dropped_frames: 0,
        message: None,
    }
}

#[tokio::test]
async fn deck_layout_full_and_compact() {
    let (mut app, _rx) = recorder_app();
    app.store.apply(Event::RecorderState(Box::new(recording(
        RecorderState::Recording,
    ))));
    let r = rows(&render(&app, 100, 40));
    // Nav (3), then the deck block (no mini player in the Recorder).
    assert!(
        r[3].starts_with("╭ Recorder · Monitor of Speakers "),
        "{}",
        r[3]
    );
    let (y, row) = row_with(
        &r,
        "╭──────────────────────────────────────────────────────────╮",
    )
    .expect("full cassette");
    assert_eq!(col(row, "╭─"), 2);
    assert!(r[y + 1].contains("▲ EJECT"), "{}", r[y + 1]);
    assert!(r[y + 11].contains("COUNTER  1:02:03"), "{}", r[y + 11]);
    assert!(row_with(&r, "● REC  1:02:03").is_some(), "{r:#?}");
    assert!(row_with(&r, "size    640.0 MB").is_some());
    assert!(row_with(&r, "format  48 kHz · stereo").is_some());
    let (_, keys) = row_with(&r, "● REC r").expect("keys");
    assert!(keys.contains("⏸ PAUSE p") && keys.contains("■ STOP s"));
    assert!(keys.contains("⇄ SOURCE o"));
    // Short: the compact cassette.
    let r = rows(&render(&app, 100, 22));
    assert!(
        row_with(&r, "( ").is_some_and(|(_, l)| l.contains("[")),
        "{r:#?}"
    );
    assert!(row_with(&r, "● REC r").is_some(), "{r:#?}");
    // Narrow: no panel, short key labels.
    let r = rows(&render(&app, 50, 30));
    assert!(row_with(&r, "size").is_none());
    assert!(row_with(&r, "● r").is_some(), "{r:#?}");
}

#[tokio::test]
async fn idle_deck_shows_a_blank_tape() {
    let (app, _rx) = recorder_app();
    let r = rows(&render(&app, 100, 40));
    assert!(row_with(&r, cassette_blank()).is_some(), "{r:#?}");
    assert!(row_with(&r, "■ STOP  0:00").is_some());
    assert!(r[3].starts_with("╭ Recorder · default source "), "{}", r[3]);
}

fn cassette_blank() -> &'static str {
    crate::views::cassette::BLANK_LABEL
}

#[tokio::test]
async fn deck_keys_send_recorder_commands() {
    let (mut app, mut rx) = recorder_app();
    // `s` and `p` while idle do nothing (they don't stop or skip the player here).
    app.on_key(key(KeyCode::Char('s')));
    app.on_key(key(KeyCode::Char('p')));
    assert_eq!(sent(&mut rx), []);
    app.on_key(key(KeyCode::Char('r')));
    assert_eq!(sent(&mut rx), [Method::RecorderStart { source: None }]);
    assert!(app.rec_flash.is_some_and(|(k, _)| k == RecKey::Rec));
    app.store.apply(Event::RecorderState(Box::new(recording(
        RecorderState::Recording,
    ))));
    app.on_key(key(KeyCode::Char('r')));
    app.on_key(key(KeyCode::Char('p')));
    assert_eq!(sent(&mut rx), [Method::RecorderPause {}]);
    app.store.apply(Event::RecorderState(Box::new(recording(
        RecorderState::Paused,
    ))));
    app.on_key(key(KeyCode::Char('r')));
    app.on_key(key(KeyCode::Char('s')));
    assert_eq!(
        sent(&mut rx),
        [Method::RecorderResume {}, Method::RecorderStop {}]
    );
    // Elsewhere `s` is the player's stop again.
    app.switch_view(View::Library);
    app.on_key(key(KeyCode::Char('s')));
    assert_eq!(sent(&mut rx), [Method::Stop {}]);
}

#[tokio::test]
async fn deck_keys_are_clickable() {
    let (mut app, mut rx) = recorder_app();
    let r = rows(&render(&app, 100, 40));
    let (y, keys) = row_with(&r, "● REC r").unwrap();
    app.on_term(click(col(keys, "REC"), y as u16));
    assert_eq!(sent(&mut rx), [Method::RecorderStart { source: None }]);
    app.on_reply(Tag::RecStart, Ok(serde_json::Value::Null));
    // The keycap's edges are part of it.
    app.on_term(click(col(keys, "REC"), y as u16 - 1));
    assert_eq!(sent(&mut rx), [Method::RecorderStart { source: None }]);
}

#[tokio::test]
async fn sessions_are_fetched_per_state_change_and_name_the_tape() {
    let (mut app, mut rx) = recorder_app();
    app.sync_views();
    assert!(sent(&mut rx).contains(&Method::RecorderSessions {}));
    app.sync_views();
    assert_eq!(sent(&mut rx), []);
    app.on_client(ClientMsg::Event(Event::RecorderState(Box::new(recording(
        RecorderState::Recording,
    )))));
    app.sync_views();
    assert_eq!(sent(&mut rx), [Method::RecorderSessions {}]);
    let session = yamp_proto::RecordingSession {
        id: "s1".into(),
        name: "Deejay Time".into(),
        source: "mon".into(),
        source_name: "Monitor".into(),
        created_ms: 0,
        duration_ms: 0,
        sample_rate: 48_000,
        channels: 2,
        state: yamp_proto::RecordingState::Recording,
        saved: false,
        segments: vec![],
        shared: Default::default(),
    };
    app.on_reply(
        Tag::RecSessions,
        Ok(serde_json::to_value(vec![session]).unwrap()),
    );
    let r = rows(&render(&app, 100, 40));
    assert!(row_with(&r, "│ Deejay Time ").is_some(), "{r:#?}");
    assert_eq!(
        app.logs.texts().last(),
        Some(&"recording from Monitor of Speakers")
    );
}

#[tokio::test]
async fn a_recording_stopped_by_the_daemon_shows_why() {
    let (mut app, _rx) = recorder_app();
    app.on_client(ClientMsg::Event(Event::RecorderState(Box::new(recording(
        RecorderState::Recording,
    )))));
    let mut stopped = recording(RecorderState::Idle);
    stopped.message = Some("the 4 h limit was reached".into());
    app.on_client(ClientMsg::Event(Event::RecorderState(Box::new(stopped))));
    let n = app.notice.as_ref().unwrap();
    assert_eq!(
        (n.level, n.text.as_str()),
        (Level::Error, "recorder: the 4 h limit was reached")
    );
    assert!(app.logs.texts().contains(&"recording stopped at 1:02:03"));
}

#[tokio::test]
async fn a_view_without_panes_still_switches_with_alt_arrows() {
    let (mut app, _rx) = recorder_app();
    // Now playing with every pane hidden: Main is the target (it was seeking before).
    app.switch_view(View::NowPlaying);
    app.main_area.set(ratatui::layout::Rect::new(0, 0, 100, 40));
    app.settings.show_lyrics = false;
    app.settings.show_queue = false;
    assert_eq!(app.main_path().target(), LayerId::Main);
    app.on_key(alt(KeyCode::Right));
    assert_eq!(app.view, View::Library);
}

fn sources() -> Reply {
    let src = |id: &str, name: &str, kind, default| yamp_proto::RecorderSource {
        id: id.into(),
        name: name.into(),
        kind,
        default,
    };
    use yamp_proto::RecorderSourceKind::{Input, Loopback};
    Ok(serde_json::to_value(vec![
        src("mon", "Monitor of Speakers", Loopback, true),
        src("mic", "Built-in Mic", Input, false),
    ])
    .unwrap())
}

#[tokio::test]
async fn source_picker_chooses_what_rec_records() {
    let (mut app, mut rx) = recorder_app();
    app.sync_views();
    assert!(sent(&mut rx).contains(&Method::RecorderSources {}));
    app.on_reply(Tag::RecSources, sources());
    let r = rows(&render(&app, 100, 40));
    assert!(
        r[3].starts_with("╭ Recorder · Monitor of Speakers ⇄ "),
        "{}",
        r[3]
    );
    // `o` refetches and opens the picker; it waits for the list.
    app.on_key(key(KeyCode::Char('o')));
    assert_eq!(sent(&mut rx), [Method::RecorderSources {}]);
    assert_eq!(app.modals.top(), Some(Modal::Source));
    assert_eq!(app.hint_context(), "Prompts");
    assert!(row_with(&rows(&render(&app, 100, 40)), "loading…").is_some());
    app.on_reply(Tag::RecSources, sources());
    let r = rows(&render(&app, 100, 40));
    let (_, mon) = row_with(&r, "✓ Monitor of Speakers").expect("ticked");
    assert!(mon.contains("loopback"), "{mon}");
    assert!(row_with(&r, "  Built-in Mic").is_some_and(|(_, l)| l.contains("input")));
    // Keys the picker doesn't know stop there (no recording starts).
    app.on_key(key(KeyCode::Char('r')));
    assert_eq!(sent(&mut rx), []);
    app.on_key(key(KeyCode::Down));
    app.on_key(key(KeyCode::Enter));
    assert!(app.modals.is_empty());
    assert_eq!(app.recorder.source.as_deref(), Some("mic"));
    let r = rows(&render(&app, 100, 40));
    assert!(r[3].starts_with("╭ Recorder · Built-in Mic ⇄ "), "{}", r[3]);
    app.on_key(key(KeyCode::Char('r')));
    assert_eq!(
        sent(&mut rx),
        [Method::RecorderStart {
            source: Some("mic".into())
        }]
    );
    // A chosen source that is gone falls back to the default.
    let gone = Ok(
        serde_json::json!([{"id": "mon", "name": "Monitor", "kind": "loopback", "default": true}]),
    );
    app.on_reply(Tag::RecSources, gone);
    assert_eq!(app.recorder.source, None);
}

#[tokio::test]
async fn source_picker_opens_from_the_title_and_takes_clicks() {
    let (mut app, mut rx) = recorder_app();
    app.on_reply(Tag::RecSources, sources());
    let r = rows(&render(&app, 100, 40));
    app.on_term(click(col(&r[3], "Monitor"), 3));
    assert_eq!(app.modals.top(), Some(Modal::Source));
    assert!(sent(&mut rx).contains(&Method::RecorderSources {}));
    app.on_reply(Tag::RecSources, sources());
    let r = rows(&render(&app, 100, 40));
    let (y, row) = row_with(&r, "Built-in Mic").unwrap();
    let x = col(row, "Built-in Mic");
    app.on_term(click(x, y as u16));
    assert_eq!(app.recorder.picker, Some(1));
    app.on_term(click(x, y as u16));
    assert!(app.modals.is_empty(), "a double-click chooses");
    assert_eq!(app.recorder.source.as_deref(), Some("mic"));
    // Esc cancels.
    app.on_key(key(KeyCode::Char('o')));
    app.on_key(key(KeyCode::Esc));
    assert!(app.modals.is_empty());
}

fn session(id: &str, name: &str, saved: bool) -> yamp_proto::RecordingSession {
    yamp_proto::RecordingSession {
        id: id.into(),
        name: name.into(),
        source: "mon".into(),
        source_name: "Monitor".into(),
        created_ms: 0,
        duration_ms: 60_000,
        sample_rate: 48_000,
        channels: 2,
        state: yamp_proto::RecordingState::Stopped,
        saved,
        segments: vec![],
        shared: Default::default(),
    }
}

fn sessions_reply(list: Vec<yamp_proto::RecordingSession>) -> Reply {
    Ok(serde_json::to_value(list).unwrap())
}

#[tokio::test]
async fn sessions_list_shows_each_session() {
    let (mut app, _rx) = recorder_app();
    assert_eq!(app.pane(), Pane::RecSessions);
    let r = rows(&render(&app, 100, 40));
    assert!(
        row_with(&r, "no recordings yet: press r to record").is_some(),
        "{r:#?}"
    );
    app.on_reply(
        Tag::RecSessions,
        sessions_reply(vec![
            session("a", "Deejay Time", false),
            session("b", "Vinyl side A", true),
        ]),
    );
    let r = rows(&render(&app, 100, 40));
    let (hy, header) = row_with(&r, "Name").expect("header");
    assert!(header.contains("Created") && header.contains("Size") && header.contains("State"));
    let (y, a) = row_with(&r, "Deejay Time").unwrap();
    assert!(y > hy);
    // 60 s of 48 kHz stereo 24-bit.
    assert!(
        a.contains("1:00") && a.contains("17.3 MB") && a.contains("unsaved"),
        "{a}"
    );
    assert!(row_with(&r, "Vinyl side A").is_some_and(|(_, l)| l.contains("saved")));
    // The recording one shows its live length and state.
    let mut rec = recording(RecorderState::Recording);
    rec.session_id = Some("b".into());
    app.store.apply(Event::RecorderState(Box::new(rec)));
    let r = rows(&render(&app, 100, 40));
    let (_, b) = row_with(&r, "● rec").unwrap();
    assert!(b.contains("Vinyl side A") && b.contains("1:02:03"), "{b}");
    // The key bar: deck keys and session keys.
    let bar = r.last().unwrap();
    assert!(
        bar.contains("rec") && bar.contains("open") && bar.contains("rename"),
        "{bar}"
    );
}

#[tokio::test]
async fn sessions_open_rename_and_delete() {
    let (mut app, mut rx) = recorder_app();
    app.on_reply(
        Tag::RecSessions,
        sessions_reply(vec![
            session("a", "Deejay Time", false),
            session("b", "Vinyl", true),
        ]),
    );
    sent(&mut rx);
    // Open: the editor replaces the deck; Esc goes back.
    app.on_key(key(KeyCode::Enter));
    assert_eq!(
        app.recorder.open_session().map(|s| s.id.as_str()),
        Some("a")
    );
    let r = rows(&render(&app, 100, 40));
    assert!(r[3].starts_with("╭ Editor · Deejay Time "), "{}", r[3]);
    sent(&mut rx); // the waveform
    app.on_key(key(KeyCode::Esc));
    assert!(app.recorder.edit.is_none());
    app.focus[View::Recorder.index()] = Pane::RecSessions;
    // Rename: a prompt above the list; the deck keys type into it.
    app.on_key(key(KeyCode::Down));
    app.on_key(key(KeyCode::Char('e')));
    assert_eq!(app.main_path().target(), LayerId::RecRename);
    assert_eq!(app.hint_context(), "Prompts");
    for _ in 0..5 {
        app.on_key(key(KeyCode::Backspace));
    }
    for c in "Side A rips".chars() {
        app.on_key(key(KeyCode::Char(c)));
    }
    assert!(row_with(&rows(&render(&app, 100, 40)), " name: Side A rips").is_some());
    app.on_key(key(KeyCode::Enter));
    assert_eq!(
        sent(&mut rx),
        [Method::RecorderUpdate {
            id: "b".into(),
            name: Some("Side A rips".into()),
            segments: None,
            shared: None,
        }]
    );
    let mut renamed = session("b", "Side A rips", true);
    renamed.duration_ms = 1000;
    app.on_reply(Tag::RecUpdate, Ok(serde_json::to_value(renamed).unwrap()));
    assert_eq!(
        app.recorder.selected().map(|s| s.name.as_str()),
        Some("Side A rips")
    );
    // An unchanged name sends nothing.
    app.on_key(key(KeyCode::Char('e')));
    app.on_key(key(KeyCode::Enter));
    assert_eq!(sent(&mut rx), []);
    // Delete asks first.
    app.on_key(key(KeyCode::Delete));
    assert_eq!(
        app.delete_prompt,
        Some(DeletePrompt::RecSession("b".into(), "Side A rips".into()))
    );
    let r = rows(&render(&app, 100, 40));
    assert!(row_with(&r, "Delete the recording \"Side A rips\" and its files?").is_some());
    app.on_key(key(KeyCode::Char('y')));
    assert_eq!(sent(&mut rx), [Method::RecorderDelete { id: "b".into() }]);
    app.on_reply(Tag::RecDelete("b".into()), Ok(serde_json::Value::Null));
    assert_eq!(app.recorder.sessions.len(), 1);
    assert_eq!(app.recorder.selected().map(|s| s.id.as_str()), Some("a"));
}

#[tokio::test]
async fn the_recording_session_cannot_be_opened_or_deleted() {
    let (mut app, mut rx) = recorder_app();
    let mut s = session("s1", "Live", false);
    s.state = yamp_proto::RecordingState::Recording;
    app.on_reply(Tag::RecSessions, sessions_reply(vec![s]));
    app.store.apply(Event::RecorderState(Box::new(recording(
        RecorderState::Recording,
    ))));
    sent(&mut rx);
    app.on_key(key(KeyCode::Enter));
    app.on_key(key(KeyCode::Char('d')));
    assert_eq!(
        (app.recorder.open_session(), app.delete_prompt.as_ref()),
        (None, None)
    );
    assert_eq!(
        app.notice.as_ref().map(|n| n.text.as_str()),
        Some("still recording: stop it first")
    );
    // The deck keys still work from the list.
    app.on_key(key(KeyCode::Char('s')));
    assert_eq!(sent(&mut rx), [Method::RecorderStop {}]);
}

#[tokio::test]
async fn sessions_take_clicks_and_the_filter() {
    let (mut app, _rx) = recorder_app();
    app.on_reply(
        Tag::RecSessions,
        sessions_reply(vec![
            session("a", "Deejay", false),
            session("b", "Vinyl", true),
        ]),
    );
    let r = rows(&render(&app, 100, 40));
    let (y, row) = row_with(&r, "Vinyl").unwrap();
    app.on_term(click(col(row, "Vinyl"), y as u16));
    assert_eq!(app.recorder.selected().map(|s| s.id.as_str()), Some("b"));
    app.on_term(click(col(row, "Vinyl"), y as u16));
    assert_eq!(
        app.recorder.open_session().map(|s| s.id.as_str()),
        Some("b"),
        "double-click opens"
    );
    app.on_key(key(KeyCode::Esc));
    app.on_key(key(KeyCode::Char('/')));
    assert_eq!(app.main_path().target(), LayerId::Filter(Pane::RecSessions));
    app.on_key(key(KeyCode::Char('d')));
    app.on_key(key(KeyCode::Char('j')));
    app.on_key(key(KeyCode::Enter));
    assert_eq!(app.recorder.selected().map(|s| s.id.as_str()), Some("a"));
}

/// Opens a 60 s session with two segments (0–20 s, 30–60 s) in the editor.
fn editor_app() -> (App, Requests) {
    let (mut app, mut rx) = recorder_app();
    let mut s = session("a", "Deejay Time", false);
    s.segments = vec![
        yamp_proto::Segment {
            start_ms: 0,
            end_ms: 20_000,
            ..Default::default()
        },
        yamp_proto::Segment {
            start_ms: 30_000,
            end_ms: 60_000,
            title: Some("Second".into()),
            ..Default::default()
        },
    ];
    app.on_reply(Tag::RecSessions, sessions_reply(vec![s]));
    app.on_key(key(KeyCode::Enter));
    sent(&mut rx);
    (app, rx)
}

#[tokio::test]
async fn editor_shows_waveform_segments_and_fetches_the_range() {
    let (mut app, mut rx) = editor_app();
    assert_eq!(app.pane(), Pane::RecWave);
    assert_eq!(app.hint_context(), "Waveform");
    let r = rows(&render(&app, 100, 40));
    assert!(r[3].starts_with("╭ Editor · Deejay Time "), "{}", r[3]);
    assert!(row_with(&r, "cursor 0:00.0").is_some(), "{r:#?}");
    assert!(row_with(&r, "Segments (2)").is_some());
    assert!(row_with(&r, "Track 1").is_some());
    assert!(
        row_with(&r, "0:30.0 → 1:00.0").is_some_and(|(_, l)| l.contains("Second")),
        "{r:#?}"
    );
    assert!(row_with(&r, "Metadata").is_some());
    assert!(row_with(&r, " Segment 1").is_some(), "{r:#?}");
    let bar = r.last().unwrap();
    assert!(
        bar.contains("crop") && bar.contains("split") && bar.contains("zoom"),
        "{bar}"
    );
    // After the draw: one request for the visible range, two buckets per cell.
    app.sync_waveform();
    let w = app.recorder.edit.as_ref().unwrap().width.get();
    assert_eq!(
        sent(&mut rx),
        [Method::RecorderWaveform {
            id: "a".into(),
            from_ms: 0,
            to_ms: Some(app.recorder.edit.as_ref().unwrap().ed.view(w).1),
            buckets: u32::from(w) * 2,
        }]
    );
    app.sync_waveform();
    assert_eq!(sent(&mut rx), []);
    let wave = yamp_proto::Waveform {
        from_ms: 0,
        to_ms: 60_000,
        duration_ms: 60_000,
        channels: vec![yamp_proto::WaveChannel {
            min: vec![0; 10],
            max: vec![255; 10],
        }],
    };
    app.on_reply(
        Tag::RecWave(
            "a".into(),
            app.recorder.edit.as_ref().unwrap().wave_asked().unwrap(),
        ),
        Ok(serde_json::to_value(wave).unwrap()),
    );
    let r = rows(&render(&app, 100, 40));
    assert!(row_with(&r, "⣿⣿⣿⣿").is_some(), "{r:#?}");
    // Zoom in: a new range is fetched.
    app.on_key(key(KeyCode::Char('z')));
    render(&app, 100, 40);
    app.sync_waveform();
    assert!(matches!(
        sent(&mut rx).as_slice(),
        [Method::RecorderWaveform { .. }]
    ));
}

#[tokio::test]
async fn editor_edits_are_sent_once_after_the_debounce_and_on_close() {
    let (mut app, mut rx) = editor_app();
    render(&app, 100, 40);
    // About 18 s in (ten columns per step): split segment 1 there, delete its first part.
    for _ in 0..3 {
        app.on_key(KeyEvent::new(KeyCode::Right, KeyModifiers::SHIFT));
    }
    app.on_key(key(KeyCode::Char('x')));
    app.on_key(key(KeyCode::Up)); // back to segment 1
    app.on_key(key(KeyCode::Char('d')));
    assert!(app.recorder.due().is_some());
    assert_eq!(sent(&mut rx), [], "debounced");
    app.rec_flush();
    let sent_now = sent(&mut rx);
    let [
        Method::RecorderUpdate {
            id,
            segments: Some(segs),
            name: None,
            shared: Some(_),
        },
    ] = sent_now.as_slice()
    else {
        panic!("one update");
    };
    assert_eq!(id, "a");
    let spans: Vec<_> = segs.iter().map(|s| (s.start_ms, s.end_ms)).collect();
    assert_eq!(spans.len(), 2, "{spans:?}");
    assert_eq!(spans[0].1, 20_000);
    assert_eq!(spans[1], (30_000, 60_000));
    // A failing edit is a toast and sends nothing.
    app.on_key(key(KeyCode::Home));
    app.on_key(key(KeyCode::Char('x')));
    assert!(app.notice.is_some());
    // Esc sends the pending edit at once, then closes.
    app.on_key(key(KeyCode::Char('m')));
    app.on_key(key(KeyCode::Esc));
    assert!(matches!(
        sent(&mut rx).as_slice(),
        [Method::RecorderUpdate { .. }]
    ));
    assert!(app.recorder.edit.is_none());
    assert_eq!(app.pane(), Pane::RecSessions);
}

#[tokio::test]
async fn editor_takes_clicks_and_drags() {
    let (mut app, _rx) = editor_app();
    let r = rows(&render(&app, 100, 40));
    let w = app.recorder.edit.as_ref().unwrap().width.get();
    // The waveform's first row is under the title; column 1 is its left edge.
    let (y, _) = row_with(&r, "╭ Editor").unwrap();
    let wave_y = (y + 2) as u16;
    let cell_ms = app.recorder.edit.as_ref().unwrap().ed.ms_per_col(w);
    app.on_term(click(1 + 10, wave_y));
    assert_eq!(
        app.recorder.edit.as_ref().unwrap().ed.cursor_ms,
        10 * cell_ms
    );
    // Grab the end of segment 1 (20 s) and drag it right by 5 columns.
    let end_col = (20_000 / cell_ms) as u16;
    app.on_term(click(1 + end_col, wave_y));
    app.on_term(TermEvent::Mouse(crossterm::event::MouseEvent {
        kind: crossterm::event::MouseEventKind::Drag(crossterm::event::MouseButton::Left),
        column: 1 + end_col + 5,
        row: wave_y,
        modifiers: KeyModifiers::NONE,
    }));
    let ed = &app.recorder.edit.as_ref().unwrap().ed;
    assert_eq!(ed.segments[0].end_ms, (end_col as u64 + 5) * cell_ms);
    assert!(app.recorder.due().is_some());
    // A click on a segment row selects it.
    let r = rows(&render(&app, 100, 40));
    let (y, row) = row_with(&r, "Second").unwrap();
    app.on_term(click(col(row, "Second"), y as u16));
    assert_eq!(app.pane(), Pane::RecSegments);
    let ed = &app.recorder.edit.as_ref().unwrap().ed;
    assert_eq!((ed.selected, ed.cursor_ms), (1, 30_000));
}

#[tokio::test]
async fn a_recording_shows_the_deck_over_the_editor() {
    let (mut app, _rx) = editor_app();
    app.store.apply(Event::RecorderState(Box::new(recording(
        RecorderState::Recording,
    ))));
    let r = rows(&render(&app, 100, 40));
    assert!(row_with(&r, "● REC r").is_some(), "{r:#?}");
    assert_eq!(app.pane(), Pane::RecSessions);
    app.store.apply(Event::RecorderState(Box::default()));
    let r = rows(&render(&app, 100, 40));
    assert!(r[3].starts_with("╭ Editor"), "{}", r[3]);
}

#[tokio::test]
async fn editor_metadata_is_edited_inline() {
    let (mut app, mut rx) = editor_app();
    render(&app, 100, 40);
    app.focus[View::Recorder.index()] = Pane::RecMeta;
    assert_eq!(app.hint_context(), "Metadata");
    // ⏎ on the name edits it in place; the edit takes every key: `x` is typed, not a
    // split.
    app.on_key(key(KeyCode::Enter));
    assert_eq!(app.main_path().target(), LayerId::RecForm);
    assert_eq!(app.hint_context(), "Song form");
    app.on_key(ctrl('u'));
    for c in "Mix 2004".chars() {
        app.on_key(key(KeyCode::Char(c)));
    }
    app.on_key(key(KeyCode::Down));
    for c in "DJ x".chars() {
        app.on_key(key(KeyCode::Char(c)));
    }
    let r = rows(&render(&app, 100, 40));
    assert!(row_with(&r, " artist       DJ x").is_some(), "{r:#?}");
    app.on_key(key(KeyCode::Enter));
    assert_eq!(app.main_path().target(), LayerId::Pane(Pane::RecMeta));
    // Segment 2's title, selected from the segment list.
    app.focus[View::Recorder.index()] = Pane::RecSegments;
    app.on_key(key(KeyCode::Down));
    app.focus[View::Recorder.index()] = Pane::RecMeta;
    for _ in 0..6 {
        app.on_key(key(KeyCode::Down));
    }
    app.on_key(key(KeyCode::Enter));
    app.on_key(ctrl('u'));
    for c in "Blue".chars() {
        app.on_key(key(KeyCode::Char(c)));
    }
    app.on_key(key(KeyCode::Enter));
    let r = rows(&render(&app, 100, 40));
    assert!(row_with(&r, " name         Mix 2004").is_some(), "{r:#?}");
    assert!(row_with(&r, " title        Blue").is_some(), "{r:#?}");
    assert!(row_with(&r, " artist       DJ x").is_some());
    app.rec_flush();
    let sent_now = sent(&mut rx);
    let [
        Method::RecorderUpdate {
            name: Some(name),
            shared: Some(shared),
            segments: Some(segs),
            ..
        },
    ] = sent_now.as_slice()
    else {
        panic!("{sent_now:?}");
    };
    assert_eq!(name, "Mix 2004");
    assert_eq!(shared.artist.as_deref(), Some("DJ x"));
    assert_eq!(segs[1].title.as_deref(), Some("Blue"));
    // Esc cancels an edit without closing the editor; `e` no longer opens a form.
    app.on_key(key(KeyCode::Enter));
    app.on_key(key(KeyCode::Esc));
    assert!(app.recorder.meta_edit.is_none() && app.recorder.edit.is_some());
    app.on_key(key(KeyCode::Char('e')));
    assert_eq!(app.main_path().target(), LayerId::Pane(Pane::RecMeta));
}

#[tokio::test]
async fn save_asks_updates_then_saves_and_offers_to_delete_the_raw_recording() {
    let (mut app, mut rx) = editor_app();
    app.on_key(key(KeyCode::Char('S')));
    let r = rows(&render(&app, 100, 40));
    assert!(
        row_with(&r, "Save 2 segment(s) of \"Deejay Time\" to the library?").is_some(),
        "{r:#?}"
    );
    app.on_key(key(KeyCode::Char('y')));
    // The current segments go first; the save follows their reply.
    let [Method::RecorderUpdate { id, segments, .. }] = &sent(&mut rx)[..] else {
        panic!();
    };
    assert_eq!(
        (id.as_str(), segments.as_ref().map(Vec::len)),
        ("a", Some(2))
    );
    let mut updated = session("a", "Deejay Time", false);
    updated.segments = app.recorder.edit.as_ref().unwrap().ed.segments.clone();
    app.on_reply(
        Tag::RecSaveUpdate("a".into()),
        Ok(serde_json::to_value(updated).unwrap()),
    );
    assert_eq!(sent(&mut rx), [Method::RecorderSave { id: "a".into() }]);
    app.on_reply(Tag::RecSave("a".into()), Ok(serde_json::Value::Null));
    // Progress in the view; edits wait.
    app.on_client(ClientMsg::Event(Event::RecorderSaveProgress {
        id: "a".into(),
        done: 1,
        total: 2,
    }));
    assert!(row_with(&rows(&render(&app, 100, 40)), "saving 1/2").is_some());
    app.on_key(key(KeyCode::Char('d')));
    assert_eq!(app.recorder.edit.as_ref().unwrap().ed.segments.len(), 2);
    // The top bar says so on every view.
    app.switch_view(View::Library);
    let r = rows(&render(&app, 120, 40));
    assert!(
        row_with(&r, "saving \"Deejay Time\" 1/2").is_some(),
        "{r:#?}"
    );
    app.switch_view(View::Recorder);
    // Another session's end is not ours.
    app.on_client(ClientMsg::Event(Event::RecorderSaved {
        id: "b".into(),
        song_ids: vec![],
        error: None,
    }));
    assert!(app.recorder.saving.is_some() && app.delete_prompt.is_none());
    app.on_client(ClientMsg::Event(Event::RecorderSaved {
        id: "a".into(),
        song_ids: vec![7, 8],
        error: None,
    }));
    assert!(app.recorder.saving.is_none());
    assert_eq!(app.recorder.sessions_for, None, "the list is fetched again");
    let r = rows(&render(&app, 100, 40));
    assert!(
        row_with(&r, "Delete the raw recording \"Deejay Time\"?").is_some(),
        "{r:#?}"
    );
    sent(&mut rx);
    app.on_key(key(KeyCode::Char('y')));
    assert_eq!(sent(&mut rx), [Method::RecorderDelete { id: "a".into() }]);
    app.on_reply(Tag::RecDelete("a".into()), Ok(serde_json::Value::Null));
    assert!(app.recorder.edit.is_none());
}

#[tokio::test]
async fn a_failed_save_is_a_toast_and_no_question() {
    let (mut app, mut rx) = editor_app();
    app.on_key(key(KeyCode::Char('S')));
    app.on_key(key(KeyCode::Esc));
    assert_eq!(sent(&mut rx), [], "cancelled");
    app.on_key(key(KeyCode::Char('S')));
    app.on_key(key(KeyCode::Enter));
    sent(&mut rx);
    // The update failed: nothing saves.
    app.on_reply(
        Tag::RecSaveUpdate("a".into()),
        Err(yamp_proto::ApiError::new(ErrorCode::SessionBusy, "busy")),
    );
    assert_eq!(sent(&mut rx), []);
    assert!(app.recorder.saving.is_none());
    // The save stops early.
    app.on_key(key(KeyCode::Char('S')));
    app.on_key(key(KeyCode::Char('y')));
    app.on_client(ClientMsg::Event(Event::RecorderSaved {
        id: "a".into(),
        song_ids: vec![7],
        error: Some("segment 2: disk full".into()),
    }));
    assert!(app.delete_prompt.is_none() && app.recorder.saving.is_none());
    let r = rows(&render(&app, 100, 40));
    assert!(row_with(&r, "segment 2: disk full").is_some(), "{r:#?}");
}

#[tokio::test]
async fn preview_events_draw_the_playhead_and_gap_replies_the_proposal() {
    let (mut app, mut rx) = editor_app();
    app.on_key(key(KeyCode::Char(' ')));
    assert_eq!(
        sent(&mut rx),
        [Method::RecorderPreview {
            id: "a".into(),
            from_ms: 0,
            to_ms: None,
        }]
    );
    app.on_client(ClientMsg::Event(Event::RecorderPreview {
        position_ms: Some(12_300),
    }));
    assert!(row_with(&rows(&render(&app, 100, 40)), "▶ 0:12.3").is_some());
    app.on_client(ClientMsg::Event(Event::RecorderPreview {
        position_ms: None,
    }));
    assert!(row_with(&rows(&render(&app, 100, 40)), "▶ ").is_none());
    app.on_reply(
        Tag::RecGaps("a".into()),
        Ok(serde_json::to_value(vec![yamp_proto::Segment {
            start_ms: 1_000,
            end_ms: 50_000,
            ..Default::default()
        }])
        .unwrap()),
    );
    assert!(row_with(&rows(&render(&app, 100, 40)), "proposal: 1 segments").is_some());
}

#[tokio::test]
async fn rec_shows_starting_until_the_daemon_answers() {
    let (mut app, mut rx) = recorder_app();
    app.on_key(key(KeyCode::Char('r')));
    assert_eq!(sent(&mut rx), [Method::RecorderStart { source: None }]);
    assert!(app.recorder.starting);
    let r = rows(&render(&app, 100, 40));
    assert!(row_with(&r, "STARTING").is_some(), "{r:#?}");
    // A second press while it opens sends nothing.
    app.on_key(key(KeyCode::Char('r')));
    assert_eq!(sent(&mut rx), []);
    // The state event ends it (the reply may come later).
    app.on_client(ClientMsg::Event(Event::RecorderState(Box::new(recording(
        RecorderState::Recording,
    )))));
    assert!(!app.recorder.starting);
    assert!(row_with(&rows(&render(&app, 100, 40)), "STARTING").is_none());
    app.on_reply(Tag::RecStart, Ok(serde_json::Value::Null));
    // A failed start: a toast, no STARTING left.
    app.on_client(ClientMsg::Event(Event::RecorderState(Box::default())));
    app.on_key(key(KeyCode::Char('r')));
    app.on_reply(
        Tag::RecStart,
        Err(yamp_proto::ApiError::new(
            ErrorCode::NoSuchSource,
            "no such source",
        )),
    );
    assert!(!app.recorder.starting);
    let r = rows(&render(&app, 100, 40));
    assert!(row_with(&r, "no such source").is_some(), "{r:#?}");
}

#[tokio::test]
async fn deck_and_sessions_use_the_palette_roles() {
    use crate::theme::{AMBER, Theme, UiStyle};
    let (mut app, _rx) = recorder_app();
    app.on_reply(
        Tag::RecSessions,
        sessions_reply(vec![
            session("a", "Deejay Time", false),
            session("b", "Vinyl side A", true),
        ]),
    );
    let filled = Theme {
        style: UiStyle::Filled,
        palette: &AMBER,
    };
    for theme in [Theme::default(), filled] {
        let p = theme.palette;
        app.theme = theme;
        app.store.apply(Event::RecorderState(Box::default()));
        let buf = render(&app, 100, 40);
        let r = rows(&buf);
        let at = |r: &[String], needle: &str| {
            let (y, row) = row_with(r, needle).unwrap();
            buf[(col(row, needle), y as u16)].clone()
        };
        assert_eq!(at(&r, "■ STOP").fg, p.disabled.fg.unwrap());
        // The second row (not under the cursor): `saved` in `success`.
        let (y, row) = row_with(&r, "Vinyl side A").unwrap();
        let x = col(row, "saved");
        assert_eq!(buf[(x, y as u16)].fg, p.success.fg.unwrap());
        if !theme.is_filled() {
            assert_eq!(at(&r, "unsaved").fg, p.warning.fg.unwrap());
        }
        app.store.apply(Event::RecorderState(Box::new(recording(
            RecorderState::Recording,
        ))));
        let buf = render(&app, 100, 40);
        let r = rows(&buf);
        let (y, row) = row_with(&r, "● REC").unwrap();
        assert_eq!(buf[(col(row, "● REC"), y as u16)].fg, p.record.fg.unwrap());
    }
}

#[tokio::test]
async fn editor_uses_the_palette_roles() {
    use crate::theme::{LIGHT, Theme, UiStyle};
    let (mut app, _rx) = editor_app();
    for theme in [
        Theme::default(),
        Theme {
            style: UiStyle::Filled,
            palette: &LIGHT,
        },
    ] {
        let p = theme.palette;
        app.theme = theme;
        let buf = render(&app, 100, 40);
        let r = rows(&buf);
        // The wave area (under the editor's title row) sits on the screen when filled.
        let (ty, _) = row_with(&r, " Editor · ").unwrap();
        let screen = theme
            .surface(crate::theme::Surface::Screen)
            .bg
            .unwrap_or(Color::Reset);
        assert_eq!(buf[(5, ty as u16 + 3)].bg, screen);
        // Segment 1 has no title: the metadata pane shows the default one in `dim`.
        let (y, row) = row_with(&r, " title ").unwrap();
        let cell = &buf[(col(row, "Track 1"), y as u16)];
        assert_eq!(cell.fg, p.dim.fg.unwrap_or(Color::Reset));
        assert_eq!(cell.modifier, p.dim.add_modifier);
    }
}
