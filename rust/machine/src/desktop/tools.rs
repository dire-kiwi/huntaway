//! The `desktop` server's tools (apps/server/src/desktop/DesktopTools.ts, tools.ts): the host's desktop, for agents,
//! through its Cua Driver. What the server adds to the driver:
//!
//! - One session per task (`huntaway-<key>`), which Cua's own state (cursors, snapshots) is kept under.
//! - A locked screen stops everything but `health` and `op_status`: nobody's there, and the agent mustn't unlock it.
//! - One task drives the desktop at a time (`DesktopClaims`): tasks' agents share one keyboard, pointer and focus.
//! - Actions are journaled (`desktop_ops`). One the agent names with `op_id` runs at most once, so after a lost answer
//!   it asks `op_status` instead of acting again, and the board shows what each task did.
//! - Computer use turned off since the run started: every tool but `health` and `op_status` refuses, and nothing starts
//!   the driver again. Reviewers and threads in plan mode only look (checked per call).
//!
//! A refusal or a driver's failure is a text result marked as an error, as the old server answered. The definitions
//! are the TypeScript's (huntaway-prompts' `tools.json`); [`register`] puts these handlers in the stubs' places.

use std::sync::Arc;

use huntaway_git::paths::truncate;
use huntaway_mcp::Run;
use huntaway_mcp::js;
use huntaway_mcp::servers::{McpServers, RegisteredTool, ToolDef};
use huntaway_mcp::tool::{Caller, ToolError, own_thread};
use huntaway_protocol::contracts::{DesktopOpStatus, DesktopOpTool};
use huntaway_store::columns::now_timestamp;
use huntaway_store::rows::json::TaskKind;
use huntaway_store::rows::task::TaskRow;
use huntaway_store::rows::{project, task};
use serde_json::{Map, Value, json};

use super::cua::{
    CuaResult, act_summary, for_agent, int_or_null, quote, quoted, result_text, text,
};
use super::driver::CALL;
use super::process::DriverError;
use super::service::Desktop;

pub const DESKTOP_SERVER: &str = "desktop";

/// The tools, in `tools/list`'s order.
pub const DESKTOP_TOOLS: [&str; 11] = [
    "health",
    "apps",
    "windows",
    "read",
    "screen",
    "zoom",
    "verify",
    "op_status",
    "act",
    "launch",
    "clipboard",
];

/// A refusal the agent is told as the tool's (error) result, or the driver's failure.
enum Stop {
    Refused(String),
    Driver(DriverError),
}

impl From<DriverError> for Stop {
    fn from(e: DriverError) -> Stop {
        Stop::Driver(e)
    }
}

type Answer = Result<Value, Stop>;

fn answer(r: Answer) -> Value {
    match r {
        Ok(v) => v,
        Err(Stop::Refused(t)) => text(&t, true),
        Err(Stop::Driver(e)) => text(&e.reason, true),
    }
}

/// `a`'s keys in `keys` that are set.
fn pick(a: &Map<String, Value>, keys: &[&str]) -> Map<String, Value> {
    keys.iter()
        .filter_map(|k| {
            a.get(*k)
                .filter(|v| !v.is_null())
                .map(|v| ((*k).to_owned(), v.clone()))
        })
        .collect()
}

/// Why the caller may not act on the desktop now: a reviewer only looks, and so does a thread in plan mode.
fn refused(task: &TaskRow, mode: &str, tool: &str) -> Option<String> {
    if task.kind == TaskKind::Review {
        return Some(format!(
            "{tool} isn't available to reviewers: they can only look at the desktop."
        ));
    }
    if mode == "plan" {
        return Some(format!(
            "{tool} isn't available in plan mode: until the user approves your plan (present it with ExitPlanMode), you can only look at the desktop."
        ));
    }
    None
}

/// The tools' shared state.
struct Tools {
    desktop: Arc<Desktop>,
    host: String,
}

/// A local caller: its run, its task, and its mode.
struct Local<'a> {
    run: &'a Run,
    task: &'a TaskRow,
    mode: &'a str,
}

