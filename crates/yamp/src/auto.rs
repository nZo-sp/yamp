//! Auto mode (spec 002 S3, S6, S8, S9; spec 025): find a running daemon or start one as
//! a child that lives as long as this process. Also `--stop` (spec 007 T2).

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::Path;
use std::process::{Child, ChildStdin, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use yamp_proto::{DAEMON_NAME, DaemonInfo};

/// How long one detection attempt may take.
pub const PROBE_TIMEOUT: Duration = Duration::from_millis(500);
/// How long a freshly started daemon has to answer.
const START_TIMEOUT: Duration = Duration::from_secs(10);
/// How long a daemon asked to stop has to go away.
const STOP_TIMEOUT: Duration = Duration::from_secs(10);
/// How long [`OwnedChild::release`] waits for the child daemon to exit (spec 025 C6).
pub const RELEASE_TIMEOUT: Duration = Duration::from_secs(5);
const POLL_EVERY: Duration = Duration::from_millis(100);
/// Log lines shown when the daemon fails to start.
const LOG_TAIL: usize = 15;

/// Asks `addr` for `GET /daemon`. `Some` only if a yamp daemon answered.
pub fn probe(addr: SocketAddr, timeout: Duration) -> Option<DaemonInfo> {
    let (status, body) = http(addr, "GET", "/daemon", timeout)?;
    if status != "200" {
        return None;
    }
    let info: DaemonInfo = serde_json::from_str(&body).ok()?;
    (info.name == DAEMON_NAME).then_some(info)
}

/// One raw HTTP/1.0 request with an empty body; returns (status code, body).
fn http(addr: SocketAddr, verb: &str, path: &str, timeout: Duration) -> Option<(String, String)> {
    let mut s = TcpStream::connect_timeout(&addr, timeout).ok()?;
    s.set_read_timeout(Some(timeout)).ok()?;
    s.set_write_timeout(Some(timeout)).ok()?;
    // HTTP/1.0: no chunked body, the server closes when done. The daemon only accepts
    // loopback Host names, whatever address it listens on.
    let req = format!("{verb} {path} HTTP/1.0\r\nHost: localhost\r\nContent-Length: 0\r\n\r\n");
    s.write_all(req.as_bytes()).ok()?;
    let mut buf = Vec::new();
    s.take(64 * 1024).read_to_end(&mut buf).ok()?;
    parse_reply(&buf)
}

fn parse_reply(buf: &[u8]) -> Option<(String, String)> {
    let text = std::str::from_utf8(buf).ok()?;
    let (head, body) = text.split_once("\r\n\r\n")?;
    let status = head.lines().next()?.split_whitespace().nth(1)?;
    Some((status.to_string(), body.to_string()))
}

/// What [`stop`] did.
#[derive(Debug, PartialEq, Eq)]
pub enum Stopped {
    /// No yamp daemon answered.
    NotRunning,
    /// The daemon with this pid was asked to stop and no longer answers.
    Stopped(u32),
}

/// Stops the daemon at `addr` (spec 007 T2): `POST /daemon/shutdown`, then waits until it
/// no longer answers.
pub fn stop(addr: SocketAddr) -> Result<Stopped> {
    let Some(info) = probe(addr, PROBE_TIMEOUT) else {
        return Ok(Stopped::NotRunning);
    };
    match http(addr, "POST", "/daemon/shutdown", PROBE_TIMEOUT) {
        Some((status, _)) if status == "200" => {}
        Some((status, body)) => bail!("the daemon refused to stop ({status}): {body}"),
        None => bail!("no reply from the daemon at {addr} to the shutdown request"),
    }
    let deadline = Instant::now() + STOP_TIMEOUT;
    while probe(addr, PROBE_TIMEOUT).is_some() {
        if Instant::now() >= deadline {
            bail!(
                "the daemon (pid {}) still answers at {addr} after {}s",
                info.pid,
                STOP_TIMEOUT.as_secs()
            );
        }
        std::thread::sleep(POLL_EVERY);
    }
    Ok(Stopped::Stopped(info.pid))
}

/// A daemon ready to talk to.
pub struct Daemon {
    pub info: DaemonInfo,
    /// The daemon is the child this process started (spec S9: the answering pid is our
    /// child's). Holding it keeps the daemon alive (spec 025).
    pub child: Option<OwnedChild>,
}

/// A daemon started by this process as `--daemon --child`. It shuts down when its stdin
/// pipe closes: on [`OwnedChild::release`], or by the OS when this process ends.
pub struct OwnedChild {
    child: Child,
    stdin: Option<ChildStdin>,
}

impl OwnedChild {
    pub fn pid(&self) -> u32 {
        self.child.id()
    }

    /// Closes the pipe, then waits up to `timeout` for the daemon to exit. `None`: still
    /// running (it is not killed).
    pub fn release(mut self, timeout: Duration) -> Option<ExitStatus> {
        drop(self.stdin.take());
        let deadline = Instant::now() + timeout;
        loop {
            match self.child.try_wait() {
                Ok(Some(status)) => return Some(status),
                Ok(None) if Instant::now() < deadline => std::thread::sleep(POLL_EVERY),
                _ => return None,
            }
        }
    }
}

/// Returns the daemon at `addr`, first starting `exe --daemon --child` if none answers.
/// The child's output is appended to `log`.
pub fn attach_or_start(addr: SocketAddr, exe: &Path, log: &Path) -> Result<Daemon> {
    if let Some(info) = probe(addr, PROBE_TIMEOUT) {
        return Ok(Daemon { info, child: None });
    }
    let mut child = spawn_daemon(exe, log, true)?;
    let pid = child.id();
    let deadline = Instant::now() + START_TIMEOUT;
    loop {
        if let Some(info) = probe(addr, PROBE_TIMEOUT) {
            // Lost the race to a concurrent `yamp`: dropping the pipe ends our child (it
            // is failing to bind anyway).
            let child = (info.pid == pid).then(|| OwnedChild {
                stdin: child.stdin.take(),
                child,
            });
            return Ok(Daemon { info, child });
        }
        if let Some(status) = child.try_wait()? {
            bail!(
                "the daemon exited during startup ({status})\n{}",
                log_tail(log)
            );
        }
        if Instant::now() >= deadline {
            bail!(
                "the daemon (pid {pid}) did not answer at {addr} within {}s\n{}",
                START_TIMEOUT.as_secs(),
                log_tail(log)
            );
        }
        std::thread::sleep(POLL_EVERY);
    }
}

/// Find the daemon or start one that survives this MCP session.
pub fn ensure_daemon(addr: SocketAddr, exe: &Path, log: &Path) -> Result<()> {
    if probe(addr, PROBE_TIMEOUT).is_some() {
        return Ok(());
    }
    if TcpStream::connect_timeout(&addr, PROBE_TIMEOUT).is_ok() {
        if probe(addr, PROBE_TIMEOUT).is_some() {
            return Ok(());
        }
        bail!("{addr} is in use but is not answering as a Yamp daemon");
    }

    let mut child = spawn_daemon(exe, log, false)?;
    let pid = child.id();
    let deadline = Instant::now() + START_TIMEOUT;
    loop {
        if probe(addr, PROBE_TIMEOUT).is_some() {
            // Reap the child if it exits while the adapter still runs, including a
            // losing process in a concurrent launch.
            std::thread::spawn(move || {
                let _ = child.wait();
            });
            return Ok(());
        }
        let exited = child.try_wait()?;
        if Instant::now() >= deadline {
            if let Some(status) = exited {
                bail!(
                    "the daemon exited during startup ({status})\n{}",
                    log_tail(log)
                );
            }
            std::thread::spawn(move || {
                let _ = child.wait();
            });
            bail!(
                "the daemon (pid {pid}) did not answer at {addr}\n{}",
                log_tail(log)
            );
        }
        std::thread::sleep(POLL_EVERY);
    }
}

/// Starts a daemon in its own process group, logging to `log`. TUI auto mode
/// owns the stdin pipe. The MCP daemon has no stdin and runs independently.
fn spawn_daemon(exe: &Path, log: &Path, watch_parent: bool) -> Result<Child> {
    #[cfg(unix)]
    use std::os::unix::process::CommandExt;
    #[cfg(windows)]
    use std::os::windows::process::CommandExt;
    if let Some(dir) = log.parent() {
        std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    }
    let out = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(log)
        .with_context(|| format!("opening {}", log.display()))?;
    let mut command = Command::new(exe);
    command.arg("--daemon");
    if watch_parent {
        command.arg("--child").stdin(Stdio::piped());
    } else {
        command.stdin(Stdio::null());
    }
    command.stdout(out.try_clone()?).stderr(out);
    #[cfg(unix)]
    command.process_group(0);
    #[cfg(windows)]
    command.creation_flags(
        0x0000_0200 // CREATE_NEW_PROCESS_GROUP
            | 0x0800_0000, // CREATE_NO_WINDOW
    );
    command
        .spawn()
        .with_context(|| format!("starting the daemon with {}", exe.display()))
}

/// The last lines of the log, for error messages.
fn log_tail(log: &Path) -> String {
    let text = std::fs::read_to_string(log).unwrap_or_default();
    let lines: Vec<&str> = text.lines().collect();
    let tail = lines[lines.len().saturating_sub(LOG_TAIL)..].join("\n");
    format!("log: {}\n{tail}", log.display())
}

#[cfg(test)]
mod tests {
    use std::net::TcpListener;

    use super::*;

    /// Serves one connection with `reply` (after reading the request), or never replies.
    fn server(reply: Option<&'static str>) -> SocketAddr {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap();
        std::thread::spawn(move || {
            let (mut s, _) = l.accept().unwrap();
            let mut buf = [0u8; 1024];
            let _ = s.read(&mut buf);
            match reply {
                Some(r) => {
                    let _ = s.write_all(r.as_bytes());
                }
                None => std::thread::sleep(Duration::from_secs(2)),
            }
        });
        addr
    }

    const T: Duration = Duration::from_millis(300);

    #[test]
    fn probe_detects_a_yamp_daemon() {
        let ok = "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\n\r\n\
                  {\"name\":\"yamp\",\"version\":\"0.1.0\",\"pid\":42}";
        let info = probe(server(Some(ok)), T).unwrap();
        assert_eq!((info.name.as_str(), info.pid), ("yamp", 42));
    }

    #[test]
    fn probe_rejects_anything_else() {
        let other = "HTTP/1.1 200 OK\r\n\r\n{\"name\":\"other\",\"version\":\"1\",\"pid\":1}";
        assert!(probe(server(Some(other)), T).is_none());
        let not_found =
            "HTTP/1.1 404 Not Found\r\n\r\n{\"name\":\"yamp\",\"version\":\"1\",\"pid\":1}";
        assert!(probe(server(Some(not_found)), T).is_none());
        assert!(probe(server(Some("garbage")), T).is_none());
        // Silent server: times out.
        let start = Instant::now();
        assert!(probe(server(None), T).is_none());
        assert!(start.elapsed() < Duration::from_secs(1));
        // Nothing listening.
        let free = TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap();
        assert!(probe(free, T).is_none());
    }

    /// A fake daemon: answers `GET /daemon` until it gets `POST /daemon/shutdown`
    /// (answered with `shutdown_reply`), then stops listening.
    fn fake_daemon(shutdown_reply: &'static str) -> SocketAddr {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap();
        std::thread::spawn(move || {
            for s in l.incoming() {
                let mut s = s.unwrap();
                let mut buf = [0u8; 1024];
                let n = s.read(&mut buf).unwrap();
                let req = String::from_utf8_lossy(&buf[..n]).to_string();
                if req.starts_with("POST /daemon/shutdown ") {
                    let _ = s.write_all(shutdown_reply.as_bytes());
                    if shutdown_reply.contains(" 200 ") {
                        return; // listener dropped: no longer answers
                    }
                } else {
                    let _ = s.write_all(
                        b"HTTP/1.1 200 OK\r\n\r\n{\"name\":\"yamp\",\"version\":\"1\",\"pid\":9}",
                    );
                }
            }
        });
        addr
    }

    #[test]
    fn stop_shuts_down_and_waits() {
        let addr = fake_daemon("HTTP/1.1 200 OK\r\n\r\n{}");
        assert_eq!(stop(addr).unwrap(), Stopped::Stopped(9));
        assert!(probe(addr, T).is_none());
    }

    #[test]
    fn stop_without_a_daemon_is_ok() {
        let free = TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap();
        assert_eq!(stop(free).unwrap(), Stopped::NotRunning);
    }

    #[test]
    fn stop_reports_a_refusal() {
        let addr = fake_daemon("HTTP/1.1 403 Forbidden\r\n\r\n{\"error\":\"no\"}");
        let err = stop(addr).unwrap_err().to_string();
        assert!(err.contains("403"), "{err}");
    }

    #[test]
    fn startup_failure_reports_the_log() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("sub/daemon.log");
        let free = TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap();
        // Both commands exit immediately without binding a socket.
        let failing_exe = if cfg!(windows) { "where.exe" } else { "false" };
        let err = attach_or_start(free, Path::new(failing_exe), &log)
            .err()
            .unwrap()
            .to_string();
        assert!(err.contains("exited during startup"), "{err}");
        assert!(err.contains("daemon.log"), "{err}");
        assert!(log.exists());
    }
}
