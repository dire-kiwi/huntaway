//! One headless Chrome for this host's tasks (apps/server/src/browser/chrome.ts): a child of the server, spoken to over
//! `--remote-debugging-pipe` (commands on its fd 3, answers and events on its fd 4, each message ended by a NUL), so no
//! port is opened that another program could reach. The same program, flags and profile folder as the TypeScript
//! host's, so either host's Chrome opens the other's profile. [`ChromeProcess::shutdown`] asks Chrome to close (so its
//! profile is written out), then kills it.

use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::{mpsc, watch};

use super::cdp::Cdp;

/// How Chrome is started: the program, its profile folder, whether it keeps its sandbox, and the host's SOCKS proxy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChromeLaunch {
    pub executable: PathBuf,
    pub profile_dir: PathBuf,
    pub sandbox: bool,
    /// HE-67: `socks5://host:port`, or None.
    pub proxy: Option<String>,
}

/// `chromeArgs`: the flags, in the TypeScript's order.
pub fn chrome_args(launch: &ChromeLaunch) -> Vec<String> {
    let mut args: Vec<String> = ["--headless", "--remote-debugging-pipe"]
        .map(str::to_owned)
        .to_vec();
    args.push(format!("--user-data-dir={}", launch.profile_dir.display()));
    args.extend(
        [
            "--no-first-run",
            "--no-default-browser-check",
            "--disable-background-networking",
            "--disable-features=Translate,MediaRouter,OptimizationHints",
            // Software compositing is cheaper on a server and still draws WebGL (SwiftShader).
            "--disable-gpu",
            // Every task's page draws and runs its timers as if in front: one in the background gives a viewer no
            // frames.
            "--disable-renderer-backgrounding",
            "--disable-background-timer-throttling",
            "--disable-backgrounding-occluded-windows",
            "--hide-scrollbars",
            "--mute-audio",
            "--password-store=basic",
            "--use-mock-keychain",
        ]
        .map(str::to_owned),
    );
    if !launch.sandbox {
        args.push("--no-sandbox".into());
    }
    // `chromeProxyArgs` (platform/socks.ts).
    if let Some(p) = &launch.proxy {
        args.push(format!("--proxy-server={p}"));
    }
    args.push("about:blank".into());
    args
}

/// Whether a line is Chrome's complaint that there's no D-Bus session (`/:ERROR:dbus\//`).
fn is_dbus(line: &str) -> bool {
    line.contains(":ERROR:dbus/")
}

/// `lastSaid`: the last three lines of what Chrome wrote to stderr, joined, for an error (after the line a crash's
/// report starts with, when it crashed), less what it says when there is no D-Bus session.
pub fn last_said(stderr: &str) -> String {
    let lines: Vec<&str> = stderr
        .split('\n')
        .map(str::trim)
        .filter(|l| !l.is_empty() && !is_dbus(l))
        .collect();
    let last = &lines[lines.len().saturating_sub(3)..];
    let crash = lines.iter().rev().find(|l| {
        l.contains("Received signal") || l.contains("Check failed") || l.contains("FATAL:")
    });
    match crash {
        Some(c) if !last.contains(c) => std::iter::once(*c)
            .chain(last.iter().copied())
            .collect::<Vec<_>>()
            .join(" / "),
        _ => last.join(" / "),
    }
}

/// `splitMessages`: whole messages from the pipe's bytes, each ended by a NUL; a message split across chunks is kept
/// whole.
#[derive(Default)]
pub struct Messages {
    rest: Vec<u8>,
}

impl Messages {
    pub fn push(&mut self, chunk: &[u8]) -> Vec<String> {
        self.rest.extend_from_slice(chunk);
        let mut out = Vec::new();
        while let Some(at) = self.rest.iter().position(|b| *b == 0) {
            let message: Vec<u8> = self.rest.drain(..=at).collect();
            out.push(String::from_utf8_lossy(&message[..at]).into_owned());
        }
        out
    }
}

