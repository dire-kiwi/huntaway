//! The board's server, for the windows (apps/desktop/src/main/Servers.ts and ServerProcess.ts): the one configured
//! (remote mode), one already running on the port, or one started here through the launcher (`huntaway serve`,
//! which runs `huntaway-rs`). A server started here that stops after it was ready is started again with backoff; one
//! this app attached to is left alone, and so is everything on quit but a server started here.
//!
//! The server to start: `HUNTAWAY_SERVER_BIN` or desktop.json's `serverBin`; else the `huntaway` beside this app's
//! binary (a release with the app in it: the bundled server); else the checkout's `apps/server/bin/huntaway`, run with
//! `HUNTAWAY_IMPL=rust` (and the `huntaway-rs` built beside this binary). Unlike the Electron app it doesn't choose
//! among the releases installed in the data folder itself: the Rust server does that as it starts (`exec_installed`,
//! R9.1), among the Rust releases in `<data>/app-rs/` (huntaway-update's `releases::APP_DIR`), marking a version that
//! never came up bad.
//!
//! Plain threads, not GPUI: the windows hear what happens through the `News` callback.

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use crate::config::Desktop;
use crate::health;
use crate::progress::{
    BackupFailure, StartupView, app_step, backup_failure, protocol_line, ready_token, server_step,
    startup_step,
};

/// The server's last lines of output kept for the progress and error pages.
pub const LOG_LINES: usize = 40;
/// How long a start waits for the ready line, from the last word of how far it has got, before it counts as slow.
pub const READY_TIMEOUT: Duration = Duration::from_secs(15);
/// How often the backup's file is looked at while the server copies the database.
const BACKUP_WATCH: Duration = Duration::from_millis(250);
/// How long to wait for the last of a server's output after it exits (agents it started may hold its pipes).
const DRAIN: Duration = Duration::from_millis(500);
/// A server started here that stops this many times in RESTART_WINDOW is not started again by itself.
const MAX_RESTARTS: usize = 5;
const RESTART_WINDOW: Duration = Duration::from_secs(5 * 60);
/// How long a stopped server has after SIGTERM before SIGKILL.
const STOP_GRACE: Duration = Duration::from_secs(10);

/// The lines a server writes to `pipe`, until it ends. Bytes that aren't UTF-8 (a build step's, a path's) are replaced:
/// stopping at them would leave the pipe unread, and the server waiting to write to it.
fn text_lines(pipe: impl std::io::Read) -> impl Iterator<Item = String> {
    BufReader::new(pipe)
        .split(b'\n')
        .map_while(Result::ok)
        .map(|l| String::from_utf8_lossy(l.strip_suffix(b"\r").unwrap_or(&l)).into_owned())
}

/// The server the board is on.
#[derive(Debug, Clone, PartialEq)]
pub struct Target {
    pub base: String,
    pub token: String,
}

/// No server could be found or started; the error page says why.
#[derive(Debug, Clone, PartialEq)]
pub struct Unavailable {
    pub message: String,
    pub title: Option<String>,
    pub backup: Option<BackupFailure>,
}

impl Unavailable {
    fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            title: None,
            backup: None,
        }
    }
}

/// How far the server's start has got, for the progress page: the step, and the server's last lines of output.
#[derive(Debug, Clone, PartialEq)]
pub struct Startup {
    pub view: StartupView,
    pub log: Vec<String>,
}

/// What the windows hear.
#[derive(Debug, Clone, PartialEq)]
pub enum News {
    /// The start moved on (the progress page).
    Startup(Startup),
    /// Whether this app is starting a server now (not attaching to one): a window shows the progress page at once.
    Starting(bool),
    /// A server is there now (windows on the error page load the board).
    Up,
    /// None is, and why.
    Down(Unavailable),
}

/// A value set once, waited for.
struct Once<T>(Mutex<Option<T>>, Condvar);

impl<T: Clone> Once<T> {
    fn new() -> Arc<Self> {
        Arc::new(Once(Mutex::new(None), Condvar::new()))
    }

    fn set(&self, v: T) {
        let mut g = lock(&self.0);
        if g.is_none() {
            *g = Some(v);
            self.1.notify_all();
        }
    }

    fn get(&self) -> Option<T> {
        lock(&self.0).clone()
    }

