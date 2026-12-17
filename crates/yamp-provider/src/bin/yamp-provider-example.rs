//! `yamp-provider-example`: the reference external provider (spec 044, `docs/providers.md`).
//!
//! A "local folder" provider: `search` matches file names under a folder, `download`
//! copies the file into the work dir, `update` does nothing. Ids are paths relative to
//! that folder, with `/` separators.
//!
//! Usage: `yamp-provider-example [--dir <folder>] [hooks] <subcommand> ...`. The folder
//! comes from `--dir` (set it through `args` in the yamp config) or `$YAMP_EXAMPLE_DIR`.
//!
//! Test hooks (used by yamp's runner tests, not needed by real providers):
//! - `--delay-ms N`: sleep this long after each copied chunk (64 KiB).
//! - `--fault F`: `error` (error line), `exit` (stderr line, exit code 3), `noresult`
//!   (exit 0 without a result), `hang` (sleep forever, ignoring stdin), `garbage` (a
//!   non-JSON line first), `protocol` (`info` reports protocol 2), `outside` (`download`
//!   returns a path outside the work dir), `grandchild` (start a `heartbeat` copy of
//!   itself, then hang), `heartbeat` (write a growing counter to
//!   `$YAMP_PROVIDER_DIR/heartbeat` every 20 ms, for at most 30 s).

use std::fs::File;
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use yamp_provider::contract::{
    DownloadResult, InfoResult, Line, Meta, PROTOCOL, Progress, SearchResult, Track, UpdateResult,
};

const DIR_ENV: &str = "YAMP_EXAMPLE_DIR";
const CHUNK: usize = 64 * 1024;

/// Set when stdin closes: yamp's signal to abort.
static ABORT: AtomicBool = AtomicBool::new(false);

/// The options before the subcommand.
#[derive(Default)]
struct Global {
    dir: Option<PathBuf>,
    fault: String,
    delay: Option<Duration>,
}

fn main() -> ExitCode {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let mut g = Global::default();
    while args.first().is_some_and(|a| a.starts_with("--")) && args.len() >= 2 {
        let value = args.remove(1);
        match args.remove(0).as_str() {
            "--dir" => g.dir = Some(value.into()),
            "--fault" => g.fault = value,
            "--delay-ms" => g.delay = value.parse().ok().map(Duration::from_millis),
            other => return fail(&format!("unknown option: {other}")),
        }
    }
    let fault = g.fault.as_str();
    match fault {
        "error" => return fail("simulated failure"),
        "exit" => {
            eprintln!("example: simulated crash");
            return ExitCode::from(3);
        }
        "noresult" => return ExitCode::SUCCESS,
        "hang" => loop {
            std::thread::sleep(Duration::from_secs(3600));
        },
        "grandchild" => {
            let started = std::env::current_exe().and_then(|exe| {
                std::process::Command::new(exe)
                    .args(["--fault", "heartbeat"])
                    .stdin(std::process::Stdio::null())
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .spawn()
            });
            if let Err(e) = started {
                return fail(&format!("cannot start the grandchild: {e}"));
            }
            loop {
                std::thread::sleep(Duration::from_secs(3600));
            }
        }
        "heartbeat" => {
            let Some(dir) = std::env::var_os("YAMP_PROVIDER_DIR") else {
                return fail("no YAMP_PROVIDER_DIR");
            };
            let beat = Path::new(&dir).join("heartbeat");
            for n in 0..1500u32 {
                let _ = std::fs::write(&beat, n.to_string());
                std::thread::sleep(Duration::from_millis(20));
            }
            return ExitCode::SUCCESS;
        }
        "garbage" => println!("this is not json"),
        _ => {}
    }
    let result = match args.first().map(String::as_str) {
        Some("info") => info(&g),
        Some("search") => search(&g, &args[1..]),
        Some("download") => download(&g, &args[1..]),
        Some("update") => update(),
        other => Err(format!("unknown subcommand: {other:?}")),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => fail(&message),
    }
}

fn fail(message: &str) -> ExitCode {
    Line::<()>::Error {
        message: message.to_string(),
    }
    .print();
    ExitCode::FAILURE
}

/// The folder to serve, if it is set and exists.
fn root(g: &Global) -> Result<PathBuf, String> {
    let dir = match &g.dir {
        Some(dir) => dir.clone(),
        None => std::env::var_os(DIR_ENV)
            .map(PathBuf::from)
            .ok_or_else(|| format!("no folder: pass --dir or set {DIR_ENV}"))?,
    };
    if dir.is_dir() {
        Ok(dir)
    } else {
        Err(format!("{DIR_ENV} is not a folder: {}", dir.display()))
    }
}

fn info(g: &Global) -> Result<(), String> {
    let root = root(g);
    Line::Result(InfoResult {
        protocol: if g.fault == "protocol" { 2 } else { PROTOCOL },
        version: Some(env!("CARGO_PKG_VERSION").to_string()),
        available: root.is_ok(),
        message: root.err(),
    })
    .print();
    Ok(())
}

