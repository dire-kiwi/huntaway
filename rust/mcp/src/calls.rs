//! Running the board's tool calls (mcp/ToolCalls.ts; docs/plan/07-agents.md, Dispatch; docs/plan/inventory/03-mcp.md
//! 2.3 and 2.4): at most once per call id, whoever delivers a call and however often. A call is recorded `executing` in
//! `mcp_calls` before it runs and `done` with its result after; a call that came on a run's output is answered on the
//! run's input before it is recorded done, so "done" means "answered". A second delivery while the call runs waits for
//! it (and is not answered on the input again); one after it is done gets the recorded result. A call found executing
//! that nothing here is running (the server stopped mid-call) runs again only if that is safe, and is otherwise
//! answered that it was interrupted. Calls run in tasks of this service's own, so a client that goes away (an HTTP
//! stream that broke) does not stop the call it made; dropping the service (the server stopping) does, leaving the
//! call executing for [`ToolCalls::resume`].
//!
//! Not here yet: calls between hosts (`remote`, `upCall`, and passing a call to a linked host: R8.2; with no links, a
//! call names this host or none).

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use huntaway_platform::db::Db;
use huntaway_runs::dir::RunDir;
use huntaway_runs::repo::RunRepo;
use huntaway_store::rows::json::{PermissionMode, TaskKind};
use huntaway_store::rows::task::TaskRow;
use serde_json::{Map, Value, json};
use tokio::sync::watch;
use tokio::task::JoinSet;

use huntaway_shared::approval_rules::{Decision, blocked_reason};

use crate::hooks::{McpHooks, Rules};
use crate::jsonrpc::{SavedControlCall, call_result, mcp_response_line, rpc_result};
use crate::repo::{CONTROL_PREFIX, CallRow, McpCallRepo, NewCall, sql_message};
use crate::servers::{McpServers, RegisteredTool};
use crate::tool::{
    BOARD_SERVER, Caller, CallerProfile, THREAD_TOOLS, ToolError, ToolResult, check_args,
};

/// How long a finished call is kept in `mcp_calls`, and how many are deleted at a time.
pub const KEEP_CALLS: std::time::Duration = std::time::Duration::from_secs(3600);
pub const PRUNE_BATCH: i64 = 1000;

/// The tools that ask the user themselves (agents/rules.ts `ASKS_ITSELF`): an ask rule doesn't ask about them twice.
pub const ASKS_ITSELF: &[&str] = &[
    "delete_task",
    "create_project",
    "create_automation",
    "update_automation",
    "delete_automation",
];

/// How a call that came on a run's output is answered: the control request and the JSON-RPC id.
#[derive(Debug, Clone, PartialEq)]
pub struct ControlAnswer {
    pub request_id: String,
    pub rpc_id: Value,
    /// A Codex dynamic tool's call (`item/tool/call`): answered with a `codex_response` to request `rpc_id`.
    pub codex: bool,
}

#[derive(Debug, Clone)]
pub struct CallInput {
    pub call_id: String,
    pub run: String,
    pub server: String,
    pub tool: String,
    /// The arguments as the agent sent them (null: none).
    pub args: Value,
    /// Set for a call that came on the run's output: it is answered on the run's input before it is recorded done.
    pub answer: Option<ControlAnswer>,
}

/// The id of a call that came on run `run`'s output as control request `request`.
pub fn control_call_id(run: &str, request: &str) -> String {
    format!("{CONTROL_PREFIX}{run}:{request}")
}

pub fn run_ended(tool: &str) -> String {
    format!(
        "This run has ended on the board, so its {tool} call wasn't run. Stop here: the board no longer follows this run."
    )
}

/// What a call found executing that cannot run again is answered.
pub fn interrupted(server: &str, tool: &str) -> String {
    let check = if server == BOARD_SERVER {
        "taken effect. Check (with get_task or list_tasks, say) before you call it again."
    } else {
        "taken effect. Check before you call it again."
    };
    format!(
        "This {tool} call was interrupted (the board's server restarted while it ran), so it isn't run again: it may or may not have {check}"
    )
}

fn unrecorded(tool: &str, e: &rusqlite::Error) -> String {
    format!(
        "The board couldn't record this {tool} call, so it wasn't run (call it again): {}",
        sql_message(e)
    )
}

/// A call's result as `mcp_calls` recorded it.
fn stored(row: &CallRow) -> ToolResult {
    if let Some(e) = &row.error {
        return ToolResult::err(e.clone());
    }
    match &row.result {
        None => ToolResult::Ok(Value::Null),
        Some(text) => ToolResult::Ok(serde_json::from_str(text).unwrap_or(Value::Null)),
    }
}

