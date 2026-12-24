//! Calls of the board's tools: each is run once, however often its agent asks for it, and what came of it is kept, for
//! the agent to be told it when it asks again, also after a restart of the board (docs/plan/08-mcp.md).

use std::collections::{HashMap, HashSet};
use std::panic::AssertUnwindSafe;
use std::sync::Mutex;

use futures_util::FutureExt;
use rusqlite::{Connection, params};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::watch;

use super::tools::{self, unlimited_hops};
use super::{Caller, Told, Tool, ToolError, across, call_result, find, missing, no, result, schema};
use crate::agents::access::BOARD_SERVER;
use crate::agents::approvals::{self, Came};
use crate::agents::rules::{self, ASKS_ITSELF};
use crate::app::App;
use crate::contract::types::*;
use crate::error::Res;
use crate::permissions::repo::Scope;
use crate::permissions::{self, Asker, mode_of};
use crate::platform::db::Tx;
use crate::platform::lock::held;
use crate::platform::row::Rows;
use crate::platform::text::{secs, uuid};
use crate::platform::time;
use crate::runs::{run, waits};
use crate::tasks::repo;
use crate::{info, profiles, telemetry, warn};

/// How long the calls of a run that ended are kept.
const KEEP: std::time::Duration = secs(3600);
const PRUNED: usize = 1000;

/// Calls that came over a run's output have ids that start so.
const CONTROL: &str = "stdio:";
pub fn control_id(run: &str, request: &str) -> String {
    format!("{CONTROL}{run}:{request}")
}

/// The tools that are about the thread they are called in, never another host's.
const OF_THE_THREAD: [&str; 20] = [
    "permission_prompt",
    "request_user_input",
    "finish_work",
    "request_connection",
    "suggest_task_actions",
    "submit_review",
    "wait",
    "background_wait",
    "track_work",
    "untrack_work",
    "list_tracked_work",
    "html_preview",
    "html_render",
    "learning_get",
    "learning_set",
    "quiz_ask",
    "quiz_prepare",
    "quiz_hint",
    "quiz_mark",
    "learning_finish",
];

/// Where the answer of a call that came over a run's output goes.
#[derive(Clone, Debug)]
pub struct Answer {
    pub request_id: String,
    pub rpc_id: Value,
    pub codex: bool,
}
/// Who calls from a host that this one hands its calls up from.
#[derive(Clone, Debug)]
pub struct From {
    pub host: String,
    pub profile: String,
    pub hops: i64,
    pub unlimited_hops: bool,
}
#[derive(Clone, Debug)]
pub struct Call {
    pub id: String,
    pub run: String,
    pub server: String,
    pub tool: String,
    pub args: Value,
    pub answer: Option<Answer>,
    pub from: Option<From>,
}

type Done = Told<Value>;
#[derive(Default)]
pub struct State {
    running: Mutex<HashMap<String, watch::Receiver<Option<Done>>>>,
    cancelled: Mutex<HashSet<String>>,
    pub waits: tools::wait::Waits,
}

// What is kept of them.

