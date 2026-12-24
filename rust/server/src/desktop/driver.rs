//! Cua Driver's process, which drives this computer's desktop: started when it is first needed, and spoken with as an MCP
//! server.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tokio::process::Command;
use tokio::sync::oneshot;
use tokio::time::timeout;

use super::cua::{self, Env, LOCKERS, own_env, session_env};
use crate::agents::adapter::Process;
use crate::app::{App, Inner};
use crate::contract::types::{DesktopCheckInstalled, DesktopCheckInstalledSource, DesktopDriverStatus, DesktopDriverStatusState};
use crate::platform::json;
use crate::platform::lock::held;
use crate::platform::proc::{find_on_path, proc, set_env};
use crate::platform::text::{secs, tail};
use crate::platform::time;

pub const CALL: Duration = secs(120);
const START: Duration = secs(30);
const LOCK_KNOWN: Duration = secs(2);
const PROGRAM: &str = "cua-driver";

type Done = Result<Value, String>;
/// The answers waited for, by the request's number; none once it is gone, and then why.
type Pending = Arc<Mutex<Result<HashMap<i64, oneshot::Sender<Done>>, String>>>;

struct Running {
    process: Mutex<Option<Process>>,
    pending: Pending,
    next: std::sync::atomic::AtomicI64,
    /// What it wrote to its errors last.
    errors: Arc<Mutex<String>>,
    /// Its tools, and the arguments each takes.
    tools: HashMap<String, HashSet<String>>,
    env: Env,
}

#[derive(Default)]
struct Now {
    running: Option<Arc<Running>>,
    /// Without its errors.
    status: DesktopDriverStatus,
    /// Counts the times it was stopped: one that was starting then isn't wanted.
    stops: u64,
    used: Option<Instant>,
}
#[derive(Default)]
pub struct State {
    now: Mutex<Now>,
    starting: tokio::sync::Mutex<()>,
    locked: Mutex<Option<(Instant, bool)>>,
}

fn with_errors(why: &str, errors: &str) -> String {
    let errors: Vec<_> = errors.trim().lines().collect();
    let last = errors[errors.len().saturating_sub(3)..].join(" / ");
    if last.is_empty() { format!("Cua Driver {why}") } else { format!("Cua Driver {why}: {last}") }
}

impl Running {
    async fn start(program: &str, env: Env) -> Result<(Self, tokio::sync::watch::Receiver<Option<String>>, Option<String>), String> {
        let mut command = Command::new(program);
        command.arg("mcp");
        set_env(&mut command, env.iter().map(|(k, v)| (k.clone(), Some(v.clone()))));
        let (pending, errors) = (Pending::new(Mutex::new(Ok(HashMap::new()))), Arc::new(Mutex::new(String::new())));
        let (answers, said) = (pending.clone(), errors.clone());
        let line = move |line: String| {
            let Ok(mut v) = json::from_str::<Value>(&line) else { return };
            let Some(id) = v["id"].as_i64().filter(|_| v.get("method").is_none()) else { return };
            let waiting = held(&answers).as_mut().ok().and_then(|p| p.remove(&id));
            if let Some(waiting) = waiting {
                let e = v["error"].take();
                let _ = waiting.send(match &e {
                    Value::Null => Ok(v["result"].take()),
                    e => Err(e["message"].as_str().map_or_else(|| e.to_string(), str::to_owned)),
                });
            }
        };
        let error = move |line: String| {
            let mut said = held(&said);
            said.push_str(&line);
            said.push('\n');
            *said = tail(&said, 4000).to_owned();
        };
        let process = Process::start(command, false, Box::new(line), Some(Box::new(error))).map_err(|e| format!("Cua Driver couldn't start ({e})"))?;
        let exit = process.exit();
        let mut me = Self { process: Mutex::new(Some(process)), pending, next: 1.into(), errors, tools: HashMap::new(), env };
        // Whatever waits for an answer is told when there won't be one.
        let (mut ended, pending, errors) = (exit.clone(), me.pending.clone(), me.errors.clone());
        tokio::spawn(async move {
            let why = how(ended.wait_for(Option::is_some).await.ok().and_then(|s| s.clone()));
            let why = with_errors(&why, &held(&errors));
            if let Ok(waiting) = std::mem::replace(&mut *held(&pending), Err(why.clone())) {
                waiting.into_values().for_each(|w| drop(w.send(Err(why.clone()))));
            }
        });
        let hello = json!({"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "huntaway", "version": "1"}});
        let hello = match me.request("initialize", &hello, START, "initialize").await {
            Ok(hello) => hello,
            Err(why) => {
                me.end();
                return Err(why);
            }
        };
        me.send(&json!({"jsonrpc": "2.0", "method": "notifications/initialized", "params": {}}));
        let list = match me.request("tools/list", &json!({}), START, "tools/list").await {
            Ok(list) => list,
            Err(why) => {
                me.end();
                return Err(why);
            }
        };
        let args = |t: &Value| t["inputSchema"]["properties"].as_object().map(|p| p.keys().cloned().collect()).unwrap_or_default();
        me.tools = list["tools"].as_array().into_iter().flatten().filter_map(|t| Some((t["name"].as_str()?.to_owned(), args(t)))).collect();
        Ok((me, exit, hello["serverInfo"]["version"].as_str().map(str::to_owned)))
    }
    fn send(&self, message: &Value) {
        if let Some(process) = held(&self.process).as_ref() {
            process.send(message);
        }
    }
    async fn request(&self, method: &str, params: &Value, limit: Duration, what: &str) -> Done {
        let id = self.next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let (waiting, answer) = oneshot::channel();
        match held(&self.pending).as_mut() {
            Ok(pending) => pending.insert(id, waiting),
            Err(why) => return Err(why.clone()),
        };
        self.send(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}));
        match timeout(limit, answer).await {
            Ok(done) => done.unwrap_or_else(|_| Err("Cua Driver stopped".into())),
            Err(_) => {
                if let Ok(pending) = held(&self.pending).as_mut() {
                    pending.remove(&id);
                }
                Err(format!("Cua Driver didn't answer {what} within {}s", limit.as_secs()))
            }
        }
    }
    /// Has it end, or ends it.
    fn end(&self) {
        let Some(mut process) = held(&self.process).take() else { return };
        tokio::spawn(async move {
            process.close_input();
            process.exited(secs(5)).await;
        });
    }
}
/// How it ended: `exited (1)`, `stopped (SIGKILL)`.
fn how(status: Option<String>) -> String {
    let status = status.unwrap_or_default();
    match (status.strip_prefix("exit status: "), status.strip_prefix("signal: ")) {
        (Some(code), _) => format!("exited ({code})"),
        (_, Some(signal)) => format!("stopped ({signal})"),
        _ => format!("stopped ({status})"),
    }
}

