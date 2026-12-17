//! `App` tests: The quit dialog and flow, through `App` (logic tested in `quit_flow`).
use super::test_support::*;
use super::*;

#[tokio::test]
async fn quit_dialog_is_drawn_centred() {
    let (client, _rx) = Client::spawn("ws://127.0.0.1:1/ws".into());
    let mut app = App::new(client, None);
    app.store.conn = Conn::Connected;
    app.on_key(key(KeyCode::Char('q')));
    let r = rows(&render(&app, 60, 20));
    let (y, line) = row_with(&r, "Stop the daemon too? [y/N]").unwrap();
    assert!(r[y - 1].contains(" Quit "), "{}", r[y - 1]);
    assert!(r[y + 1].contains("Esc don't quit"), "{}", r[y + 1]);
    assert!((8..=11).contains(&y), "centred: {y}");
    let x = col(line, "Stop");
    assert!((15..=20).contains(&x), "centred: {x}");
    app.on_key(key(KeyCode::Char('y')));
    let r = rows(&render(&app, 60, 20));
    assert!(row_with(&r, "stopping the daemon…").is_some());
}

/// One `App` test for the quit flow (its logic is tested in `quit_flow`): keys reach
/// it, `daemon.shutdown` goes out and its reply quits.
#[tokio::test]
async fn stop_sends_shutdown_and_quits_on_reply() {
    let (mut app, mut rx) = owning_app();
    app.on_key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL));
    assert_eq!(app.quit.prompt(), QuitPrompt::Stopping);
    assert!(app.quit.deadline().is_some());
    assert!(!app.quit.exiting());
    loop {
        match rx.recv().await.unwrap() {
            msg @ ClientMsg::Reply { .. } => {
                assert!(matches!(
                    &msg,
                    ClientMsg::Reply {
                        tag: Tag::Shutdown,
                        ..
                    }
                ));
                app.on_client(msg);
                break;
            }
            _ => continue,
        }
    }
    assert!(app.quit.exiting());
}