#[derive(Deserialize)]
pub struct Kept {
    pub run_id: String,
    pub tool: String,
    pub args: Text,
    status: String,
    result: Option<Text>,
    error: Option<Text>,
}
/// A column as the text it is, whatever it looks like.
#[derive(Deserialize)]
#[serde(untagged)]
pub enum Text {
    Said(String),
    Read(Value),
}
impl Text {
    pub fn read(self) -> Value {
        match self {
            Self::Said(text) => serde_json::from_str(&text).unwrap_or_default(),
            Self::Read(value) => value,
        }
    }
    fn said(self) -> String {
        match self {
            Self::Said(text) => text,
            Self::Read(value) => value.to_string(),
        }
    }
}
pub fn kept(c: &Connection, id: &str) -> Res<Option<Kept>> {
    c.row("SELECT run_id, tool, args, status, result, error FROM mcp_calls WHERE id = ?", [id])
}
fn write(t: &Tx<'_>, call: &Call, task: &str, args: &Value, now: &str, done: Option<&Done>) -> Res<()> {
    let sql = "INSERT INTO mcp_calls (id, run_id, task_id, tool, args, status, result, error, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
        ON CONFLICT(id) DO UPDATE SET status = excluded.status, result = excluded.result, error = excluded.error";
    let status = if done.is_some() { "done" } else { "executing" };
    let (value, error) = (done.and_then(|d| d.as_ref().ok()).map(Value::to_string), done.and_then(|d| d.as_ref().err()).map(|e| &e.message));
    t.run(sql, params![call.id, call.run, task, call.tool, args.to_string(), status, value, error, now]).map(drop)
}
/// The state of what a call asked the user, if it asked.
fn asked(c: &Connection, id: &str, kind: Option<&str>) -> Res<Option<String>> {
    match kind {
        Some(kind) => c.one("SELECT status FROM permission_requests WHERE call_id = ? AND kind = ? LIMIT 1", [id, kind]),
        None => c.one("SELECT status FROM permission_requests WHERE call_id = ? AND kind = 'tool' AND rule IS NOT NULL LIMIT 1", [id]),
    }
}
/// Whether a call that was cut short can be run again: it changes nothing, or it was still waiting for the user.
fn rerunnable(c: &Connection, id: &str, tool: Option<&Tool>) -> Res<bool> {
    if asked(c, id, None)?.is_some_and(|s| s != "allowed") {
        return Ok(true);
    }
    let Some(tool) = tool else { return Ok(false) };
    match &tool.approval {
        _ if tool.rerunnable => Ok(true),
        Some(kind) => Ok(asked(c, id, Some(kind))?.is_some_and(|s| s != "allowed")),
        None => Ok(false),
    }
}

// Whether a call may be made.

fn check_rules(app: &App, task: &Task, tool: &str, args: &Value) -> Told<Option<ApprovalRule>> {
    let found = app.tx(|t| {
        let Some(held) = approvals::for_task(t, task)? else { return Ok(Ok(None)) };
        let Some(rule) = rules::decide_board(&held.rules, tool) else { return Ok(Ok(None)) };
        Ok(match rule.decision {
            RuleDecision::Never => {
                approvals::record(t, task, &rules::board_tool(tool), args, rule, Came::Settled(ActionOutcome::Blocked, AnsweredBy::Rule))?;
                Err(rules::blocked_reason(&rule.tool))
            }
            RuleDecision::Ask if !ASKS_ITSELF.contains(&tool) => Ok(Some(rule.clone())),
            _ => Ok(None),
        })
    })?;
    found.map_err(no)
}

/// Asks the user about a tool of the board's, by a rule of theirs or because it always asks.
pub async fn ask_rule(app: &App, caller: &Caller, name: &str, input: &Value, rule: Option<&ApprovalRule>) -> Told<()> {
    let (run, _) = caller.local(name)?;
    let asker = Asker { run: run.clone(), call: caller.call.clone(), control: None };
    let decision = permissions::ask_rule(app, &asker, name, input, rule).await?;
    if decision["behavior"] == "allow" { Ok(()) } else { Err(no(decision["message"].as_str().unwrap_or("denied"))) }
}

async fn own_call(app: &App, call: &Call, tool: Option<&Tool>) -> Done {
    let name = call.tool.as_str();
    let args = tool.map_or(Ok(Value::Null), |t| schema::check_names(t, &call.args))?;
    let caller = app.read(|t| {
        let Some(run) = run::get(t, &call.run)? else { return Ok(Err("unknown run".to_owned())) };
        if !run.is_live() {
            return Ok(Err(format!("This run has ended on the board, so its {name} call wasn't run. Stop here: the board no longer follows this run.")));
        }
        let Some(task) = repo::get(t, &run.task_id)? else { return Ok(Err("unknown task".into())) };
        let Some(profile) = profiles::get(t, &task.profile_id)? else { return Ok(Err("unknown profile".into())) };
        Ok(Ok(Caller {
            call: call.id.clone(),
            server: call.server.clone(),
            mode: mode_of(t, &task)?,
            hops: run.hops,
            unlimited_hops: unlimited_hops(t, &task)?,
            profile_id: Some(profile.id),
            profile: profile.name,
            own: Some((run, task)),
        }))
    })?;
    let caller = caller.map_err(no)?;
    let Some(tool) = tool else { return Err(no(format!("unknown tool {name}"))) };
    let run_it = |args: Value| async { tools::run(app, &call.server, tool, args, &caller).await };
    if call.server != BOARD_SERVER {
        return run_it(args).await;
    }
    let (run, task) = caller.local(name)?;
    if task.kind == TaskKind::Review && !tool.reviewers {
        return Err(no(format!("{name} isn't available to reviewers: they can only read the board and submit_review")));
    }
    let is_assistants = task.kind == TaskKind::Task && matches!(task.task_type, Some(TaskType::Assistant | TaskType::Routine));
    if tool.assistant && !is_assistants {
        return Err(no(format!(
            "{name} is only available to the profile's assistant. Ask the assistant (or the user) for any board or project configuration changes."
        )));
    }
    if caller.mode == PermissionMode::Plan && !tool.planning {
        return Err(no(format!(
            "{name} isn't available in plan mode: until the user approves your plan (present it with ExitPlanMode), you can only read the board, wait and request_user_input"
        )));
    }
    if name != "wait" {
        app.tx(|t| waits::over(t, &task.id, &run.id))?;
        app.mcp.waits.stop(&run.id);
    }
    if name != "request_user_input"
        && let Some(rule) = check_rules(app, task, name, &args)?
    {
        ask_rule(app, &caller, &rules::board_tool(name), &args, Some(&rule)).await?;
    }
    if OF_THE_THREAD.contains(&name) {
        return run_it(args).await;
    }
    across::run(app, &caller, name, args, None, true, run_it).await
}

