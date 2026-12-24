//! Computer use: agents drive this host's desktop through Cua Driver, one task at a time, where the user has turned it on.

pub mod cua;
pub mod driver;
pub mod tools;

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use rusqlite::Connection;
use serde_json::{Value, json};
use tokio::sync::watch;

use crate::app::{App, Inner};
use crate::contract::types::{
    ConflictReason, DesktopCheck, DesktopCheckInUseBy, DesktopCheckRelease, DesktopDriverStatusState, DesktopFrame, DesktopFramePayload, DesktopFrameResult,
    DesktopInstall, DesktopInstallPhase as Phase, DesktopOp, DesktopOpStatus, DesktopStatus, DesktopTarget, Task, TaskDesktop,
};
use crate::error::{Res, conflict, unavailable};
use crate::platform::archive::{Kind, Wanted, install as unpack};
use crate::platform::config::CuaRelease;
use crate::platform::lock::held;
use crate::platform::row::{Cols, Rows};
use crate::platform::text::{hash, head, secs};
use crate::platform::time;
use crate::settings::store;
use crate::tasks::repo;

const SETTING: &str = "desktop_tools";
/// How long the desktop is a task's after its last action.
const LEASE: Duration = secs(120);
/// How long the driver stays without anything to do.
const IDLE: Duration = secs(600);
/// How old a picture may be that several viewers are shown.
const FRAME: Duration = Duration::from_millis(400);

#[derive(Clone, Debug, PartialEq)]
struct Holder {
    task: String,
    at: Instant,
}
/// A process and a window of it, as far as they are known.
type Window = (Option<i64>, Option<i64>);
#[derive(Default)]
pub struct State {
    pub driver: driver::State,
    install: watch::Sender<Option<DesktopInstall>>,
    holder: Mutex<Option<Holder>>,
    /// The window each task was last at.
    targets: Mutex<HashMap<String, DesktopTarget>>,
    frames: Mutex<HashMap<Window, (Instant, DesktopFrame)>>,
}
impl State {
    /// Takes the desktop for a task, or says which one has it.
    fn claim(&self, task: &str, now: Instant) -> Option<Holder> {
        let mut holder = held(&self.holder);
        let other = holder.clone().filter(|h| h.task != task && now.saturating_duration_since(h.at) < LEASE);
        if other.is_none() {
            *holder = Some(Holder { task: task.to_owned(), at: now });
        }
        other
    }
    fn holder(&self) -> Option<Holder> {
        held(&self.holder).clone().filter(|h| h.at.elapsed() < LEASE)
    }
    fn aim(&self, task: &str, pid: i64, window_id: Option<i64>) {
        held(&self.targets).insert(task.to_owned(), DesktopTarget { pid, window_id, at: time::now() });
    }
    fn target(&self, task: &str) -> Option<DesktopTarget> {
        held(&self.targets).get(task).cloned()
    }
}

fn is_enabled(app: &Inner) -> bool {
    app.read(|t| store::get(t, SETTING)).is_ok_and(|v| v.as_deref() == Some("true"))
}
/// Whether agents are given the desktop's tools.
pub fn is_available(app: &Inner) -> bool {
    is_enabled(app) && driver::find(app).is_some()
}
fn platform(app: &Inner) -> &'static str {
    if app.config.platform.starts_with("mac") { "darwin" } else { std::env::consts::OS }
}
fn release(app: &Inner) -> Option<CuaRelease> {
    app.config.cua_release.clone().or_else(|| cua::pinned(&app.config.platform))
}
fn holding(app: &Inner) -> Option<Task> {
    let holder = app.desktop.holder()?;
    app.read(|t| repo::get(t, &holder.task)).ok().flatten()
}

