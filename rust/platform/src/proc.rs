//! Running commands (apps/server/src/platform/Proc.ts; docs/plan/06-server.md, Proc): to their end, with a timeout,
//! a cap on what is kept of their output, and their whole process tree stopped when the time is up or the caller stops
//! waiting ([`Running`]). Agents do not run through this: they run under ia-shim and outlive the server.
//!
//! Each command leads a process group of its own, so what it starts (a shell's children, git's helpers) goes with it.
//! What it inherits is the server's environment with [`RunOptions::env`] applied; what the server starts for agents and
//! projects passes [`crate::config::ServerConfig::agent_env`] there.

use std::path::PathBuf;
use std::process::{ExitStatus, Stdio};
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::process::{Child, ChildStderr, ChildStdin, ChildStdout, Command};

/// `bash -c WATCHDOG <name> <command> <args…>` runs the command with its stdin taken from the server's pipe: when that
/// closes (the server is gone), its process group (spawn it as a group's leader) dies. SSH links' tunnels, tailcat's
/// shares.
pub const WATCHDOG: &str =
    r#"exec 3<&0 </dev/null; (read -r _ <&3; kill -KILL 0) & exec 3<&-; exec "$@""#;

/// What is kept of a command's output, per stream.
pub const MAX_OUTPUT: usize = 16 * 1024 * 1024;

/// How long a command may run unless told otherwise.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(60);

/// A command could not be started, or did not end within its time (`ProcFailed`).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{command}: {reason}")]
pub struct ProcFailed {
    /// The command and its arguments, at most 200 characters.
    pub command: String,
    pub reason: String,
}

/// How a command ended. A non-zero exit is a result, not a failure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcResult {
    /// Its exit code; 128 + the signal for one a signal ended, as a shell reports it.
    pub code: i32,
    pub stdout: String,
    pub stderr: String,
}

#[derive(Debug, Clone, Default)]
pub struct RunOptions {
    pub cwd: Option<PathBuf>,
    /// Default [`DEFAULT_TIMEOUT`].
    pub timeout: Option<Duration>,
    /// Over the server's environment: a value sets a variable, None removes it.
    pub env: Vec<(String, Option<String>)>,
    /// Written to the command's stdin, which is then closed; without it stdin is empty.
    pub stdin: Option<String>,
}