/// An agent of a profile on another host, as far as it may use this one's boards.
fn remote_caller(c: &Connection, app: &App, id: &str, profile: &str, hops: i64, unlimited_hops: bool) -> Told<Caller> {
    let all = profiles::all(c)?;
    let own = all.iter().find(|p| p.name == profile);
    if own.is_none() && !all.iter().any(|p| tools::reach::grants(p, profile)) {
        let host = &app.identity.host_name;
        return Err(missing(format!("not found: {host} has no profile named {profile}, and no profile there lets its agents in")));
    }
    Ok(Caller {
        call: id.into(),
        server: BOARD_SERVER.into(),
        own: None,
        profile_id: own.map(|p| p.id.clone()),
        profile: profile.into(),
        mode: PermissionMode::Default,
        hops,
        unlimited_hops,
    })
}
fn remote_tool(name: &str, args: &Value) -> Told<(&'static Tool, Value)> {
    if OF_THE_THREAD.contains(&name) {
        return Err(no(format!("{name} only works on the host the agent runs on")));
    }
    let tool = find(BOARD_SERVER, name).ok_or_else(|| no(format!("unknown tool {name}")))?;
    Ok((tool, schema::check_names(tool, args)?))
}
async fn call_from(app: &App, call: &Call, from: &From) -> Done {
    let (tool, args) = remote_tool(&call.tool, &call.args)?;
    let caller = app.read(|t| Ok(remote_caller(t, app, &call.id, &from.profile, from.hops, from.unlimited_hops)))??;
    across::run(app, &caller, &call.tool, args, Some(&from.host), true, |args| async { tools::run(app, BOARD_SERVER, tool, args, &caller).await }).await
}

pub fn outcome_of(done: Done) -> ToolOutcome {
    match done {
        Ok(value) => ToolOutcome::Ok { value },
        Err(ToolError { message, not_found }) => ToolOutcome::Err { message, not_found },
    }
}
/// Runs a tool for an agent on the host that is this one's hub, on this one's boards alone.
pub async fn remote(app: &App, input: &RemoteToolCall) -> ToolOutcome {
    let run = async || {
        let (tool, args) = remote_tool(&input.tool, &input.args)?;
        let id = input.call_id.clone().unwrap_or_else(uuid);
        let caller = app.read(|t| Ok(remote_caller(t, app, &id, &input.profile, input.hops.unwrap_or(0), input.unlimited_hops == Some(true))))??;
        let named = |e: ToolError| if e.not_found { missing(format!("not found: {}", e.message)) } else { e };
        tools::run(app, BOARD_SERVER, tool, args, &caller).await.map_err(named)
    };
    outcome_of(run().await)
}
/// Runs a call that a host linked to this one hands up: on this one's boards, and those of its other hosts.
pub async fn up(app: &App, call_id: &str, tool: &str, args: Value, from: From) -> ToolOutcome {
    let (id, run) = (format!("up:{}:{call_id}", from.host), format!("up:{}", from.host));
    let call = Call { id, run, server: BOARD_SERVER.into(), tool: tool.into(), args, answer: None, from: Some(from) };
    outcome_of(self::call(app, call).await)
}

