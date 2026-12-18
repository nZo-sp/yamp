//! `App` tests: TUI and daemon settings.
use super::test_support::*;
use super::*;
use std::time::Duration;

#[tokio::test]
async fn settings_load_and_save() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("yamp/tui.toml");
    let (mut app, _rx) = owning_app();
    app.load_settings(Some(path.clone()));
    assert_eq!(app.settings, TuiSettings::default());
    assert!(app.notice.is_none(), "a missing file is not an error");
    assert!(!path.exists(), "nothing written until a change");

    app.settings.spectrum_fps = 20;
    app.settings.peak_hold_ms = 100;
    app.save_settings();
    let (mut app, _rx) = owning_app();
    app.load_settings(Some(path.clone()));
    assert_eq!(app.settings.spectrum_fps, 20);
    assert_eq!(
        app.store.spectrum.peak_hold,
        Duration::from_millis(100),
        "the bars get the loaded peak times"
    );

    std::fs::write(&path, "spectrum_fps = 7").unwrap();
    let (mut app, _rx) = owning_app();
    app.load_settings(Some(path));
    assert_eq!(app.settings.spectrum_fps, 30, "back to the default");
    assert_eq!(app.notice.as_ref().map(|n| n.level), Some(Level::Error));
}

#[tokio::test]
async fn theme_follows_the_settings() {
    use crate::theme::{AMBER, UiStyle};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("yamp/tui.toml");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, "style = \"filled\"\npalette = \"amber\"").unwrap();
    let (mut app, _rx) = owning_app();
    assert_eq!(app.theme, Theme::default());
    app.load_settings(Some(path.clone()));
    assert_eq!(app.theme.style, UiStyle::Filled);
    assert_eq!(app.theme.palette, &AMBER);
    // A changed setting is applied with the next `SettingsChanged`, and saved.
    app.settings.style = "classic".into();
    app.run_action(Action::SettingsChanged);
    assert_eq!(app.theme.style, UiStyle::Classic);
    assert_eq!(TuiSettings::load(&path).0.style, "classic");
    // An unknown name falls back to the default with a warning.
    std::fs::write(&path, "palette = \"neon\"").unwrap();
    let (mut app, _rx) = owning_app();
    app.load_settings(Some(path));
    assert_eq!(app.theme, Theme::default());
    assert_eq!(app.notice.as_ref().map(|n| n.level), Some(Level::Error));
}

#[tokio::test]
async fn style_and_palette_rows_pick_apply_and_save() {
    use crate::theme::{GRAPHITE, UiStyle};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("tui.toml");
    let (mut app, _rx) = owning_app();
    app.load_settings(Some(path.clone()));
    app.store.status = Some(playing_status(yamp_proto::PlaybackState::Playing, false));
    app.on_key(alt(KeyCode::Char('7')));
    let r = rows(&render(&app, 100, 40));
    assert!(row_with(&r, "Style").is_some_and(|(_, l)| l.contains("[classic]")));
    assert!(row_with(&r, "Palette").is_some_and(|(_, l)| l.contains("[terminal]")));

    // `G` = the last row (Palette); the picker: ↓ ⏎ picks graphite.
    app.on_key(key(KeyCode::Char('G')));
    app.on_key(key(KeyCode::Enter));
    assert!(app.settings_view.picking());
    app.on_key(key(KeyCode::Down));
    app.on_key(key(KeyCode::Enter));
    assert_eq!(app.theme.palette, &GRAPHITE);
    assert_eq!(TuiSettings::load(&path).0.palette, "graphite");

    // ↑ to Style, → = filled.
    app.on_key(key(KeyCode::Up));
    app.on_key(key(KeyCode::Right));
    assert_eq!(app.theme.style, UiStyle::Filled);
    assert_eq!(TuiSettings::load(&path).0.style, "filled");
}

