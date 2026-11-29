//! The host's one Cua Driver (apps/server/src/desktop/CuaDriver.ts): `cua-driver mcp`, a child of this server spoken
//! MCP to over its stdio. On Linux it owns the driver's runtime for as long as its stdin is open, so every task's calls
//! go through this one process. It starts when a call needs it and stops after [`IDLE`] without one; stopping closes
//! its stdin, then kills it if it hasn't gone 5 s later. Where the driver comes from: the server's
//! `HUNTAWAY_CUA_DRIVER`, else the newest the host's page installed (`<data>/cua-driver/<version>/cua-driver`), else
//! `cua-driver` on PATH. Never this machine's desktop in tests: their configuration names the fake driver
//! (`fake-cua-driver`) and says whether the screen is locked.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use huntaway_platform::proc::{Proc, RunOptions};
use huntaway_protocol::contracts::{
    DesktopDriverStatus, DesktopDriverStatusState as State, DesktopStatusInstalled,
    DesktopStatusInstalledSource as Source,
};
use huntaway_store::columns::now_timestamp;
use serde_json::{Value, json};
use tokio::sync::watch;

use super::cua::{
    CuaResult, Env, LOCKERS, SESSION_VARS, is_version, newest_first, session_env, session_kind,
};
use super::process::{DriverError, DriverProcess};

/// Stop the driver after this long without a call.
pub const IDLE: Duration = Duration::from_secs(600);
/// How long the driver has to start (and answer `initialize` and `tools/list`).
const START: Duration = Duration::from_secs(30);
/// A call's default time limit.
pub const CALL: Duration = Duration::from_secs(120);
/// How long a stopped driver has to exit on its own before it is killed.
const STOP_GRACE: Duration = Duration::from_secs(5);
/// How long whether the screen is locked is kept.
const LOCK_CACHE: Duration = Duration::from_millis(2000);

/// Where the driver comes from, and what this host would run.
pub type Found = DesktopStatusInstalled;

/// What the driver is given and looked for with.
#[derive(Debug, Clone)]
pub struct DriverConfig {
    /// Where the host page's installs go (`<data>/cua-driver`), each in a folder named for its version.
    pub install_root: PathBuf,
    /// `HUNTAWAY_CUA_DRIVER`.
    pub cua_driver: Option<PathBuf>,
    /// The server's `PATH`.
    pub path: String,
    /// `HUNTAWAY_DESKTOP_LOCKED`: when given, neither the session nor the screen's lock is asked of the machine.
    pub locked: Option<bool>,
    /// The server's own session variables (and `XDG_RUNTIME_DIR`, `XDG_SESSION_ID`, `CUA_DRIVER_RS_ENABLE_WAYLAND`).
    pub own_env: Env,
    /// Node's name for the platform (`linux`, `darwin`).
    pub platform: String,
    /// [`IDLE`], but for tests.
    pub idle: Duration,
}

impl DriverConfig {
    /// The server's session variables, from this process's environment.
    pub fn own_env_of_process() -> Env {
        SESSION_VARS
            .iter()
            .copied()
            .chain([
                "XDG_RUNTIME_DIR",
                "XDG_SESSION_ID",
                "CUA_DRIVER_RS_ENABLE_WAYLAND",
            ])
            .filter_map(|k| std::env::var(k).ok().map(|v| (k.to_owned(), v)))
            .collect()
    }
}

/// The running driver, and what it offers: each tool's argument names.
struct Running {
    proc: Arc<DriverProcess>,
    tools: HashMap<String, HashSet<String>>,
    env: Env,
}

struct Inner {
    running: Option<Arc<Running>>,
    /// Its `stderr` is filled in when asked (`status`).
    status: DesktopDriverStatus,
    /// Bumped by every stop: a start that was going when it came doesn't keep what it started.
    generation: u64,
}

fn stopped() -> DesktopDriverStatus {
    DesktopDriverStatus {
        state: State::Stopped,
        version: None,
        error: None,
        started_at: None,
        last_call_at: None,
        tools: 0,
        stderr: String::new(),
    }
}

pub struct CuaDriver {
    cfg: DriverConfig,
    me: Weak<CuaDriver>,
    inner: Mutex<Inner>,
    starting: tokio::sync::Mutex<()>,
    idle: Mutex<Option<tokio::task::AbortHandle>>,
    lock_cache: Mutex<Option<(Instant, Option<bool>)>>,
    changed: watch::Sender<State>,
    proc: Proc,
}

fn exists(p: &Path) -> bool {
    p.exists()
}

