//! What the `desktop` server's tools do.

use std::time::Instant;

use serde_json::{Map, Value, json};

use super::{begin_op, cua, driver, end_op, holding, is_enabled, op, platform};
use crate::agents::prompt::key_of;
use crate::app::{App, Inner};
use crate::contract::types::{DesktopOp, DesktopOpStatus as Status, DesktopOpTool, PermissionMode, Task, TaskKind};
use crate::error::Res;
use crate::mcp::{Caller, Told, text_content};
use crate::platform::text::{cut, uuid};
use crate::platform::time;
use crate::runs::run::Run;
use crate::tasks::{kind, repo};

/// What an agent is told, or why it is refused.
type Answer = Result<Value, String>;

fn key(app: &Inner, task: &Task) -> Res<String> {
    let project = task.project_id.as_deref();
    let project = app.read(|t| project.map_or(Ok(None), |p| crate::projects::repo::get(t, p)))?;
    Ok(key_of(kind::of(task), task, project.as_ref(), task.number))
}
/// Those of the arguments that were given.
fn pick(args: &Value, names: &[&str]) -> Map<String, Value> {
    names.iter().filter(|n| !args[**n].is_null()).map(|n| ((*n).to_owned(), args[*n].clone())).collect()
}

/// What only looks isn't for anyone else to be stopped by; what acts is for one task at a time.
pub fn may_act(run: &Caller, task: &Task, tool: &str, what: &str) -> Result<(), String> {
    if task.kind == TaskKind::Review {
        return Err(format!("{tool} isn't available to reviewers: they can only look at {what}."));
    }
    if run.mode == PermissionMode::Plan {
        return Err(format!(
            "{tool} isn't available in plan mode: until the user approves your plan (present it with ExitPlanMode), you can only look at {what}."
        ));
    }
    Ok(())
}