/// A Codex dynamic tool's answer from a `tools/call` result (agents/codex/requests.ts `toolAnswer`).
pub fn tool_answer(result: &Value) -> Value {
    let text = result
        .get("content")
        .and_then(Value::as_array)
        .map(|c| {
            c.iter()
                .map(|i| i.get("text").and_then(Value::as_str).unwrap_or(""))
                .collect::<Vec<_>>()
                .join("\n")
        })
        .unwrap_or_default();
    json!({ "contentItems": [{ "type": "inputText", "text": text }], "success": result.get("isError") != Some(&Value::Bool(true)) })
}

/// A `codex_response` line answering request `id` (agents/codex/requests.ts `codexResponse`).
pub fn codex_response_line(id: &Value, answer: Map<String, Value>) -> String {
    let mut o = Map::new();
    o.insert("type".into(), "codex_response".into());
    o.insert("id".into(), id.clone());
    o.extend(answer);
    crate::js::stringify(&Value::Object(o))
}

/// What the dispatcher is built over.
#[derive(Clone)]
pub struct Parts {
    pub db: Arc<Db>,
    pub dirs: Arc<RunDir>,
    pub servers: Arc<McpServers>,
    pub hooks: Arc<dyn McpHooks>,
    pub rules: Arc<dyn Rules>,
    /// This host's id and name: a call's `host` naming either is for here.
    pub host_id: String,
    pub host_name: String,
}

struct Inner {
    parts: Parts,
    repo: McpCallRepo,
    runs: RunRepo,
    /// The calls running here, each with what its other deliveries wait on; the ones the agent gave up on.
    running: Mutex<HashMap<String, watch::Receiver<Option<ToolResult>>>>,
    cancelled: Mutex<HashSet<String>>,
}

/// The dispatcher. Dropping it stops the calls it is running (they stay `executing`, for the next one to take up).
pub struct ToolCalls {
    inner: Arc<Inner>,
    tasks: Mutex<JoinSet<()>>,
}

impl ToolCalls {
    pub fn new(parts: Parts) -> ToolCalls {
        ToolCalls {
            inner: Arc::new(Inner {
                repo: McpCallRepo::new(parts.db.clone()),
                runs: RunRepo::new(parts.db.clone()),
                parts,
                running: Mutex::new(HashMap::new()),
                cancelled: Mutex::new(HashSet::new()),
            }),
            tasks: Mutex::new(JoinSet::new()),
        }
    }

    pub fn servers(&self) -> &Arc<McpServers> {
        &self.inner.parts.servers
    }

    pub fn repo(&self) -> &McpCallRepo {
        &self.inner.repo
    }

    pub fn dirs(&self) -> &Arc<RunDir> {
        &self.inner.parts.dirs
    }

    pub fn runs(&self) -> &RunRepo {
        &self.inner.runs
    }

    fn spawn(&self, f: impl std::future::Future<Output = ()> + Send + 'static) {
        let mut tasks = self.tasks.lock().unwrap_or_else(|e| e.into_inner());
        while tasks.try_join_next().is_some() {}
        tasks.spawn(f);
    }

    /// Stops every call running here, as the server stopping does: each stays `executing` for the next start.
    pub fn shutdown(&self) {
        self.tasks
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .abort_all();
    }

    /// The call running, or started now: what its result comes on.
    fn delivered(&self, input: CallInput) -> watch::Receiver<Option<ToolResult>> {
        let mut running = self.inner.running.lock().unwrap_or_else(|e| e.into_inner());
        match running.get(&input.call_id) {
            // A duplicate delivery while the first runs waits for its result.
            Some(rx) if rx.has_changed().is_ok() => rx.clone(),
            _ => {
                let (tx, rx) = watch::channel(None);
                running.insert(input.call_id.clone(), rx.clone());
                let inner = self.inner.clone();
                self.spawn(async move { inner.execute(input, tx).await });
                rx
            }
        }
    }

    /// Runs a call at most once per call id, whoever delivers it and however often; its result.
    pub async fn call(&self, input: CallInput) -> ToolResult {
        let mut rx = self.delivered(input);
        match rx.wait_for(Option::is_some).await {
            Ok(r) => r.clone().unwrap_or_else(|| ToolResult::err("interrupted")),
            Err(_) => ToolResult::err("This call was interrupted: the board's server is stopping."),
        }
    }

    /// The agent no longer wants call `call` of run `run` answered: if it is running, it is not answered, the prompt
    /// it raised expires and its wait ends.
    pub async fn cancel(&self, run: &str, call: &str) {
        if !self.is_running(call) {
            return;
        }
        self.inner
            .cancelled
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(call.to_owned());
        if let Ok(Some(row)) = self.inner.runs.get(run) {
            self.inner.parts.hooks.cancelled(&row, call).await;
        }
    }

