//! `yamp`: the single yamp executable. With no arguments it attaches the TUI to a running
//! daemon, or first starts one that stops when this process ends; `--daemon` runs only the
//! daemon, `--addr` only the TUI, `--stop` stops a running daemon.
//!
//! The binary is a thin `main` around [`run`]; a custom build calls it with its own
//! [`Extras`] (embedded download providers, spec 044). The auto-started daemon runs as
//! `<current exe> --daemon`, so it gets the same extras.

mod auto;
mod mcp;

pub use yampd::{EmbeddedProvider, Extras, ProviderEnv};

use anyhow::{Context, Result, bail};

const USAGE: &str = "\
usage: yamp                      start the TUI (and, if none is running, a daemon that
                                  stops with it)
       yamp --daemon [--dev-play] run only the daemon, in the foreground
       yamp --mcp                 serve local MCP tools over stdin/stdout
       yamp --addr HOST:PORT      run only the TUI, connected to HOST:PORT
       yamp --stop [--addr HOST:PORT]
                                  stop the running daemon (default address: the config's)";

/// What to run.
#[derive(Debug, PartialEq, Eq)]
enum Mode {
    /// Attach to a running daemon, or start one first.
    Auto,
    /// Only the daemon, in the foreground. `child` (internal `--child`, spec 025): stop
    /// when stdin closes, i.e. when the `yamp` that started it ends.
    Daemon {
        dev_play: bool,
        child: bool,
    },
    /// Only the TUI, at the given address.
    Tui {
        addr: String,
    },
    /// Stop the daemon at `addr` (default: the config's).
    Stop {
        addr: Option<String>,
    },
    Mcp,
    Help,
}

fn parse(args: impl IntoIterator<Item = String>) -> Result<Mode> {
    let (mut daemon, mut dev_play, mut child, mut stop, mut mcp, mut addr) =
        (false, false, false, false, false, None);
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--daemon" => daemon = true,
            "--dev-play" => dev_play = true,
            // Internal (spec 025 C2): set by auto mode on the daemon it starts.
            "--child" => child = true,
            "--stop" => stop = true,
            "--mcp" => mcp = true,
            "--addr" => match args.next() {
                Some(a) => addr = Some(a),
                None => bail!("--addr needs a value\n{USAGE}"),
            },
            "-h" | "--help" => return Ok(Mode::Help),
            other => bail!("unknown argument {other:?}\n{USAGE}"),
        }
    }
    if mcp {
        if daemon || dev_play || child || stop || addr.is_some() {
            bail!("--mcp must be used on its own\n{USAGE}");
        }
        return Ok(Mode::Mcp);
    }
    if child && !daemon {
        bail!("--child needs --daemon\n{USAGE}");
    }
    if stop {
        if daemon || dev_play {
            bail!("--stop can't be used with --daemon or --dev-play\n{USAGE}");
        }
        return Ok(Mode::Stop { addr });
    }
    match (daemon, dev_play, addr) {
        (true, _, Some(_)) => bail!("--addr can't be used with --daemon\n{USAGE}"),
        (true, dev_play, None) => Ok(Mode::Daemon { dev_play, child }),
        (false, true, _) => bail!("--dev-play needs --daemon\n{USAGE}"),
        (false, false, Some(addr)) => Ok(Mode::Tui { addr }),
        (false, false, None) => Ok(Mode::Auto),
    }
}

/// Parses the process arguments and runs the chosen mode (today's `yamp` executable).
pub fn run(extras: Extras) -> Result<()> {
    match parse(std::env::args().skip(1))? {
        Mode::Help => {
            println!("{USAGE}");
            Ok(())
        }
        Mode::Daemon { dev_play, child } => yampd::run_daemon_with(dev_play, child, extras),
        Mode::Mcp => mcp::run(),
        Mode::Tui { addr } => yamp_tui::run(&addr, None),
        Mode::Stop { addr } => {
            let addr = match addr {
                Some(a) => resolve(&a)?,
                None => yampd::client_addr()?,
            };
            match auto::stop(addr)? {
                auto::Stopped::NotRunning => println!("no yamp daemon at {addr}"),
                auto::Stopped::Stopped(pid) => println!("stopped the yamp daemon (pid {pid})"),
            }
            Ok(())
        }
        Mode::Auto => {
            let addr = yampd::client_addr()?;
            let exe = std::env::current_exe().context("locating the yamp executable")?;
            let daemon = auto::attach_or_start(addr, &exe, &yampd::daemon_log_path()?)?;
            let owned = daemon.child.as_ref().map(|c| c.pid());
            let result = yamp_tui::run(&addr.to_string(), owned);
            // Spec 025 C6: the prompt comes back once the music has stopped.
            if let Some(child) = daemon.child
                && child.release(auto::RELEASE_TIMEOUT).is_none()
            {
                eprintln!(
                    "the yamp daemon (pid {}) is still shutting down",
                    daemon.info.pid
                );
            }
            result
        }
    }
}

/// `HOST:PORT` → the first resolved address where a yamp daemon answers, else the first
/// one (`localhost` may resolve to `::1` while the daemon listens on `127.0.0.1`).
fn resolve(addr: &str) -> Result<std::net::SocketAddr> {
    use std::net::ToSocketAddrs;
    let all: Vec<_> = addr
        .to_socket_addrs()
        .with_context(|| format!("bad address {addr:?}"))?
        .collect();
    all.iter()
        .find(|a| auto::probe(**a, auto::PROBE_TIMEOUT).is_some())
        .or(all.first())
        .copied()
        .with_context(|| format!("{addr:?} resolves to no address"))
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
        assert_eq!(p(&["--mcp"]).unwrap(), Mode::Mcp);
        assert!(p(&["--mcp", "--daemon"]).is_err());
        assert!(p(&["--mcp", "--addr", "127.0.0.1:7373"]).is_err());
        let daemon = |dev_play, child| Mode::Daemon { dev_play, child };
        assert_eq!(p(&["--daemon"]).unwrap(), daemon(false, false));
        assert_eq!(p(&["--dev-play", "--daemon"]).unwrap(), daemon(true, false));
        assert_eq!(p(&["--child", "--daemon"]).unwrap(), daemon(false, true));
        assert_eq!(
            p(&["--daemon", "--child", "--dev-play"]).unwrap(),
            daemon(true, true)
        );
        assert_eq!(
            p(&["--addr", "h:1"]).unwrap(),
            Mode::Tui { addr: "h:1".into() }
        );
        assert_eq!(p(&["--daemon", "-h"]).unwrap(), Mode::Help);
        assert_eq!(p(&["--stop"]).unwrap(), Mode::Stop { addr: None });
        assert_eq!(
            p(&["--addr", "h:1", "--stop"]).unwrap(),
            Mode::Stop {
                addr: Some("h:1".into())
            }
        );
    }

    #[test]
    fn bad_args() {
        for args in [
            &["--nope"][..],
            &["--addr"],
            &["--daemon", "--addr", "h:1"],
            &["--dev-play"],
            &["--dev-play", "--addr", "h:1"],
            &["--stop", "--daemon"],
            &["--stop", "--dev-play"],
            &["--child"],
            &["--child", "--addr", "h:1"],
            &["--child", "--stop"],
        ] {
            assert!(p(args).is_err(), "{args:?}");
        }
    }
}