impl CuaDriver {
    pub fn new(cfg: DriverConfig) -> Arc<CuaDriver> {
        Arc::new_cyclic(|me| CuaDriver {
            cfg,
            me: me.clone(),
            inner: Mutex::new(Inner {
                running: None,
                status: stopped(),
                generation: 0,
            }),
            starting: tokio::sync::Mutex::new(()),
            idle: Mutex::new(None),
            lock_cache: Mutex::new(None),
            changed: watch::channel(State::Stopped).0,
            proc: Proc::new(),
        })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn set_status(&self, f: impl FnOnce(&mut DesktopDriverStatus)) {
        let state = {
            let mut i = self.lock();
            f(&mut i.status);
            i.status.state
        };
        self.changed.send_replace(state);
    }

    /// Where the host page's installs go.
    pub fn install_root(&self) -> &Path {
        &self.cfg.install_root
    }

    pub fn platform(&self) -> &str {
        &self.cfg.platform
    }

    /// The installed versions, newest first.
    pub fn installed_versions(&self) -> Vec<String> {
        let Ok(names) = std::fs::read_dir(&self.cfg.install_root) else {
            return Vec::new();
        };
        let found: Vec<String> = names
            .filter_map(|e| e.ok()?.file_name().into_string().ok())
            .filter(|v| is_version(v) && exists(&self.cfg.install_root.join(v).join("cua-driver")))
            .collect();
        newest_first(&found)
    }

    /// The driver this host would run, or None if it has none.
    pub fn find(&self) -> Option<Found> {
        if let Some(p) = &self.cfg.cua_driver {
            return Some(Found {
                path: p.to_string_lossy().into_owned(),
                source: Source::Env,
                version: None,
            });
        }
        if let Some(v) = self.installed_versions().into_iter().next() {
            return Some(Found {
                path: self
                    .cfg
                    .install_root
                    .join(&v)
                    .join("cua-driver")
                    .to_string_lossy()
                    .into_owned(),
                source: Source::Installed,
                version: Some(v),
            });
        }
        for dir in self.cfg.path.split(':') {
            if dir.is_empty() {
                continue;
            }
            let p = format!("{dir}/cua-driver");
            if exists(Path::new(&p)) {
                return Some(Found {
                    path: p,
                    source: Source::Path,
                    version: None,
                });
            }
        }
        None
    }

    /// The environment a start gives the driver over the server's: the graphical session's, found if it lacks it.
    async fn fresh_env(&self) -> Env {
        let own = &self.cfg.own_env;
        let linux = self.cfg.platform == "linux";
        let set = |k: &str| own.get(k).is_some_and(|v| !v.is_empty());
        if self.cfg.locked.is_some() || !linux || set("WAYLAND_DISPLAY") || set("DISPLAY") {
            return session_env(own, linux, "", &[]);
        }
        let systemd = self
            .proc
            .run(
                "systemctl",
                &["--user", "show-environment"],
                RunOptions {
                    timeout: Some(Duration::from_secs(5)),
                    ..RunOptions::default()
                },
            )
            .await
            .ok()
            .filter(|r| r.code == 0)
            .map(|r| r.stdout)
            .unwrap_or_default();
        let sockets: Vec<String> = own
            .get("XDG_RUNTIME_DIR")
            .filter(|r| !r.is_empty())
            .and_then(|r| std::fs::read_dir(r).ok())
            .map(|d| {
                d.filter_map(|e| e.ok()?.file_name().into_string().ok())
                    .collect()
            })
            .unwrap_or_default();
        session_env(own, linux, &systemd, &sockets)
    }

    /// The environment it runs with: the running driver's, else the one it would start with.
    pub async fn env(&self) -> Env {
        let running = self.lock().running.clone();
        match running {
            Some(r) => r.env.clone(),
            None => self.fresh_env().await,
        }
    }

    /// What kind of desktop it sees.
    pub async fn session(&self) -> Option<&'static str> {
        session_kind(&self.env().await, &self.cfg.platform)
    }

    /// Ends a driver: its stdin closed, then killed if it hasn't gone after the grace. In the background.
    fn end(running: Arc<Running>) {
        tokio::spawn(async move {
            running.proc.close();
            let _ = tokio::time::timeout(STOP_GRACE, running.proc.exited()).await;
            running.proc.kill();
        });
    }

    /// Forgets the driver and ends it. Not through `stop`: the idle task runs this, and `stop`'s abort of the idle task
    /// would end that task before it got here.
    fn stop_now(&self) {
        let was = {
            let mut i = self.lock();
            let was = i.running.take();
            i.generation += 1;
            if was.is_some() || i.status.state == State::Starting {
                i.status.state = State::Stopped;
                i.status.error = None;
                i.status.tools = 0;
            }
            was
        };
        self.changed.send_replace(self.lock().status.state);
        if let Some(r) = was {
            CuaDriver::end(r);
        }
    }

