//! Spec 025: `yamp --daemon --child` stops when its stdin pipe closes; a plain
//! `yamp --daemon` does not.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::Path;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

/// Generous: shutdown waits up to 2 s for the player and 1 s for connections.
const EXIT_TIMEOUT: Duration = Duration::from_secs(10);
const START_TIMEOUT: Duration = Duration::from_secs(20);

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

/// Starts `yamp --daemon [extra]` with an isolated home/config, stdin piped.
fn start(dir: &Path, port: u16, extra: &[&str]) -> Child {
    let (config, data, state, music) = (
        dir.join("config"),
        dir.join("data"),
        dir.join("state"),
        dir.join("Music"),
    );
    for d in [&config, &data, &state, &music] {
        std::fs::create_dir_all(d).unwrap();
    }
    std::fs::create_dir_all(config.join("yamp")).unwrap();
    // TOML literal strings: Windows backslashes stay as they are.
    let toml = format!(
        "library_path = '{}'\nport = {port}\ndb_path = '{}'\n\
         [providers.ytdlp]\nbinary = 'path'\n",
        music.display(),
        data.join("library.db").display(),
    );
    std::fs::write(config.join("yamp/config.toml"), toml).unwrap();
    Command::new(env!("CARGO_BIN_EXE_yamp"))
        .arg("--daemon")
        .args(extra)
        .env("HOME", dir)
        .env("XDG_CONFIG_HOME", &config)
        .env("XDG_DATA_HOME", &data)
        .env("XDG_STATE_HOME", &state)
        .env("USERPROFILE", dir)
        .env("APPDATA", &config)
        .env("LOCALAPPDATA", &data)
        .env("RUST_LOG", "warn")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap()
}

/// One raw HTTP/1.0 request; `Some(status line)` if the daemon answered.
fn request(addr: SocketAddr, verb: &str, path: &str) -> Option<String> {
    let mut s = TcpStream::connect_timeout(&addr, Duration::from_millis(300)).ok()?;
    s.set_read_timeout(Some(Duration::from_secs(2))).ok()?;
    let req = format!("{verb} {path} HTTP/1.0\r\nHost: localhost\r\nContent-Length: 0\r\n\r\n");
    s.write_all(req.as_bytes()).ok()?;
    let mut buf = String::new();
    s.read_to_string(&mut buf).ok()?;
    buf.lines().next().map(str::to_string)
}

fn wait_until_up(child: &mut Child, addr: SocketAddr) {
    let deadline = Instant::now() + START_TIMEOUT;
    while request(addr, "GET", "/daemon").is_none() {
        assert!(
            child.try_wait().unwrap().is_none(),
            "daemon exited at startup"
        );
        assert!(Instant::now() < deadline, "daemon did not answer");
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn wait_exit(child: &mut Child, timeout: Duration) -> Option<ExitStatus> {
    let deadline = Instant::now() + timeout;
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            return Some(status);
        }
        if Instant::now() >= deadline {
            return None;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn child_daemon_stops_when_its_stdin_closes() {
    let dir = tempfile::tempdir().unwrap();
    let port = free_port();
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    let mut child = start(dir.path(), port, &["--child"]);
    wait_until_up(&mut child, addr);

    drop(child.stdin.take());
    let status = wait_exit(&mut child, EXIT_TIMEOUT);
    if status.is_none() {
        let _ = child.kill();
    }
    assert!(status.expect("daemon still running").success());
    assert!(request(addr, "GET", "/daemon").is_none());
}

#[test]
fn plain_daemon_ignores_stdin_closing() {
    let dir = tempfile::tempdir().unwrap();
    let port = free_port();
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    let mut child = start(dir.path(), port, &[]);
    wait_until_up(&mut child, addr);

    drop(child.stdin.take());
    let early = wait_exit(&mut child, Duration::from_millis(1500));
    if early.is_some() {
        panic!("daemon exited when stdin closed: {early:?}");
    }
    assert!(request(addr, "GET", "/daemon").is_some());

    let reply = request(addr, "POST", "/daemon/shutdown");
    let status = wait_exit(&mut child, EXIT_TIMEOUT);
    if status.is_none() {
        let _ = child.kill();
    }
    assert!(reply.is_some_and(|l| l.contains("200")), "shutdown refused");
    assert!(status.expect("daemon still running").success());
}