/// Where the versions of it that the board installs are.
pub fn root(app: &Inner) -> PathBuf {
    app.dir.file(PROGRAM)
}
pub fn find(app: &Inner) -> Option<DesktopCheckInstalled> {
    use DesktopCheckInstalledSource as From;
    if let Some(own) = &app.config.cua_driver {
        return Some(DesktopCheckInstalled { path: own.clone(), source: From::Env, version: None });
    }
    let root = root(app);
    let versions = std::fs::read_dir(&root).into_iter().flatten().flatten().filter_map(|e| {
        let name = e.file_name().to_string_lossy().into_owned();
        Some((cua::numbers(&name)?, name)).filter(|(_, name)| root.join(name).join(PROGRAM).exists())
    });
    if let Some((_, version)) = versions.max() {
        let path = root.join(&version).join(PROGRAM).to_string_lossy().into_owned();
        return Some(DesktopCheckInstalled { path, source: From::Installed, version: Some(version) });
    }
    find_on_path(&app.config.path, PROGRAM).map(|path| DesktopCheckInstalled { path, source: From::Path, version: None })
}

async fn output(program: &str, args: &[&str], limit: Duration) -> String {
    let done = proc(program).args(args.iter().copied()).limit(limit).run().await;
    done.ok().filter(|o| o.ok()).map(|o| o.stdout).unwrap_or_default()
}
async fn fresh_env(app: &Inner) -> Env {
    let own = own_env();
    if app.config.desktop_locked.is_some() || !cfg!(target_os = "linux") || cua::has_display(&own) {
        return session_env(own, "", &[]);
    }
    let systemd = output("systemctl", &["--user", "show-environment"], secs(5)).await;
    let sockets = own.get("XDG_RUNTIME_DIR").into_iter().flat_map(std::fs::read_dir).flatten().flatten();
    let sockets: Vec<_> = sockets.map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    session_env(own, &systemd, &sockets)
}
pub async fn env(app: &Inner) -> Env {
    let running = held(&app.desktop.driver.now).running.clone();
    match running {
        Some(running) => running.env.clone(),
        None => fresh_env(app).await,
    }
}

/// Whether the screen is locked, where that can be known.
pub async fn locked(app: &Inner) -> Option<bool> {
    if app.config.desktop_locked.is_some() || !cfg!(target_os = "linux") {
        return app.config.desktop_locked;
    }
    let known = *held(&app.desktop.driver.locked);
    if let Some((_, locked)) = known.filter(|(at, _)| at.elapsed() < LOCK_KNOWN) {
        return Some(locked);
    }
    // SAFETY: it only answers.
    let uid = unsafe { libc::getuid() }.to_string();
    let limit = secs(3);
    let mut session = env(app).await.remove("XDG_SESSION_ID").unwrap_or_default();
    if session.is_empty() {
        output("loginctl", &["show-user", &uid, "-p", "Display", "--value"], limit).await.trim().clone_into(&mut session);
    }
    let locked = (!session.is_empty() && output("loginctl", &["show-session", &session, "-p", "LockedHint", "--value"], limit).await.trim() == "yes")
        || !output("pgrep", &["-u", &uid, "-x", LOCKERS], limit).await.trim().is_empty();
    *held(&app.desktop.driver.locked) = Some((Instant::now(), locked));
    Some(locked)
}

