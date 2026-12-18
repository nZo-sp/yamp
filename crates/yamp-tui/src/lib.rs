//! Terminal client for the yamp daemon. Talks to it only over its WebSocket.

mod app;
mod client;
mod editor;
mod eq_controller;
mod fuzzy;
mod lrc;
mod mouse;
mod notice;
mod quit_flow;
mod recorder_edit;
mod route;
mod settings;
mod spectrum_sync;
mod state;
mod tag_filter;
// Roles are adopted view by view (plan 049 parts 1–2); the allow goes at the end.
#[allow(dead_code)]
mod theme;
mod views;

/// Runs the TUI against the daemon at `addr` (`HOST:PORT`) until the user quits.
/// `owned_pid`: pid of a daemon this process started (the quit prompt then defaults to
/// stopping it).
pub fn run(addr: &str, owned_pid: Option<u32>) -> anyhow::Result<()> {
    let url = format!("ws://{addr}/ws");
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    rt.block_on(async {
        let (client, rx) = client::Client::spawn(url);
        // `init` enters raw mode + the alternate screen and installs a panic hook that
        // restores the terminal before the panic message is printed.
        let mut terminal = ratatui::init();
        // Chained before ratatui's hook, so a panic also turns mouse capture off (else
        // the shell is left receiving mouse codes).
        let restore = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            set_mouse_capture(false);
            restore(info);
        }));
        set_mouse_capture(true);
        let mut app = app::App::new(client, owned_pid);
        app.load_settings(settings::path_from_env());
        let res = app.run(&mut terminal, rx).await;
        set_mouse_capture(false);
        ratatui::restore();
        res
    })
}

/// Turns terminal mouse reporting on or off (errors ignored: the TUI works without it).
fn set_mouse_capture(on: bool) {
    use crossterm::event::{DisableMouseCapture, EnableMouseCapture};
    let mut out = std::io::stdout();
    let _ = if on {
        crossterm::execute!(out, EnableMouseCapture)
    } else {
        crossterm::execute!(out, DisableMouseCapture)
    };
}
