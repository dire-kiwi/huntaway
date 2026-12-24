//! A headless Chrome, spoken to over a pipe.

use std::os::fd::AsRawFd;
use std::process::{ExitStatus, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::UnixStream;
use tokio::process::{ChildStderr, Command};
use tokio::sync::{Notify, mpsc};
use tokio::time::timeout;

use super::cdp::Cdp;
use crate::platform::lock::held;
use crate::platform::text::{clip, secs};
use crate::warn;

const ARGS: &str = "--headless --remote-debugging-pipe --no-first-run --no-default-browser-check --disable-background-networking --disable-component-update \
     --disable-features=Translate,MediaRouter,OptimizationHints --disable-gpu --disable-renderer-backgrounding \
     --disable-background-timer-throttling --disable-backgrounding-occluded-windows --hide-scrollbars --mute-audio \
     --password-store=basic --use-mock-keychain";
/// How much of what it writes last is kept.
const KEPT: usize = 4000;

pub struct Launch<'a> {
    pub executable: &'a str,
    pub profile_dir: &'a str,
    pub sandbox: bool,
    pub proxy: Option<&'a str>,
}

/// What it has said on stderr.
#[derive(Default)]
struct Said {
    last: String,
    /// The first line that says it is going down.
    fatal: Option<String>,
}
pub struct Chrome {
    pub cdp: Cdp,
    said: Arc<Mutex<Said>>,
    kill: Arc<Notify>,
}

/// The last things it said that say something, with what brought it down.
pub fn last_said(stderr: &str) -> String {
    let lines: Vec<&str> = stderr.lines().map(str::trim).filter(|l| !l.is_empty() && !l.contains(":ERROR:dbus/")).collect();
    let last = &lines[lines.len().saturating_sub(3)..];
    let crash = lines.iter().rev().find(|l| ["Received signal", "Check failed", "FATAL:"].iter().any(|w| l.contains(w)));
    crash.filter(|c| !last.contains(c)).into_iter().chain(last).copied().collect::<Vec<_>>().join(" / ")
}

impl Said {
    fn take(&mut self, chunk: &str) {
        let line = self.last.rfind('\n').map_or(0, |at| at + 1);
        if self.fatal.is_none() {
            let new = format!("{}{chunk}", &self.last[line..]);
            self.fatal = new.lines().find(|l| l.contains(":FATAL:") || l.contains("Check failed")).map(|l| clip(l.trim(), 1000));
        }
        self.last.push_str(chunk);
        let over = self.last.len().saturating_sub(KEPT);
        let cut = (over..=self.last.len()).find(|at| self.last.is_char_boundary(*at)).unwrap_or_default();
        self.last.drain(..cut);
    }
    /// Why it ended, by how it did and what it said.
    fn why(&self, status: Option<ExitStatus>) -> String {
        let why = status.map_or_else(|| "Chrome stopped".to_owned(), |s| format!("Chrome exited ({})", crate::platform::proc::code(s)));
        if !status.is_some_and(|s| s.success()) {
            warn!("browser", "{why}; what it wrote last:\n{}", self.last);
        }
        let last = last_said(&self.last);
        let fatal = self.fatal.as_ref().filter(|f| !last.contains(f.as_str()));
        let said = fatal.into_iter().chain(Some(&last).filter(|l| !l.is_empty())).cloned().collect::<Vec<_>>().join(" / ");
        if said.is_empty() { why } else { format!("{why}: {said}") }
    }
}
async fn listen(mut from: ChildStderr, said: Arc<Mutex<Said>>) {
    let mut chunk = [0; 4096];
    while let Ok(n @ 1..) = from.read(&mut chunk).await {
        held(&said).take(&String::from_utf8_lossy(&chunk[..n]));
    }
}