    fn wait(&self) -> T {
        let mut g = lock(&self.0);
        loop {
            if let Some(v) = g.as_ref() {
                return v.clone();
            }
            g = self.1.wait(g).unwrap_or_else(|e| e.into_inner());
        }
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// One server started here, through the launcher.
struct Handle {
    pid: u32,
    /// Its token once it printed its ready line (none inside when it was given one, which it doesn't print).
    ready: Arc<Once<Option<String>>>,
    /// Its exit code (none when a signal ended it), once it has exited and the last of its output is in.
    exited: Arc<Once<Option<i32>>>,
    backup: Arc<Mutex<Option<BackupFailure>>>,
    /// Woken on any of those, and on its progress.
    poke: Arc<(Mutex<u64>, Condvar)>,
}

impl Handle {
    fn poke(poke: &(Mutex<u64>, Condvar)) {
        *lock(&poke.0) += 1;
        poke.1.notify_all();
    }

    /// SIGTERM to the launcher (which stops the server), SIGKILL after 10 seconds; waits for it to exit. Only the
    /// launcher is signalled: agents run under ia-shim and outlive the server.
    fn stop(&self) {
        signal(self.pid, libc::SIGTERM);
        let deadline = Instant::now() + STOP_GRACE;
        while self.exited.get().is_none() {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                signal(self.pid, libc::SIGKILL);
                self.exited.wait();
                return;
            }
            let g = lock(&self.poke.0);
            let _ = self
                .poke
                .1
                .wait_timeout(g, left.min(Duration::from_millis(100)));
        }
    }
}

fn signal(pid: u32, sig: libc::c_int) {
    // SAFETY: kill(2) on the launcher this app started, by its pid.
    unsafe {
        libc::kill(pid as libc::pid_t, sig);
    }
}

/// Why a start failed (it exited or couldn't be run before it said it was ready, or took too long), and why it couldn't
/// back up the database, if that was it. With no installed versions to fall back from here (the server chooses among
/// them itself), whether it was early doesn't matter.
#[derive(Debug, Clone)]
struct StartFailed {
    message: String,
    backup: Option<BackupFailure>,
}

/// A server to start, and the environment it's started with.
#[derive(Debug, Clone)]
pub struct Choice {
    pub bin: PathBuf,
    pub env: Vec<(String, String)>,
}

/// The server to start (see the module), or why there's none.
pub fn find_server(
    desktop: &Desktop,
    var: impl Fn(&str) -> Option<String>,
) -> Result<Choice, String> {
    if let Some(bin) = desktop.server_bin.as_ref().filter(|b| b.exists()) {
        return Ok(Choice {
            bin: bin.clone(),
            env: vec![],
        });
    }
    if let Some(dir) = &desktop.exe_dir {
        let bundled = dir.join("huntaway");
        if bundled.is_file() && desktop.checkout_root.is_none() {
            let mut env = vec![(
                "HUNTAWAY_BUNDLED_SERVER".to_owned(),
                bundled.to_string_lossy().into_owned(),
            )];
            if var("HUNTAWAY_RELEASE_UPDATES").is_none() {
                env.push((
                    "HUNTAWAY_RELEASE_UPDATES".into(),
                    "dire-kiwi/huntaway".into(),
                ));
            }
            return Ok(Choice { bin: bundled, env });
        }
    }
    if let Some(root) = &desktop.checkout_root {
        let launcher = root.join("apps/server/bin/huntaway");
        let mut env = vec![];
        if var("HUNTAWAY_IMPL").is_none() {
            env.push(("HUNTAWAY_IMPL".to_owned(), "rust".to_owned()));
        }
        // The huntaway-rs built with this app (the same target folder and profile), else the launcher's choice.
        if var("HUNTAWAY_RS_BIN").is_none()
            && let Some(rs) = desktop
                .exe_dir
                .as_ref()
                .map(|d| d.join("huntaway-rs"))
                .filter(|p| p.is_file())
        {
            env.push(("HUNTAWAY_RS_BIN".into(), rs.to_string_lossy().into_owned()));
        }
        return Ok(Choice { bin: launcher, env });
    }
    Err("Could not find the huntaway server. Set HUNTAWAY_SERVER_BIN, or serverBin in desktop.json.".into())
}

type Listener = Box<dyn Fn(News) + Send + Sync>;
/// The environment, by name.
type Env = Box<dyn Fn(&str) -> Option<String> + Send + Sync>;

struct State {
    startup: Startup,
    server: Option<Arc<Handle>>,
    stopping: bool,
    skip_backup_once: bool,
    restarts: Vec<Instant>,
    windows: usize,
    target: Option<Target>,
    /// The resolution under way: windows that load together share one.
    resolving: Option<Arc<Once<Result<Target, Unavailable>>>>,
    starting: bool,
}

struct Inner {
    desktop: Desktop,
    state: Mutex<State>,
    listener: Listener,
    /// The environment the server to start is looked for in (the process's; a test's own).
    var: Env,
}

/// The servers of the windows: see the module.
#[derive(Clone)]
pub struct Servers(Arc<Inner>);

impl Servers {
    /// For `desktop`, telling `listener` what happens (from the servers' threads).
    pub fn new(desktop: Desktop, listener: impl Fn(News) + Send + Sync + 'static) -> Servers {
        Self::with_env(desktop, listener, |k| std::env::var(k).ok())
    }

