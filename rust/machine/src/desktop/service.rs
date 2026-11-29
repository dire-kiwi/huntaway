//! Computer use as the host's page and a task's viewer see it (apps/server/src/desktop/Desktop.ts): whether the host's
//! agents may use its desktop (the `desktop_tools` setting, off until the page turns it on), installing its Cua Driver,
//! and what a task's agent looks at (`frame`) and did (`ops`). The viewer never starts the driver and never shows a
//! locked screen; it asks for a display-only capture, so the agent's snapshot tokens stay valid. And the journal
//! (`DesktopOpRepo.ts`) over `huntaway_store::rows::desktop_op`.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use huntaway_platform::db::Db;
use huntaway_protocol::contracts::{
    ConflictReason, DesktopCheck, DesktopFrame, DesktopFrameResult, DesktopInstallPhase, DesktopOp,
    DesktopOpStatus, DesktopOpTool, DesktopStatus, DesktopStatusInUseBy, DesktopStatusRelease,
    TaskDesktop,
};
use huntaway_protocol::errors::RpcError;
use huntaway_store::columns::now_timestamp;
use huntaway_store::rows::{desktop_op, settings, task};
use serde_json::{Map, Value, json};

use super::claims::{Clock, DesktopClaims};
use super::cua::{CuaRelease, CuaResult, Env, image_of, structured_number, texts_of};
use super::driver::{CuaDriver, DriverConfig, IDLE};
use super::install::CuaInstall;
use super::process::DriverError;

/// The setting that lets this host's agents use its desktop.
pub const SETTING: &str = "desktop_tools";

/// How long a frame is kept, so viewers polling at once don't each make the driver capture.
const FRAME_MS: i64 = 400;

/// What the area is made of: the server's configuration of it.
pub struct DesktopParts {
    pub db: Arc<Db>,
    pub data_dir: PathBuf,
    /// `HUNTAWAY_CUA_DRIVER`.
    pub cua_driver: Option<PathBuf>,
    /// `HUNTAWAY_CUA_DRIVER_RELEASE`: the release the page installs, over the pinned one.
    pub cua_release: Option<CuaRelease>,
    /// `HUNTAWAY_DESKTOP_LOCKED`.
    pub desktop_locked: Option<bool>,
    /// The server's `PATH`.
    pub path: String,
    pub own_env: Env,
    /// Node's names for the platform and the architecture (`linux`, `x64`).
    pub platform: String,
    pub arch: String,
    /// This process's boot id (`Events.boot`): an op still running with another's was cut short.
    pub boot: String,
    pub clock: Arc<dyn Clock>,
    /// The driver's idle time (10 minutes but in tests).
    pub idle: Duration,
}

impl DesktopParts {
    /// The parts for a data folder, with the defaults.
    pub fn new(db: Arc<Db>, data_dir: PathBuf, boot: String) -> DesktopParts {
        DesktopParts {
            db,
            data_dir,
            cua_driver: None,
            cua_release: None,
            desktop_locked: None,
            path: std::env::var("PATH").unwrap_or_default(),
            own_env: DriverConfig::own_env_of_process(),
            platform: super::cua::node_platform().into(),
            arch: super::cua::node_arch().into(),
            boot,
            clock: Arc::new(super::claims::SystemClock),
            idle: IDLE,
        }
    }
}

pub struct Desktop {
    pub driver: Arc<CuaDriver>,
    pub installs: Arc<CuaInstall>,
    pub claims: DesktopClaims,
    db: Arc<Db>,
    boot: String,
    platform: String,
    arch: String,
    /// The release the host's page installs, or None where Cua has none for this platform.
    pub release: Option<CuaRelease>,
    frames: Mutex<HashMap<String, (i64, DesktopFrame)>>,
}

/// An op the journal recorded.
pub struct Started {
    pub started: bool,
    pub op: DesktopOp,
}

