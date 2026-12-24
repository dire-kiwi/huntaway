//! This computer's server, found, started and watched on a thread of its own (apps/desktop/src/main/Servers.ts).
//!
//! Every window of the app is a process, and the server outlives the one that started it: it writes to a file rather
//! than to a pipe, `native-server.json` says which process it is, and the last window that uses it stops it. The windows
//! share a lock on `native-windows.lock` for that, and only the one that holds `native-start.lock` starts a server.

use std::fs::{File, OpenOptions, TryLockError};
use std::io::{ErrorKind, Read, Seek, SeekFrom, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use huntaway_client::{BoardLink, Wake};
use serde_json::{Value, json};

use super::place::{Choice, Place};
use super::said::{self, Doing, Line, NoBackup, Step};

/// How many of the server's last lines are kept to show.
const LINES: usize = 40;
/// After how many looks one that the app didn't start is said to be gone: a restart takes a few.
const AWAY: u32 = 5;
const RECORD: &str = "native-server.json";
const LOG: &str = "native-server.log";
/// Set for this app and not for what it starts. The first has a board's token in it.
const OWN: [&str; 4] = [crate::BOARD, crate::AT, "HUNTAWAY_DESKTOP_DIR", "HUNTAWAY_PACKAGED_RESOURCES"];

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Fault {
    /// What is wrong, when it isn't that the server couldn't start.
    pub title: Option<String>,
    pub why: String,
    pub backup: Option<NoBackup>,
}

impl Fault {
    fn new(why: impl Into<String>) -> Self {
        Self { why: why.into(), ..Self::default() }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Now {
    Starting(Step),
    Up(BoardLink),
    Failed(Fault),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Shown {
    pub now: Now,
    /// What one that runs says as it starts itself again, after an update for one.
    pub again: Option<Step>,
    /// One that the app didn't start doesn't answer any more. It may be on its way back, so none is started in its place
    /// until someone asks for that: two would write to the same database.
    pub away: bool,
    pub log: Vec<String>,
}

enum Ask {
    Start { skip_backup: bool },
    Stop(Box<dyn FnOnce() + Send>),
}

/// How long things may take.
#[derive(Clone, Copy)]
struct Pace {
    /// Between two looks at a starting server's output.
    look: Duration,
    /// Between two looks at a running one.
    watch: Duration,
    /// Until one that says nothing is given up.
    quiet: Duration,
    /// Until the first restart; each later one takes twice as long.
    again: Duration,
    /// For one that was asked to stop.
    stop: Duration,
}

const PACE: Pace = Pace {
    look: Duration::from_millis(100),
    watch: Duration::from_secs(2),
    quiet: Duration::from_secs(15),
    again: Duration::from_secs(1),
    stop: Duration::from_secs(10),
};

pub struct Server {
    asks: Sender<Ask>,
    shown: Arc<Mutex<Shown>>,
}

impl Server {
    /// Finds the server, or starts it.
    pub fn begin(place: Place, wake: Wake) -> Self {
        Self::paced(place, wake, PACE)
    }

    fn paced(place: Place, wake: Wake, pace: Pace) -> Self {
        let (asks, asked) = channel();
        let shown = Arc::new(Mutex::new(Shown { now: Now::Starting(Step::new("Looking for the server")), again: None, away: false, log: Vec::new() }));
        let run = Run {
            place,
            pace,
            asked,
            shown: shown.clone(),
            wake,
            child: None,
            ended: None,
            failed: Vec::new(),
            restarts: Vec::new(),
            windows: None,
            path: None,
            done: None,
        };
        let _started = rune::task::spawn("local-server", move || run.run());
        Self { asks, shown }
    }

    pub fn shown(&self) -> Shown {
        self.shown.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// Tries again after it failed.
    pub fn retry(&self, skip_backup: bool) {
        let _gone = self.asks.send(Ask::Start { skip_backup });
    }

    /// Lets go of it, and stops it if no other window uses it. `then` runs once that is done.
    pub fn stop(self, then: impl FnOnce() + Send + 'static) {
        if let Err(gone) = self.asks.send(Ask::Stop(Box::new(then)))
            && let Ask::Stop(then) = gone.0
        {
            then();
        }
    }
}

/// Why there is no server.
enum Halt {
    /// Nobody wants one any more.
    Stop,
    Fault(Fault),
    /// It ended before it was ready, so another version may do better.
    Early(Fault),
}

/// Why a server isn't watched any more.
enum Lost {
    /// Nobody wants it.
    Unwanted,
    Ended,
    /// Another is to be started in its place.
    Replaced,
}

enum Heard {
    Nothing,
    Start { skip_backup: bool },
    Stop,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Probe {
    Up,
    /// Nothing listens there.
    Refused,
    /// Something does, and it isn't a server that is up.
    Other,
}

fn probe(port: u16) -> Probe {
    let second = Duration::from_secs(1);
    let mut line = match TcpStream::connect_timeout(&SocketAddr::from(([127, 0, 0, 1], port)), second) {
        Ok(line) => line,
        Err(why) if why.kind() == ErrorKind::ConnectionRefused => return Probe::Refused,
        Err(_) => return Probe::Other,
    };
    let mut ask = || {
        line.set_read_timeout(Some(second))?;
        line.set_write_timeout(Some(second))?;
        line.write_all(format!("GET /api/health HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n").as_bytes())?;
        let mut head = [0; 10];
        line.read_exact(&mut head)?;
        std::io::Result::Ok(head)
    };
    if ask().is_ok_and(|head| head.starts_with(b"HTTP/1.") && head[8..] == *b" 2") { Probe::Up } else { Probe::Other }
}

/// What tells a process from a later one of the same number: when it began. Nothing when it is gone.
#[cfg(target_os = "linux")]
fn born(pid: u32) -> Option<String> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // Its name stands in brackets and may hold any.
    let mut parts = stat.rsplit_once(')')?.1.split_whitespace();
    let dead = matches!(parts.next()?, "Z" | "X");
    if dead { None } else { parts.nth(18).map(str::to_owned) }
}

#[cfg(all(unix, not(target_os = "linux")))]
fn born(pid: u32) -> Option<String> {
    let said = Command::new("ps").args(["-o", "lstart=", "-p", &pid.to_string()]).output().ok()?;
    Some(String::from_utf8_lossy(&said.stdout).trim().to_owned()).filter(|at| !at.is_empty())
}

/// Not known here, so a server is only ever stopped by the window that started it.
#[cfg(not(unix))]
fn born(_: u32) -> Option<String> {
    None
}

#[cfg(unix)]
fn signal(pid: u32, kill: bool) {
    use rustix::process::{Pid, Signal, kill_process};
    if let Some(pid) = i32::try_from(pid).ok().and_then(Pid::from_raw) {
        let _gone = kill_process(pid, if kill { Signal::KILL } else { Signal::TERM });
    }
}

/// The file `name`, that only this person can read, to write to.
fn private(at: &Path, name: &str, fresh: bool) -> std::io::Result<File> {
    std::fs::create_dir_all(at)?;
    let mut options = OpenOptions::new();
    options.create(true).truncate(fresh).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(at.join(name))
}

/// The lines that a file gets.
struct Tail {
    file: File,
    rest: Vec<u8>,
}

impl Tail {
    fn of(path: &Path, from: SeekFrom) -> std::io::Result<Self> {
        let mut file = File::open(path)?;
        file.seek(from)?;
        Ok(Self { file, rest: Vec::new() })
    }

    /// The whole lines since the last time, and a last one without its end when `all`.
    fn lines(&mut self, all: bool) -> Vec<String> {
        let _what_there_is = self.file.read_to_end(&mut self.rest);
        let end = if all { self.rest.len() } else { self.rest.iter().rposition(|b| *b == b'\n').map_or(0, |at| at + 1) };
        let whole: Vec<u8> = self.rest.drain(..end).collect();
        String::from_utf8_lossy(&whole).lines().map(str::to_owned).collect()
    }
}

struct Run {
    place: Place,
    pace: Pace,
    asked: Receiver<Ask>,
    shown: Arc<Mutex<Shown>>,
    wake: Wake,
    child: Option<Child>,
    /// The last one that this window started and saw end.
    ended: Option<u32>,
    /// The versions that didn't start, to note once another has.
    failed: Vec<String>,
    /// When it was started again.
    restarts: Vec<Instant>,
    /// Held as long as this window uses the server.
    windows: Option<File>,
    /// The `PATH` of the person's shell.
    path: Option<String>,
    done: Option<Box<dyn FnOnce() + Send>>,
}

impl Run {
    fn show(&self, change: impl FnOnce(&mut Shown)) {
        change(&mut self.shown.lock().unwrap_or_else(PoisonError::into_inner));
        (self.wake)();
    }

    fn step(&self, step: Step) {
        self.show(|s| (s.now, s.again, s.away) = (Now::Starting(step), None, false));
    }

    fn note(&self, line: impl Into<String>) {
        let line = line.into();
        self.show(|s| {
            s.log.push(line);
            let over = s.log.len().saturating_sub(LINES);
            s.log.drain(..over);
        });
    }

    /// Waits, unless something is asked.
    fn rest(&mut self, time: Duration) -> Heard {
        match self.asked.recv_timeout(time) {
            Err(RecvTimeoutError::Timeout) => Heard::Nothing,
            Err(RecvTimeoutError::Disconnected) => Heard::Stop,
            Ok(Ask::Start { skip_backup }) => Heard::Start { skip_backup },
            Ok(Ask::Stop(done)) => {
                self.done = Some(done);
                Heard::Stop
            }
        }
    }

    /// Waits while something is under way, which only a stop breaks off.
    fn wait(&mut self, time: Duration) -> Result<(), Halt> {
        if matches!(self.rest(time), Heard::Stop) { Err(Halt::Stop) } else { Ok(()) }
    }

    fn run(mut self) {
        let (mut skip_backup, mut had) = (false, false);
        loop {
            match self.ensure(std::mem::take(&mut skip_backup)) {
                Ok(token) => {
                    self.show(|s| s.now = Now::Up(BoardLink { url: self.place.url(), token }));
                    had = true;
                    match self.watch() {
                        Lost::Unwanted => break,
                        Lost::Replaced => continue,
                        Lost::Ended => {}
                    }
                    let now = Instant::now();
                    self.restarts.retain(|at| now.duration_since(*at) < Duration::from_secs(300));
                    let times = u32::try_from(self.restarts.len()).unwrap_or(u32::MAX);
                    if times < 5 {
                        self.restarts.push(now);
                        let halt = self.wait(self.pace.again.saturating_mul(1 << times).min(Duration::from_secs(30)));
                        if halt.is_err() {
                            break;
                        }
                        continue;
                    }
                    self.restarts.clear();
                    self.fail(Fault::new(format!("It stopped {} times in five minutes.", times + 1)), had);
                }
                Err(Halt::Stop) => break,
                Err(Halt::Fault(fault) | Halt::Early(fault)) => {
                    let why = if had { format!("It didn't start again: {}", fault.why) } else { fault.why };
                    self.fail(Fault { why, ..fault }, had);
                }
            }
            // It may come up late, or another window or person may start one.
            skip_backup = loop {
                match self.rest(self.pace.watch) {
                    Heard::Stop => return self.finish(),
                    Heard::Start { skip_backup } => break skip_backup,
                    Heard::Nothing if probe(self.place.port) == Probe::Up => break false,
                    Heard::Nothing => {}
                }
            };
        }
        self.finish();
    }

    fn fail(&self, fault: Fault, had: bool) {
        let title = had.then(|| "Huntaway's server stopped".to_owned());
        self.show(|s| s.now = Now::Failed(Fault { title, ..fault }));
    }

    /// Watches the server until it is gone. One that the app didn't start is waited for, until another is asked for.
    fn watch(&mut self) -> Lost {
        let mut away = 0_u32;
        let mut tail = Tail::of(&self.place.config.join(LOG), SeekFrom::End(0)).ok();
        loop {
            match self.rest(self.pace.watch) {
                Heard::Stop => return Lost::Unwanted,
                Heard::Start { .. } if away >= AWAY => return Lost::Replaced,
                Heard::Start { .. } | Heard::Nothing => {}
            }
            for line in tail.iter_mut().flat_map(|tail| tail.lines(false)) {
                match said::read(&line) {
                    Line::Doing(doing) => self.show(|s| s.again = Some(doing.step(None))),
                    Line::Ready(_) => self.show(|s| s.again = None),
                    Line::NoBackup(_) | Line::Said(_) => {}
                }
            }
            let was_ours = self.record().is_some();
            // One that installs an update stops listening for a while, and its process stays.
            let alive = self.ours().is_some();
            if alive || probe(self.place.port) != Probe::Refused {
                if was_ours && !alive {
                    self.lose();
                }
                if std::mem::take(&mut away) >= AWAY {
                    let link = BoardLink { url: self.place.url(), token: self.token() };
                    self.show(|s| (s.now, s.away) = (Now::Up(link), false));
                }
                continue;
            }
            if was_ours {
                return Lost::Ended;
            }
            away += 1;
            if away == AWAY {
                self.show(|s| s.away = true);
            }
        }
    }

    /// The server's token once it answers, whoever started it.
    fn ensure(&mut self, skip_backup: bool) -> Result<String, Halt> {
        self.step(Step::new("Looking for the server").more(format!("on port {}", self.place.port)));
        self.hold()?;
        let _turn = self.lock("native-start.lock", File::try_lock)?;
        if self.answers()? {
            if self.ours().is_none() {
                // Someone else's: what the app started before says nothing of it.
                let _none = std::fs::remove_file(self.place.config.join(RECORD));
            }
            return Ok(self.token());
        }
        if self.ours().is_some() {
            self.step(Step::new("Waiting for the server"));
            let until = Instant::now() + self.pace.quiet * 4;
            while self.ours().is_some() {
                if probe(self.place.port) == Probe::Up {
                    return Ok(self.token());
                }
                if Instant::now() >= until {
                    return Err(Halt::Fault(Fault::new("The server is running, and doesn't answer.")));
                }
                self.wait(self.pace.look)?;
            }
        }
        match self.start(skip_backup) {
            Err(Halt::Fault(_) | Halt::Early(_)) if probe(self.place.port) == Probe::Up => {
                // Someone else's was quicker, which may be why this one ended.
                self.forget_dead();
                Ok(self.token())
            }
            other => other,
        }
    }

    fn token(&self) -> String {
        self.place.token().unwrap_or_default()
    }

    /// Whether a board is there already.
    fn answers(&mut self) -> Result<bool, Halt> {
        for _ in 0..10 {
            match probe(self.place.port) {
                Probe::Up => return Ok(true),
                Probe::Refused => return Ok(false),
                Probe::Other => self.wait(self.pace.watch / 2)?,
            }
        }
        let port = self.place.port;
        let why = format!("Something on {} doesn't answer as a Huntaway server. Is another program using port {port}?", self.place.url());
        Err(Halt::Fault(Fault::new(why)))
    }

    /// The lock `name`, once it can be had.
    fn lock(&mut self, name: &str, take: fn(&File) -> Result<(), TryLockError>) -> Result<File, Halt> {
        let at = self.place.config.clone();
        let broken = |why: std::io::Error| Halt::Fault(Fault::new(format!("Couldn't write to {}: {why}", at.display())));
        let file = private(&at, name, false).map_err(broken)?;
        loop {
            match take(&file) {
                Ok(()) => return Ok(file),
                Err(TryLockError::Error(why)) => return Err(broken(why)),
                Err(TryLockError::WouldBlock) => self.wait(self.pace.look)?,
            }
        }
    }

    /// Counts this window as one that uses the server. While the last one stops it, this waits.
    fn hold(&mut self) -> Result<(), Halt> {
        if self.windows.is_none() {
            self.windows = Some(self.lock("native-windows.lock", File::try_lock_shared)?);
        }
        Ok(())
    }

    fn start(&mut self, skip_backup: bool) -> Result<String, Halt> {
        self.show(|s| s.log.clear());
        if let Some(version) = self.place.trying().filter(|v| !self.failed.contains(v)) {
            self.note(format!("huntaway {version} didn't come up after an update"));
            self.failed.push(version);
        }
        let mut skip = skip_backup;
        loop {
            let Some(choice) = self.place.choose(&self.failed) else {
                self.failed.clear();
                return Err(Halt::Fault(Fault::new("Couldn't find Huntaway's server. In a checkout, run `pnpm install` at its top.")));
            };
            match self.start_one(&choice, std::mem::take(&mut skip)) {
                Ok(token) => {
                    for version in std::mem::take(&mut self.failed) {
                        self.note(format!("marking huntaway {version} bad"));
                        if let Err(why) = self.place.mark_bad(&version) {
                            self.note(format!("couldn't save that: {why}"));
                        }
                    }
                    return Ok(token.unwrap_or_else(|| self.token()));
                }
                Err(Halt::Early(fault)) => {
                    let taken = probe(self.place.port) != Probe::Refused;
                    let Some(version) = choice.version.filter(|_| fault.backup.is_none() && !taken) else {
                        self.failed.clear();
                        return Err(Halt::Fault(fault));
                    };
                    self.note(format!("huntaway {version} didn't start ({})", fault.why));
                    self.failed.push(version);
                }
                Err(halt) => return Err(halt),
            }
        }
    }

    fn command(&mut self, choice: &Choice, skip_backup: bool) -> std::io::Result<(Command, PathBuf)> {
        let log = private(&self.place.config, LOG, true)?;
        let path = self.path.get_or_insert_with(|| path(&self.place));
        let mut command = Command::new(&choice.bin);
        command.args(self.place.arguments()).env("PATH", path).envs(self.place.release_vars()).stdin(Stdio::null());
        command.stdout(log.try_clone()?).stderr(log);
        for name in OWN {
            command.env_remove(name);
        }
        if self.place.skip_backup {
            command.env("HUNTAWAY_SKIP_DB_BACKUP", "1");
        }
        if skip_backup {
            command.env("HUNTAWAY_SKIP_DB_BACKUP_ONCE", "1");
        }
        // Nothing that ends this window, such as a Ctrl+C where it was started, ends the server too.
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(&mut command, 0);
        Ok((command, self.place.config.join(LOG)))
    }

    /// Starts one, and gives the token it says once it is ready.
    fn start_one(&mut self, choice: &Choice, skip_backup: bool) -> Result<Option<String>, Halt> {
        let which = match &choice.version {
            Some(version) => format!(" {version}"),
            None if choice.bundled => " that came with the app".into(),
            None => String::new(),
        };
        self.step(Step::new(format!("Starting the server{which}")));
        if skip_backup {
            self.note("starting without a backup of the database, as asked");
        }
        let cannot = |why: std::io::Error| Halt::Early(Fault::new(format!("Couldn't run {}: {why}", choice.bin.display())));
        let (mut command, log) = self.command(choice, skip_backup).map_err(cannot)?;
        let mut tail = Tail::of(&log, SeekFrom::Start(0)).map_err(cannot)?;
        let child = command.spawn().map_err(cannot)?;
        self.remember(child.id());
        self.child = Some(child);

        let mut heard = Instant::now();
        let mut backup: Option<(Doing, u64)> = None;
        let mut no_backup = None;
        loop {
            let ended = self.reaped();
            for line in tail.lines(ended.is_some()) {
                match said::read(&line) {
                    Line::Ready(token) => {
                        self.step(Step::new("Opening the board"));
                        return Ok(token);
                    }
                    Line::Doing(doing) => {
                        heard = Instant::now();
                        self.step(doing.step(None));
                        backup = (doing.step == "backup" && doing.file.is_some()).then_some((doing, 0));
                    }
                    Line::NoBackup(why) => no_backup = Some(why),
                    Line::Said(line) if !line.trim().is_empty() => self.note(line),
                    Line::Said(_) => {}
                }
            }
            if let Some(status) = ended {
                let how = status.code().map_or_else(|| "a signal".to_owned(), |code| format!("code {code}"));
                let why =
                    no_backup.as_ref().map_or_else(|| format!("The server exited with {how}."), |b| format!("It couldn't back up the database: {}", b.why));
                return Err(Halt::Early(Fault { why, backup: no_backup, title: None }));
            }
            if let Some((doing, had)) = &mut backup {
                let size = doing.file.as_ref().and_then(|f| std::fs::metadata(f).ok()).map_or(0, |m| m.len());
                if size != *had {
                    (heard, *had) = (Instant::now(), size);
                    let step = doing.step(Some(size));
                    self.step(step);
                }
            }
            if heard.elapsed() >= self.pace.quiet {
                let doing = match self.shown.lock().unwrap_or_else(PoisonError::into_inner).now.clone() {
                    Now::Starting(step) => step.what.to_lowercase(),
                    _ => "starting".into(),
                };
                let why = format!("The server didn't start: it said nothing for {} seconds while {doing}.", self.pace.quiet.as_secs());
                return Err(Halt::Fault(Fault::new(why)));
            }
            self.wait(self.pace.look)?;
        }
    }

    /// How the server that this window started ended, if it did.
    fn reaped(&mut self) -> Option<ExitStatus> {
        let ended = self.child.as_mut()?.try_wait().ok()??;
        self.ended = self.child.take().map(|child| child.id());
        Some(ended)
    }

    /// The one that the app started is gone and something else has its port: that is watched as someone else's. Not while a
    /// window starts another, whose note this could take for the old one.
    fn lose(&mut self) {
        let turn = private(&self.place.config, "native-start.lock", false).ok().filter(|file| file.try_lock().is_ok());
        if turn.is_some() {
            self.forget_dead();
        }
    }

    /// Takes the note away of a server that is known to have ended.
    fn forget_dead(&mut self) {
        let _ended = self.reaped();
        let Some((pid, at)) = self.record() else { return };
        let child = self.child.as_ref().is_some_and(|c| c.id() == pid);
        // Without when it began there is no telling whether another window's still runs.
        let gone = self.ended == Some(pid) || !at.is_empty() && born(pid).is_none_or(|now| now != at);
        if !child && gone {
            let _none = std::fs::remove_file(self.place.config.join(RECORD));
        }
    }

    /// Notes for the other windows, and for later ones, which process the server is.
    fn remember(&self, pid: u32) {
        let said = json!({ "pid": pid, "born": born(pid), "port": self.place.port }).to_string();
        let kept = private(&self.place.config, RECORD, true).and_then(|mut file| file.write_all(said.as_bytes()));
        if let Err(why) = kept {
            self.note(format!("couldn't note which process the server is: {why}"));
        }
    }

    /// The process of the server that a window of this app started, alive or not.
    fn record(&self) -> Option<(u32, String)> {
        let had: Value = serde_json::from_slice(&std::fs::read(self.place.config.join(RECORD)).ok()?).ok()?;
        let pid = u32::try_from(had["pid"].as_u64()?).ok()?;
        (had["port"] == self.place.port).then(|| (pid, had["born"].as_str().unwrap_or_default().to_owned()))
    }

    /// The same, when it is alive.
    fn ours(&mut self) -> Option<u32> {
        let _ended = self.reaped();
        let (pid, at) = self.record()?;
        let child = self.child.as_ref().is_some_and(|c| c.id() == pid);
        (child || born(pid).is_some_and(|now| now == at)).then_some(pid)
    }

    /// Stops the server when no window is left that uses it.
    fn finish(&mut self) {
        // Let go of rather than only closed: a program that is being started has a copy of it for a moment.
        if let Some(held) = self.windows.take() {
            let _free = held.unlock();
        }
        let last = private(&self.place.config, "native-windows.lock", false).ok().filter(|file| file.try_lock().is_ok());
        if last.is_some()
            && let Some(pid) = self.ours()
        {
            self.step(Step::new("Stopping the server").more("Agents keep running, and the next server picks them back up."));
            self.end(pid);
            let _none = std::fs::remove_file(self.place.config.join(RECORD));
        }
        drop(last);
        if let Some(done) = self.done.take() {
            done();
        }
    }

    #[cfg(unix)]
    fn end(&mut self, pid: u32) {
        signal(pid, false);
        let until = Instant::now() + self.pace.stop;
        while self.ours().is_some() {
            if Instant::now() >= until {
                return signal(pid, true);
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[cfg(not(unix))]
    fn end(&mut self, _: u32) {
        if let Some(mut child) = self.child.take() {
            let _gone = child.kill().and_then(|()| child.wait());
        }
    }
}

/// The `PATH` for what the app starts.
pub fn path(place: &Place) -> String {
    if place.bundle.is_some() { shell_path(place) } else { place.path.clone() }
}

/// The `PATH` that the person's shell has once they log in: a program started from the desktop has a shorter one, and
/// agents and git are looked for along it.
fn shell_path(place: &Place) -> String {
    const MARK: &str = "__HUNTAWAY_PATH__";
    if cfg!(windows) {
        return place.path.clone();
    }
    let mut shell = Command::new(&place.shell);
    shell.args(["-ilc", &format!("printf '\\n{MARK}%s\\n' \"$PATH\"")]).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    let said = shell.spawn().ok().and_then(|mut child| {
        let mut out = child.stdout.take()?;
        let (tell, told) = channel();
        let _started = rune::task::spawn("shell-path", move || {
            let mut said = String::new();
            let _read = out.read_to_string(&mut said);
            let _gone = tell.send(said);
        });
        let said = told.recv_timeout(Duration::from_secs(5)).ok();
        let _ended = child.kill();
        let _reaped = child.wait();
        said
    });
    let theirs = said.as_deref().unwrap_or_default().lines().find_map(|line| line.strip_prefix(MARK)).unwrap_or_default();
    let mut all: Vec<&str> = Vec::new();
    for dir in theirs.split(':').chain(place.path.split(':')) {
        if !dir.is_empty() && !all.contains(&dir) {
            all.push(dir);
        }
    }
    all.join(":")
}

#[cfg(all(test, unix))]
mod tests;
