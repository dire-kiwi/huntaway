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
//! Calls between hosts (mcp/acrossHosts.ts, R8.2; docs/plan/08-hosts.md, Board tools across hosts): a board call that
//! names another host, or doesn't find here what it names, goes to the other hosts ([`OtherHosts`], which the hosts area
//! gives once it is built); a call down a link from a hub runs here only ([`ToolCalls::remote`]); a call another host's
//! agent passed up its link runs here and on this host's other links ([`ToolCalls::up_call`]), at most once per call id.

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex, OnceLock};

use huntaway_platform::db::Db;
use huntaway_protocol::rpc::tools::{RemoteToolCall, ToolOutcome};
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

/// A future another host's answer comes on.
pub type Boxed<T> = Pin<Box<dyn Future<Output = T> + Send>>;

/// A host a call can be passed to (`OtherHost`): its id and name, and how a call gets there. A host that can't be
/// reached answers an `Err` (not "not found"); a hub that doesn't take this host's calls answers `Off`; one that went
/// quiet after the call went up says it may or may not have taken effect.
#[derive(Clone)]
pub struct OtherHost {
    pub id: String,
    pub name: String,
    pub call: Arc<dyn Fn(RemoteToolCall) -> Boxed<ToolOutcome> + Send + Sync>,
}

/// The other hosts a board tool call can go to (`OtherHosts`): what the dispatcher needs of the hosts area, which is
/// built after it.
pub trait OtherHosts: Send + Sync {
    /// The linked hosts connected now (down: this host is their hub), in the order they are asked.
    fn links(&self) -> Vec<OtherHost>;
    /// The hubs that take this host's agents' calls now (up), but not a hub it links itself (asked down instead).
    fn hubs(&self) -> Vec<OtherHost>;
}

/// A call that an agent on linked host `host` passed up its link to this host, its hub.
#[derive(Debug, Clone)]
pub struct UpCallInput {
    pub host: String,
    /// The agent's own call id: the call runs at most once per (host, call id).
    pub call_id: String,
    pub profile: String,
    pub tool: String,
    pub args: Value,
    /// The hops of the agent's turn there.
    pub hops: i64,
}

/// Where an up-call came from: that host, the caller's profile's name and its hops.
#[derive(Debug, Clone)]
struct UpFrom {
    host: String,
    profile: String,
    hops: i64,
}

/// The run id up-calls from `host` are recorded under in `mcp_calls`, and their call id.
pub fn up_run(host: &str) -> String {
    format!("up:{host}")
}

pub fn up_call_id(host: &str, call: &str) -> String {
    format!("up:{host}:{call}")
}

/// Tools that list from every host rather than look for one thing.
pub fn fans_out(tool: &str, args: &Map<String, Value>) -> bool {
    tool == "list_projects"
        || tool == "list_pens"
        || (tool == "list_tasks"
            && (args.get("project_id") == Some(&json!("all"))
                || args.get("profile") == Some(&json!("all"))))
}

/// Whether `o` is the host `h` names: its id, or its name in any case.
fn named(h: &str, o: &OtherHost) -> bool {
    o.id == h || o.name.eq_ignore_ascii_case(h)
}

/// What a hub that doesn't take this host's calls is said to need.
fn off_note(here: &str, off: &[(String, Option<String>)]) -> String {
    let why: Vec<String> = off
        .iter()
        .map(|(hub, reason)| {
            reason.clone().unwrap_or_else(|| {
                format!(
                    "{hub} doesn't let this host's agents use its board; the user can switch on \"Let this host's agents use this board\" for {here} in Settings → Hosts there"
                )
            })
        })
        .collect();
    if why.is_empty() {
        String::new()
    } else {
        format!(" ({})", why.join("; "))
    }
}

/// An outcome from another host as the agent is told it.
fn answered(o: ToolOutcome) -> Result<Value, ToolError> {
    match o {
        ToolOutcome::Ok { value } => Ok(value),
        ToolOutcome::Err { message, not_found } => Err(if not_found {
            ToolError::not_found(message)
        } else {
            ToolError::other(message)
        }),
        ToolOutcome::Off { why } => {
            Err(ToolError::other(why.unwrap_or_else(|| "not taken".into())))
        }
    }
}