/// The most of Chrome's stderr kept.
const STDERR_KEEP: usize = 4000;

/// What Chrome wrote to stderr: its last 4,000 characters, and the first fatal line (a CHECK that failed says which
/// first, then a stack long enough to push that out).
#[derive(Default)]
struct Said {
    text: String,
    fatal: Option<String>,
}

impl Said {
    fn take(&mut self, chunk: &str) {
        let before_line = self
            .text
            .rsplit_once('\n')
            .map_or(self.text.as_str(), |(_, l)| l)
            .to_owned();
        self.text.push_str(chunk);
        let n = self.text.chars().count();
        if n > STDERR_KEEP {
            self.text = self.text.chars().skip(n - STDERR_KEEP).collect();
        }
        if self.fatal.is_some() {
            return;
        }
        let joined = format!("{before_line}{chunk}");
        if let Some(found) = joined
            .split('\n')
            .find(|l| l.contains(":FATAL:") || l.contains("Check failed"))
        {
            self.fatal = Some(found.trim().chars().take(1000).collect());
        }
    }

    /// `lastLines`: ": <what it said>", or "".
    fn last_lines(&self) -> String {
        let last = last_said(&self.text);
        let said = match &self.fatal {
            Some(first) if !last.contains(first.as_str()) => format!("{first} / {last}"),
            _ => last,
        };
        if said.is_empty() {
            String::new()
        } else {
            format!(": {said}")
        }
    }
}

/// A Chrome started for the tasks: its connection, and what it said.
pub struct ChromeProcess {
    pub cdp: Cdp,
    said: Arc<Mutex<Said>>,
    pid: Option<i32>,
    /// Set once it has exited.
    exited: watch::Receiver<bool>,
    end_writes: watch::Sender<bool>,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// A pipe, both ends close-on-exec and numbered above 9, so the child's dup2 onto 3 and 4 never meets one of them.
fn pipe() -> std::io::Result<(OwnedFd, OwnedFd)> {
    let mut fds = [0 as RawFd; 2];
    // SAFETY: `fds` is two ints for pipe2 to fill.
    if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    let high = |fd: RawFd| -> std::io::Result<OwnedFd> {
        // SAFETY: `fd` was just made by pipe2 and is ours alone.
        let owned = unsafe { OwnedFd::from_raw_fd(fd) };
        // SAFETY: F_DUPFD_CLOEXEC on a valid fd.
        let moved = unsafe { libc::fcntl(owned.as_raw_fd(), libc::F_DUPFD_CLOEXEC, 10) };
        if moved < 0 {
            return Err(std::io::Error::last_os_error());
        }
        // SAFETY: `moved` is a new fd of ours.
        Ok(unsafe { OwnedFd::from_raw_fd(moved) })
    };
    Ok((high(fds[0])?, high(fds[1])?))
}

impl ChromeProcess {
    /// Start Chrome; its connection is gone once it exits. A program that can't start gives a connection whose every
    /// command fails with why.
    pub fn start(launch: &ChromeLaunch) -> ChromeProcess {
        let said = Arc::new(Mutex::new(Said::default()));
        let (end_writes, _) = watch::channel(false);
        match Self::spawn(launch, said.clone(), &end_writes) {
            Ok((cdp, pid, exited)) => ChromeProcess {
                cdp,
                said,
                pid: Some(pid),
                exited,
                end_writes,
            },
            Err(e) => {
                let why = format!("Chrome couldn't start ({e})");
                lock(&said).text = why.clone();
                ChromeProcess {
                    cdp: Cdp::gone(&why),
                    said,
                    pid: None,
                    exited: watch::channel(true).1,
                    end_writes,
                }
            }
        }
    }

