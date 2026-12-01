//! Terminal client for the yamp daemon. Talks to it only over its WebSocket.

mod app;
mod client;
mod editor;
mod notice;
mod state;
mod views;

/// Runs the TUI against the daemon at `addr` (`HOST:PORT`) until the user quits.
/// `owned_pid`: pid of a daemon this process started (enables the quit prompt).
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
        let res = app::App::new(client, owned_pid)
            .run(&mut terminal, rx)
            .await;
        ratatui::restore();
        res
    })
}