#[tokio::test]
async fn pane_toggles_flip_by_key_and_click_and_save() {
    use yamp_proto::PlaybackState as S;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("yamp/tui.toml");
    let (mut app, _rx) = owning_app();
    app.load_settings(Some(path.clone()));
    app.store.status = Some(playing_status(S::Playing, false));
    // `1` shows the Spectrum pane, flashes its key and saves.
    app.on_key(key(KeyCode::Char('1')));
    assert!(app.settings.show_spectrum);
    assert_eq!(app.flash.unwrap().0, Button::Spectrum);
    assert!(TuiSettings::load(&path).0.show_spectrum);
    // A click on the pressed `LYRC 2` key (face on row 11) hides the lyrics.
    let r = rows(&render(&app, 120, 30));
    assert!(r[11].contains("LYRC 2"), "{}", r[11]);
    app.on_term(click(col(&r[11], "LYRC 2"), 11));
    assert!(!app.settings.show_lyrics);
    assert!(!TuiSettings::load(&path).0.show_lyrics);
    // Outside Now playing the digits do nothing here.
    app.switch_view(View::Logs);
    app.on_key(key(KeyCode::Char('3')));
    assert!(app.settings.show_queue);
}

/// The tags of the replies that come back within a short wait (the test client is
/// never connected, so every request gets an immediate `unavailable` reply).
async fn reply_tags(rx: &mut UnboundedReceiver<ClientMsg<Tag>>) -> Vec<String> {
    let mut tags = Vec::new();
    while let Ok(Some(msg)) = tokio::time::timeout(Duration::from_millis(50), rx.recv()).await {
        if let ClientMsg::Reply { tag, .. } = msg {
            tags.push(format!("{tag:?}"));
        }
    }
    tags
}

#[tokio::test]
async fn daemon_settings_fetched_once_per_connect() {
    let (mut app, mut rx) = owning_app();
    app.sync_views();
    assert!(!reply_tags(&mut rx).await.contains(&"Settings".into()));
    app.on_key(alt(KeyCode::Char('7')));
    app.sync_views();
    app.on_key(alt(KeyCode::Char('1')));
    app.on_key(alt(KeyCode::Char('7')));
    app.sync_views();
    let tags = reply_tags(&mut rx).await;
    assert_eq!(
        tags.iter().filter(|t| *t == "Settings").count(),
        1,
        "{tags:?}"
    );
    // The `unavailable` reply is no error toast: the next connect fetches again.
    app.on_reply(
        Tag::Settings,
        Err(ApiError::new(ErrorCode::Unavailable, "down")),
    );
    assert!(app.notice.is_none());

    app.on_reply(
        Tag::Settings,
        Ok(serde_json::to_value(daemon_settings(true)).unwrap()),
    );
    assert_eq!(app.daemon_settings, Some(daemon_settings(true)));
    app.on_client(ClientMsg::Connected);
    assert_eq!(
        app.daemon_settings, None,
        "a reconnect may be another daemon"
    );
    app.sync_views();
    let tags = reply_tags(&mut rx).await;
    assert_eq!(
        tags.iter().filter(|t| *t == "Settings").count(),
        1,
        "{tags:?}"
    );
}

#[tokio::test]
async fn daemon_setting_change_and_replies() {
    let (mut app, mut rx) = owning_app();
    app.daemon_settings = Some(daemon_settings(true));
    app.on_key(alt(KeyCode::Char('7')));
    let patch = Method::SettingsSet {
        library_path: None,
        downloads_subdir: None,
        volume: None,
        lyrics_auto_fetch: Some(false),
        output_device: None,
        agent_instruction: None,
        reserve_db: None,
        providers: None,
    };
    assert!(app.run_action(Action::DaemonSetting(patch)));
    assert!(reply_tags(&mut rx).await.contains(&"SettingsSet".into()));

    app.on_reply(
        Tag::SettingsSet,
        Err(ApiError::new(ErrorCode::InvalidParams, "not a directory")),
    );
    assert_eq!(
        app.daemon_settings,
        Some(daemon_settings(true)),
        "values kept"
    );
    let n = app.notice.as_ref().unwrap();
    assert_eq!(
        (n.level, n.text.as_str()),
        (Level::Error, "settings: not a directory")
    );

    app.on_reply(
        Tag::SettingsSet,
        Ok(serde_json::to_value(daemon_settings(false)).unwrap()),
    );
    assert_eq!(app.daemon_settings, Some(daemon_settings(false)));
    let n = app.notice.as_ref().unwrap();
    assert_eq!(
        (n.level, n.text.as_str()),
        (Level::Info, "saved to config.toml")
    );
}