    /// Whether a call is running here now.
    pub fn is_running(&self, call: &str) -> bool {
        self.inner
            .running
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(call)
            .is_some_and(|rx| rx.has_changed().is_ok())
    }

    /// For recovery: the calls that came on the output of runs that have not exited and were executing when the server
    /// stopped are taken up again in the background (run again if safe, else answered that they were interrupted), and
    /// answered on their runs' input. Calls made over HTTP are taken up when their client reconnects.
    pub fn resume(&self) {
        for open in self.inner.repo.open_on_output(None) {
            let Some(saved) = SavedControlCall::parse(&open.args) else {
                tracing::warn!(
                    "call {} can't be taken up again: its saved request doesn't read",
                    open.id
                );
                continue;
            };
            let input = CallInput {
                call_id: open.id,
                run: open.run_id,
                server: BOARD_SERVER.into(),
                tool: open.tool,
                args: saved.arguments.unwrap_or(Value::Null),
                answer: Some(ControlAnswer {
                    request_id: saved.request_id,
                    rpc_id: saved.rpc_id,
                    codex: saved.codex.is_some(),
                }),
            };
            self.delivered(input);
        }
    }

    /// Deletes the calls older than `KEEP_CALLS` whose run is gone or ended before then; how many.
    pub fn prune(&self) -> usize {
        let before =
            huntaway_store::columns::timestamp(chrono::Utc::now() - chrono::Duration::hours(1));
        let mut total = 0;
        loop {
            let n = self.inner.repo.prune(&before, PRUNE_BATCH);
            total += n;
            if (n as i64) < PRUNE_BATCH {
                return total;
            }
        }
    }

    /// Prunes now and every hour after, while `self` lives.
    pub fn prune_hourly(self: &Arc<Self>) {
        let weak = Arc::downgrade(self);
        tokio::spawn(async move {
            let mut every = tokio::time::interval(KEEP_CALLS);
            loop {
                every.tick().await;
                let Some(me) = weak.upgrade() else { return };
                let n = me.prune();
                if n > 0 {
                    tracing::info!("removed {n} board calls");
                }
            }
        });
    }
}

impl Inner {
    /// The thread's mode now: its own, else its project's, else the host's default, else `default` (Ask).
    fn mode_of(&self, task: &TaskRow) -> String {
        if let Some(m) = task.permission_mode {
            return m.as_str().to_owned();
        }
        let db = &self.parts.db;
        if let Some(p) = &task.project_id
            && let Ok(Some(project)) = db.read(|c| huntaway_store::rows::project::get(c, p))
            && let Some(m) = project.permission_mode
        {
            return m.as_str().to_owned();
        }
        db.read(huntaway_store::rows::settings::host_settings)
            .ok()
            .and_then(|s| s.default_permission_mode)
            .unwrap_or(PermissionMode::Default)
            .as_str()
            .to_owned()
    }

    /// The user's approval rules for the board's own tools, which the board holds as it runs them.
    async fn check_rules(
        &self,
        caller: &Caller,
        task: &TaskRow,
        tool: &str,
        args: &Value,
    ) -> Result<(), ToolError> {
        let Some((name, rule)) = self.parts.rules.decide_board_tool(task, tool)? else {
            return Ok(());
        };
        if rule.decision == Decision::Allow
            || (rule.decision == Decision::Ask && ASKS_ITSELF.contains(&tool))
        {
            return Ok(());
        }
        if rule.decision == Decision::Never {
            self.parts.rules.record_blocked(task, &name, args, &rule);
            return Err(ToolError::other(blocked_reason(&rule.tool)));
        }
        self.parts
            .hooks
            .ask_rule(caller, &name, args, Some(&rule))
            .await
            .map(|_| ())
    }

    /// A board call here (`across.run` with no linked hosts): `host` naming this host or none runs it here; any
    /// other host is none this host links to. A list that fans out lists this host's; what isn't found is not found.
    async fn across(
        &self,
        caller: Caller,
        tool: &str,
        args: Map<String, Value>,
        registered: &RegisteredTool,
    ) -> Result<Value, ToolError> {
        let h = args
            .get("host")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        let here =
            |h: &str| h == self.parts.host_id || h.eq_ignore_ascii_case(&self.parts.host_name);
        if !h.is_empty() && !here(&h) {
            return Err(ToolError::other(format!("no linked host named {h}")));
        }
        if !h.is_empty() {
            return registered.run(args, caller).await;
        }
        let fans_out = tool == "list_projects"
            || tool == "list_pens"
            || (tool == "list_tasks"
                && (args.get("project_id") == Some(&json!("all"))
                    || args.get("profile") == Some(&json!("all"))));
        match registered.run(args, caller).await {
            Ok(v) if fans_out => Ok(if v.is_array() { v } else { json!([]) }),
            Ok(v) => Ok(v),
            Err(e) if e.not_found => Err(ToolError::not_found(format!("not found: {}", e.message))),
            Err(e) => Err(e),
        }
    }