impl Tools {
    fn off(&self) -> String {
        format!(
            "Computer use has been turned off on {}, so its desktop can't be used. Don't try to work around it: tell the user if the task needs it.",
            self.host
        )
    }

    /// A task's key, e.g. HA-12.
    fn key_of(&self, t: &TaskRow) -> String {
        let project = t.project_id.as_deref().and_then(|p| {
            self.desktop
                .db()
                .read(|c| project::get(c, p))
                .ok()
                .flatten()
        });
        task::key(t, project.as_ref().map(|p| p.key.as_str()))
    }

    /// The session a task's calls are kept under.
    fn session_of(&self, t: &TaskRow) -> String {
        format!("huntaway-{}", self.key_of(t))
    }

    /// Calls the driver's `tool`, with the task's session if the tool takes one: its result as it is.
    async fn drive_raw(
        &self,
        c: &Local<'_>,
        tool: &str,
        args: Map<String, Value>,
    ) -> Result<CuaResult, DriverError> {
        let d = &self.desktop.driver;
        d.start().await?;
        let mut args = args;
        if d.has(tool, Some("session")) {
            args.insert("session".into(), Value::String(self.session_of(c.task)));
        }
        d.call(tool, Value::Object(args), CALL).await
    }

    async fn drive(&self, c: &Local<'_>, tool: &str, args: Map<String, Value>) -> Answer {
        Ok(for_agent(&self.drive_raw(c, tool, args).await?))
    }

    /// The viewer shows the window the agent last looked at or acted on.
    fn note_target(&self, c: &Local<'_>, a: &Map<String, Value>) {
        if let Some(pid) = int_or_null(a.get("pid")) {
            self.desktop
                .claims
                .set_target(&c.task.id, pid, int_or_null(a.get("window_id")));
        }
    }

    /// Refuses on a locked screen.
    async fn check_lock(&self) -> Result<(), Stop> {
        if self.desktop.driver.locked().await == Some(true) {
            return Err(Stop::Refused(format!(
                "The screen of {} is locked, so its desktop can't be used until someone unlocks it. Don't try to unlock it: tell the user.",
                self.host
            )));
        }
        Ok(())
    }

    /// Refuses when another task is driving the desktop; else this task holds it.
    fn check_claim(&self, c: &Local<'_>) -> Result<(), Stop> {
        let Some(h) = self.desktop.claims.claim(&c.task.id, None) else {
            return Ok(());
        };
        let held = self
            .desktop
            .db()
            .read(|conn| task::get(conn, &h.task_id))
            .ok()
            .flatten();
        let who = match held {
            Some(t) => format!("{} ({})", self.key_of(&t), quoted(&truncate(&t.title, 60))),
            None => "another task".into(),
        };
        let ago = ((self.desktop.claims.now_ms() - h.at) as f64 / 1000.0 + 0.5).floor() as i64;
        Err(Stop::Refused(format!(
            "{who} is using this desktop (its last action was {ago}s ago), and only one task drives it at a time. Wait a couple of minutes and try again, or tell the user."
        )))
    }

    /// A tool that looks: refused while computer use is off or the screen is locked.
    async fn reading(&self, body: impl Future<Output = Answer>) -> Value {
        if !self.desktop.enabled() {
            return text(&self.off(), true);
        }
        if let Err(e) = self.check_lock().await {
            return answer(Err(e));
        }
        answer(body.await)
    }

    /// An action: refused off, for reviewers and in plan mode; then claimed, journaled, and run once per op_id.
    async fn writing(
        &self,
        c: &Local<'_>,
        name: DesktopOpTool,
        a: &Map<String, Value>,
        prepare: impl Future<Output = Result<(String, Map<String, Value>, String), Stop>>,
    ) -> Value {
        answer(self.write_body(c, name, a, prepare).await)
    }