struct Use<'a> {
    app: &'a App,
    run: &'a Run,
    task: &'a Task,
    key: String,
}
impl Use<'_> {
    fn off(&self) -> String {
        let host = &self.app.identity.host_name;
        format!("Computer use has been turned off on {host}, so its desktop can't be used. Don't try to work around it: tell the user if the task needs it.")
    }
    async fn is_there(&self) -> Result<(), String> {
        if !is_enabled(self.app) {
            return Err(self.off());
        }
        self.is_open().await
    }
    async fn is_open(&self) -> Result<(), String> {
        if driver::locked(self.app).await != Some(true) {
            return Ok(());
        }
        let host = &self.app.identity.host_name;
        Err(format!("The screen of {host} is locked, so its desktop can't be used until someone unlocks it. Don't try to unlock it: tell the user."))
    }
    fn claim(&self) -> Result<(), String> {
        let now = Instant::now();
        let Some(holder) = self.app.desktop.claim(&self.task.id, now) else { return Ok(()) };
        let ago = now.saturating_duration_since(holder.at).as_secs_f64().round();
        let task = self.app.read(|t| repo::get(t, &holder.task)).ok().flatten();
        let name = |t: &Task| key(self.app, t).map(|key| format!("{key} ({})", cua::quoted(&t.title, 60)));
        let who = task.and_then(|t| name(&t).ok()).unwrap_or_else(|| "another task".into());
        Err(format!(
            "{who} is using this desktop (its last action was {ago}s ago), and only one task drives it at a time. Wait a couple of minutes and try again, or tell the user."
        ))
    }
    async fn ask(&self, tool: &str, mut args: Map<String, Value>) -> Answer {
        driver::start(self.app).await?;
        if driver::has(self.app, tool, Some("session")) {
            args.insert("session".into(), format!("huntaway-{}", self.key).into());
        }
        driver::call(self.app, tool, &args.into(), driver::CALL).await
    }
    async fn look(&self, tool: &str, args: Map<String, Value>) -> Answer {
        self.is_there().await?;
        self.ask(tool, args).await.map(|r| cua::for_agent(&r))
    }
    fn aim(&self, args: &Value) {
        if let Some(pid) = args["pid"].as_i64() {
            self.app.desktop.aim(&self.task.id, pid, args["window_id"].as_i64());
        }
    }
    async fn at_window(&self, tool: &str, args: &Value, given: Map<String, Value>) -> Answer {
        self.is_there().await?;
        self.aim(args);
        self.ask(tool, given).await.map(|r| cua::for_agent(&r))
    }
    async fn screen(&self, args: &Value) -> Answer {
        if args["pid"].is_null() {
            return self.look("get_desktop_state", Map::new()).await;
        }
        self.is_there().await?;
        self.aim(args);
        driver::start(self.app).await?;
        let mut given = pick(args, &["pid", "window_id"]);
        given.insert("include_screenshot".into(), true.into());
        if driver::has(self.app, "get_window_state", Some("include_accessibility_tree")) {
            given.insert("include_accessibility_tree".into(), false.into());
        }
        self.ask("get_window_state", given).await.map(|r| cua::for_agent(&r))
    }
    async fn health(&self) -> Answer {
        let app = self.app;
        let found = driver::find(app);
        let error = if !is_enabled(app) {
            Some(self.off())
        } else if found.is_some() {
            driver::start(app).await.err()
        } else {
            None
        };
        let status = driver::status(app);
        let env = driver::env(app).await;
        let other = holding(app).filter(|t| t.id != self.task.id);
        let about = |f: crate::contract::types::DesktopCheckInstalled| json!({"path": f.path, "version": status.version.clone().or(f.version), "state": status.state, "error": error.clone().or(status.error.clone())});
        let mut said = json!({
            "host": app.identity.host_name,
            "platform": platform(app),
            "session": cua::session_kind(&env, platform(app)),
            "driver": found.map(about),
            "locked": driver::locked(app).await,
            "in_use_by": other.map(|t| key(app, &t)).transpose().map_err(|e| e.text())?,
            "you": format!("huntaway-{}", self.key),
        });
        if driver::has(app, "check_permissions", None) {
            let permissions = self.ask("check_permissions", Map::new()).await;
            said["permissions"] = permissions.map_or_else(|why| format!("couldn't check: {why}"), |r| text_of(&cua::for_agent(&r))).into();
        }
        Ok(text_content(serde_json::to_string_pretty(&said).unwrap_or_default(), false))
    }
    fn op(&self, id: &str) -> Result<Option<DesktopOp>, String> {
        let boot = &self.app.events.boot;
        self.app.read(|t| op(t, boot, &self.task.id, id)).map_err(|e| e.text())
    }
    fn op_status(&self, id: &str) -> Answer {
        let Some(op) = self.op(id)? else {
            return Ok(text_content(format!("No op {} in this task: it never started, so it didn't run.", Value::from(id)), false));
        };
        let how = if op.status == Status::Interrupted {
            " (the board's server stopped while it ran: whether it took effect isn't known, so look before acting again)"
        } else {
            ""
        };
        let result = op.result.filter(|r| !r.is_empty()).map(|r| format!("\n\n{r}")).unwrap_or_default();
        Ok(text_content(format!("op {id}: {} {}: {}{how}{result}", op.tool, op.summary, op.status), false))
    }

    /// Does something, once: it is noted before it is done, and what came of it after.
    async fn act(&self, tool: DesktopOpTool, args: &Value, does: (&str, Map<String, Value>, String)) -> Answer {
        let op_id = args["op_id"].as_str().filter(|o| !o.is_empty());
        self.is_open().await?;
        self.claim()?;
        if tool == DesktopOpTool::Act {
            self.aim(args);
        }
        let (cua_tool, given, summary) = does;
        let op = DesktopOp {
            id: uuid(),
            task_id: self.task.id.clone(),
            run_id: Some(self.run.id.clone()),
            op_id: op_id.map(str::to_owned),
            tool,
            summary,
            created_at: time::now(),
            ..DesktopOp::default()
        };
        if let Some(there) = begin_op(self.app, &op, args).map_err(|e| e.text())? {
            return Ok(match there.status {
                Status::Running => text_content(format!("op {} is already running; call op_status with it later.", op_id.unwrap_or_default()), true),
                _ => already(&there),
            });
        }
        let done = self.ask(cua_tool, given).await;
        let (status, said) = match &done {
            Err(why) => (Status::Failed, why.clone()),
            Ok(r) => (if r["isError"] == true { Status::Failed } else { Status::Ok }, text_of(&cua::for_agent(r))),
        };
        end_op(self.app, &op.id, status, &said).map_err(|e| e.text())?;
        let done = done?;
        let started = &done["structuredContent"];
        if let Some(pid) = started["pid"].as_i64().filter(|_| tool == DesktopOpTool::Launch) {
            self.app.desktop.aim(&self.task.id, pid, started["windows"][0]["window_id"].as_i64());
        }
        Ok(cua::for_agent(&done))
    }
}
/// The part of an answer that the journal keeps.
fn text_of(told: &Value) -> String {
    cut(&cua::texts(told), 20_000)
}
fn already(op: &DesktopOp) -> Value {
    let unknown = if op.status == Status::Interrupted { ": whether it took effect isn't known; look before acting again" } else { "" };
    let result = op.result.as_ref().filter(|r| !r.is_empty()).map(|r| format!("\n\n{r}")).unwrap_or_default();
    let id = op.op_id.as_deref().unwrap_or_default();
    text_content(format!("op {id} already ran ({}{unknown}), so it wasn't run again.{result}", op.status), op.status == Status::Failed)
}