    /// The gates, in order, then the tool (docs/plan/07-agents.md, Dispatch).
    async fn gated(
        &self,
        input: &CallInput,
        registered: Option<&RegisteredTool>,
    ) -> Result<Value, ToolError> {
        let tool = input.tool.as_str();
        let server = input.server.as_str();
        let args = match registered {
            None => Map::new(),
            Some(r) => check_args(tool, &r.def.args, &input.args)?,
        };
        let db = &self.parts.db;
        let Some(run) = self.runs.get(&input.run).ok().flatten() else {
            return Err(ToolError::other("unknown run"));
        };
        // The board has reported the run as over: its thread is no longer its own, so nothing it asks for is done.
        if !run.is_live() {
            return Err(ToolError::other(run_ended(tool)));
        }
        let Some(task) = db
            .read(|c| huntaway_store::rows::task::get(c, &run.task_id))
            .ok()
            .flatten()
        else {
            return Err(ToolError::other("unknown task"));
        };
        let Some(profile) = db
            .read(|c| huntaway_store::rows::profile::get(c, &task.profile_id))
            .ok()
            .flatten()
        else {
            return Err(ToolError::other("unknown profile"));
        };
        let Some(registered) = registered else {
            return Err(ToolError::other(format!("unknown tool {tool}")));
        };
        let caller = Caller {
            call_id: input.call_id.clone(),
            server: server.to_owned(),
            hops: run.hops,
            mode: self.mode_of(&task),
            profile: CallerProfile {
                id: Some(profile.id.clone()),
                name: profile.name.clone(),
            },
            run: Some(run),
            task: Some(task.clone()),
        };
        if server == BOARD_SERVER {
            let meta = &registered.def.meta;
            // Whatever the run's tool list offers, a reviewer only reads.
            if task.kind == TaskKind::Review && !meta.for_reviewers {
                return Err(ToolError::other(format!(
                    "{tool} isn't available to reviewers: they can only read the board and submit_review"
                )));
            }
            // Nor does a thread in plan mode until its plan is approved: the run's tool list was fixed when it started.
            if caller.mode == "plan" && !meta.for_planning {
                return Err(ToolError::other(format!(
                    "{tool} isn't available in plan mode: until the user approves your plan (present it with ExitPlanMode), you can only read the board, wait and request_user_input"
                )));
            }
            // Any other call means the run is working again.
            if tool != "wait" {
                self.parts.hooks.call_made(&caller).await;
            }
            // The rules hold for every board tool but the plumbing of questions, `wait` included.
            if tool != "request_user_input" {
                self.check_rules(&caller, &task, tool, &Value::Object(args.clone()))
                    .await?;
            }
            if !THREAD_TOOLS.contains(&tool) {
                return self.across(caller, tool, args, registered).await;
            }
        }
        registered.run(args, caller).await
    }

    /// The call's outcome: the tool's result, or its error; a defect is logged and told as an error.
    async fn outcome(&self, input: &CallInput, registered: Option<&RegisteredTool>) -> ToolResult {
        match self.gated(input, registered).await {
            Ok(v) => ToolResult::Ok(v),
            Err(e) if e.defect => {
                tracing::error!(
                    "call {} ({}) failed: {}",
                    input.call_id,
                    input.tool,
                    e.message
                );
                ToolResult::err(format!(
                    "The board failed running {}: {}",
                    input.tool, e.message
                ))
            }
            Err(e) => ToolResult::Err {
                message: e.message,
                not_found: e.not_found,
            },
        }
    }

    /// Whether a call cut short may run again: the tool says so, or it has changed nothing yet (it was waiting on an
    /// approval).
    fn rerunnable(&self, id: &str, registered: Option<&RegisteredTool>) -> bool {
        if self.repo.ruled_prompt(id).is_some_and(|s| s != "allowed") {
            return true;
        }
        let Some(r) = registered else { return false };
        if r.def.meta.rerunnable {
            return true;
        }
        match &r.def.meta.approval_kind {
            None => false,
            Some(kind) => self.repo.approval(id, kind).is_some_and(|s| s != "allowed"),
        }
    }