// Running one.

/// Tells a run's agent, which asked over its output, what came of its call; not when it took it back.
fn tell(app: &App, call: &Call, done: &Done) {
    let Some(to) = call.answer.as_ref().filter(|_| !held(&app.mcp.cancelled).contains(&call.id)) else { return };
    let said = call_result(done.clone(), BOARD_SERVER);
    let line = if to.codex { super::control::codex_answer(&to.rpc_id, &said) } else { super::control::line(&to.request_id, &result(&to.rpc_id, said)) };
    if !app.run_dir(&call.run).append_input(&line) {
        warn!("mcp", "run={} the agent no longer takes input, so its {} wasn't answered", call.run, to.request_id);
    }
}

fn unrecorded(tool: &str, e: &crate::error::Error) -> Done {
    Err(no(format!("The board couldn't record this {tool} call, so it wasn't run (call it again): {}", e.text())))
}
async fn execute(app: &App, call: &Call) -> Done {
    let plugins = crate::plugins::tool(app, &call.server, &call.tool);
    let tool = find(&call.server, &call.tool).or(plugins.as_ref());
    let args = match &call.answer {
        None => call.args.clone(),
        Some(a) => {
            let mut saved = json!({"request_id": a.request_id, "rpc_id": a.rpc_id, "arguments": call.args});
            if a.codex {
                saved["codex"] = true.into();
            }
            saved
        }
    };
    let now = time::now();
    enum Before {
        New(String),
        Done(Done),
        CutShort(String),
    }
    let before = app.tx(|t| {
        let task = run::get(t, &call.run)?.map(|r| r.task_id).unwrap_or_default();
        match kept(t, &call.id)? {
            Some(was) if was.status == "done" => {
                return Ok(Before::Done(was.error.map_or_else(|| Ok(was.result.map(Text::read).unwrap_or_default()), |e| Err(no(e.said())))));
            }
            Some(_) if !rerunnable(t, &call.id, tool)? => return Ok(Before::CutShort(task)),
            Some(_) => info!("mcp", "run={} carrying on with call {} ({})", call.run, call.id, call.tool),
            None => {}
        }
        write(t, call, &task, &args, &now, None)?;
        Ok(Before::New(task))
    });
    let (task, done) = match before {
        Ok(Before::Done(done)) => return done,
        Ok(Before::CutShort(task)) => {
            let check = if call.server == BOARD_SERVER { " (with get_task or list_tasks, say)" } else { "" };
            let why = format!(
                "This {} call was interrupted (the board's server restarted while it ran), so it isn't run again: it may or may not have taken effect. Check{check} before you call it again.",
                call.tool
            );
            (task, Err(no(why)))
        }
        Ok(Before::New(task)) => {
            let began = std::time::Instant::now();
            let work = async {
                match &call.from {
                    None => own_call(app, call, tool).await,
                    Some(from) => call_from(app, call, from).await,
                }
            };
            let done = AssertUnwindSafe(work).catch_unwind().await.unwrap_or_else(|_| {
                crate::error!("mcp", "call {} ({}) failed", call.id, call.tool);
                Err(no(format!("The board failed running {}", call.tool)))
            });
            let row = json!({
                "event": "board_tool", "run_id": call.run, "tool": call.tool, "status": if done.is_ok() { "ok" } else { "error" },
                "duration_ms": u64::try_from(began.elapsed().as_millis()).unwrap_or(u64::MAX),
            });
            let told = app.tx(|t| {
                if !task.is_empty() && telemetry::began_since(t, &now) {
                    telemetry::of_task(t, &task, row);
                }
                Ok(())
            });
            if let Err(e) = told {
                crate::warn!("mcp", "telling of call {}: {e}", call.id);
            }
            (task, done)
        }
        Err(e) => {
            let done = unrecorded(&call.tool, &e);
            tell(app, call, &done);
            return done;
        }
    };
    tell(app, call, &done);
    if let Err(e) = app.tx(|t| write(t, call, &task, &args, &now, Some(&done))) {
        crate::error!("mcp", "recording the result of call {} ({}): {e}", call.id, call.tool);
    }
    done
}