    async fn write_body(
        &self,
        c: &Local<'_>,
        name: DesktopOpTool,
        a: &Map<String, Value>,
        prepare: impl Future<Output = Result<(String, Map<String, Value>, String), Stop>>,
    ) -> Answer {
        if !self.desktop.enabled() {
            return Ok(text(&self.off(), true));
        }
        if let Some(why) = refused(c.task, c.mode, name.as_str()) {
            return Ok(text(&why, true));
        }
        let op_id = a
            .get("op_id")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let ran = |status: DesktopOpStatus, result: Option<&str>| {
            let how = if status == DesktopOpStatus::Interrupted {
                ": whether it took effect isn't known; look before acting again"
            } else {
                ""
            };
            let after = match result {
                Some(r) if !r.is_empty() => format!("\n\n{r}"),
                _ => String::new(),
            };
            text(
                &format!(
                    "op {} already ran ({status}{how}), so it wasn't run again.{after}",
                    op_id.as_deref().unwrap_or("")
                ),
                status == DesktopOpStatus::Failed,
            )
        };
        if let Some(id) = &op_id
            && let Some(done) = self.desktop.find_op(&c.task.id, id)
        {
            return Ok(ran(done.status, done.result.as_deref()));
        }
        self.check_lock().await?;
        self.check_claim(c)?;
        let (tool, args, summary) = prepare.await?;
        let started = self
            .desktop
            .start_op(
                &uuid::Uuid::new_v4().to_string(),
                &c.task.id,
                Some(&c.run.id),
                op_id.as_deref(),
                name,
                &summary,
                &Value::Object(a.clone()),
                &now_timestamp(),
            )
            .map_err(|e| Stop::Refused(format!("Error: {e}")))?;
        // The same op_id from another call: it's running it, or has.
        if !started.started {
            return Ok(if started.op.status == DesktopOpStatus::Running {
                text(
                    &format!(
                        "op {} is already running; call op_status with it later.",
                        op_id.as_deref().unwrap_or("")
                    ),
                    true,
                )
            } else {
                ran(started.op.status, started.op.result.as_deref())
            });
        }
        let result = match self.drive_raw(c, &tool, args).await {
            Ok(r) => r,
            Err(e) => {
                self.desktop
                    .finish_op(&started.op.id, DesktopOpStatus::Failed, &e.reason);
                return Err(Stop::Driver(e));
            }
        };
        let told = for_agent(&result);
        self.desktop.finish_op(
            &started.op.id,
            if result.failed() {
                DesktopOpStatus::Failed
            } else {
                DesktopOpStatus::Ok
            },
            &result_text(&told),
        );
        if name == DesktopOpTool::Launch {
            self.note_launched(c, &result);
        }
        Ok(told)
    }

    /// A launched app's window is the one the viewer shows.
    fn note_launched(&self, c: &Local<'_>, result: &CuaResult) {
        let Some(Value::Object(fields)) = &result.structured else {
            return;
        };
        let Some(pid) = int_or_null(fields.get("pid")) else {
            return;
        };
        let window_id = fields
            .get("windows")
            .and_then(Value::as_array)
            .and_then(|w| w.first())
            .and_then(Value::as_object)
            .and_then(|w| int_or_null(w.get("window_id")));
        self.desktop.claims.set_target(&c.task.id, pid, window_id);
    }