    /// Stops it (it starts again on the next call).
    pub fn stop(&self) {
        if let Some(h) = self.idle.lock().unwrap_or_else(|e| e.into_inner()).take() {
            h.abort();
        }
        self.stop_now();
    }

    /// Stops it and waits (at most 5 s) for it to exit, then kills it: the server stopping.
    pub async fn shutdown(&self) {
        if let Some(h) = self.idle.lock().unwrap_or_else(|e| e.into_inner()).take() {
            h.abort();
        }
        let was = self.lock().running.take();
        if let Some(r) = was {
            r.proc.close();
            let _ = tokio::time::timeout(STOP_GRACE, r.proc.exited()).await;
            r.proc.kill();
        }
    }

    /// After a call, or a start: the driver stops once it has gone `idle` without another.
    fn touch(&self) {
        let at = now_timestamp();
        self.set_status(|s| s.last_call_at = Some(at));
        let me = self.me.clone();
        let idle = self.cfg.idle;
        let task = tokio::spawn(async move {
            tokio::time::sleep(idle).await;
            if let Some(d) = me.upgrade() {
                d.stop_now();
            }
        });
        if let Some(old) = self
            .idle
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .replace(task.abort_handle())
        {
            old.abort();
        }
    }

    /// The driver has exited by itself (`why`): forgotten, unless another has replaced it.
    fn exited(&self, running: &Arc<Running>, why: &str) {
        let gone = {
            let mut i = self.lock();
            let same = i
                .running
                .as_ref()
                .is_some_and(|r| Arc::ptr_eq(&r.proc, &running.proc));
            if same {
                i.running = None;
                i.status.state = if why.starts_with("stopped") || why == "exited (0)" {
                    State::Stopped
                } else {
                    State::Failed
                };
                i.status.error = Some(format!("Cua Driver {why}"));
                i.status.tools = 0;
            }
            same
        };
        if gone {
            self.changed.send_replace(self.lock().status.state);
            running.proc.kill();
        }
    }