/// How it is, without what it wrote to its errors last.
pub fn status(app: &Inner) -> DesktopDriverStatus {
    held(&app.desktop.driver.now).status.clone()
}
pub fn errors(app: &Inner) -> String {
    let running = held(&app.desktop.driver.now).running.clone();
    running.map(|r| held(&r.errors).clone()).unwrap_or_default()
}
/// Whether the one that runs has a tool, which takes that argument.
pub fn has(app: &Inner, tool: &str, arg: Option<&str>) -> bool {
    let now = held(&app.desktop.driver.now);
    let args = now.running.as_ref().and_then(|r| r.tools.get(tool));
    args.is_some_and(|args| arg.is_none_or(|a| args.contains(a)))
}

pub async fn start(app: &App) -> Result<(), String> {
    let s = &app.desktop.driver;
    let _one = s.starting.lock().await;
    if held(&s.now).running.is_some() {
        return Ok(());
    }
    let Some(found) = find(app) else {
        return Err("Cua Driver isn't installed on this host: install it from the host's page in Settings → Hosts".into());
    };
    let stops = {
        let mut now = held(&s.now);
        let status = &mut now.status;
        (status.state, status.error, status.started_at) = (DesktopDriverStatusState::Starting, None, Some(time::now()));
        now.stops
    };
    let env = fresh_env(app).await;
    let started = Running::start(&found.path, env).await;
    let mut now = held(&s.now);
    let (running, exit, version) = match started {
        Ok(started) => started,
        Err(why) => {
            (now.status.state, now.status.error) = (DesktopDriverStatusState::Failed, Some(why.clone()));
            return Err(why);
        }
    };
    if now.stops != stops {
        running.end();
        return Err("Cua Driver was stopped while it started".into());
    }
    let running = Arc::new(running);
    let status = &mut now.status;
    (status.state, status.version, status.error) = (DesktopDriverStatusState::Running, version, None);
    status.tools = i64::try_from(running.tools.len()).unwrap_or_default();
    now.running = Some(running.clone());
    touch(&mut now);
    tokio::spawn(noticing(app.clone(), running, exit));
    Ok(())
}
/// Notes that it ended by itself.
async fn noticing(app: App, running: Arc<Running>, mut exit: tokio::sync::watch::Receiver<Option<String>>) {
    let why = how(exit.wait_for(Option::is_some).await.ok().and_then(|s| s.clone()));
    let mut now = held(&app.desktop.driver.now);
    if now.running.as_ref().is_some_and(|r| Arc::ptr_eq(r, &running)) {
        now.running = None;
        let is_fine = why.starts_with("stopped") || why == "exited (0)";
        now.status.state = if is_fine { DesktopDriverStatusState::Stopped } else { DesktopDriverStatusState::Failed };
        (now.status.error, now.status.tools) = (Some(format!("Cua Driver {why}")), 0);
    }
}
fn touch(now: &mut Now) {
    now.used = Some(Instant::now());
    now.status.last_call_at = Some(time::now());
}

pub async fn call(app: &App, tool: &str, args: &Value, limit: Duration) -> Done {
    start(app).await?;
    let running = {
        let mut now = held(&app.desktop.driver.now);
        let running = now.running.clone().ok_or("Cua Driver stopped")?;
        if !running.tools.contains_key(tool) {
            let version = now.status.version.as_deref().unwrap_or("unknown version");
            return Err(format!("this host's Cua Driver ({version}) has no {tool} tool"));
        }
        touch(&mut now);
        running
    };
    let done = running.request("tools/call", &json!({"name": tool, "arguments": args}), limit, tool).await;
    touch(&mut held(&app.desktop.driver.now));
    done
}

pub fn stop(app: &Inner) {
    let mut now = held(&app.desktop.driver.now);
    now.stops += 1;
    let running = now.running.take();
    if running.is_some() || now.status.state == DesktopDriverStatusState::Starting {
        (now.status.state, now.status.error, now.status.tools) = (DesktopDriverStatusState::Stopped, None, 0);
    }
    if let Some(running) = running {
        running.end();
    }
}
/// Stops one that nothing has asked anything of for that long.
pub fn rest(app: &Inner, idle: Duration) {
    let is_idle = held(&app.desktop.driver.now).used.is_some_and(|at| at.elapsed() >= idle);
    if is_idle {
        held(&app.desktop.driver.now).used = None;
        stop(app);
    }
}