    /// A call that came on the run's output is answered on its input, unless the agent gave up on it.
    fn answer(&self, input: &CallInput, result: &ToolResult) {
        let Some(to) = &input.answer else { return };
        if self
            .cancelled
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains(&input.call_id)
        {
            return;
        }
        let content = call_result(result, BOARD_SERVER);
        let line = if to.codex {
            let mut answer = Map::new();
            answer.insert("result".into(), tool_answer(&content));
            codex_response_line(&to.rpc_id, answer)
        } else {
            mcp_response_line(&to.request_id, rpc_result(&to.rpc_id, content))
        };
        match self.parts.dirs.folder(&input.run).append_input(&line) {
            Ok(true) => {}
            Ok(false) => tracing::warn!(
                "run={} the agent no longer takes input, so its {} wasn't answered",
                input.run,
                to.request_id
            ),
            Err(e) => tracing::warn!("run={} answering its {}: {e}", input.run, to.request_id),
        }
    }

    fn finish(&self, record: &NewCall, result: &ToolResult) {
        let done = match result {
            ToolResult::Ok(v) => self
                .repo
                .finish(record, Some(&crate::js::stringify(v)), None),
            ToolResult::Err { message, .. } => self.repo.finish(record, None, Some(message)),
        };
        if let Err(e) = done {
            tracing::error!(
                "recording the result of call {} ({}): {e}",
                record.id,
                record.tool
            );
        }
    }

    /// One delivery that runs the call (no other delivery is running it here).
    async fn execute(self: Arc<Self>, input: CallInput, done: watch::Sender<Option<ToolResult>>) {
        let result = self.execute_once(&input).await;
        self.running
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&input.call_id);
        self.cancelled
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&input.call_id);
        let _ = done.send(Some(result));
    }

    async fn execute_once(&self, input: &CallInput) -> ToolResult {
        let registered = self.parts.servers.find(&input.server, &input.tool);
        let run = self.runs.get(&input.run).ok().flatten();
        let saved = match &input.answer {
            None => input.args.clone(),
            Some(a) => SavedControlCall {
                request_id: a.request_id.clone(),
                rpc_id: a.rpc_id.clone(),
                arguments: Some(input.args.clone()),
                codex: a.codex.then_some(Value::Bool(true)),
            }
            .to_value(),
        };
        let record = NewCall {
            id: input.call_id.clone(),
            run_id: input.run.clone(),
            task_id: run.map(|r| r.task_id).unwrap_or_default(),
            tool: input.tool.clone(),
            args: crate::js::stringify(&saved),
            created_at: huntaway_store::columns::now_timestamp(),
        };
        // Nothing runs unless the board knows it's running: a call it can't record may already have.
        match self.repo.find(&input.call_id) {
            Err(e) => {
                let result = ToolResult::err(unrecorded(&input.tool, &e));
                self.answer(input, &result);
                return result;
            }
            // Answered before: its result as recorded, not answered again.
            Ok(Some(row)) if row.status == "done" => return stored(&row),
            // Executing when the server stopped.
            Ok(Some(_)) => {
                if !self.rerunnable(&input.call_id, registered.as_ref()) {
                    let result = ToolResult::err(interrupted(&input.server, &input.tool));
                    self.answer(input, &result);
                    self.finish(&record, &result);
                    return result;
                }
                tracing::info!(
                    "run={} carrying on with call {} ({})",
                    input.run,
                    input.call_id,
                    input.tool
                );
            }
            Ok(None) => {}
        }
        if let Err(e) = self.repo.begin(&record) {
            let result = ToolResult::err(unrecorded(&input.tool, &e));
            self.answer(input, &result);
            return result;
        }
        let began = std::time::Instant::now();
        let ran = self.outcome(input, registered.as_ref()).await;
        // Answered, then recorded: a call recorded done has been answered.
        self.answer(input, &ran);
        self.finish(&record, &ran);
        // 6.9: telemetry's `board_tool` (not its arguments or answer, which can be anything a task says). A call that
        // began before the host started sending is backfill's.
        if let Some(t) = self.parts.db.telemetry()
            && !record.task_id.is_empty()
            && t.began_since(&record.created_at)
        {
            t.task_event(
                &record.task_id,
                huntaway_platform::telemetry::row(json!({
                    "event": "board_tool", "run_id": input.run, "tool": input.tool,
                    "status": if matches!(ran, ToolResult::Ok(_)) { "ok" } else { "error" },
                    "duration_ms": began.elapsed().as_millis() as u64,
                })),
            );
        }
        ran
    }
}
