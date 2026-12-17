//! Running one provider operation: spawn, read JSON lines, wait, and stop the process
//! when the operation is dropped or times out (stdin close, grace period, kill).

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use serde::de::DeserializeOwned;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::{Child, ChildStdin, Command};
use tokio::sync::watch;

use crate::contract::{self, Line};
use crate::{Error, Progress};

/// One invocation of a provider.
pub(super) struct Op<'a> {
    /// The provider name, prefixed to every error message.
    pub name: &'a str,
    pub command: &'a OsStr,
    /// Config args, then the subcommand and its options.
    pub args: Vec<OsString>,
    pub provider_dir: &'a Path,
    pub timeout: Option<Duration>,
    /// Wait this long after closing stdin before killing the process.
    pub grace: Duration,
    pub progress: Option<&'a watch::Sender<Progress>>,
    /// A folder removed when the operation fails or is dropped (after the process is gone).
    pub work_dir: Option<PathBuf>,
}

/// Runs `op` and returns its `result`. On success the caller owns `work_dir` again.
pub(super) async fn run<R: DeserializeOwned>(op: Op<'_>) -> Result<R, Error> {
    let name = op.name;
    let fail = |msg: String| Error::Failed(format!("{name}: {msg}"));
    std::fs::create_dir_all(op.provider_dir)
        .map_err(|e| fail(format!("cannot create {}: {e}", op.provider_dir.display())))?;
    let mut command = Command::new(op.command);
    command
        .args(&op.args)
        .env(contract::ENV_PROTOCOL, contract::PROTOCOL.to_string())
        .env(contract::ENV_PROVIDER_DIR, op.provider_dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(unix)]
    command.process_group(0);
    #[cfg(windows)]
    {
        /// `CREATE_NO_WINDOW`: a console child of the detached daemon must not open a window.
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = command.spawn().map_err(|e| {
        fail(format!(
            "cannot run {}: {e}",
            Path::new(op.command).display()
        ))
    })?;
    #[cfg(windows)]
    let job = child
        .raw_handle()
        .map(super::job::Job::assign)
        .and_then(|r| {
            r.map_err(|e| {
                tracing::warn!(
                    provider = name,
                    "no job object, a kill stops only the process: {e}"
                )
            })
            .ok()
        });
    let stdout = child.stdout.take().expect("piped stdout");
    let stderr = child.stderr.take().expect("piped stderr");
    let mut guard = Running {
        stdin: child.stdin.take(),
        child: Some(child),
        grace: op.grace,
        work_dir: op.work_dir,
        #[cfg(windows)]
        job,
    };

    let progress = op.progress;
    let read_stdout = async {
        let (mut result, mut error) = (None, None);
        let mut lines = BufReader::new(stdout).split(b'\n');
        while let Ok(Some(raw)) = lines.next_segment().await {
            let text = String::from_utf8_lossy(&raw);
            match Line::<R>::parse(&text) {
                Some(Line::Result(r)) => result = Some(r),
                Some(Line::Progress(p)) => {
                    if let Some(tx) = progress {
                        tx.send_replace(p.into());
                    }
                }
                Some(Line::Error { message }) => error = Some(message),
                None if text.trim().is_empty() => {}
                None => {
                    tracing::debug!(provider = name, line = %text.trim(), "ignored stdout line")
                }
            }
        }
        (result, error)
    };
    let read_stderr = async {
        let mut last = None;
        let mut lines = BufReader::new(stderr).split(b'\n');
        while let Ok(Some(raw)) = lines.next_segment().await {
            let text = String::from_utf8_lossy(&raw);
            let text = text.trim();
            if !text.is_empty() {
                tracing::debug!(provider = name, "{text}");
                last = Some(text.to_string());
            }
        }
        last
    };
    let finish = async {
        let ((result, error), last_stderr) = tokio::join!(read_stdout, read_stderr);
        let child = guard.child.as_mut().expect("child until finished");
        let status = child.wait().await;
        (result, error, last_stderr, status)
    };
    let (result, error, last_stderr, status) = match op.timeout {
        Some(limit) => tokio::time::timeout(limit, finish)
            .await
            .map_err(|_| fail(format!("timed out after {}s", limit.as_secs_f32())))?,
        None => finish.await,
    };
    // The process has exited: nothing left to stop.
    guard.child = None;
    guard.stdin = None;
    let status = status.map_err(|e| fail(e.to_string()))?;

    if let Some(message) = error {
        return Err(fail(message));
    }
    if !status.success() {
        return Err(fail(match (last_stderr, status.code()) {
            (Some(line), _) => line,
            (None, Some(code)) => format!("exited with code {code}"),
            (None, None) => format!("exited with {status}"),
        }));
    }
    let result = result.ok_or_else(|| fail("exited without a result".into()))?;
    guard.work_dir = None;
    Ok(result)
}

impl From<contract::Progress> for Progress {
    fn from(p: contract::Progress) -> Self {
        Self {
            percent: p
                .percent
                .filter(|v| v.is_finite())
                .map(|v| v.clamp(0.0, 100.0)),
            downloaded_bytes: p.downloaded_bytes,
            total_bytes: p.total_bytes,
            speed_bps: p.speed_bps,
            eta_secs: p.eta_secs,
        }
    }
}

/// A started process. Dropped while `child` is still set (cancel, timeout), it closes
/// stdin, waits `grace`, then kills the process (its whole group on Unix, its job on
/// Windows) and removes `work_dir`.
struct Running {
    child: Option<Child>,
    stdin: Option<ChildStdin>,
    grace: Duration,
    work_dir: Option<PathBuf>,
    /// The process's job (spec 044 E10). Dropping it, however the operation ends, kills
    /// whatever the provider left running.
    #[cfg(windows)]
    job: Option<super::job::Job>,
}

impl Drop for Running {
    fn drop(&mut self) {
        let Some(mut child) = self.child.take() else {
            if let Some(dir) = self.work_dir.take() {
                crate::workdir::remove(&dir);
            }
            return;
        };
        drop(self.stdin.take()); // EOF: the provider's signal to abort
        let mut kill = KillGroup {
            pid: child.id(),
            work_dir: self.work_dir.take(),
            #[cfg(windows)]
            job: self.job.take(),
        };
        let grace = self.grace;
        let stop = async move {
            if tokio::time::timeout(grace, child.wait()).await.is_ok() {
                kill.pid = None; // exited by itself (on Windows the job still goes)
            } else {
                kill.kill_group();
                let _ = child.kill().await;
            }
            drop(kill);
        };
        // If the task can't run (no runtime, shutdown), dropping `stop` drops `child`
        // (`kill_on_drop`) and `kill`, which kills the group and removes the folder.
        match tokio::runtime::Handle::try_current() {
            Ok(handle) => {
                handle.spawn(stop);
            }
            Err(_) => drop(stop),
        }
    }
}

/// Kills the process group `pid` (Unix) unless cleared, or the job (Windows), then
/// removes `work_dir`.
struct KillGroup {
    pid: Option<u32>,
    work_dir: Option<PathBuf>,
    #[cfg(windows)]
    job: Option<super::job::Job>,
}

impl KillGroup {
    fn kill_group(&mut self) {
        #[cfg(unix)]
        if let Some(pid) = self.pid.take() {
            // No safe killpg in std; `kill -- -PGID` signals the whole group.
            let _ = std::process::Command::new("kill")
                .args(["-s", "KILL", "--", &format!("-{pid}")])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
        #[cfg(windows)]
        if let Some(job) = self.job.take() {
            job.kill();
        }
        // Without a job (Windows) only the process itself is killed, by the caller or
        // `kill_on_drop`.
        self.pid = None;
    }
}

impl Drop for KillGroup {
    fn drop(&mut self) {
        self.kill_group();
        if let Some(dir) = self.work_dir.take() {
            crate::workdir::remove(&dir);
        }
    }
}