    pub fn with_env(
        desktop: Desktop,
        listener: impl Fn(News) + Send + Sync + 'static,
        var: impl Fn(&str) -> Option<String> + Send + Sync + 'static,
    ) -> Servers {
        Servers(Arc::new(Inner {
            desktop,
            state: Mutex::new(State {
                startup: Startup {
                    view: app_step("Starting the server", None),
                    log: vec![],
                },
                server: None,
                stopping: false,
                skip_backup_once: false,
                restarts: vec![],
                windows: 1,
                target: None,
                resolving: None,
                starting: false,
            }),
            listener: Box::new(listener),
            var: Box::new(var),
        }))
    }

    pub fn desktop(&self) -> &Desktop {
        &self.0.desktop
    }

    fn state(&self) -> MutexGuard<'_, State> {
        lock(&self.0.state)
    }

    fn tell(&self, news: News) {
        (self.0.listener)(news);
    }

    /// How far the start has got now.
    pub fn startup(&self) -> Startup {
        self.state().startup.clone()
    }

    /// The server's last lines of output and the app's notes about its start.
    pub fn log(&self) -> Vec<String> {
        self.state().startup.log.clone()
    }

    pub fn starting(&self) -> bool {
        self.state().starting
    }

    /// The last server resolved.
    pub fn target(&self) -> Option<Target> {
        self.state().target.clone()
    }

    /// How many board windows are open: a server lost with none open is not started again.
    pub fn set_windows(&self, n: usize) {
        self.state().windows = n;
    }

    fn update_startup(&self, f: impl FnOnce(&mut Startup)) {
        let s = {
            let mut st = self.state();
            f(&mut st.startup);
            st.startup.clone()
        };
        self.tell(News::Startup(s));
    }

    /// What the app is doing about its server now, for the progress page ("Restarting the app").
    pub fn set_step(&self, view: StartupView) {
        self.update_startup(|s| s.view = view);
    }

    fn keep(&self, line: &str) {
        self.update_startup(|s| {
            s.log.push(line.to_owned());
            let over = s.log.len().saturating_sub(LOG_LINES);
            s.log.drain(..over);
        });
    }

    /// A line about the server's start, in the app's log and the error page's server output.
    fn note(&self, line: &str) {
        eprintln!("{line}");
        self.keep(line);
    }

    fn set_starting(&self, now: bool) {
        self.state().starting = now;
        self.tell(News::Starting(now));
    }

    /// The next start goes ahead without a backup of the database (the error page's "Start without a backup").
    pub fn skip_backup_once(&self) {
        self.note("starting without a backup of the database, as asked");
        self.state().skip_backup_once = true;
    }

    fn read_token(&self) -> String {
        std::fs::read_to_string(self.0.desktop.data_dir.join("auth_token"))
            .map(|t| t.trim().to_owned())
            .unwrap_or_default()
    }

    fn base(&self) -> String {
        format!("http://127.0.0.1:{}", self.0.desktop.port)
    }