    async fn health(&self, c: &Local<'_>) -> Value {
        let d = &self.desktop;
        let found = d.driver.find();
        let on = d.enabled();
        let mut error = if on { None } else { Some(self.off()) };
        // Off, it only says so: the driver isn't started for it.
        if found.is_some() && on {
            error = d.driver.start().await.err().map(|e| e.reason);
        }
        let holder = d.claims.holder().and_then(|h| {
            d.db()
                .read(|conn| task::get(conn, &h.task_id))
                .ok()
                .flatten()
        });
        let status = d.driver.status();
        let mut out = Map::new();
        out.insert("host".into(), json!(self.host));
        out.insert("platform".into(), json!(d.platform()));
        out.insert("session".into(), json!(d.driver.session().await));
        out.insert(
            "driver".into(),
            match &found {
                None => Value::Null,
                Some(f) => json!({
                    "path": f.path,
                    "version": status.version.clone().or(f.version.clone()),
                    "state": status.state,
                    "error": error.or(status.error),
                }),
            },
        );
        out.insert("locked".into(), json!(d.driver.locked().await));
        out.insert(
            "in_use_by".into(),
            match holder {
                Some(h) if h.id != c.task.id => json!(self.key_of(&h)),
                _ => Value::Null,
            },
        );
        out.insert("you".into(), json!(self.session_of(c.task)));
        if d.driver.has("check_permissions", None) {
            let said = match self.drive(c, "check_permissions", Map::new()).await {
                Ok(v) => result_text(&v),
                Err(Stop::Driver(e)) => format!("couldn't check: {}", e.reason),
                Err(Stop::Refused(t)) => t,
            };
            out.insert("permissions".into(), json!(said));
        }
        text(&js::pretty(&Value::Object(out)), false)
    }

    fn op_status(&self, c: &Local<'_>, op_id: &str) -> Value {
        let Some(op) = self.desktop.find_op(&c.task.id, op_id) else {
            return text(
                &format!(
                    "No op {} in this task: it never started, so it didn't run.",
                    quoted(op_id)
                ),
                false,
            );
        };
        let how = if op.status == DesktopOpStatus::Interrupted {
            " (the board's server stopped while it ran: whether it took effect isn't known, so look before acting again)"
        } else {
            ""
        };
        let after = match &op.result {
            Some(r) if !r.is_empty() => format!("\n\n{r}"),
            _ => String::new(),
        };
        text(
            &format!(
                "op {}: {} {}: {}{how}{after}",
                op.op_id.as_deref().unwrap_or(""),
                op.tool,
                op.summary,
                op.status
            ),
            false,
        )
    }