/// Runs a call, or waits for it when it runs already. It goes on to its end even when nobody waits for it any more.
pub async fn call(app: &App, call: Call) -> Done {
    let (mut done, sender) = {
        let mut running = held(&app.mcp.running);
        match running.get(&call.id) {
            Some(first) => (first.clone(), None),
            None => {
                let (sender, receiver) = watch::channel(None);
                running.insert(call.id.clone(), receiver.clone());
                (receiver, Some(sender))
            }
        }
    };
    if let Some(sender) = sender {
        let app = app.clone();
        tokio::spawn(async move {
            let result = execute(&app, &call).await;
            held(&app.mcp.running).remove(&call.id);
            held(&app.mcp.cancelled).remove(&call.id);
            let _ = sender.send(Some(result));
        });
    }
    let done = done.wait_for(Option::is_some).await.ok().and_then(|d| d.clone());
    done.unwrap_or_else(|| Err(no("The board failed running this call")))
}

/// The agent took a call back: what it asks the user is let go of, and it isn't answered.
pub fn cancel(app: &App, run: &str, id: &str) -> Res<()> {
    if !held(&app.mcp.running).contains_key(id) {
        return Ok(());
    }
    held(&app.mcp.cancelled).insert(id.to_owned());
    if let Some(run) = app.read(|t| run::get(t, run))? {
        app.tx(|t| tools::wait::cancelled(t, &run, id))?;
        app.mcp.waits.wake();
        permissions::expire(app, Scope::Call(id))?;
    }
    Ok(())
}

/// The calls over their output that runs still wait for.
#[derive(Deserialize)]
pub struct Open {
    pub id: String,
    pub run_id: String,
    pub tool: String,
    args: Text,
}
impl Open {
    pub fn take(self) -> (Self, Value) {
        let args = self.args.read();
        (Self { args: Text::Read(Value::Null), id: self.id, run_id: self.run_id, tool: self.tool }, args)
    }
}
pub fn open(c: &Connection, run: Option<&str>) -> Res<Vec<Open>> {
    let sql = "SELECT m.id, m.run_id, m.tool, m.args FROM mcp_calls m JOIN runs r ON r.id = m.run_id
        WHERE m.status = 'executing' AND substr(m.id, 1, 6) = ?1 AND r.status != 'exited' AND (?2 IS NULL OR m.run_id = ?2) ORDER BY m.created_at, m.id";
    c.rows(sql, params![CONTROL, run])
}
/// Goes on, after a restart, with the calls that runs still wait for.
pub fn resume(app: &App) -> Res<()> {
    for one in app.read(|t| open(t, None))? {
        let (one, saved) = one.take();
        let Some(request_id) = saved["request_id"].as_str().map(str::to_owned) else {
            warn!("mcp", "call {} can't be taken up again", one.id);
            continue;
        };
        let answer = Answer { request_id, rpc_id: saved["rpc_id"].clone(), codex: saved["codex"] == true };
        let again = Call {
            id: one.id,
            run: one.run_id,
            server: BOARD_SERVER.into(),
            tool: one.tool,
            args: saved["arguments"].clone(),
            answer: Some(answer),
            from: None,
        };
        let app = app.clone();
        tokio::spawn(async move { call(&app, again).await.map(drop) });
    }
    Ok(())
}

fn prune(app: &App, before: &str) -> Res<usize> {
    let mut gone = 0;
    let sql = "DELETE FROM mcp_calls WHERE rowid IN (SELECT m.rowid FROM mcp_calls m LEFT JOIN runs r ON r.id = m.run_id
        WHERE m.created_at < ?1 AND (r.id IS NULL OR (r.status = 'exited' AND COALESCE(r.ended_at, r.created_at) < ?1)) LIMIT ?2)";
    loop {
        let n = app.tx(|t| t.run(sql, params![before, PRUNED]))?;
        gone += n;
        if n < PRUNED {
            return Ok(gone);
        }
    }
}
/// Drops, every hour, the calls of runs that are long over.
pub async fn pruning(app: App) -> Res<()> {
    loop {
        match prune(&app, &time::iso(time::now_ms() - KEEP.as_millis() as i64)) {
            Ok(0) => {}
            Ok(n) => info!("mcp", "removed {n} board calls"),
            Err(e) => warn!("mcp", "pruning board calls failed: {e}"),
        }
        tokio::time::sleep(KEEP).await;
    }
}