    /// The server to use, found or started (one at a time: windows that load together share one). Blocking.
    pub fn resolve(&self) -> Result<Target, Unavailable> {
        let (pending, mine) = {
            let mut st = self.state();
            match &st.resolving {
                Some(p) => (p.clone(), false),
                None => {
                    let p = Once::new();
                    st.resolving = Some(p.clone());
                    (p, true)
                }
            }
        };
        if mine {
            let found = self.resolve_target();
            let mut st = self.state();
            st.resolving = None;
            if let Ok(t) = &found {
                st.target = Some(t.clone());
            }
            drop(st);
            pending.set(found);
        }
        pending.wait()
    }

    fn resolve_target(&self) -> Result<Target, Unavailable> {
        if let Some(base) = self.0.desktop.remote() {
            return Ok(Target {
                base,
                token: self.0.desktop.file.token.clone().unwrap_or_default(),
            });
        }
        let port = self.0.desktop.port;
        self.set_step(app_step(
            "Looking for the server",
            Some(&format!("on port {port}")),
        ));
        let base = self.base();
        let up = health::healthy(port, 10).map_err(Unavailable::new)?;
        if up {
            return Ok(Target {
                base,
                token: self.read_token(),
            });
        }
        match self.start_server() {
            Ok(token) => Ok(Target { base, token }),
            Err(e) => {
                // Another launch's server may have taken the port meanwhile: use it.
                if health::healthy(port, 3).unwrap_or(false) {
                    return Ok(Target {
                        base,
                        token: self.read_token(),
                    });
                }
                Err(Unavailable {
                    message: e.message,
                    title: None,
                    backup: e.backup,
                })
            }
        }
    }

    fn server_args(&self) -> Vec<String> {
        let d = &self.0.desktop;
        let mut args = vec!["serve".into(), "--port".into(), d.port.to_string()];
        if d.data_dir_given {
            args.push("--data-dir".into());
            args.push(d.data_dir.to_string_lossy().into_owned());
        }
        if let Some(host) = &d.file.host {
            args.push("--host".into());
            args.push(host.clone());
        }
        args
    }

    /// Start a server and answer its token.
    fn start_server(&self) -> Result<String, StartFailed> {
        self.set_starting(true);
        self.update_startup(|s| s.log.clear());
        let result = (|| {
            let choice =
                find_server(&self.0.desktop, &self.0.var).map_err(|message| StartFailed {
                    message,
                    backup: None,
                })?;
            self.start_one(&choice)
        })();
        self.set_starting(false);
        let token = result?;
        Ok(token.unwrap_or_else(|| self.read_token()))
    }