/// Goes between the pipe and what speaks over it: messages each way end in a NUL.
async fn relay(pipe: UnixStream, cdp: Cdp, mut writes: mpsc::UnboundedReceiver<String>) {
    let (mut from, mut to) = pipe.into_split();
    let writing = async {
        while let Some(message) = writes.recv().await {
            if to.write_all(format!("{message}\0").as_bytes()).await.is_err() {
                break;
            }
        }
        let _ = to.shutdown().await;
        std::future::pending::<()>().await;
    };
    let reading = async {
        let (mut rest, mut chunk) = (vec![], vec![0; 64 * 1024]);
        while let Ok(n @ 1..) = from.read(&mut chunk).await {
            rest.extend_from_slice(&chunk[..n]);
            let mut start = 0;
            // Only what is new can have an end in it.
            let mut look = rest.len() - n;
            while let Some(at) = rest[look..].iter().position(|b| *b == 0) {
                cdp.receive(&String::from_utf8_lossy(&rest[start..look + at]));
                start = look + at + 1;
                look = start;
            }
            rest.drain(..start);
        }
    };
    tokio::select! { () = writing => {}, () = reading => {} }
}

/// Starts it. One that can't start answers every command with why.
pub fn start(launch: &Launch<'_>) -> Chrome {
    let (write, writes) = mpsc::unbounded_channel();
    let chrome = Chrome { cdp: Cdp::new(write), said: Arc::default(), kill: Arc::default() };
    if let Err(e) = spawn(launch, &chrome, writes) {
        chrome.cdp.close(&format!("Chrome couldn't start ({}: {e})", launch.executable));
    }
    chrome
}
fn spawn(launch: &Launch<'_>, chrome: &Chrome, writes: mpsc::UnboundedReceiver<String>) -> std::io::Result<()> {
    let (own, its) = std::os::unix::net::UnixStream::pair()?;
    own.set_nonblocking(true)?;
    let fd = its.as_raw_fd();
    let mut command = Command::new(launch.executable);
    command.args(ARGS.split_whitespace()).arg(format!("--user-data-dir={}", launch.profile_dir));
    command.args((!launch.sandbox).then_some("--no-sandbox")).args(launch.proxy.map(|p| format!("--proxy-server={p}"))).arg("about:blank");
    command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped()).kill_on_drop(true);
    // SAFETY: only system calls between the fork and the exec. The copies it is read from go with the exec.
    unsafe {
        command.pre_exec(move || {
            let copy = libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, 10);
            if copy < 0 || libc::dup2(copy, 3) < 0 || libc::dup2(copy, 4) < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let mut child = command.spawn()?;
    drop(its);
    let listening = child.stderr.take().map(|from| tokio::spawn(listen(from, chrome.said.clone())));
    let relaying = tokio::spawn(relay(UnixStream::from_std(own)?, chrome.cdp.clone(), writes));
    let (cdp, said, kill) = (chrome.cdp.clone(), chrome.said.clone(), chrome.kill.clone());
    tokio::spawn(async move {
        let status = tokio::select! {
            status = child.wait() => status.ok(),
            () = kill.notified() => {
                let _ = child.start_kill();
                child.wait().await.ok()
            }
        };
        if let Some(listening) = listening {
            let _ = timeout(secs(2), listening).await;
        }
        relaying.abort();
        cdp.close(&held(&said).why(status));
    });
    Ok(())
}

impl Chrome {
    pub fn last_said(&self) -> String {
        last_said(&held(&self.said).last)
    }
    /// Has it close, or ends it.
    pub async fn stop(&self) {
        if self.cdp.why_closed().is_none() {
            let _ = self.cdp.send("Browser.close", json!({}), None, secs(2)).await;
            let _ = timeout(Duration::from_secs(3), self.cdp.closed()).await;
        }
        self.kill.notify_one();
        let _ = timeout(secs(5), self.cdp.closed()).await;
    }
}
impl Drop for Chrome {
    fn drop(&mut self) {
        self.kill.notify_one();
    }
}