/// Effect's `Duration.format`: `1m`, `20s`, `1s 500ms`.
pub fn format_duration(d: Duration) -> String {
    if d.is_zero() {
        return "0".into();
    }
    let total_ms = d.as_millis();
    let nanos = d.subsec_nanos() % 1_000_000;
    let parts = [
        (total_ms / 86_400_000, "d"),
        (total_ms / 3_600_000 % 24, "h"),
        (total_ms / 60_000 % 60, "m"),
        (total_ms / 1000 % 60, "s"),
        (total_ms % 1000, "ms"),
        (u128::from(nanos), "ns"),
    ];
    parts
        .iter()
        .filter(|(n, _)| *n != 0)
        .map(|(n, unit)| format!("{n}{unit}"))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Write `text` to `path` as an executable (mode 755) that can be run straight away. Written by this process, the file
/// would be open for writing in each child another thread forks meanwhile, until that child execs, and running the
/// file then fails with "Text file busy" (ETXTBSY): a short-lived `sh` writes it instead, so no fork of this process
/// ever holds it open. The fake programs tests write and run; gh's shim.
pub fn write_executable(
    path: impl AsRef<std::path::Path>,
    text: impl AsRef<[u8]>,
) -> std::io::Result<()> {
    use std::io::Write;
    let path = path.as_ref();
    let mut child = std::process::Command::new("/bin/sh")
        .args(["-c", r#"cat > "$0" && chmod 755 "$0""#])
        .arg(path)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(text.as_ref())?;
    }
    let out = child.wait_with_output()?;
    if out.status.success() {
        Ok(())
    } else {
        Err(std::io::Error::other(format!(
            "couldn't write {}: {}",
            path.display(),
            String::from_utf8_lossy(&out.stderr).trim()
        )))
    }
}

/// How long a command has after SIGTERM to end, with all it started, before it's killed.
pub const STOP_GRACE: Duration = Duration::from_secs(3);

/// Signals the process group `pgid`: whether it's still there (a group that is gone gives ESRCH). With signal 0, only
/// looks.
fn signal_group(pgid: i32, signal: i32) -> bool {
    // SAFETY: kill(2) with a negative pid signals the group, and touches no memory of ours.
    unsafe { libc::kill(-pgid, signal) == 0 }
}

/// Waits for `child` and everything else in its group to go: whether they did within [`STOP_GRACE`].
async fn gone(child: &mut Child, pgid: i32) -> bool {
    tokio::time::timeout(STOP_GRACE, async {
        let _ = child.wait().await;
        // What it started isn't this process's to wait for, so it's looked for.
        while signal_group(pgid, 0) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .is_ok()
}

/// A command that leads a process group of its own, until [`Running::ended`]. Stopped before that, the whole group is
/// sent SIGTERM (on which git removes its lock files, which SIGKILL would leave to fail every later command in the
/// worktree), and SIGKILL if any of it is left after [`STOP_GRACE`]: a hook or a push's helper that ran on would change
/// things after its failure was reported. [`Running::stop`] waits for that, for a command whose time is up; dropped
/// (its caller stopped waiting), the same happens in the background.
pub struct Running {
    pub stdin: Option<ChildStdin>,
    pub stdout: Option<ChildStdout>,
    pub stderr: Option<ChildStderr>,
    /// None once it has ended or is being stopped.
    child: Option<Child>,
    pgid: i32,
}

impl Running {
    pub fn spawn(command: &mut Command) -> std::io::Result<Running> {
        let mut child = command.process_group(0).spawn()?;
        let pgid = child
            .id()
            .and_then(|id| i32::try_from(id).ok())
            .ok_or_else(|| std::io::Error::other("the process has no id"))?;
        Ok(Running {
            stdin: child.stdin.take(),
            stdout: child.stdout.take(),
            stderr: child.stderr.take(),
            child: Some(child),
            pgid,
        })
    }

    /// Waits for the command itself to exit.
    pub async fn wait(&mut self) -> std::io::Result<ExitStatus> {
        match self.child.as_mut() {
            Some(child) => child.wait().await,
            None => Err(std::io::Error::other("the process was stopped")),
        }
    }

    /// It ended by itself: what it left running was started to outlive it, and is left alone.
    pub fn ended(mut self) {
        self.child = None;
    }

    /// Stops it with everything it started, and waits until they have gone. Goes on if the caller stops waiting.
    pub async fn stop(mut self) {
        if let Some(stopping) = self.stopping() {
            let _ = stopping.await;
        }
    }

    fn stopping(&mut self) -> Option<tokio::task::JoinHandle<()>> {
        let mut child = self.child.take()?;
        let pgid = self.pgid;
        signal_group(pgid, libc::SIGTERM);
        match tokio::runtime::Handle::try_current() {
            Ok(rt) => Some(rt.spawn(async move {
                if !gone(&mut child, pgid).await {
                    signal_group(pgid, libc::SIGKILL);
                    gone(&mut child, pgid).await;
                }
            })),
            // No runtime to wait in (it is shutting down): killed now.
            Err(_) => {
                signal_group(pgid, libc::SIGKILL);
                None
            }
        }
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        self.stopping();
    }
}

/// Reads a stream to its end, keeping its first `MAX_OUTPUT` bytes.
async fn collect(mut stream: impl AsyncRead + Unpin) -> Vec<u8> {
    let mut kept = Vec::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        match stream.read(&mut buf).await {
            Ok(0) | Err(_) => return kept,
            Ok(n) => {
                let room = MAX_OUTPUT.saturating_sub(kept.len());
                kept.extend_from_slice(&buf[..n.min(room)]);
            }
        }
    }
}

/// Runs commands.
#[derive(Debug, Clone, Default)]
pub struct Proc;

impl Proc {
    pub fn new() -> Proc {
        Proc
    }

    /// Runs `command` with `args` to its end and keeps its output (up to [`MAX_OUTPUT`] each). Fails if it can't
    /// start, or doesn't end within its time (once its process group is stopped). Dropping the future stops it too.
    pub async fn run(
        &self,
        command: &str,
        args: &[&str],
        options: RunOptions,
    ) -> Result<ProcResult, ProcFailed> {
        let name: String = std::iter::once(command)
            .chain(args.iter().copied())
            .collect::<Vec<_>>()
            .join(" ")
            .chars()
            .take(200)
            .collect();
        let fail = |reason: String| ProcFailed {
            command: name.clone(),
            reason,
        };
        let timeout = options.timeout.unwrap_or(DEFAULT_TIMEOUT);
        let mut cmd = Command::new(command);
        cmd.args(args)
            .stdin(if options.stdin.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if let Some(cwd) = &options.cwd {
            cmd.current_dir(cwd);
        }
        for (k, v) in &options.env {
            match v {
                Some(v) => cmd.env(k, v),
                None => cmd.env_remove(k),
            };
        }
        let mut running = Running::spawn(&mut cmd).map_err(|e| fail(e.to_string()))?;
        let stdin = running.stdin.take();
        let input = options.stdin.clone();
        let stdout = running.stdout.take();
        let stderr = running.stderr.take();
        let finished = async {
            let write = async {
                if let (Some(mut pipe), Some(text)) = (stdin, input) {
                    // A command that doesn't read all of it closes the pipe: that's its business.
                    let _ = pipe.write_all(text.as_bytes()).await;
                }
            };
            let out = async {
                match stdout {
                    Some(s) => collect(s).await,
                    None => vec![],
                }
            };
            let err = async {
                match stderr {
                    Some(s) => collect(s).await,
                    None => vec![],
                }
            };
            let ((), out, err, status) = tokio::join!(write, out, err, running.wait());
            (out, err, status)
        };
        let done = tokio::time::timeout(timeout, finished).await;
        let Ok((out, err, status)) = done else {
            running.stop().await;
            return Err(fail(format!(
                "timed out after {}",
                format_duration(timeout)
            )));
        };
        running.ended();
        let status = status.map_err(|e| fail(e.to_string()))?;
        use std::os::unix::process::ExitStatusExt;
        let code = status
            .code()
            .or_else(|| status.signal().map(|s| 128 + s))
            .unwrap_or(-1);
        Ok(ProcResult {
            code,
            stdout: String::from_utf8_lossy(&out).into_owned(),
            stderr: String::from_utf8_lossy(&err).into_owned(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sh(script: &str) -> Vec<&str> {
        vec!["-c", script]
    }

    /// Written while other threads fork and exec, each script runs at once: no "Text file busy".
    #[test]
    fn an_executable_written_runs_straight_away_while_other_threads_fork() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let forks: Vec<_> = (0..4)
            .map(|_| {
                let stop = stop.clone();
                std::thread::spawn(move || {
                    while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                        let _ = std::process::Command::new("true").status();
                    }
                })
            })
            .collect();
        for i in 0..200 {
            let p = dir.path().join(format!("s{i}"));
            write_executable(&p, format!("#!/bin/sh\necho {i}\n")).unwrap();
            let out = std::process::Command::new(&p).output().unwrap();
            assert_eq!(String::from_utf8_lossy(&out.stdout), format!("{i}\n"));
        }
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        for f in forks {
            f.join().unwrap();
        }
        let mode = std::fs::metadata(dir.path().join("s0"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o755);
        assert!(write_executable(dir.path().join("no/such/dir/s"), "x").is_err());
    }

    #[tokio::test]
    async fn keeps_output_and_a_non_zero_exit_is_a_result() {
        let proc = Proc::new();
        let out = proc
            .run(
                "sh",
                &sh("cat; echo out; echo err >&2; exit 3"),
                RunOptions {
                    stdin: Some("in\n".into()),
                    env: vec![("HOME".into(), None)],
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        assert_eq!(
            out,
            ProcResult {
                code: 3,
                stdout: "in\nout\n".into(),
                stderr: "err\n".into()
            }
        );
        let env = proc
            .run(
                "sh",
                &sh("echo \"$A:${HOME-unset}\"; pwd"),
                RunOptions {
                    env: vec![("A".into(), Some("a".into())), ("HOME".into(), None)],
                    cwd: Some("/".into()),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        assert_eq!(env.stdout, "a:unset\n/\n");
    }

    #[tokio::test]
    async fn a_command_that_cannot_start_fails() {
        let failed = Proc::new()
            .run("/nonexistent/program", &["x"], RunOptions::default())
            .await
            .unwrap_err();
        assert_eq!(failed.command, "/nonexistent/program x");
    }

    #[tokio::test]
    async fn output_past_the_cap_is_dropped() {
        let out = Proc::new()
            .run(
                "head",
                &["-c", &(MAX_OUTPUT + 1000).to_string(), "/dev/zero"],
                RunOptions::default(),
            )
            .await
            .unwrap();
        assert_eq!(out.stdout.len(), MAX_OUTPUT);
    }

    #[tokio::test]
    async fn the_time_up_kills_the_whole_tree() {
        let dir = tempfile::tempdir().unwrap();
        let fifo = dir.path().join("fifo");
        let made = std::process::Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .unwrap();
        assert!(made.success());
        // A grandchild holds the fifo open for writing: it is closed (and the reader sees its end) only when the
        // grandchild dies.
        let reader = {
            let fifo = fifo.clone();
            std::thread::spawn(move || std::fs::read(fifo).unwrap())
        };
        let script = format!("sleep 1000 > '{}' & wait", fifo.display());
        let failed = Proc::new()
            .run(
                "sh",
                &sh(&script),
                RunOptions {
                    timeout: Some(Duration::from_millis(300)),
                    ..Default::default()
                },
            )
            .await
            .unwrap_err();
        assert_eq!(failed.reason, "timed out after 300ms");
        let ended = tokio::task::spawn_blocking(move || reader.join().unwrap());
        tokio::time::timeout(Duration::from_secs(20), ended)
            .await
            .expect("the grandchild was killed")
            .unwrap();
    }

    #[tokio::test]
    async fn the_time_up_is_told_once_the_command_has_gone() {
        let dir = tempfile::tempdir().unwrap();
        let finished = dir.path().join("finished");
        let script = format!(
            "trap 'sleep 0.2; echo > {}; exit 0' TERM; sleep 1000 & wait",
            finished.display()
        );
        Proc::new()
            .run(
                "sh",
                &sh(&script),
                RunOptions {
                    timeout: Some(Duration::from_secs(1)),
                    ..Default::default()
                },
            )
            .await
            .unwrap_err();
        assert!(finished.exists());
    }

    #[test]
    fn durations_read_as_effects() {
        assert_eq!(format_duration(Duration::from_secs(60)), "1m");
        assert_eq!(format_duration(Duration::from_secs(20)), "20s");
        assert_eq!(format_duration(Duration::from_millis(1500)), "1s 500ms");
        assert_eq!(format_duration(Duration::from_secs(90_061)), "1d 1h 1m 1s");
        assert_eq!(format_duration(Duration::ZERO), "0");
    }
}
