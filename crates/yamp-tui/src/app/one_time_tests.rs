//! `App` tests: one-time notices (spec 048 D5).
use super::test_support::*;
use super::*;

static TEST_NOTICE: OneTimeNotice = OneTimeNotice {
    id: "test-notice",
    title: "Test notice",
    body: &["First paragraph.", "Second paragraph."],
};

#[tokio::test]
async fn waits_for_other_popups_then_closes_and_saves() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("yamp/tui.toml");
    let (mut app, _rx) = owning_app();
    app.load_settings(Some(path.clone()));
    app.help = true;
    app.request_notice(&TEST_NOTICE);
    assert!(!app.sync_notices());
    app.on_key(key(KeyCode::Esc));
    assert!(!app.help);
    assert!(app.sync_notices());
    assert_eq!(app.path().target(), LayerId::Overlay(Overlay::Notice));

    let r = rows(&render(&app, 80, 24));
    assert!(row_with(&r, " Test notice ").is_some(), "{r:#?}");
    assert!(row_with(&r, "First paragraph.").is_some());
    assert!(row_with(&r, "Second paragraph.").is_some());
    assert!(row_with(&r, "close").is_some());

    // Other keys are blocked; Esc closes, marks it seen and saves.
    app.on_key(key(KeyCode::Char('?')));
    assert!(!app.help);
    app.on_key(key(KeyCode::Esc));
    assert_eq!(app.one_time.open(), None);
    assert_eq!(app.settings.seen_notices, vec!["test-notice".to_string()]);
    assert_eq!(TuiSettings::load(&path).0.seen_notices, vec!["test-notice"]);

    // Seen in the file: a new session doesn't show it.
    let (mut app, _rx) = owning_app();
    app.load_settings(Some(path));
    app.request_notice(&TEST_NOTICE);
    assert!(!app.sync_notices());
}

#[tokio::test]
async fn a_failed_save_is_a_toast_and_the_notice_stays_closed() {
    let dir = tempfile::tempdir().unwrap();
    // The settings folder is a file: saving fails.
    std::fs::write(dir.path().join("yamp"), "").unwrap();
    let (mut app, _rx) = owning_app();
    app.load_settings(Some(dir.path().join("yamp/tui.toml")));
    app.request_notice(&TEST_NOTICE);
    assert!(app.sync_notices());
    app.on_key(key(KeyCode::Enter));
    assert_eq!(app.notice.as_ref().map(|n| n.level), Some(Level::Error));
    app.request_notice(&TEST_NOTICE);
    assert!(!app.sync_notices());
}

fn sources(kinds: &[&str]) -> Reply {
    let list: Vec<serde_json::Value> = kinds
        .iter()
        .enumerate()
        .map(|(i, k)| serde_json::json!({"id": format!("s{i}"), "name": k, "kind": k}))
        .collect();
    Ok(serde_json::Value::Array(list))
}

/// Spec 048 D4: a source list without loopback → the notice, once.
#[tokio::test]
async fn recorder_no_loopback_notice() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("tui.toml");
    let recorder_app = |path: &std::path::Path| {
        let (client, rx) = Client::capture();
        let mut app = App::new(client, None);
        app.store.conn = Conn::Connected;
        app.load_settings(Some(path.to_path_buf()));
        app.switch_view(View::Recorder);
        (app, rx)
    };
    let (mut app, _rx) = recorder_app(&path);
    app.on_reply(Tag::RecSources, sources(&["input"]));
    assert!(app.sync_notices());
    assert_eq!(
        app.one_time.open().map(|n| n.id),
        Some("recorder-no-loopback")
    );
    let r = rows(&render(&app, 80, 24));
    assert!(row_with(&r, " No system audio source ").is_some(), "{r:#?}");
    app.on_key(key(KeyCode::Enter));
    app.on_reply(Tag::RecSources, sources(&["input"]));
    assert!(!app.sync_notices());

    // Seen: a later session doesn't show it.
    let (mut app, _rx) = recorder_app(&path);
    app.on_reply(Tag::RecSources, sources(&["input"]));
    assert!(!app.sync_notices());

    // A loopback source: no notice.
    let (mut app, _rx) = recorder_app(&dir.path().join("other.toml"));
    app.on_reply(Tag::RecSources, sources(&["loopback", "input"]));
    assert!(!app.sync_notices());
}