    /// Start `choice`, answering its token once it is ready. Fails if it exits (or can't be run) first, or
    /// after READY_TIMEOUT with no word of how far it has got; should it be ready after all while it is still the
    /// latest start, the windows hear it is up. If it exits after it was ready, it was lost (`server_lost`).
    fn start_one(&self, choice: &Choice) -> Result<Option<String>, StartFailed> {
        eprintln!("starting the huntaway server: {}", choice.bin.display());
        self.set_step(app_step("Starting the server", None));
        let mut command = Command::new(&choice.bin);
        command
            .args(self.server_args())
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        for (k, v) in &choice.env {
            command.env(k, v);
        }
        let once = std::mem::take(&mut self.state().skip_backup_once);
        if self.0.desktop.file.skip_db_backup {
            command.env("HUNTAWAY_SKIP_DB_BACKUP", "1");
        }
        if once {
            command.env("HUNTAWAY_SKIP_DB_BACKUP_ONCE", "1");
        }
        let mut child: Child = command.spawn().map_err(|e| StartFailed {
            message: format!("{}: {e}", choice.bin.display()),
            backup: None,
        })?;
        let handle = Arc::new(Handle {
            pid: child.id(),
            ready: Once::new(),
            exited: Once::new(),
            backup: Arc::new(Mutex::new(None)),
            poke: Arc::new((Mutex::new(0), Condvar::new())),
        });
        self.state().server = Some(handle.clone());
        // When it last said how far it had got: the wait for its ready line runs from there.
        let heard = Arc::new(Mutex::new(Instant::now()));
        // The step now, which the backup's watcher follows.
        let step: Arc<Mutex<Option<u64>>> = Arc::new(Mutex::new(None));
        let timed_out = Arc::new(Mutex::new(false));
        let mut readers = vec![];
        if let Some(out) = child.stdout.take() {
            let (this, handle, heard, step, late) = (
                self.clone(),
                handle.clone(),
                heard.clone(),
                step.clone(),
                timed_out.clone(),
            );
            readers.push(std::thread::spawn(move || {
                let mut steps = 0u64;
                for line in text_lines(out) {
                    println!("{line}");
                    if !line.trim().is_empty() && !protocol_line(&line) {
                        this.keep(&line);
                    }
                    if line.contains("HUNTAWAY_READY ") {
                        this.set_step(app_step("Opening the board", None));
                    }
                    if let Some(token) = ready_token(&line) {
                        handle.ready.set(token);
                        Handle::poke(&handle.poke);
                        // Ready only after the wait timed out: the windows hear it is up, if it's still the latest.
                        if *lock(&late) && this.is_latest(&handle) {
                            this.tell(News::Up);
                        }
                    }
                    if let Some(f) = backup_failure(&line) {
                        *lock(&handle.backup) = Some(f);
                    }
                    if let Some(said) = startup_step(&line) {
                        steps += 1;
                        *lock(&heard) = Instant::now();
                        *lock(&step) = Some(steps);
                        this.set_step(server_step(&said, None));
                        Handle::poke(&handle.poke);
                        if said.step == "backup"
                            && let Some(file) = said.file.clone()
                        {
                            this.watch_backup(said, PathBuf::from(file), steps, &step, &heard);
                        }
                    }
                }
            }));
        }
        if let Some(err) = child.stderr.take() {
            let this = self.clone();
            readers.push(std::thread::spawn(move || {
                for line in text_lines(err) {
                    eprintln!("{line}");
                    if !line.trim().is_empty() {
                        this.keep(&line);
                    }
                }
            }));
        }
        // Its exit, whenever that is: once the last of its output is in.
        {
            let (this, handle, step) = (self.clone(), handle.clone(), step.clone());
            std::thread::spawn(move || {
                let code = child.wait().ok().and_then(|s| s.code());
                let deadline = Instant::now() + DRAIN;
                for r in readers {
                    while !r.is_finished() && Instant::now() < deadline {
                        std::thread::sleep(Duration::from_millis(10));
                    }
                }
                *lock(&step) = None;
                handle.exited.set(code);
                Handle::poke(&handle.poke);
                this.exited(&handle, code);
            });
        }
        // Wait: ready, exited, or quiet too long.
        loop {
            if let Some(token) = handle.ready.get() {
                return Ok(token);
            }
            if let Some(code) = handle.exited.get() {
                let backup = lock(&handle.backup).clone();
                let message = match &backup {
                    Some(b) => format!("It couldn't back up the database: {}", b.why),
                    None => match code {
                        Some(c) => format!("Server exited with code {c}"),
                        None => "Server exited with a signal".into(),
                    },
                };
                return Err(StartFailed { message, backup });
            }
            let left = (*lock(&heard) + READY_TIMEOUT).saturating_duration_since(Instant::now());
            if left.is_zero() {
                *lock(&timed_out) = true;
                let doing = self.startup().view.step.to_lowercase();
                return Err(StartFailed {
                    message: format!(
                        "Server did not start: it said nothing for {}s while {doing}",
                        READY_TIMEOUT.as_secs()
                    ),
                    backup: None,
                });
            }
            let g = lock(&handle.poke.0);
            let _ = handle
                .poke
                .1
                .wait_timeout(g, left.min(Duration::from_millis(200)));
            // A server that is ready only after the wait timed out is still taken (the windows hear it then).
        }
    }

    /// The backup's file growing, until the server moves on: the copy holds its one thread, so it can't say.
    fn watch_backup(
        &self,
        backup: huntaway_protocol::contracts::StartupStep,
        file: PathBuf,
        at: u64,
        step: &Arc<Mutex<Option<u64>>>,
        heard: &Arc<Mutex<Instant>>,
    ) {
        let (this, step, heard) = (self.clone(), step.clone(), heard.clone());
        std::thread::spawn(move || {
            let mut last = None;
            loop {
                std::thread::sleep(BACKUP_WATCH);
                if *lock(&step) != Some(at) {
                    return;
                }
                let size = std::fs::metadata(&file).map_or(0, |m| m.len());
                if last == Some(size) {
                    continue;
                }
                last = Some(size);
                *lock(&heard) = Instant::now();
                this.set_step(server_step(&backup, Some(size as f64)));
            }
        });
    }

