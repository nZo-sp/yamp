//! `App` tests: Lyrics (spec 005): fetch, panel layout, pane focus and scrolling.
use super::test_support::*;
use super::*;
use std::time::Duration;

const LRC: &str = "[ti:x]\n[00:01.00]one\n[00:02.00]two\n[00:03.00]three";

/// Playing song 1 (with `LRC`) at 2.5 s, queue = [song 1].
fn lyrics_app() -> (App, UnboundedReceiver<ClientMsg<Tag>>) {
    use yamp_proto::PlaybackState as S;
    let (mut app, rx) = owning_app();
    app.store.status = Some(playing_status(S::Playing, false));
    app.store.queue = yamp_proto::Queue {
        playlist: None,
        current: Some(0),
        songs: vec![song(1)],
    };
    app.store.position_at = Some(app.started);
    app.now = app.started + Duration::from_millis(2500);
    app.on_reply(
        Tag::CurrentLyrics(1),
        lyrics_detail(1, LRC, yamp_proto::LyricsFormat::Lrc),
    );
    (app, rx)
}

#[tokio::test]
async fn current_lyrics_are_fetched_and_follow_the_song() {
    use yamp_proto::LyricsFormat as F;
    let (mut app, _rx) = lyrics_app();
    assert!(matches!(
        &app.store.lyrics.as_ref().unwrap().body,
        LyricsBody::Timed(l) if l.lines().len() == 3
    ));
    // One request per song and connect; `song_updated` for it asks again.
    app.sync_views();
    assert_eq!(app.lyrics_loaded_for, Some((1, app.connects)));
    app.on_client(ClientMsg::Event(Event::SongUpdated(song(2))));
    assert_eq!(app.lyrics_loaded_for, Some((1, app.connects)));
    app.on_client(ClientMsg::Event(Event::SongUpdated(song(1))));
    assert_eq!(app.lyrics_loaded_for, None);
    // Plain lyrics are kept as plain lines (blank ones around trimmed); a stale reply
    // changes nothing; blank lyrics are none.
    app.on_reply(
        Tag::CurrentLyrics(1),
        lyrics_detail(1, "\nwords\n\nmore\n\n", F::Plain),
    );
    assert_eq!(
        app.store.lyrics.as_ref().unwrap().body,
        LyricsBody::Plain(vec!["words".into(), "".into(), "more".into()])
    );
    app.on_reply(Tag::CurrentLyrics(2), lyrics_detail(2, LRC, F::Lrc));
    assert!(matches!(
        app.store.lyrics.as_ref().unwrap().body,
        LyricsBody::Plain(_)
    ));
    app.on_reply(Tag::CurrentLyrics(1), lyrics_detail(1, " \n", F::Plain));
    assert!(app.store.lyrics.is_none());
    app.on_reply(Tag::CurrentLyrics(1), lyrics_detail(1, LRC, F::Lrc));
    assert!(app.store.lyrics.is_some());
    // Another song: cleared at once.
    app.on_client(ClientMsg::Event(Event::TrackChanged {
        index: Some(1),
        song: Some(song(2)),
        duration_ms: None,
    }));
    assert!(app.store.lyrics.is_none());
}

#[tokio::test]
async fn lyrics_panel_split_beside_the_queue() {
    let (app, _rx) = lyrics_app();
    let buf = render(&app, 90, 30);
    let rows = rows(&buf);
    let (y, title) = row_with(&rows, " Lyrics ").expect("lyrics panel");
    assert!(title.contains("Queue (1)"), "side by side: {title}");
    // `two` (2 s) is current, highlighted, in the middle row of the panel.
    let (ty, line) = row_with(&rows, "two").unwrap();
    let x = line.chars().position(|c| c == 't').unwrap() as u16;
    assert_eq!(buf[(x, ty as u16)].fg, ratatui::style::Color::Yellow);
    let inner_h = rows.len() - 1 - y - 1 - 1; // minus bar, top and bottom border
    assert_eq!(ty, y + 1 + inner_h / 2, "{rows:#?}");
    assert!(rows[ty - 1].contains("one") && rows[ty + 1].contains("three"));
    assert!(!rows.iter().any(|r| r.contains("[ti")));
}