#[tokio::test]
async fn settings_doc_modal() {
    let (mut app, _rx) = owning_app();
    app.store.status = Some(playing_status(yamp_proto::PlaybackState::Playing, false));
    app.on_key(alt(KeyCode::Char('7')));
    let r = rows(&render(&app, 100, 28));
    assert!(
        row_with(&r, "rescans the library").is_none(),
        "no doc column"
    );
    assert!(row_with(&r, "· ? help").is_some(), "hint suffix");

    // `?` opens the selected row's doc; any key closes it and does nothing else.
    app.on_key(key(KeyCode::Char('?')));
    assert!(!app.help);
    let r = rows(&render(&app, 100, 28));
    assert!(
        r.iter().any(|l| l.contains("╭ Library folder ")),
        "{}",
        r.join("\n")
    );
    assert!(row_with(&r, "Stored in: config.toml library_path").is_some());
    assert!(row_with(&r, "all key help").is_some());
    app.on_key(key(KeyCode::Down));
    assert!(!app.settings_view.doc_open());
    assert!(app.on_list(ListId::Settings, ListOp::Select(1)));

    // `?` in the modal closes it and opens the key help.
    app.on_key(key(KeyCode::Char('?')));
    app.on_key(key(KeyCode::Char('?')));
    assert!(!app.settings_view.doc_open());
    assert!(app.help);
    app.on_key(key(KeyCode::Esc));
    assert!(!app.help);

    // A click anywhere closes it and does nothing else.
    app.on_key(key(KeyCode::Char('?')));
    render(&app, 100, 28);
    assert!(app.on_term(click(1, 1)));
    assert!(!app.settings_view.doc_open());
    assert_eq!(
        app.view,
        View::Settings,
        "the nav click under it did nothing"
    );

    // Row clicks are blocked under it; switching sections closes it.
    app.on_key(key(KeyCode::Char('?')));
    assert!(!app.on_list(ListId::Settings, ListOp::Select(2)));
    app.on_key(alt(KeyCode::Char('1')));
    assert!(!app.settings_view.doc_open());
    // Narrow and short terminals don't panic.
    app.on_key(alt(KeyCode::Char('7')));
    app.on_key(key(KeyCode::Char('?')));
    render(&app, 20, 8);
}

#[tokio::test]
async fn settings_section_changes_and_saves_at_once() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("tui.toml");
    let (mut app, _rx) = owning_app();
    app.load_settings(Some(path.clone()));
    app.store.status = Some(playing_status(yamp_proto::PlaybackState::Playing, false));
    app.on_key(alt(KeyCode::Char('7')));
    assert_eq!((app.view, app.pane()), (View::Settings, Pane::Settings));
    assert_eq!(app.hint_context(), "Settings");

    let r = rows(&render(&app, 100, 20));
    assert!(r[1].contains("Settings"), "{}", r[1]);
    assert!(row_with(&r, "Daemon").is_some_and(|(_, l)| l.contains("config.toml")));
    assert!(row_with(&r, "Library folder").is_some());
    let row = r.iter().find(|l| l.contains("Spectrum fps")).unwrap();
    assert!(row.contains("[30]"), "{row}");

    // ← changes the value (not a seek) and writes the file.
    assert!(app.on_list(ListId::Settings, ListOp::Select(12)));
    app.on_key(key(KeyCode::Left));
    assert_eq!(app.settings.spectrum_fps, 20);
    assert_eq!(TuiSettings::load(&path).0.spectrum_fps, 20);
    let r = rows(&render(&app, 100, 20));
    assert!(r.iter().any(|l| l.contains("[20]")));

    // A double-click on the row = Enter: the picker opens; ↓ ⏎ picks the next value.
    assert!(app.on_list(ListId::Settings, ListOp::Activate(12)));
    assert_eq!(app.settings.spectrum_fps, 20);
    let r = rows(&render(&app, 100, 20));
    assert!(r.iter().any(|l| l.contains("20 · current")), "{r:#?}");
    app.on_key(key(KeyCode::Down));
    app.on_key(key(KeyCode::Enter));
    assert!(!app.settings_view.picking());
    assert_eq!(app.settings.spectrum_fps, 30);
    assert_eq!(TuiSettings::load(&path).0.spectrum_fps, 30);
    // A heading row can't be clicked.
    assert!(!app.on_list(ListId::Settings, ListOp::Select(0)));

    // Daemon rows show the fetched values.
    app.store.conn = Conn::Connected;
    app.daemon_settings = Some(daemon_settings(true));
    let r = rows(&render(&app, 100, 14));
    let row = |s| row_with(&r, s).unwrap().1.clone();
    assert!(row("Library folder").contains("/music"));
    assert!(row("Downloads folder").contains("downloads"));
    assert!(row("Auto lyrics").contains("[on]"));
    assert!(row("Address").contains("127.0.0.1:7700"));

    // A double-click on a path row edits it; typed keys are text, not global keys.
    assert!(app.on_list(ListId::Settings, ListOp::Activate(1)));
    assert_eq!(app.hint_context(), "Prompts");
    for c in "/x y".chars() {
        app.on_key(key(KeyCode::Char(c)));
    }
    assert_eq!(app.pane(), Pane::Settings);
    assert!(!app.help);
    let r = rows(&render(&app, 100, 14));
    assert!(
        row_with(&r, "Library folder")
            .unwrap()
            .1
            .contains("/music/x y")
    );
    app.on_key(key(KeyCode::Enter));
    let r = rows(&render(&app, 100, 14));
    assert!(
        row_with(&r, "Library folder")
            .unwrap()
            .1
            .contains("rescan library at /music/x y? [y/N]")
    );
    app.on_key(key(KeyCode::Esc));
    assert_eq!(app.hint_context(), "Settings", "Esc = no");
}