/// An item's `id`, if it has a string one.
fn id_of(item: &Value) -> Option<&str> {
    item.as_object()?.get("id")?.as_str()
}

/// A call's result as another host is told it.
pub fn outcome_of(result: ToolResult) -> ToolOutcome {
    match result {
        ToolResult::Ok(value) => ToolOutcome::Ok { value },
        ToolResult::Err { message, not_found } => ToolOutcome::Err { message, not_found },
    }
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
    /// The other hosts, once the hosts area gives them.
    others: OnceLock<Arc<dyn OtherHosts>>,
    /// The up-calls being delivered, by their call id: where each came from.
    up_from: Mutex<HashMap<String, UpFrom>>,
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
                others: OnceLock::new(),
                up_from: Mutex::new(HashMap::new()),
            }),
            tasks: Mutex::new(JoinSet::new()),
        }
    }

    pub fn servers(&self) -> &Arc<McpServers> {
        &self.inner.parts.servers
    }

    /// The other hosts calls can go to (once): until then, a call names this host or none.
    pub fn set_other_hosts(&self, others: Arc<dyn OtherHosts>) {
        let _ = self.inner.others.set(others);
    }

    /// A board tool call of another host's agent that came down a link from its hub (`tools.call`): run here only, as
    /// this host's profile of the caller's name (or for the profiles that let that name in), with no run or thread
    /// here. Not recorded (it has no call id: the hub doesn't retry it).
    pub async fn remote(&self, input: RemoteToolCall) -> ToolOutcome {
        let ran = async {
            let (registered, args) = self.inner.remote_tool(&input.tool, &input.args)?;
            let call_id = input
                .call_id
                .clone()
                .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
            let caller =
                self.inner
                    .remote_caller(&input.profile, &call_id, input.hops.unwrap_or(0))?;
            // Here only: a call down a link is never passed on.
            registered.run(args, caller).await.map_err(|e| {
                if e.not_found {
                    ToolError::not_found(format!("not found: {}", e.message))
                } else {
                    e
                }
            })
        }
        .await;
        outcome_of(match ran {
            Ok(v) => ToolResult::Ok(v),
            Err(e) => ToolResult::Err {
                message: e.message,
                not_found: e.not_found,
            },
        })
    }

    /// A board tool call of an agent on linked host `host` that it passed up its link, once the hub has let it in:
    /// run here, and on this host's other links, never back down to that host nor further up; at most once per call
    /// id (recorded as `up:<host>:<call id>`).
    pub async fn up_call(&self, input: UpCallInput) -> ToolOutcome {
        let call_id = up_call_id(&input.host, &input.call_id);
        self.inner
            .up_from
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(
                call_id.clone(),
                UpFrom {
                    host: input.host.clone(),
                    profile: input.profile.clone(),
                    hops: input.hops,
                },
            );
        let result = self
            .call(CallInput {
                call_id: call_id.clone(),
                run: up_run(&input.host),
                server: BOARD_SERVER.into(),
                tool: input.tool,
                args: input.args,
                answer: None,
            })
            .await;
        self.inner
            .up_from
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&call_id);
        outcome_of(result)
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

    /// The tool another host's agent calls, its arguments checked; thread tools are refused.
    fn remote_tool(
        &self,
        tool: &str,
        given: &Value,
    ) -> Result<(RegisteredTool, Map<String, Value>), ToolError> {
        if THREAD_TOOLS.contains(&tool) {
            return Err(ToolError::other(crate::tool::only_on_its_host(tool)));
        }
        let Some(registered) = self.parts.servers.find(BOARD_SERVER, tool) else {
            return Err(ToolError::other(format!("unknown tool {tool}")));
        };
        let args = check_args(tool, &registered.def.args, given)?;
        Ok((registered, args))
    }

    /// Another host's agent as a caller here: this host's profile of its name, else one with no id that reaches only
    /// the boards of the profiles that let that name in (none: it isn't found). No run, no thread, no mode of its own.
    fn remote_caller(&self, name: &str, call_id: &str, hops: i64) -> Result<Caller, ToolError> {
        let all = self
            .parts
            .db
            .read(huntaway_store::rows::profile::list)
            .map_err(|e| ToolError::defect(e.to_string()))?;
        let own = all.iter().find(|p| p.name == name);
        if own.is_none() && !all.iter().any(|p| crate::board::reach::grants(p, name)) {
            return Err(ToolError::not_found(format!(
                "not found: {} has no profile named {name}, and no profile there lets its agents in",
                self.parts.host_name
            )));
        }
        Ok(Caller {
            call_id: call_id.to_owned(),
            server: BOARD_SERVER.into(),
            run: None,
            task: None,
            profile: match own {
                Some(p) => CallerProfile {
                    id: Some(p.id.clone()),
                    name: p.name.clone(),
                },
                None => CallerProfile {
                    id: None,
                    name: name.to_owned(),
                },
            },
            mode: "default".into(),
            hops,
        })
    }

    /// An up-call (`from`): the gates for another host's agent, then the tool here or on this host's other links.
    async fn up_gated(&self, input: &CallInput, from: &UpFrom) -> Result<Value, ToolError> {
        let (registered, args) = self.remote_tool(&input.tool, &input.args)?;
        let caller = self.remote_caller(&from.profile, &input.call_id, from.hops)?;
        self.across(caller, &input.tool, args, &registered, Some(&from.host))
            .await
    }

    /// A board tool call here or on other hosts (acrossHosts.ts, rule for rule):
    ///
    /// - `host` (a name, case-insensitive, or an id) pins the call to one host: this one's own name or id means here; a
    ///   linked host gets it with `host` taken out; otherwise it goes up to the hub of that name (or the first hub,
    ///   which may link it), with `host` as it is. A call that came up from a host is never passed back down to it.
    /// - `list_projects`, `list_pens`, and `list_tasks` of `all` list every host: here, each link, then each hub (an
    ///   item a hub's list has that another list had already, by `id`, is left out). A profile only on other hosts
    ///   isn't "not found".
    /// - Anything else runs here, and what isn't found here is asked of each link, then each hub; the first that has
    ///   it answers. A host that has it but refused has its reason told rather than "not found"; a hub that doesn't
    ///   take this host's calls is named in the "not found" with why.
    /// - A call that came up a link (`from`, that host's id) goes to this host's other links but never up again.
    async fn across(
        &self,
        caller: Caller,
        tool: &str,
        args: Map<String, Value>,
        registered: &RegisteredTool,
        from: Option<&str>,
    ) -> Result<Value, ToolError> {
        let host_name = self.parts.host_name.clone();
        let others = self.others.get().cloned();
        let all_links = || others.as_ref().map(|o| o.links()).unwrap_or_default();
        let links_for = || -> Vec<OtherHost> {
            all_links()
                .into_iter()
                .filter(|l| from.is_none_or(|f| l.id != f))
                .collect()
        };
        let hubs_for = || -> Vec<OtherHost> {
            match (from, &others) {
                (None, Some(o)) => o.hubs(),
                _ => vec![],
            }
        };
        let remote = |a: Value, call_id: Option<String>| RemoteToolCall {
            profile: caller.profile.name.clone(),
            tool: tool.to_owned(),
            args: a,
            call_id,
            hops: Some(caller.hops),
        };
        let mut without_host = args.clone();
        without_host.remove("host");
        let without_host = Value::Object(without_host);
        let up_id = caller.call_id.clone();
        let down = |link: &OtherHost| (link.call)(remote(without_host.clone(), None));
        let up =
            |hub: &OtherHost| (hub.call)(remote(Value::Object(args.clone()), Some(up_id.clone())));
        let here = |a: Map<String, Value>| registered.run(a, caller.clone());

        let h = args
            .get("host")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        let is_here = |h: &str| h == self.parts.host_id || h.eq_ignore_ascii_case(&host_name);
        if !h.is_empty() && !is_here(&h) {
            let link = all_links().into_iter().find(|o| named(&h, o));
            // Never back down: the calling host's own board is its own to ask, not this host's to pass it to.
            if let (Some(link), Some(from)) = (&link, from)
                && link.id == from
            {
                return Err(ToolError::other(format!(
                    "{h} is the host this call came up from ({}), and {host_name} doesn't pass calls back down: leave out host to use that host's own board",
                    link.name
                )));
            }
            if let Some(link) = link {
                return answered(down(&link).await);
            }
            // A hub this host is linked to, or one of its hosts: it goes there with `host` as it is.
            let hubs = hubs_for();
            let Some(hub) = hubs.iter().find(|o| named(&h, o)).or_else(|| hubs.first()) else {
                return Err(ToolError::other(format!("no linked host named {h}")));
            };
            return match up(hub).await {
                ToolOutcome::Off { why } => Err(ToolError::other(format!(
                    "no linked host named {h}{}",
                    off_note(&host_name, &[(hub.name.clone(), why)])
                ))),
                o => answered(o),
            };
        }
        if !h.is_empty() {
            return here(args).await;
        }

        if fans_out(tool, &args) {
            let mut all: Vec<Value> = vec![];
            // A profile that's only on other hosts isn't found here.
            let mut missing: Option<String> = None;
            match here(args.clone()).await {
                Ok(Value::Array(items)) => all.extend(items),
                Ok(_) => {}
                Err(e) if e.not_found => missing = Some(e.message),
                Err(e) => return Err(e),
            }
            for link in links_for() {
                match down(&link).await {
                    ToolOutcome::Ok {
                        value: Value::Array(items),
                    } => {
                        all.extend(items);
                        missing = None;
                    }
                    ToolOutcome::Err { message, .. } => {
                        tracing::debug!(module = "mcp", "{tool} on {}: {message}", link.name)
                    }
                    _ => {}
                }
            }
            for hub in hubs_for() {
                match up(&hub).await {
                    ToolOutcome::Ok {
                        value: Value::Array(items),
                    } => {
                        let seen: HashSet<String> =
                            all.iter().filter_map(id_of).map(str::to_owned).collect();
                        all.extend(
                            items
                                .into_iter()
                                .filter(|i| !seen.contains(id_of(i).unwrap_or(""))),
                        );
                        missing = None;
                    }
                    ToolOutcome::Err { message, .. } => {
                        tracing::debug!(module = "mcp", "{tool} on {}: {message}", hub.name)
                    }
                    _ => {}
                }
            }
            if let Some(missing) = missing
                && all.is_empty()
            {
                return Err(ToolError::not_found(format!("not found: {missing}")));
            }
            return Ok(Value::Array(all));
        }

        let e = match here(args.clone()).await {
            Ok(v) => return Ok(v),
            Err(e) if !e.not_found => return Err(e),
            Err(e) => e,
        };
        // Why a host that has it couldn't do it (a change that needs approval, say), rather than "not found".
        let mut refused: Option<String> = None;
        for link in links_for() {
            match down(&link).await {
                ToolOutcome::Ok { value } => return Ok(value),
                ToolOutcome::Err {
                    message,
                    not_found: false,
                } => {
                    refused.get_or_insert(message);
                }
                _ => {}
            }
        }
        // Then the hubs that take this host's calls, which look on their own boards and their other hosts.
        let mut off: Vec<(String, Option<String>)> = vec![];
        for hub in hubs_for() {
            match up(&hub).await {
                ToolOutcome::Ok { value } => return Ok(value),
                ToolOutcome::Off { why } => off.push((hub.name.clone(), why)),
                ToolOutcome::Err {
                    message,
                    not_found: false,
                } => {
                    refused.get_or_insert(message);
                }
                ToolOutcome::Err { .. } => {}
            }
        }
        if let Some(refused) = refused {
            return Err(ToolError::other(refused));
        }
        Err(ToolError::not_found(format!(
            "not found: {}{}",
            e.message,
            off_note(&host_name, &off)
        )))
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
                return self.across(caller, tool, args, registered, None).await;
            }
        }
        registered.run(args, caller).await
    }

    /// The call's outcome: the tool's result, or its error; a defect is logged and told as an error.
    async fn outcome(&self, input: &CallInput, registered: Option<&RegisteredTool>) -> ToolResult {
        let from = self
            .up_from
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&input.call_id)
            .cloned();
        let ran = match &from {
            Some(from) => self.up_gated(input, from).await,
            None => self.gated(input, registered).await,
        };
        match ran {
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