    async fn call(
        &self,
        tool: &str,
        a: Map<String, Value>,
        c: &Local<'_>,
    ) -> Result<Value, ToolError> {
        let d = &self.desktop;
        Ok(match tool {
            "health" => self.health(c).await,
            "apps" => self.reading(self.drive(c, "list_apps", Map::new())).await,
            "windows" => {
                self.reading(self.drive(
                    c,
                    "list_windows",
                    pick(&a, &["pid", "app", "on_screen_only"]),
                ))
                .await
            }
            "read" => {
                self.reading(async {
                    self.note_target(c, &a);
                    let mut args = Map::new();
                    args.insert("include_screenshot".into(), json!(false));
                    args.extend(pick(
                        &a,
                        &[
                            "pid",
                            "window_id",
                            "query",
                            "since",
                            "max_elements",
                            "max_depth",
                            "include_screenshot",
                        ],
                    ));
                    self.drive(c, "get_window_state", args).await
                })
                .await
            }
            "screen" => {
                self.reading(async {
                    if a.get("pid").is_none_or(Value::is_null) {
                        return self.drive(c, "get_desktop_state", Map::new()).await;
                    }
                    self.note_target(c, &a);
                    d.driver.start().await?;
                    let mut args = pick(&a, &["pid", "window_id"]);
                    args.insert("include_screenshot".into(), json!(true));
                    // A look that keeps the tree's tokens valid, where the driver can.
                    if d.driver
                        .has("get_window_state", Some("include_accessibility_tree"))
                    {
                        args.insert("include_accessibility_tree".into(), json!(false));
                    }
                    self.drive(c, "get_window_state", args).await
                })
                .await
            }
            "zoom" => {
                self.reading(async {
                    self.note_target(c, &a);
                    self.drive(
                        c,
                        "zoom",
                        pick(&a, &["pid", "window_id", "x1", "y1", "x2", "y2"]),
                    )
                    .await
                })
                .await
            }
            "verify" => {
                self.reading(async {
                    self.note_target(c, &a);
                    self.drive(
                        c,
                        "verify_state",
                        pick(&a, &["pid", "window_id", "expect", "include_screenshot"]),
                    )
                    .await
                })
                .await
            }
            "op_status" => self.op_status(c, a.get("op_id").and_then(Value::as_str).unwrap_or("")),
            "act" => {
                self.writing(c, DesktopOpTool::Act, &a, async {
                    let steps = a
                        .get("steps")
                        .and_then(Value::as_array)
                        .cloned()
                        .unwrap_or_default();
                    if steps.is_empty() {
                        return Err(Stop::Refused("act needs steps: [{tool, args}, …]".into()));
                    }
                    self.note_target(c, &a);
                    let mut args = Map::new();
                    args.insert("observe".into(), json!({}));
                    args.extend(pick(
                        &a,
                        &[
                            "pid",
                            "window_id",
                            "steps",
                            "observe",
                            "delivery_mode",
                            "delay_ms",
                        ],
                    ));
                    if args.get("observe") == Some(&Value::Bool(false)) {
                        args.shift_remove("observe");
                    }
                    Ok(("run_steps".to_owned(), args, act_summary(&steps)))
                })
                .await
            }
            "launch" => {
                self.writing(c, DesktopOpTool::Launch, &a, async {
                    let name = ["name", "launch_path", "bundle_id"]
                        .iter()
                        .find_map(|k| a.get(*k).and_then(Value::as_str))
                        .unwrap_or("an app");
                    Ok((
                        "launch_app".to_owned(),
                        pick(
                            &a,
                            &[
                                "name",
                                "launch_path",
                                "bundle_id",
                                "urls",
                                "additional_arguments",
                            ],
                        ),
                        format!("launch {name}"),
                    ))
                })
                .await
            }
            "clipboard" => {
                self.writing(c, DesktopOpTool::Clipboard, &a, async {
                    if let Some(t) = a.get("text").and_then(Value::as_str) {
                        let mut args = Map::new();
                        args.insert("text".into(), json!(t));
                        return Ok((
                            "clipboard_write".to_owned(),
                            args,
                            format!("copy {}", quote(t, 40)),
                        ));
                    }
                    // Cua's clipboard_read says only what's on the clipboard (its types) unless it's asked for the text.
                    d.driver.start().await?;
                    let mut args = Map::new();
                    if d.driver.has("clipboard_read", Some("include_text")) {
                        args.insert("include_text".into(), json!(true));
                    }
                    Ok((
                        "clipboard_read".to_owned(),
                        args,
                        "read the clipboard".to_owned(),
                    ))
                })
                .await
            }
            other => return Err(ToolError::other(format!("no tool {other}"))),
        })
    }
}

/// The `desktop` server's handlers on `servers`, in its stubs' places, served to runs while computer use is on and
/// there's a driver. `host` is the host's name, as the tools tell it.
pub fn register(servers: &McpServers, desktop: Arc<Desktop>, host: &str) {
    let tools = Arc::new(Tools {
        desktop: desktop.clone(),
        host: host.to_owned(),
    });
    let registered = DESKTOP_TOOLS
        .iter()
        .filter_map(|name| {
            let def = ToolDef::built_in(DESKTOP_SERVER, name)?;
            let tools = tools.clone();
            let name = (*name).to_owned();
            Some(RegisteredTool::new(def, move |args, caller: Caller| {
                let tools = tools.clone();
                let name = name.clone();
                async move {
                    let (run, task) = own_thread(&caller, &name)?;
                    let local = Local {
                        run,
                        task,
                        mode: &caller.mode,
                    };
                    tools.call(&name, args, &local).await
                }
            }))
        })
        .collect();
    servers.add(DESKTOP_SERVER, registered);
    servers.serve_when(
        DESKTOP_SERVER,
        Arc::new(move || {
            let desktop = desktop.clone();
            Box::pin(async move { desktop.available() })
        }),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_desktop_tool_has_its_definition() {
        for name in DESKTOP_TOOLS {
            assert!(ToolDef::built_in(DESKTOP_SERVER, name).is_some(), "{name}");
        }
    }
}