    async fn launch(&self) -> Result<(), DriverError> {
        let Some(found) = self.find() else {
            return Err(DriverError::new(
                "Cua Driver isn't installed on this host: install it from the host's page in Settings → Hosts",
            ));
        };
        let generation = self.lock().generation;
        let at = now_timestamp();
        self.set_status(|s| {
            s.state = State::Starting;
            s.error = None;
            s.started_at = Some(at);
        });
        let env = self.fresh_env().await;
        let p = Arc::new(DriverProcess::start(&found.path, &env));
        let handshake = async {
            let init = p
                .request(
                    "initialize",
                    json!({"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "huntaway", "version": "1"}}),
                    START,
                    "initialize",
                )
                .await?;
            p.notify("notifications/initialized");
            let list = p
                .request("tools/list", json!({}), START, "tools/list")
                .await?;
            Ok::<_, DriverError>((version_of(&init), tools_of(&list)))
        };
        let (version, tools) = match handshake.await {
            Ok(v) => v,
            Err(e) => {
                let reason = e.reason.clone();
                self.set_status(|s| {
                    s.state = State::Failed;
                    s.error = Some(reason);
                });
                CuaDriver::end(Arc::new(Running {
                    proc: p,
                    tools: HashMap::new(),
                    env,
                }));
                return Err(e);
            }
        };
        let running = Arc::new(Running {
            proc: p,
            tools,
            env,
        });
        let kept = {
            let mut i = self.lock();
            if i.generation != generation {
                false
            } else {
                i.running = Some(running.clone());
                i.status.state = State::Running;
                i.status.version = version;
                i.status.error = None;
                i.status.tools = running.tools.len() as i64;
                true
            }
        };
        self.changed.send_replace(self.lock().status.state);
        if !kept {
            CuaDriver::end(running);
            return Err(DriverError::new("Cua Driver was stopped while it started"));
        }
        // It's forgotten once it exits by itself.
        let me = self.me.clone();
        let r = running.clone();
        tokio::spawn(async move {
            let why = r.proc.exited().await;
            if let Some(d) = me.upgrade() {
                d.exited(&r, &why);
            }
        });
        self.touch();
        Ok(())
    }

    /// Starts it if it isn't running; fails if it can't start.
    pub async fn start(&self) -> Result<(), DriverError> {
        let _one = self.starting.lock().await;
        if self.lock().running.is_some() {
            return Ok(());
        }
        self.launch().await
    }

    /// Whether the running driver offers `tool` (and, with `arg`, takes that argument).
    pub fn has(&self, tool: &str, arg: Option<&str>) -> bool {
        let i = self.lock();
        let Some(r) = &i.running else { return false };
        r.tools
            .get(tool)
            .is_some_and(|args| arg.is_none_or(|a| args.contains(a)))
    }

    /// Calls one of the driver's tools (starting it if need be): its MCP result.
    pub async fn call(
        &self,
        tool: &str,
        args: Value,
        timeout: Duration,
    ) -> Result<CuaResult, DriverError> {
        self.start().await?;
        let (running, version) = {
            let i = self.lock();
            (i.running.clone(), i.status.version.clone())
        };
        let Some(running) = running else {
            return Err(DriverError::new("Cua Driver stopped"));
        };
        if !running.tools.contains_key(tool) {
            return Err(DriverError::new(format!(
                "this host's Cua Driver ({}) has no {tool} tool",
                version.as_deref().unwrap_or("unknown version")
            )));
        }
        self.touch();
        let result = running
            .proc
            .request(
                "tools/call",
                json!({"name": tool, "arguments": args}),
                timeout,
                tool,
            )
            .await;
        self.touch();
        Ok(CuaResult::decode(&result?).unwrap_or_default())
    }

    /// The driver as the host's page shows it (`stderr` is [`CuaDriver::stderr`]'s).
    pub fn status(&self) -> DesktopDriverStatus {
        self.lock().status.clone()
    }

    /// Waits until the driver's state is `state`.
    pub async fn wait_for(&self, state: State) {
        let mut rx = self.changed.subscribe();
        let _ = rx.wait_for(|_| self.lock().status.state == state).await;
    }

    /// The last lines it wrote to stderr, for the host's page.
    pub fn stderr(&self) -> String {
        self.lock()
            .running
            .as_ref()
            .map(|r| r.proc.stderr())
            .unwrap_or_default()
    }

    /// A short query of the session; a failure reads as no answer.
    async fn run(&self, cmd: &str, args: &[&str]) -> (i32, String) {
        match self
            .proc
            .run(
                cmd,
                args,
                RunOptions {
                    timeout: Some(Duration::from_secs(3)),
                    ..RunOptions::default()
                },
            )
            .await
        {
            Ok(r) => (r.code, r.stdout),
            Err(_) => (1, String::new()),
        }
    }

    /// Whether a screen locker runs, or logind says the session is locked.
    async fn ask_locked(&self, env: &Env) -> bool {
        // SAFETY: getuid(2) has no preconditions.
        let uid = unsafe { libc::getuid() }.to_string();
        let (_, user) = self
            .run("loginctl", &["show-user", &uid, "-p", "Display", "--value"])
            .await;
        let session = match env.get("XDG_SESSION_ID") {
            Some(s) if !s.is_empty() => s.clone(),
            _ => user.trim().to_owned(),
        };
        if !session.is_empty() {
            let (_, hint) = self
                .run(
                    "loginctl",
                    &["show-session", &session, "-p", "LockedHint", "--value"],
                )
                .await;
            if hint.trim() == "yes" {
                return true;
            }
        }
        let lockers = LOCKERS.join("|");
        let (code, out) = self.run("pgrep", &["-u", &uid, "-x", &lockers]).await;
        code == 0 && !out.trim().is_empty()
    }

    /// Whether the screen is locked: true, false, or None where it can't be told (not Linux). Kept for 2 s.
    pub async fn locked(&self) -> Option<bool> {
        if let Some(given) = self.cfg.locked {
            return Some(given);
        }
        if self.cfg.platform != "linux" {
            return None;
        }
        let kept = *self.lock_cache.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((at, locked)) = kept
            && at.elapsed() < LOCK_CACHE
        {
            return locked;
        }
        let env = self.env().await;
        let is = Some(self.ask_locked(&env).await);
        *self.lock_cache.lock().unwrap_or_else(|e| e.into_inner()) = Some((Instant::now(), is));
        is
    }
}

/// The driver's own version, from its `initialize` answer.
fn version_of(init: &Value) -> Option<String> {
    init.get("serverInfo")?
        .get("version")?
        .as_str()
        .map(str::to_owned)
}

/// Each of the driver's tools' argument names, from its `tools/list` answer (none if it doesn't read).
fn tools_of(list: &Value) -> HashMap<String, HashSet<String>> {
    let mut out = HashMap::new();
    let Some(tools) = list.get("tools").and_then(Value::as_array) else {
        return out;
    };
    for t in tools {
        let Some(name) = t.get("name").and_then(Value::as_str) else {
            return HashMap::new();
        };
        let args = t
            .get("inputSchema")
            .and_then(|s| s.get("properties"))
            .and_then(Value::as_object)
            .map(|p| p.keys().cloned().collect())
            .unwrap_or_default();
        out.insert(name.to_owned(), args);
    }
    out
}