pub async fn status(app: &Inner) -> DesktopStatus {
    let errors = driver::errors(app);
    let lines: Vec<_> = errors.lines().collect();
    let env = driver::env(app).await;
    let install = app.desktop.install.borrow().clone();
    let mut driver = driver::status(app);
    driver.stderr = lines[lines.len().saturating_sub(20)..].join("\n");
    DesktopStatus {
        enabled: is_enabled(app),
        platform: platform(app).into(),
        release: release(app).map(|r| DesktopCheckRelease { version: r.version, bytes: r.bytes.cast_signed() }),
        installed: driver::find(app),
        install,
        driver,
        session: cua::session_kind(&env, platform(app)).map(str::to_owned),
        locked: driver::locked(app).await,
        in_use_by: holding(app).map(|t| DesktopCheckInUseBy { task_id: t.id, title: t.title }),
    }
}
pub async fn set_enabled(app: &Inner, on: bool) -> Res<DesktopStatus> {
    app.tx(|t| store::set(t, SETTING, on.then_some("true")))?;
    if !on {
        driver::stop(app);
    }
    Ok(status(app).await)
}
pub async fn stop(app: &Inner) -> DesktopStatus {
    driver::stop(app);
    status(app).await
}
/// Starts the driver and says what it may do.
pub async fn check(app: &App) -> Res<Value> {
    let said = async {
        driver::start(app).await?;
        if !driver::has(app, "check_permissions", None) {
            return Ok("The driver started.".into());
        }
        Ok::<_, String>(cua::texts(&driver::call(app, "check_permissions", &json!({}), secs(30)).await?))
    };
    let check = said.await.unwrap_or_else(|why| why);
    let mut told = json!(status(app).await);
    told["check"] = check.into();
    debug_assert!(serde_json::from_value::<DesktopCheck>(told.clone()).is_ok());
    Ok(told)
}

fn is_going(install: Option<&DesktopInstall>) -> bool {
    install.is_some_and(|i| !matches!(i.phase, Phase::Done | Phase::Failed))
}
/// Starts installing the driver, unless it is being installed.
pub async fn install(app: &App) -> Res<DesktopStatus> {
    let Some(release) = release(app) else {
        let arch = app.config.platform.split('-').nth(1).unwrap_or_default();
        return Err(unavailable("Cua Driver", format!("Cua Driver has no release for {} on {arch}", platform(app))));
    };
    begin(app, release);
    Ok(status(app).await)
}
fn begin(app: &App, release: CuaRelease) {
    let fresh = DesktopInstall { version: release.version.clone(), total: release.bytes.cast_signed(), started_at: time::now(), ..DesktopInstall::default() };
    let begins = app.desktop.install.send_if_modified(|now| {
        let begins = !is_going(now.as_ref());
        if begins {
            *now = Some(fresh);
        }
        begins
    });
    if begins {
        let app = app.clone();
        tokio::spawn(async move { installing(&app, &release).await });
    }
}
async fn installing(app: &Inner, r: &CuaRelease) {
    let change = |f: &dyn Fn(&mut DesktopInstall)| app.desktop.install.send_modify(|i| i.iter_mut().for_each(f));
    let wanted = Wanted {
        version: &r.version,
        url: &r.url,
        bytes: r.bytes,
        sha256: &r.sha256,
        kind: Kind::TarGz,
        program: "cua-driver",
        too_big: format!("the download is bigger than the release's {} bytes", r.bytes),
    };
    let mut on = |phase: &'static str, received: u64| {
        change(&|i| (i.phase, i.received) = (Phase::read(phase).unwrap_or(i.phase), received.cast_signed()));
    };
    let done = unpack(&app.http, &driver::root(app), &wanted, &mut on).await;
    if let Err(why) = &done {
        crate::error!("desktop", "installing Cua Driver {} failed: {why}", r.version);
    } else {
        // The next to use it starts the new one.
        driver::stop(app);
    }
    change(&|i| {
        i.phase = if done.is_ok() { Phase::Done } else { Phase::Failed };
        (i.error, i.finished_at) = (done.clone().err(), Some(time::now()));
    });
}
pub async fn uninstall(app: &Inner) -> Res<DesktopStatus> {
    if is_going(app.desktop.install.borrow().as_ref()) {
        return Err(conflict(ConflictReason::InUse, "Cua Driver is being installed"));
    }
    driver::stop(app);
    let _ = std::fs::remove_dir_all(driver::root(app));
    app.desktop.install.send_replace(None);
    Ok(status(app).await)
}