    fn spawn(
        launch: &ChromeLaunch,
        said: Arc<Mutex<Said>>,
        end_writes: &watch::Sender<bool>,
    ) -> std::io::Result<(Cdp, i32, watch::Receiver<bool>)> {
        // Commands: we write `to_chrome.1`, Chrome reads its fd 3. Answers: Chrome writes its fd 4, we read `from.0`.
        let (child_read, write_end) = pipe()?;
        let (read_end, child_write) = pipe()?;
        let (child_in, child_out) = (child_read.as_raw_fd(), child_write.as_raw_fd());
        let mut command = tokio::process::Command::new(&launch.executable);
        command
            .args(chrome_args(launch))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        // SAFETY: only async-signal-safe calls (dup2) between fork and exec.
        unsafe {
            command.pre_exec(move || {
                if libc::dup2(child_in, 3) < 0 || libc::dup2(child_out, 4) < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let mut child = command.spawn()?;
        let pid = child.id().map_or(0, |p| p as i32);
        // The child's ends are the child's now: closed here, so its exit ends what we read.
        drop(child_read);
        drop(child_write);
        let mut writer = tokio::net::unix::pipe::Sender::from_owned_fd(write_end)?;
        let mut reader = tokio::net::unix::pipe::Receiver::from_owned_fd(read_end)?;

        // What Chrome writes to stderr, kept for an error.
        let stderr = child.stderr.take();
        let said_by = said.clone();
        let errors = tokio::spawn(async move {
            let Some(mut stderr) = stderr else {
                return;
            };
            let mut buf = vec![0u8; 8192];
            let mut carry: Vec<u8> = Vec::new();
            while let Ok(n) = stderr.read(&mut buf).await {
                if n == 0 {
                    break;
                }
                carry.extend_from_slice(&buf[..n]);
                // Whole UTF-8 only: a character split across reads waits for its rest.
                let upto = match std::str::from_utf8(&carry) {
                    Ok(_) => carry.len(),
                    Err(e) => e.valid_up_to(),
                };
                let text = String::from_utf8_lossy(&carry[..upto]).into_owned();
                carry.drain(..upto);
                lock(&said_by).take(&text);
            }
        });

        // Its exit, as the connection's last word.
        let (exited_tx, exited) = watch::channel(false);
        let (code_tx, code_rx) = tokio::sync::oneshot::channel::<Option<i32>>();
        tokio::spawn(async move {
            let status = child.wait().await.ok().and_then(|s| s.code());
            exited_tx.send_replace(true);
            let _ = code_tx.send(status);
        });
        let said_end = said.clone();
        let ended = Box::pin(async move {
            let code = code_rx.await.ok().flatten();
            let (why, ok) = match code {
                Some(c) => (format!("Chrome exited ({c})"), c == 0),
                None => ("Chrome stopped".to_owned(), false),
            };
            let _ = errors.await;
            let said = lock(&said_end);
            if !ok {
                tracing::warn!(
                    module = "browser",
                    "{why}; what it wrote last:\n{}",
                    said.text
                );
            }
            format!("{why}{}", said.last_lines())
        });

        let (write, mut writes) = mpsc::unbounded_channel::<String>();
        let mut ending = end_writes.subscribe();
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    m = writes.recv() => {
                        let Some(m) = m else { break };
                        let mut bytes = m.into_bytes();
                        bytes.push(0);
                        if writer.write_all(&bytes).await.is_err() {
                            break;
                        }
                    }
                    _ = async { let _ = ending.wait_for(|e| *e).await; } => break,
                }
            }
            // The pipe closes: Chrome takes that as the end.
        });
        let (messages_tx, messages) = mpsc::unbounded_channel::<String>();
        tokio::spawn(async move {
            let mut split = Messages::default();
            let mut buf = vec![0u8; 64 * 1024];
            while let Ok(n) = reader.read(&mut buf).await {
                if n == 0 {
                    break;
                }
                for m in split.push(&buf[..n]) {
                    if messages_tx.send(m).is_err() {
                        return;
                    }
                }
            }
        });
        Ok((Cdp::new(write, messages, ended), pid, exited))
    }