impl Desktop {
    pub fn new(p: DesktopParts) -> Arc<Desktop> {
        let release = p
            .cua_release
            .clone()
            .or_else(|| super::cua::pinned_release(&p.platform, &p.arch));
        let driver = CuaDriver::new(DriverConfig {
            install_root: p.data_dir.join("cua-driver"),
            cua_driver: p.cua_driver,
            path: p.path,
            locked: p.desktop_locked,
            own_env: p.own_env,
            platform: p.platform.clone(),
            idle: p.idle,
        });
        let installs = CuaInstall::new(driver.clone());
        Arc::new(Desktop {
            driver,
            installs,
            claims: DesktopClaims::new(p.clock),
            db: p.db,
            boot: p.boot,
            platform: p.platform,
            arch: p.arch,
            release,
            frames: Mutex::new(HashMap::new()),
        })
    }

    pub fn db(&self) -> &Arc<Db> {
        &self.db
    }

    pub fn platform(&self) -> &str {
        &self.platform
    }

    /// Whether the host's page turned computer use on.
    pub fn enabled(&self) -> bool {
        self.db
            .read(|c| settings::get(c, SETTING))
            .ok()
            .flatten()
            .as_deref()
            == Some("true")
    }

    /// Whether this host's runs get the `desktop` server: it's on, and there's a driver to run.
    pub fn available(&self) -> bool {
        self.enabled() && self.driver.find().is_some()
    }

    pub async fn status(&self) -> DesktopStatus {
        let found = self.driver.find();
        let in_use_by = self.claims.holder().and_then(|h| {
            self.db
                .read(|c| task::get(c, &h.task_id))
                .ok()
                .flatten()
                .map(|t| DesktopStatusInUseBy {
                    task_id: t.id,
                    title: t.title,
                })
        });
        let stderr = self.driver.stderr();
        let lines: Vec<&str> = stderr.split('\n').collect();
        let mut driver = self.driver.status();
        driver.stderr = lines[lines.len().saturating_sub(20)..].join("\n");
        DesktopStatus {
            enabled: self.enabled(),
            platform: self.platform.clone(),
            release: self.release.as_ref().map(|r| DesktopStatusRelease {
                version: r.version.clone(),
                bytes: r.bytes as i64,
            }),
            installed: found,
            install: self.installs.current(),
            driver,
            session: self.driver.session().await.map(str::to_owned),
            locked: self.driver.locked().await,
            in_use_by,
        }
    }

    /// Turns computer use on or off for this host's agents (from their next run); off stops the driver.
    pub async fn set_enabled(&self, on: bool) -> DesktopStatus {
        let _ = self
            .db
            .tx(|tx| settings::set(tx, SETTING, on.then_some("true")));
        if !on {
            self.driver.stop();
        }
        self.status().await
    }

    pub async fn install(&self) -> Result<DesktopStatus, RpcError> {
        let Some(release) = self.release.clone() else {
            return Err(RpcError::Unavailable {
                what: "Cua Driver".into(),
                reason: format!(
                    "Cua Driver has no release for {} on {}",
                    self.platform, self.arch
                ),
            });
        };
        self.installs.start(release);
        Ok(self.status().await)
    }

    pub async fn uninstall(&self) -> Result<DesktopStatus, RpcError> {
        if let Some(j) = self.installs.current()
            && j.phase != DesktopInstallPhase::Done
            && j.phase != DesktopInstallPhase::Failed
        {
            return Err(RpcError::Conflict {
                reason: ConflictReason::InUse,
                detail: "Cua Driver is being installed".into(),
            });
        }
        self.driver.stop();
        self.installs.uninstall();
        Ok(self.status().await)
    }

    pub async fn stop(&self) -> DesktopStatus {
        self.driver.stop();
        self.status().await
    }

