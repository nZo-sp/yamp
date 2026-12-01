//! `yamp`: the single yamp executable. With no arguments it attaches the TUI to a running
//! daemon, or starts one in the background first; `--daemon` runs only the daemon,
//! `--addr` only the TUI.

mod auto;

use anyhow::{Context, Result, bail};

const USAGE: &str = "\
usage: yamp                      start the TUI (and a background daemon if none is running)
       yamp --daemon [--dev-play] run only the daemon, in the foreground
       yamp --addr HOST:PORT      run only the TUI, connected to HOST:PORT";

/// What to run.
#[derive(Debug, PartialEq, Eq)]
enum Mode {
    /// Attach to a running daemon, or start one first.
    Auto,
    /// Only the daemon, in the foreground.
    Daemon {
        dev_play: bool,
    },
    /// Only the TUI, at the given address.
    Tui {
        addr: String,
    },
    Help,
}

fn parse(args: impl IntoIterator<Item = String>) -> Result<Mode> {
    let (mut daemon, mut dev_play, mut addr) = (false, false, None);
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--daemon" => daemon = true,
            "--dev-play" => dev_play = true,
            "--addr" => match args.next() {
                Some(a) => addr = Some(a),
                None => bail!("--addr needs a value\n{USAGE}"),
            },
            "-h" | "--help" => return Ok(Mode::Help),
            other => bail!("unknown argument {other:?}\n{USAGE}"),
        }
    }
    match (daemon, dev_play, addr) {
        (true, _, Some(_)) => bail!("--addr can't be used with --daemon\n{USAGE}"),
        (true, dev_play, None) => Ok(Mode::Daemon { dev_play }),
        (false, true, _) => bail!("--dev-play needs --daemon\n{USAGE}"),
        (false, false, Some(addr)) => Ok(Mode::Tui { addr }),
        (false, false, None) => Ok(Mode::Auto),
    }
}

fn main() -> Result<()> {
    match parse(std::env::args().skip(1))? {
        Mode::Help => {
            println!("{USAGE}");
            Ok(())
        }
        Mode::Daemon { dev_play } => yampd::run_daemon(dev_play),
        Mode::Tui { addr } => yamp_tui::run(&addr, None),
        Mode::Auto => {
            let addr = yampd::client_addr()?;
            let exe = std::env::current_exe().context("locating the yamp executable")?;
            let daemon = auto::attach_or_start(addr, &exe, &yampd::daemon_log_path()?)?;
            let owned = daemon.owned.then_some(daemon.info.pid);
            yamp_tui::run(&addr.to_string(), owned)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(args: &[&str]) -> Result<Mode> {
        parse(args.iter().map(|s| s.to_string()))
    }

    #[test]
    fn modes() {
        assert_eq!(p(&[]).unwrap(), Mode::Auto);
        assert_eq!(p(&["--daemon"]).unwrap(), Mode::Daemon { dev_play: false });
        assert_eq!(
            p(&["--dev-play", "--daemon"]).unwrap(),
            Mode::Daemon { dev_play: true }
        );
        assert_eq!(
            p(&["--addr", "h:1"]).unwrap(),
            Mode::Tui { addr: "h:1".into() }
        );
        assert_eq!(p(&["--daemon", "-h"]).unwrap(), Mode::Help);
    }

    #[test]
    fn bad_args() {
        for args in [
            &["--nope"][..],
            &["--addr"],
            &["--daemon", "--addr", "h:1"],
            &["--dev-play"],
            &["--dev-play", "--addr", "h:1"],
        ] {
            assert!(p(args).is_err(), "{args:?}");
        }
    }
}