    /// The last of what Chrome wrote to stderr (at most 4,000 characters).
    pub fn stderr(&self) -> String {
        lock(&self.said).text.clone()
    }

    /// Asked to close first, so the profile (cookies, storage) is written out; killed after, if it's still there.
    pub async fn shutdown(&self) {
        if self.cdp.status().is_none() {
            let _ = self
                .cdp
                .send("Browser.close", json!({}), None, Duration::from_secs(2))
                .await;
        }
        self.end_writes.send_replace(true);
        let _ = tokio::time::timeout(Duration::from_secs(3), self.cdp.closed()).await;
        self.cdp.close("the browser was closed");
        self.kill();
    }

    /// SIGKILL, unless it has exited (its pid may be another's by then).
    pub fn kill(&self) {
        if let Some(pid) = self.pid
            && !*self.exited.borrow()
            && pid > 0
        {
            // SAFETY: a signal to our own child, which hasn't been reaped.
            unsafe {
                libc::kill(pid, libc::SIGKILL);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cuts_the_pipe_at_each_nul_keeping_a_message_split_across_chunks_whole() {
        let mut m = Messages::default();
        let mut out = m.push(b"{\"a\":1}\0{\"b\"");
        out.extend(m.push(b":2}\0{\"c\":3}"));
        out.extend(m.push(b"\0"));
        assert_eq!(out, vec![r#"{"a":1}"#, r#"{"b":2}"#, r#"{"c":3}"#]);
    }

    fn dbus(n: u32) -> String {
        format!(
            "[13085:{n}:1121/063720.998639:ERROR:dbus/bus.cc:406] Failed to connect to the bus: Could not parse server address: Unknown address type"
        )
    }

    #[test]
    fn keeps_chromes_last_three_lines_less_its_complaints_that_theres_no_dbus() {
        let said = [
            "first".to_owned(),
            "[1:2:1121/0.1:ERROR:content/a.cc:1] second".into(),
            dbus(1),
            String::new(),
            "  third  ".into(),
            dbus(2),
            "[1:2:1121/0.1:ERROR:dbus/object_proxy.cc:572] x".into(),
        ];
        assert_eq!(
            last_said(&said.join("\n")),
            "first / [1:2:1121/0.1:ERROR:content/a.cc:1] second / third"
        );
        assert_eq!(last_said(&dbus(3)), "");
    }

    #[test]
    fn names_the_line_a_crashs_report_starts_with_before_its_last_lines() {
        let crash = [
            "Received signal 11 SEGV_MAPERR 000000000010",
            "#0 0x55 base::debug::CollectStackTrace()",
            "r8: 0 r9: 0",
            "ip: 7d2e efl: 246",
            "[end of stack trace]",
        ];
        assert_eq!(
            last_said(&crash.join("\n")),
            "Received signal 11 SEGV_MAPERR 000000000010 / r8: 0 r9: 0 / ip: 7d2e efl: 246 / [end of stack trace]"
        );
    }

    #[test]
    fn the_flags_are_the_typescripts() {
        let args = chrome_args(&ChromeLaunch {
            executable: "/usr/bin/chromium".into(),
            profile_dir: "/data/browser/profile".into(),
            sandbox: false,
            proxy: Some("socks5://127.0.0.1:1080".into()),
        });
        assert_eq!(
            args,
            [
                "--headless",
                "--remote-debugging-pipe",
                "--user-data-dir=/data/browser/profile",
                "--no-first-run",
                "--no-default-browser-check",
                "--disable-background-networking",
                "--disable-features=Translate,MediaRouter,OptimizationHints",
                "--disable-gpu",
                "--disable-renderer-backgrounding",
                "--disable-background-timer-throttling",
                "--disable-backgrounding-occluded-windows",
                "--hide-scrollbars",
                "--mute-audio",
                "--password-store=basic",
                "--use-mock-keychain",
                "--no-sandbox",
                "--proxy-server=socks5://127.0.0.1:1080",
                "about:blank",
            ]
        );
    }
}