    /// Starts the driver and asks it what it may do (its `check_permissions`), with the status.
    pub async fn check(&self) -> DesktopCheck {
        let said = async {
            self.driver.start().await?;
            if !self.driver.has("check_permissions", None) {
                return Ok::<_, DriverError>("The driver started.".to_owned());
            }
            let r = self
                .driver
                .call("check_permissions", json!({}), Duration::from_secs(30))
                .await?;
            Ok(texts_of(r.content()))
        }
        .await
        .unwrap_or_else(|e| e.reason);
        let s = self.status().await;
        DesktopCheck {
            enabled: s.enabled,
            platform: s.platform,
            release: s.release,
            installed: s.installed,
            install: s.install,
            driver: s.driver,
            session: s.session,
            locked: s.locked,
            in_use_by: s.in_use_by,
            check: said,
        }
    }

    /// The driver's look at a window (or the whole desktop), for the viewer.
    async fn look(
        &self,
        pid: Option<i64>,
        window_id: Option<i64>,
    ) -> Result<CuaResult, DriverError> {
        let timeout = Duration::from_secs(15);
        let Some(pid) = pid else {
            return self
                .driver
                .call("get_desktop_state", json!({}), timeout)
                .await;
        };
        let mut args = Map::new();
        args.insert("pid".into(), json!(pid));
        args.insert("include_screenshot".into(), json!(true));
        if let Some(w) = window_id {
            args.insert("window_id".into(), json!(w));
        }
        // A look for a live preview, which leaves the agent's snapshot and pixel frame alone, where the driver can.
        if self
            .driver
            .has("get_window_state", Some("include_accessibility_tree"))
        {
            args.insert("include_accessibility_tree".into(), json!(false));
        }
        if self.driver.has("get_window_state", Some("display_only")) {
            args.insert("display_only".into(), json!(true));
        }
        if self
            .driver
            .has("get_window_state", Some("max_image_dimension"))
        {
            args.insert("max_image_dimension".into(), json!(1280));
        }
        self.driver
            .call("get_window_state", Value::Object(args), timeout)
            .await
    }