async fn answer(u: &Use<'_>, tool: &str, args: &Value, caller: &Caller) -> Answer {
    let text = |name: &str| args[name].as_str();
    let acting = match tool {
        "health" => return u.health().await,
        "apps" => return u.look("list_apps", Map::new()).await,
        "windows" => return u.look("list_windows", pick(args, &["pid", "app", "on_screen_only"])).await,
        "read" => {
            let mut given = Map::from_iter([("include_screenshot".to_owned(), Value::from(false))]);
            given.append(&mut pick(args, &["pid", "window_id", "query", "since", "max_elements", "max_depth", "include_screenshot"]));
            return u.at_window("get_window_state", args, given).await;
        }
        "screen" => return u.screen(args).await,
        "zoom" => return u.at_window("zoom", args, pick(args, &["pid", "window_id", "x1", "y1", "x2", "y2"])).await,
        "verify" => return u.at_window("verify_state", args, pick(args, &["pid", "window_id", "expect", "include_screenshot"])).await,
        "op_status" => return u.op_status(text("op_id").unwrap_or_default()),
        "act" => DesktopOpTool::Act,
        "launch" => DesktopOpTool::Launch,
        "clipboard" => DesktopOpTool::Clipboard,
        _ => return Err(format!("{tool} can't be used on this host yet")),
    };
    if !is_enabled(u.app) {
        return Err(u.off());
    }
    may_act(caller, u.task, tool, "the desktop")?;
    // One that ran is told of whatever the desktop is like now.
    if let Some(id) = text("op_id").filter(|o| !o.is_empty())
        && let Some(done) = u.op(id)?
    {
        return Ok(already(&done));
    }
    let does = match acting {
        DesktopOpTool::Act => {
            let steps = args["steps"].as_array().map(Vec::as_slice).unwrap_or_default();
            if steps.is_empty() {
                return Err("act needs steps: [{tool, args}, …]".into());
            }
            let mut given = Map::from_iter([("observe".to_owned(), json!({}))]);
            given.append(&mut pick(args, &["pid", "window_id", "steps", "observe", "delivery_mode", "delay_ms"]));
            if given["observe"] == false {
                given.remove("observe");
            }
            ("run_steps", given, cua::summary(steps))
        }
        DesktopOpTool::Launch => {
            let what = text("name").or(text("launch_path")).or(text("bundle_id")).unwrap_or("an app");
            ("launch_app", pick(args, &["name", "launch_path", "bundle_id", "urls", "additional_arguments"]), format!("launch {what}"))
        }
        DesktopOpTool::Clipboard => {
            if let Some(copied) = text("text") {
                ("clipboard_write", pick(args, &["text"]), format!("copy {}", cua::quoted(copied, 40)))
            } else {
                u.is_open().await?;
                driver::start(u.app).await?;
                let all = driver::has(u.app, "clipboard_read", Some("include_text"));
                let given = if all { Map::from_iter([("include_text".to_owned(), true.into())]) } else { Map::new() };
                ("clipboard_read", given, "read the clipboard".into())
            }
        }
    };
    u.act(acting, args, does).await
}

pub async fn run(app: &App, tool: &str, args: &Value, caller: &Caller) -> Told<Value> {
    let (run, task) = caller.local(tool)?;
    let u = Use { app, run, task, key: key(app, task)? };
    Ok(answer(&u, tool, args, caller).await.unwrap_or_else(|why| text_content(why, true)))
}
