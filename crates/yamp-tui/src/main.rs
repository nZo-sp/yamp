//! `yamp`: terminal client for the yamp daemon. Talks to `yampd` only over its WebSocket.

mod app;
mod client;
mod editor;
mod state;
mod views;

use anyhow::{Context, bail};

const DEFAULT_ADDR: &str = "127.0.0.1:7373";
const USAGE: &str = "usage: yamp [--addr HOST:PORT]   (default 127.0.0.1:7373)";

fn parse_args() -> anyhow::Result<String> {
    let mut addr = DEFAULT_ADDR.to_string();
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--addr" => addr = args.next().context("--addr needs a value")?,
            "-h" | "--help" => {
                println!("{USAGE}");
                std::process::exit(0);
            }
            other => bail!("unknown argument {other:?}\n{USAGE}"),
        }
    }
    Ok(addr)
}

fn main() -> anyhow::Result<()> {
    let addr = parse_args()?;
    let url = format!("ws://{addr}/ws");
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    rt.block_on(async {
        let (client, rx) = client::Client::spawn(url);
        // `init` enters raw mode + the alternate screen and installs a panic hook that
        // restores the terminal before the panic message is printed.
        let mut terminal = ratatui::init();
        let res = app::App::new(client).run(&mut terminal, rx).await;
        ratatui::restore();
        res
    })
}