#[tokio::test]
async fn digits_type_in_a_filter_instead_of_toggling_panes() {
    let (mut app, _rx) = owning_app();
    app.store.status = Some(playing_status(yamp_proto::PlaybackState::Playing, false));
    render(&app, 100, 40);
    assert_eq!(app.pane(), Pane::Queue);
    app.on_key(key(KeyCode::Char('/')));
    app.on_key(key(KeyCode::Char('1')));
    assert!(!app.settings.show_spectrum);
}

#[tokio::test]
async fn settings_show_the_providers_group() {
    let (mut app, mut rx) = owning_app();
    app.store.status = Some(playing_status(yamp_proto::PlaybackState::Playing, false));
    let entry = |name: &str| yamp_proto::ProviderEntry {
        name: name.into(),
        command: format!("/opt/{name}"),
        args: vec![],
        auto_update: true,
    };
    let mut set = daemon_settings(true);
    set.providers_started = vec![entry("ext")];
    set.providers = vec![entry("ext"), entry("later")];
    set.providers_restart = true;
    app.daemon_settings = Some(set.clone());
    app.on_key(alt(KeyCode::Char('7')));
    app.sync_views();
    assert!(reply_tags(&mut rx).await.contains(&"Providers".into()));

    let info = |name: &str| yamp_proto::ProviderInfo {
        name: name.into(),
        available: true,
        version: Some("2.0".into()),
        ..Default::default()
    };
    app.on_reply(
        Tag::Providers,
        Ok(serde_json::to_value([info("emb"), info("ext")]).unwrap()),
    );
    let r = rows(&render(&app, 120, 30));
    let row = |s| row_with(&r, s).unwrap().1.clone();
    assert!(row("Providers").contains("restart the daemon to apply"));
    assert!(row("emb").contains("2.0 available · built in"), "{r:#?}");
    assert!(row(" ext ").contains("2.0 available"));
    assert!(row("later").contains("not running · after restart"));
    assert!(row("+ add").contains("a new config entry"));

    // A provider_changed event shows at once.
    let mut updating = info("ext");
    updating.update = Some(yamp_proto::ProviderUpdate {
        running: true,
        ..Default::default()
    });
    app.on_client(ClientMsg::Event(Event::ProviderChanged(Box::new(updating))));
    let r = rows(&render(&app, 120, 30));
    assert!(
        row_with(&r, " ext ").unwrap().1.contains("updating"),
        "{r:#?}"
    );

    // Off loopback the group is read-only.
    set.providers_editable = false;
    set.providers_restart = false;
    app.daemon_settings = Some(set);
    let r = rows(&render(&app, 120, 30));
    assert!(row_with(&r, "Providers").unwrap().1.contains("read-only"));
    assert!(row_with(&r, "+ add").is_none());
}