/// Splits `[options] -- positional` into the option list and the positional argument.
fn split_args(args: &[String]) -> Result<(&[String], &str), String> {
    let sep = args
        .iter()
        .position(|a| a == "--")
        .ok_or("missing `--` before the argument")?;
    match &args[sep + 1..] {
        [one] => Ok((&args[..sep], one)),
        _ => Err("expected exactly one argument after `--`".into()),
    }
}

fn option<'a>(options: &'a [String], name: &str) -> Result<&'a str, String> {
    options
        .iter()
        .position(|a| a == name)
        .and_then(|i| options.get(i + 1))
        .map(String::as_str)
        .ok_or_else(|| format!("missing {name}"))
}

fn search(g: &Global, args: &[String]) -> Result<(), String> {
    let (options, query) = split_args(args)?;
    let limit: usize = option(options, "--limit")?
        .parse()
        .map_err(|_| "bad --limit".to_string())?;
    let root = root(g)?;
    let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    let mut files = Vec::new();
    walk(&root, &mut files);
    files.sort();
    let tracks = files
        .iter()
        .filter_map(|path| {
            let rel = path.strip_prefix(&root).ok()?;
            let name = rel.file_name()?.to_string_lossy().to_lowercase();
            words
                .iter()
                .all(|w| name.contains(w))
                .then(|| track(rel, path))
        })
        .take(limit)
        .collect();
    Line::Result(SearchResult { tracks }).print();
    Ok(())
}

/// All files under `dir`, skipping hidden entries.
fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        if entry.file_name().to_string_lossy().starts_with('.') {
            continue;
        }
        let path = entry.path();
        if path.is_dir() {
            walk(&path, out);
        } else {
            out.push(path);
        }
    }
}

/// `Artist - Title.ext` → artist + title; anything else → title only.
fn title_artist(path: &Path) -> (String, Option<String>) {
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    match stem.split_once(" - ") {
        Some((artist, title)) => (title.trim().to_string(), Some(artist.trim().to_string())),
        None => (stem, None),
    }
}

fn track(rel: &Path, path: &Path) -> Track {
    let (title, artist) = title_artist(rel);
    let id = rel
        .components()
        .map(|c| c.as_os_str().to_string_lossy())
        .collect::<Vec<_>>()
        .join("/");
    Track {
        id,
        title,
        artist,
        duration_ms: None,
        url: Some(format!("file://{}", path.display())),
    }
}

fn download(g: &Global, args: &[String]) -> Result<(), String> {
    let (options, id) = split_args(args)?;
    let work_dir = PathBuf::from(option(options, "--work-dir")?);
    let root = root(g)?;
    // Only plain relative paths: no `..`, no absolute paths.
    let rel = Path::new(id);
    if id.is_empty() || !rel.components().all(|c| matches!(c, Component::Normal(_))) {
        return Err(format!("bad id: {id}"));
    }
    let source = root.join(rel);
    let name = source.file_name().ok_or("bad id")?;
    let target = work_dir.join(name);
    watch_stdin();
    copy(&source, &target, g.delay).map_err(|e| format!("{}: {e}", source.display()))?;
    let (title, artist) = title_artist(rel);
    Line::Result(DownloadResult {
        path: if g.fault == "outside" { source } else { target },
        meta: Some(Meta {
            title,
            artist,
            album: None,
            year: None,
        }),
    })
    .print();
    Ok(())
}

/// Copies in chunks, printing progress and stopping when stdin closes.
fn copy(source: &Path, target: &Path, delay: Option<Duration>) -> std::io::Result<()> {
    let mut input = File::open(source)?;
    let total = input.metadata()?.len();
    let mut output = File::create(target)?;
    let mut buf = vec![0; CHUNK];
    let mut done = 0u64;
    loop {
        if ABORT.load(Ordering::Relaxed) {
            return Err(std::io::Error::other("cancelled"));
        }
        let n = input.read(&mut buf)?;
        if n == 0 {
            break;
        }
        output.write_all(&buf[..n])?;
        done += n as u64;
        Line::<()>::Progress(Progress {
            percent: (total > 0).then(|| (done as f64 * 100.0 / total as f64) as f32),
            downloaded_bytes: Some(done),
            total_bytes: Some(total),
            ..Progress::default()
        })
        .print();
        if let Some(delay) = delay {
            std::thread::sleep(delay);
        }
    }
    output.flush()
}

/// Sets [`ABORT`] when stdin reaches EOF (yamp closes it to cancel).
fn watch_stdin() {
    std::thread::spawn(|| {
        let mut buf = [0u8; 256];
        let mut stdin = std::io::stdin();
        while matches!(stdin.read(&mut buf), Ok(n) if n > 0) {}
        ABORT.store(true, Ordering::Relaxed);
    });
}

fn update() -> Result<(), String> {
    Line::Result(UpdateResult {
        updated: false,
        version: Some(env!("CARGO_PKG_VERSION").to_string()),
    })
    .print();
    Ok(())
}