#[tokio::test]
async fn lyrics_panel_stacks_on_narrow_and_hides_on_compact() {
    let (mut app, _rx) = lyrics_app();
    let rows = rows(&render(&app, 70, 30));
    let (ly, lrow) = row_with(&rows, " Lyrics ").expect("lyrics panel");
    let (qy, _) = row_with(&rows, "Queue (1)").unwrap();
    assert!(ly < qy, "lyrics above the queue");
    assert!(!lrow.contains("Queue"));

    // Compact player box: no lyrics.
    let rows = super::test_support::rows(&render(&app, 90, 15));
    assert!(row_with(&rows, " Lyrics ").is_none());
    assert!(row_with(&rows, "Queue (1)").is_some());

    // Before the first stamp: first line shown, not highlighted.
    app.now = app.started + Duration::from_millis(500);
    let buf = render(&app, 90, 30);
    let rows = super::test_support::rows(&buf);
    let (y, line) = row_with(&rows, "one").unwrap();
    let x = line.chars().position(|c| c == 'o').unwrap() as u16;
    assert_ne!(buf[(x, y as u16)].fg, ratatui::style::Color::Yellow);
}

#[tokio::test]
async fn needs_sync_lyrics_roll_without_highlight() {
    let (mut app, _rx) = lyrics_app();
    app.on_reply(
        Tag::CurrentLyrics(1),
        lyrics_detail_sync(1, LRC, yamp_proto::LyricsFormat::Lrc, true),
    );
    assert!(app.store.lyrics.as_ref().unwrap().needs_sync);
    let buf = render(&app, 90, 30);
    let rows = rows(&buf);
    let (y, title) = row_with(&rows, " Lyrics · needs sync ").expect("flagged panel");
    assert!(title.contains("Queue (1)"));
    // `two` still sits in the middle row, but isn't highlighted.
    let (ty, line) = row_with(&rows, "two").unwrap();
    let x = line.chars().position(|c| c == 't').unwrap() as u16;
    assert_ne!(buf[(x, ty as u16)].fg, ratatui::style::Color::Yellow);
    let inner_h = rows.len() - 1 - y - 1 - 1;
    assert_eq!(ty, y + 1 + inner_h / 2);
}

#[tokio::test]
async fn focus_cycles_panes_routes_keys_and_follows_clicks() {
    use ratatui::style::{Color, Modifier};
    let (mut app, _rx) = lyrics_app();
    app.store.queue.songs = vec![song(1), song(2)];
    app.queue_view.sync(&app.store.queue);
    // Before a draw the layout is unknown (compact): only the queue.
    assert_eq!(app.panes(), [Pane::Queue]);
    let buf = render(&app, 90, 30);
    assert_eq!(app.panes(), [Pane::Lyrics, Pane::Queue]);
    assert_eq!((app.pane(), app.hint_context()), (Pane::Queue, "Queue"));
    // The focused pane's border is bold cyan, the other one dim.
    let r = rows(&buf);
    let (qy, ql) = row_with(&r, "Queue (2)").unwrap();
    let qx = col(ql, "Queue (2)") - 2;
    assert_eq!(buf[(qx, qy as u16)].fg, Color::Cyan);
    assert!(buf[(qx, qy as u16)].modifier.contains(Modifier::BOLD));
    assert!(buf[(0, qy as u16)].modifier.contains(Modifier::DIM));

    // Tab / S-Tab cycle the panes (not the views), wrapping.
    app.on_key(key(KeyCode::Tab));
    assert_eq!((app.view, app.pane()), (View::NowPlaying, Pane::Lyrics));
    assert_eq!(app.hint_context(), "Now playing");
    // Queue keys don't reach the queue now: `Del` does nothing, `↓` doesn't move.
    let logged = app.logs.texts().len();
    app.on_key(key(KeyCode::Delete));
    app.on_key(key(KeyCode::Down));
    assert_eq!(app.logs.texts().len(), logged);
    assert_eq!(app.queue_view.cursor(), Some(0));
    app.on_key(key(KeyCode::BackTab));
    assert_eq!(app.pane(), Pane::Queue);
    // `*` then `Del` clears the queue (D11).
    app.on_key(key(KeyCode::Char('*')));
    app.on_key(key(KeyCode::Delete));
    assert_eq!(app.logs.texts().last(), Some(&"queue: remove 2 entries"));

    // Focus is remembered per view; the lyrics pane gone, the default (queue) takes it.
    app.on_key(key(KeyCode::Tab));
    app.on_key(alt(KeyCode::Char('2')));
    assert_eq!(app.pane(), Pane::Library);
    app.on_key(key(KeyCode::Tab));
    assert_eq!(app.pane(), Pane::Queue);
    app.on_key(key(KeyCode::Tab));
    assert_eq!(app.pane(), Pane::Library, "wraps");
    app.on_key(alt(KeyCode::Char('3')));
    app.on_key(key(KeyCode::Tab));
    assert_eq!(app.pane(), Pane::Jobs, "one pane: stays");
    app.on_key(alt(KeyCode::Char('1')));
    assert_eq!(app.pane(), Pane::Lyrics);
    // The compact layout has no lyrics pane.
    render(&app, 90, 15);
    assert_eq!(app.pane(), Pane::Queue);
    render(&app, 90, 30);
    assert_eq!(app.pane(), Pane::Lyrics, "back when shown again");

    // A popup holds the focus: Tab does nothing, no pane draws focused.
    app.open_song(1);
    app.on_key(key(KeyCode::Tab));
    assert_eq!((app.pane(), app.modals.len()), (Pane::Lyrics, 1));
    assert!(!app.focused(Pane::Lyrics));
    app.modals.clear();

    // A click in a pane focuses it (and still acts on the row under it).
    let r = rows(&render(&app, 90, 30));
    let (y, l) = row_with(&r, "song 2").unwrap();
    assert!(app.on_term(click(col(l, "song 2"), y as u16)));
    assert_eq!(
        (app.pane(), app.queue_view.cursor()),
        (Pane::Queue, Some(1))
    );
    let (ly, ll) = row_with(&r, "three").unwrap();
    assert!(app.on_term(click(col(ll, "three"), ly as u16)));
    assert_eq!(app.pane(), Pane::Lyrics);
}

