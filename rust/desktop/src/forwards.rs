//! A task's dev server on the board's host, forwarded to this computer with tailcat (apps/desktop/src/main/forwards.ts:
//! HE-81; https://tailscale.com/tailcat). The board asks its host to share the server (`tasks.forwardServer`, which runs
//! `tailcat serve` there) and gives the address here ([`huntaway_ui::forward_port`]); this runs `tailcat forward
//! <address> <port>:<port>`, which listens on the same port on 127.0.0.1 (HE-154: so the links an agent gives, and the
//! server's own, work here), or on a free one (`0:<port>`) when this computer can't give it that, and answers its URL.
//! One forward per board, host and port (HE-82): the host's next share of that port has a new address, and asking for
//! it stops the forward of the old one, which leads nowhere (tailcat says nothing when its peer is gone). Kept until
//! then, the app quits or tailcat stops; under the watchdog, so they go with the app.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read};
use std::os::unix::process::CommandExt as _;
use std::process::{ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use futures::FutureExt as _;
use futures::future::LocalBoxFuture;

use crate::config::Desktop;

/// How long tailcat has to say where it listens.
const START_TIMEOUT: Duration = Duration::from_secs(30);

/// How long the login shell has to say its PATH.
const SHELL_TIMEOUT: Duration = Duration::from_secs(5);

/// `bash -c WATCHDOG <name> <command> <args…>` runs the command with its stdin taken from the app's pipe: when that
/// closes (the app is gone, even crashed), its process group (its own) dies. The server's (`huntaway_platform::proc`).
pub const WATCHDOG: &str =
    r#"exec 3<&0 </dev/null; (read -r _ <&3; kill -KILL 0) & exec 3<&-; exec "$@""#;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// A tailcat address, as `tailcat serve` prints it (and no longer than any it prints).
pub fn is_tailcat_address(value: &str) -> bool {
    value.strip_prefix("tc").is_some_and(|rest| {
        (8..=1024).contains(&rest.len())
            && rest
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    })
}

/// Where `tailcat forward` listens, from its line `# forwarding 127.0.0.1:43265 -> remote localhost:38701`.
pub fn forwarded_at(line: &str) -> Option<&str> {
    let line = line.trim();
    let line = line.strip_prefix('#').unwrap_or(line).trim_start();
    let (at, _) = line.strip_prefix("forwarding ")?.split_once(" ->")?;
    let port = at
        .strip_prefix("127.0.0.1:")
        .or_else(|| at.strip_prefix("[::1]:"))?;
    (!port.is_empty() && port.bytes().all(|b| b.is_ascii_digit())).then_some(at)
}

/// Whether tailcat stopped as it couldn't listen on its local port (`listen on 127.0.0.1:80: listen tcp …: bind: …`):
/// taken, or not allowed.
pub fn cant_listen(why: &str) -> bool {
    why.starts_with("listen on ")
}

/// The line of tailcat's stderr that says why it stopped (its last, without the `# `).
fn last_line(lines: &[String]) -> &str {
    lines
        .iter()
        .rev()
        .map(|l| l.strip_prefix('#').unwrap_or(l).trim())
        .find(|l| !l.is_empty())
        .unwrap_or_default()
}

/// What the app knows that a forward needs.
#[derive(Debug, Clone)]
pub struct Setup {
    /// `HUNTAWAY_TAILCAT`, else `tailcat`.
    pub tailcat: String,
    /// An installed app, not a build in a checkout: its PATH may be a desktop launcher's, without ~/go/bin, Homebrew's
    /// or ~/.local/bin, where tailcat may be, so the login shell's goes in front.
    pub packaged: bool,
    pub login_shell: String,
    pub path: String,
}

impl Setup {
    pub fn read(desktop: &Desktop, var: impl Fn(&str) -> Option<String>) -> Self {
        let given = |k: &str, or: &str| {
            var(k)
                .filter(|v| !v.is_empty())
                .unwrap_or_else(|| or.to_owned())
        };
        Self {
            tailcat: given("HUNTAWAY_TAILCAT", "tailcat"),
            packaged: desktop.checkout_root.is_none(),
            login_shell: given("SHELL", "/bin/sh"),
            path: given("PATH", "/usr/bin:/bin"),
        }
    }

    /// The PATH tailcat is looked for on (install.ts's `serverPath`).
    fn search_path(&self) -> String {
        if !self.packaged {
            return self.path.clone();
        }
        let login = login_path(&self.login_shell).unwrap_or_default();
        let mut dirs: Vec<&str> = vec![];
        for dir in login.split(':').chain(self.path.split(':')) {
            if !dir.is_empty() && !dirs.contains(&dir) {
                dirs.push(dir);
            }
        }
        dirs.join(":")
    }
}

/// What the login shell's PATH comes after, among what its profile prints.
const MARK: &str = "__HUNTAWAY_PATH__";

/// The PATH of `shell` as a login shell, or none when it doesn't say in time.
fn login_path(shell: &str) -> Option<String> {
    let mut child = Command::new(shell)
        .args(["-ilc", &format!(r#"printf "\n{MARK}%s\n" "$PATH""#)])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .map_err(|e| eprintln!("couldn't read the login shell's PATH: {e}"))
        .ok()?;
    let out = child.stdout.take()?;
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        for line in BufReader::new(out).split(b'\n').map_while(Result::ok) {
            if let Some(path) = String::from_utf8_lossy(&line).strip_prefix(MARK) {
                let _ = tx.send(path.to_owned());
                return;
            }
        }
    });
    let found = rx.recv_timeout(SHELL_TIMEOUT).ok();
    // SAFETY: kill(2) on the shell's own group; it isn't reaped yet, so the group is still its.
    unsafe {
        libc::kill(-(child.id() as i32), libc::SIGKILL);
    }
    let _ = child.wait();
    found
}

/// What a tailcat does.
enum Event {
    Line(String),
    /// It exited, with its code (none when killed).
    Exited(Option<i32>),
    /// Its stderr is closed: no line comes after.
    Eof,
}

/// A tailcat running under the watchdog. Dropped, it's stopped, and waited for.
struct Tailcat {
    pid: i32,
    /// Whether it has exited and been reaped.
    ended: Arc<(Mutex<bool>, Condvar)>,
    /// The watchdog's: closed with the app.
    _stdin: Option<ChildStdin>,
}

impl Tailcat {
    fn start(command: &mut Command) -> std::io::Result<(Tailcat, Receiver<Event>)> {
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .process_group(0)
            .spawn()?;
        let pid = child.id() as i32;
        let (tx, rx) = channel();
        if let Some(stderr) = child.stderr.take() {
            let tx = tx.clone();
            std::thread::spawn(move || read_lines(stderr, &tx));
        }
        let tailcat = Tailcat {
            pid,
            ended: Arc::default(),
            _stdin: child.stdin.take(),
        };
        let ended = tailcat.ended.clone();
        std::thread::spawn(move || {
            // Seen but not reaped, so its group is its own until the watchdog's reader, which is in it and holds its
            // stderr, is killed too.
            // SAFETY: waitid(2) on our own child, writing to a zeroed siginfo_t of ours.
            unsafe {
                let mut info: libc::siginfo_t = std::mem::zeroed();
                while libc::waitid(
                    libc::P_PID,
                    pid as libc::id_t,
                    &mut info,
                    libc::WEXITED | libc::WNOWAIT,
                ) == -1
                    && std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted
                {
                }
            }
            let (flag, done) = &*ended;
            let mut flag = lock(flag);
            // SAFETY: kill(2) on the group of a child not reaped yet.
            unsafe {
                libc::kill(-pid, libc::SIGKILL);
            }
            let status = child.wait().ok();
            *flag = true;
            done.notify_all();
            drop(flag);
            let _ = tx.send(Event::Exited(status.and_then(|s| s.code())));
        });
        Ok((tailcat, rx))
    }

    fn running(&self) -> bool {
        !*lock(&self.ended.0)
    }
}

impl Drop for Tailcat {
    fn drop(&mut self) {
        let (flag, done) = &*self.ended;
        let mut flag = lock(flag);
        if !*flag {
            // SAFETY: kill(2) on the group of a child not reaped yet: reaping it takes the lock held here.
            unsafe {
                libc::kill(-self.pid, libc::SIGKILL);
            }
        }
        while !*flag {
            flag = done.wait(flag).unwrap_or_else(|e| e.into_inner());
        }
    }
}

/// `stderr`'s lines to `tx`, read to its end whether or not anything takes them: tailcat would stop at a full pipe.
fn read_lines(stderr: impl Read, tx: &Sender<Event>) {
    for line in BufReader::new(stderr).split(b'\n').map_while(Result::ok) {
        let _ = tx.send(Event::Line(String::from_utf8_lossy(&line).into_owned()));
    }
    let _ = tx.send(Event::Eof);
}

/// How an attempt to forward went.
enum Attempt {
    Forwarded(Tailcat, String),
    /// It couldn't listen on the local port.
    Taken,
    Failed(String),
}

struct Forward {
    address: String,
    url: String,
    tailcat: Tailcat,
}

type Slot = Arc<Mutex<Option<Forward>>>;

/// The app's forwards. Dropped, they stop.
pub struct Forwards {
    setup: Setup,
    path: OnceLock<String>,
    /// By board, host and port. Each has a lock of its own, held while it starts: two clicks don't start two, and a
    /// slow start doesn't hold up another's (HE-84).
    forwards: Mutex<HashMap<String, Slot>>,
}

impl Forwards {
    pub fn new(setup: Setup) -> Self {
        Self {
            setup,
            path: OnceLock::new(),
            forwards: Mutex::default(),
        }
    }

    /// The local URL of the share at `address` of `port` on the board `board`'s host `host`, or why there's none. Blocks
    /// while tailcat starts. A board that gives no host (one from before HE-82) has a forward per address and port,
    /// which a new share doesn't replace.
    pub fn forward(
        &self,
        board: &str,
        address: &str,
        port: i64,
        host: Option<&str>,
    ) -> Result<String, String> {
        if !is_tailcat_address(address) {
            return Err("That isn't a tailcat address.".into());
        }
        let Some(port) = u16::try_from(port).ok().filter(|p| *p > 0) else {
            return Err("That isn't a port.".into());
        };
        if host.is_some_and(|h| h.is_empty() || h.encode_utf16().count() > 256) {
            return Err("That isn't a host.".into());
        }
        // Only the host's id may have a space in it, and it goes last.
        let key = match host {
            Some(host) => format!("{port} {board} {host}"),
            None => format!("{address}:{port}"),
        };
        let slot = lock(&self.forwards).entry(key).or_default().clone();
        let mut slot = lock(&slot);
        if let Some(f) = &*slot
            && f.address == address
            && f.tailcat.running()
        {
            return Ok(f.url.clone());
        }
        // The forward of the host's last share of the port, which leads nowhere now: stopped, and waited for.
        *slot = None;
        let deadline = Instant::now() + START_TIMEOUT;
        let mut attempt = self.attempt(address, port, port, deadline);
        if matches!(attempt, Attempt::Taken) {
            attempt = self.attempt(address, port, 0, deadline);
        }
        match attempt {
            Attempt::Forwarded(tailcat, url) => {
                *slot = Some(Forward {
                    address: address.to_owned(),
                    url: url.clone(),
                    tailcat,
                });
                Ok(url)
            }
            Attempt::Failed(why) => Err(why),
            Attempt::Taken => unreachable!("only a port asked for can be taken"),
        }
    }

    /// `tailcat forward` from the port `local` here (0 for a free one), until it says where it listens or stops.
    fn attempt(&self, address: &str, port: u16, local: u16, deadline: Instant) -> Attempt {
        let bin = &self.setup.tailcat;
        let not_installed = || {
            Attempt::Failed(format!(
                "tailcat isn't installed on this computer (looked for {bin}): see https://tailscale.com/tailcat"
            ))
        };
        let path = self.path.get_or_init(|| self.setup.search_path());
        let mut command = Command::new("bash");
        command
            .args(["-c", WATCHDOG, "huntaway-tailcat", bin, "forward", address])
            .arg(format!("{local}:{port}"))
            .env("PATH", path);
        let (tailcat, events) = match Tailcat::start(&mut command) {
            Ok(started) => started,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return not_installed(),
            Err(e) => return Attempt::Failed(e.to_string()),
        };
        let (mut lines, mut code) = (Vec::new(), None);
        let (mut exited, mut eof) = (false, false);
        while !(exited && eof) {
            match events.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                Ok(Event::Line(line)) => {
                    if let Some(at) = forwarded_at(&line) {
                        return Attempt::Forwarded(tailcat, format!("http://{at}/"));
                    }
                    lines.push(line);
                    if lines.len() > 20 {
                        lines.remove(0);
                    }
                }
                Ok(Event::Exited(c)) => (exited, code) = (true, c),
                Ok(Event::Eof) => eof = true,
                Err(RecvTimeoutError::Timeout) => {
                    return Attempt::Failed("tailcat didn't forward the port in time".into());
                }
                Err(RecvTimeoutError::Disconnected) => break,
            }
        }
        // bash's for a command it can't find.
        if code == Some(127) {
            return not_installed();
        }
        match last_line(&lines) {
            why if local != 0 && cant_listen(why) => Attempt::Taken,
            "" => Attempt::Failed("tailcat stopped before it forwarded the port".into()),
            why => Attempt::Failed(format!("tailcat: {why}")),
        }
    }

    /// Stops them all: the app is quitting.
    pub fn stop(&self) {
        lock(&self.forwards).clear();
    }
}

/// The board's Forward port in this app ([`huntaway_ui::forward_port`]).
pub struct Forwarder {
    forwards: Arc<Forwards>,
    board: String,
    server_here: bool,
}

impl Forwarder {
    pub fn new(desktop: &Desktop, forwards: Arc<Forwards>) -> Self {
        Self {
            forwards,
            board: desktop
                .remote()
                .unwrap_or_else(|| format!("http://127.0.0.1:{}", desktop.port)),
            server_here: desktop.remote().is_none(),
        }
    }
}

impl huntaway_ui::forward_port::PortForwarder for Forwarder {
    fn forwards(&self) -> bool {
        true
    }

    fn server_here(&self) -> bool {
        self.server_here
    }

    fn forward(
        &self,
        address: &str,
        port: i64,
        host: &str,
    ) -> LocalBoxFuture<'static, Result<String, String>> {
        let (forwards, board) = (self.forwards.clone(), self.board.clone());
        let (address, host) = (address.to_owned(), host.to_owned());
        // A thread of its own, which waits for tailcat: not one of the executor's few.
        let (tx, rx) = futures::channel::oneshot::channel();
        std::thread::spawn(move || {
            let _ = tx.send(forwards.forward(&board, &address, port, Some(&host)));
        });
        async move {
            rx.await
                .unwrap_or_else(|_| Err("The app didn't say where it forwarded the port.".into()))
        }
        .boxed_local()
    }
}

#[cfg(test)]
mod tests;