/// What the desktop shows, or the window a task is at, for someone looking.
pub async fn frame(app: &App, asked: DesktopFramePayload) -> DesktopFrameResult {
    let without = |why: &str| DesktopFrameResult { reason: Some(why.into()), ..DesktopFrameResult::default() };
    if !is_enabled(app) {
        return without("Computer use is off on this host.");
    }
    if driver::status(app).state != DesktopDriverStatusState::Running {
        return without("The driver isn't running: it starts when an agent uses the desktop.");
    }
    if driver::locked(app).await == Some(true) {
        return without("The screen is locked.");
    }
    let target = asked.task_id.as_ref().and_then(|t| app.desktop.target(t));
    let pid = asked.pid.or(target.as_ref().map(|t| t.pid));
    let window_id = asked.window_id.or(target.and_then(|t| t.window_id));
    let reply = |f: DesktopFrame| match &asked.if_none_match {
        Some(known) if f.hash.as_ref() == Some(known) => DesktopFrameResult { unchanged: Some(true), ..DesktopFrameResult::default() },
        _ => DesktopFrameResult { frame: Some(f), ..DesktopFrameResult::default() },
    };
    let kept = held(&app.desktop.frames).get(&(pid, window_id)).filter(|(at, _)| at.elapsed() < FRAME).map(|(_, f)| f.clone());
    if let Some(kept) = kept {
        return reply(kept);
    }
    let (tool, args) = match pid {
        None => ("get_desktop_state", json!({})),
        Some(pid) => {
            let mut args = json!({"pid": pid, "include_screenshot": true});
            if let Some(window) = window_id {
                args["window_id"] = window.into();
            }
            for (name, value) in [("include_accessibility_tree", json!(false)), ("display_only", json!(true)), ("max_image_dimension", json!(1280))] {
                if driver::has(app, "get_window_state", Some(name)) {
                    args[name] = value;
                }
            }
            ("get_window_state", args)
        }
    };
    let shown = match driver::call(app, tool, &args, secs(15)).await {
        Ok(shown) => shown,
        Err(why) => return without(&why),
    };
    let Some((data, mime)) = cua::image(&shown) else {
        let why = cua::texts(&shown);
        return without(if shown["isError"] == true && !why.is_empty() { head(&why, 300) } else { "The driver returned no image." });
    };
    let size = |name: &str| shown["structuredContent"][name].as_f64();
    let frame = DesktopFrame {
        mime: mime.into(),
        data: data.into(),
        width: size("screenshot_width"),
        height: size("screenshot_height"),
        pid,
        window_id,
        at: time::now(),
        hash: Some(hash(data)),
    };
    let mut frames = held(&app.desktop.frames);
    frames.retain(|_, (at, _)| at.elapsed() < FRAME);
    frames.insert((pid, window_id), (Instant::now(), frame.clone()));
    reply(frame)
}

pub fn ops(app: &Inner, task: &str) -> Res<TaskDesktop> {
    let ops = app.read(|t| {
        repo::need(t, task)?;
        t.rows(&format!("{OPS} WHERE task_id = ?2 ORDER BY created_at DESC, rowid DESC LIMIT 50"), [app.events.boot.as_str(), task])
    })?;
    Ok(TaskDesktop { ops, target: app.desktop.target(task) })
}

// What was done, so that an action whose answer was lost isn't done twice.

/// One that ran when the server before this one went is one nobody knows the end of.
const OPS: &str = "SELECT id, task_id, run_id, op_id, tool, summary, CASE WHEN status = 'running' AND boot <> ?1 THEN 'interrupted' ELSE status END AS status, \
     result, created_at, finished_at FROM desktop_ops";
fn op(c: &Connection, boot: &str, task: &str, op_id: &str) -> Res<Option<DesktopOp>> {
    c.row(&format!("{OPS} WHERE task_id = ?2 AND op_id = ?3"), [boot, task, op_id])
}
/// Notes an action before it is done; one with its id that is there already instead.
fn begin_op(app: &Inner, op: &DesktopOp, args: &Value) -> Res<Option<DesktopOp>> {
    let boot = app.events.boot.as_str();
    app.tx(|t| {
        if let Some(id) = &op.op_id
            && let Some(there) = self::op(t, boot, &op.task_id, id)?
        {
            return Ok(Some(there));
        }
        let cols = Cols::new().set("id", &op.id).set("task_id", &op.task_id).set("run_id", &op.run_id).set("op_id", &op.op_id).set("tool", op.tool);
        let cols = cols.set("summary", &op.summary).json("args", args).set("status", DesktopOpStatus::Running).set("boot", boot);
        t.insert("desktop_ops", &cols.set("created_at", &op.created_at))?;
        Ok(None)
    })
}
fn end_op(app: &Inner, id: &str, status: DesktopOpStatus, result: &str) -> Res<()> {
    let cols = Cols::new().set("status", status).set("result", result).set("finished_at", time::now());
    app.tx(|t| t.update("desktop_ops", id, &cols)).map(drop)
}

pub async fn tending(app: App) -> Res<()> {
    let mut each = tokio::time::interval(secs(30));
    loop {
        each.tick().await;
        driver::rest(&app, IDLE);
    }
}

#[cfg(test)]
mod tests;