    /// The server started here exited.
    fn exited(&self, handle: &Arc<Handle>, code: Option<i32>) {
        {
            let mut st = self.state();
            if st.server.as_ref().is_some_and(|s| Arc::ptr_eq(s, handle)) {
                st.server = None;
            }
            if st.stopping {
                return;
            }
        }
        eprintln!(
            "huntaway server exited ({})",
            code.map_or("signal".into(), |c| c.to_string())
        );
        // One that exits before it was ready failed its start (the windows show why); one after was lost.
        if handle.ready.get().is_some() {
            let this = self.clone();
            std::thread::spawn(move || this.server_lost());
        }
    }

    fn is_latest(&self, handle: &Arc<Handle>) -> bool {
        let st = self.state();
        !st.stopping && st.server.as_ref().is_some_and(|s| Arc::ptr_eq(s, handle))
    }

    /// The server started here stopped after it was ready. The board stays open and reconnects once there is a server
    /// again: one that started meanwhile, or one started here again, waiting longer after each that stops at once (1,
    /// 2, 4, 8, 16 seconds). After five of those in five minutes, the error page says why, in every window.
    fn server_lost(&self) {
        let now = Instant::now();
        let recent = {
            let mut st = self.state();
            st.restarts
                .retain(|t| now.duration_since(*t) < RESTART_WINDOW);
            let recent = st.restarts.len();
            if recent >= MAX_RESTARTS {
                st.restarts.clear();
            } else {
                st.restarts.push(now);
            }
            recent
        };
        if recent >= MAX_RESTARTS {
            self.tell(News::Down(Unavailable {
                message: format!("It stopped {} times in five minutes.", recent + 1),
                title: Some("Huntaway's server stopped".into()),
                backup: None,
            }));
            return;
        }
        std::thread::sleep(Duration::from_secs(1 << recent.min(4)).min(Duration::from_secs(30)));
        {
            let st = self.state();
            if st.stopping || st.windows == 0 {
                return;
            }
        }
        let port = self.0.desktop.port;
        let up = match health::healthy(port, 10) {
            Ok(true) => Ok(()),
            Ok(false) => self.start_server().map(|_| ()),
            Err(e) => Err(StartFailed {
                message: e,
                backup: None,
            }),
        };
        match up {
            Ok(()) => {
                eprintln!("the huntaway server is up again");
                self.tell(News::Up);
            }
            Err(e) if !health::healthy(port, 3).unwrap_or(false) => {
                self.tell(News::Down(Unavailable {
                    message: format!("It didn't start again: {}", e.message),
                    title: Some("Huntaway's server stopped".into()),
                    backup: e.backup,
                }))
            }
            Err(_) => self.tell(News::Up),
        }
    }

    /// Whether a server started here is running.
    pub fn running(&self) -> bool {
        self.state().server.is_some()
    }

    /// The app is quitting: stop the server started here (SIGTERM, SIGKILL after 10 seconds), waiting for it. False
    /// when there was none.
    pub fn quit(&self) -> bool {
        let current = {
            let mut st = self.state();
            st.stopping = true;
            st.server.take()
        };
        let Some(server) = current else { return false };
        self.set_step(app_step(
            "Stopping the server",
            Some("Agents keep running, and the next server picks them back up."),
        ));
        server.stop();
        true
    }

    /// The app goes on after all (an update's new app didn't start): a server is started again as before [`Self::quit`].
    pub fn resume(&self) {
        self.state().stopping = false;
    }

    /// The pid of the launcher started here, if one runs.
    pub fn pid(&self) -> Option<u32> {
        self.state().server.as_ref().map(|s| s.pid)
    }
}

/// The token in a data folder's `auth_token`, if any.
pub fn token_of(data_dir: &Path) -> Option<String> {
    std::fs::read_to_string(data_dir.join("auth_token"))
        .ok()
        .map(|t| t.trim().to_owned())
        .filter(|t| !t.is_empty())
}

#[cfg(test)]
mod tests;