#[tokio::test]
async fn lyrics_pane_shows_none_or_plain_text_that_scrolls() {
    use yamp_proto::LyricsFormat as F;
    let (mut app, _rx) = lyrics_app();
    // No lyrics: the pane says so, beside the queue.
    app.store.lyrics = None;
    let r = rows(&render(&app, 90, 30));
    let (_, title) = row_with(&r, " Lyrics ").expect("always shown");
    assert!(title.contains("Queue (1)"), "{title}");
    assert!(row_with(&r, "no lyrics").is_some());
    // Plain lyrics: static, from the top.
    let text: Vec<String> = (1..=40).map(|i| format!("line {i}")).collect();
    app.on_reply(
        Tag::CurrentLyrics(1),
        lyrics_detail(1, &text.join("\n"), F::Plain),
    );
    let r = rows(&render(&app, 90, 30));
    assert!(row_with(&r, "line 1 ").is_some(), "{r:#?}");
    let rows_shown = app.lyrics_pane.rows.get();
    assert!(rows_shown > 0 && rows_shown < 40);
    // Focused: the keys scroll it, clamped at the end; g goes back up.
    app.on_key(key(KeyCode::BackTab));
    assert_eq!(app.pane(), Pane::Lyrics);
    app.on_key(key(KeyCode::Down));
    app.on_key(key(KeyCode::PageDown));
    assert_eq!(app.lyrics_pane.scroll, 1 + rows_shown);
    app.on_key(key(KeyCode::Char('G')));
    assert_eq!(app.lyrics_pane.scroll, 40 - rows_shown);
    let r = rows(&render(&app, 90, 30));
    assert!(row_with(&r, "line 40").is_some() && row_with(&r, "line 1 ").is_none());
    app.on_key(key(KeyCode::Char('g')));
    assert_eq!(app.lyrics_pane.scroll, 0);
    // The wheel scrolls it too.
    let r = rows(&render(&app, 90, 30));
    let (y, l) = row_with(&r, "line 2").unwrap();
    app.on_term(wheel(true, col(l, "line 2"), y as u16));
    assert_eq!(app.lyrics_pane.scroll, 3);
    // New lyrics start at the top.
    app.on_reply(Tag::CurrentLyrics(1), lyrics_detail(1, "x", F::Plain));
    assert_eq!(app.lyrics_pane.scroll, 0);
    // Timed lyrics: the keys do nothing here (they fall through to the global map).
    app.on_reply(Tag::CurrentLyrics(1), lyrics_detail(1, LRC, F::Lrc));
    assert!(!app.on_key(key(KeyCode::Char('g'))));
    // `v` / `r` are gone (R1).
    app.on_key(key(KeyCode::Char('v')));
    let r = rows(&render(&app, 90, 30));
    assert!(row_with(&r, "Queue (1)").is_some());
}