    /// An image of the window task `task_id`'s agent last used (or `pid` and `window_id`), or why there is none.
    pub async fn frame(
        &self,
        task_id: Option<&str>,
        pid: Option<i64>,
        window_id: Option<i64>,
    ) -> DesktopFrameResult {
        let none = |reason: &str| DesktopFrameResult {
            frame: None,
            reason: Some(reason.to_owned()),
        };
        if !self.enabled() {
            return none("Computer use is off on this host.");
        }
        if self.driver.status().state
            != huntaway_protocol::contracts::DesktopDriverStatusState::Running
        {
            return none("The driver isn't running: it starts when an agent uses the desktop.");
        }
        if self.driver.locked().await == Some(true) {
            return none("The screen is locked.");
        }
        let target = task_id.and_then(|t| self.claims.target(t));
        let pid = pid.or(target.as_ref().map(|t| t.pid));
        let window_id = window_id.or(target.as_ref().and_then(|t| t.window_id));
        let js = |v: Option<i64>| v.map_or("null".to_owned(), |n| n.to_string());
        let key = format!("{}:{}", js(pid), js(window_id));
        let now = self.claims.now_ms();
        if let Some((at, f)) = self
            .frames
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&key)
            && now - at < FRAME_MS
        {
            return DesktopFrameResult {
                frame: Some(f.clone()),
                reason: None,
            };
        }
        let result = match self.look(pid, window_id).await {
            Ok(r) => r,
            Err(e) => return none(&e.reason),
        };
        let Some((data, mime)) = image_of(&result) else {
            let why = texts_of(result.content());
            return if result.failed() && !why.is_empty() {
                none(&String::from_utf16_lossy(
                    &why.encode_utf16().take(300).collect::<Vec<u16>>(),
                ))
            } else {
                none("The driver returned no image.")
            };
        };
        let f = DesktopFrame {
            mime,
            data,
            width: structured_number(&result, "screenshot_width"),
            height: structured_number(&result, "screenshot_height"),
            pid,
            window_id,
            at: now_timestamp(),
        };
        // Only a fresh frame is used: the others go, or every window ever looked at kept its screenshot.
        let mut frames = self.frames.lock().unwrap_or_else(|e| e.into_inner());
        frames.retain(|_, (at, _)| now - *at < FRAME_MS);
        frames.insert(key, (now, f.clone()));
        DesktopFrameResult {
            frame: Some(f),
            reason: None,
        }
    }

    /// What a task's agent did on the desktop (newest first), and the window it last used.
    pub fn ops(&self, task_id: &str) -> Result<TaskDesktop, RpcError> {
        let Some(t) = self.db.read(|c| task::get(c, task_id)).ok().flatten() else {
            return Err(RpcError::NotFound {
                what: "task".into(),
                id: task_id.to_owned(),
            });
        };
        Ok(TaskDesktop {
            ops: self.of_task(&t.id, 50),
            target: self.claims.target(&t.id),
        })
    }

    // ---- the journal ----

    /// An op as the board reads it: one left running by an earlier process was cut short, and whether it took effect
    /// isn't known.
    fn op_of(&self, row: desktop_op::DesktopOpRow) -> DesktopOp {
        let status = match DesktopOpStatus::parse(&row.status) {
            Some(DesktopOpStatus::Running) if row.boot != self.boot => DesktopOpStatus::Interrupted,
            Some(s) => s,
            None => DesktopOpStatus::Failed,
        };
        DesktopOp {
            id: row.id,
            task_id: row.task_id,
            run_id: row.run_id,
            op_id: row.op_id,
            tool: DesktopOpTool::parse(&row.tool).unwrap_or(DesktopOpTool::Act),
            summary: row.summary,
            status,
            result: row.result,
            created_at: row.created_at,
            finished_at: row.finished_at,
        }
    }

    /// Task `task`'s op that the agent named `op_id`.
    pub fn find_op(&self, task: &str, op_id: &str) -> Option<DesktopOp> {
        self.db
            .read(|c| desktop_op::find(c, task, op_id))
            .ok()
            .flatten()
            .map(|r| self.op_of(r))
    }

    /// A task's latest ops, newest first.
    pub fn of_task(&self, task: &str, limit: i64) -> Vec<DesktopOp> {
        self.db
            .read(|c| desktop_op::of_task(c, task, limit))
            .unwrap_or_default()
            .into_iter()
            .map(|r| self.op_of(r))
            .collect()
    }

    /// Records an op as it starts (in one transaction, so two calls with one `op_id` can't both start it).
    #[allow(clippy::too_many_arguments)]
    pub fn start_op(
        &self,
        id: &str,
        task_id: &str,
        run_id: Option<&str>,
        op_id: Option<&str>,
        tool: DesktopOpTool,
        summary: &str,
        args: &Value,
        now: &str,
    ) -> Result<Started, String> {
        let op = desktop_op::NewOp {
            id: id.to_owned(),
            task_id: task_id.to_owned(),
            run_id: run_id.map(str::to_owned),
            op_id: op_id.map(str::to_owned),
            tool: tool.as_str().to_owned(),
            summary: summary.to_owned(),
            args: huntaway_mcp::js::stringify(args),
            boot: self.boot.clone(),
            now: now.to_owned(),
        };
        let (started, row) = self
            .db
            .tx(|tx| desktop_op::start(tx, &op))
            .map_err(|e| e.to_string())?;
        Ok(Started {
            started,
            op: self.op_of(row),
        })
    }

    pub fn finish_op(&self, id: &str, status: DesktopOpStatus, result: &str) {
        let now = now_timestamp();
        if let Err(e) = self
            .db
            .tx(|tx| desktop_op::finish(tx, id, status.as_str(), result, &now))
        {
            tracing::error!(module = "desktop", "finishing op {id} failed: {e}");
        }
    }

    /// The server stops: the driver with it.
    pub async fn shutdown(&self) {
        self.driver.shutdown().await;
    }
}
