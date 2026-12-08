//! `Permissions` (apps/server/src/permissions/Permissions.ts): asking, waiting, answering, expiring. See the module's
//! documentation (mod.rs).
//!
//! Waiting for the user is a [`Notify`] per request id, registered (and enabled) before the row is read, so an answer
//! can't slip in between; a call delivered again (after a restart) finds the same row and waits again.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, RwLock};

use chrono::{DateTime, Utc};
use huntaway_agents::acp::spec::is_approved_mcp;
use huntaway_agents::claude::translate::state_from_items;
use huntaway_agents::claude::{Prompt, TranslatorState, request_for_prompt};
use huntaway_agents::codex::items::{field, str_field};
use huntaway_agents::codex::requests::{CodexRequest, request_id};
use huntaway_board::Fail;
use huntaway_board::tasks::TaskColumns;
use huntaway_board::tasks::decide::derive_columns;
use huntaway_board::tasks::repo as tasks;
use huntaway_platform::changes::{Actor, Change, Changes};
use huntaway_platform::db::{Db, Tx};
use huntaway_protocol::contracts::{
    Approval, PendingPermission, PermissionAnswer, PermissionDecision, PermissionMode, Status,
    Task, TaskKind,
};
use huntaway_protocol::errors::RpcError;
use huntaway_protocol::thread::{
    RequestResolution, RequestResolutionOutcome, ThreadMetadata, ThreadRequest,
};
use huntaway_shared::approval_rules::{Decision as RuleDecision, Rule, blocked_reason};
use huntaway_store::datadir::DataDir;
use huntaway_store::rows::permission::{self as rows, ExpireScope, PromptRow, PromptStatus};
use huntaway_threads::NewEvent;
use huntaway_threads::model::{AgentWrite, ItemMetas};
use huntaway_threads::readers::ThreadReaders;
use huntaway_threads::store as thread_store;
use huntaway_threads::threads::{Error as ThreadError, Threads};
use serde_json::{Value, json};
use tokio::sync::{Notify, watch};

use super::js::{object, parsed, stringify};
use super::own_folder::writes_own_folder;
use super::prompts::*;
use super::rules::{ASKS_ITSELF, ApprovalRules, BOARD_SERVER, Entry, Recorded, Ruled, board_rule};
use super::{NoRuns, RunLink};
use crate::Run;

/// The call id of `can_use_tool` request `request` on run `run`'s output.
pub fn prompt_call_id(run: &str, request: &str) -> String {
    format!("stdio:{run}:{request}")
}

/// A tool call an agent asks about: Claude Code's `can_use_tool`.
#[derive(Debug, Clone, PartialEq)]
pub struct ToolUse {
    pub tool_name: String,
    /// Null for none.
    pub input: Value,
    /// The call it is for, which links the thread's request to it (and names the subagent asking).
    pub tool_use_id: Option<String>,
    /// A Codex request's (R6.1): what answering it needs (`{id, method, permissions?}`), kept with the thread's request.
    pub codex: Option<Value>,
    /// An ACP agent's request, which comes as Codex's: the card says the agent asks, not Codex.
    pub acp: bool,
    /// A pre-approved inbuilt or project MCP tool call of an ACP run (HE-147): allowed unless an approval rule says
    /// otherwise.
    pub pre_approved: bool,
}

impl ToolUse {
    pub fn new(tool: impl Into<String>, input: Value) -> ToolUse {
        ToolUse {
            tool_name: tool.into(),
            input,
            tool_use_id: None,
            codex: None,
            acp: false,
            pre_approved: false,
        }
    }
}

/// Who asks: a call (`call_id`) of a run. A `can_use_tool` prompt also has its control request (`control_id`).
#[derive(Debug, Clone)]
pub struct Asker {
    pub run: Run,
    pub call_id: String,
    pub control_id: Option<String>,
}

impl Asker {
    pub fn new(run: Run, call_id: impl Into<String>) -> Asker {
        Asker {
            run,
            call_id: call_id.into(),
            control_id: None,
        }
    }
}

/// Why `answer` refused.
#[derive(Debug, Clone, PartialEq)]
pub enum AnswerError {
    /// No prompt with the id (`PromptNotFound`).
    NotFound(String),
    /// Answered already (another answer came first), or expired (`PromptNotPending`).
    NotPending(String),
    /// A question or plan whose run ended, asked before a message the agent was sent since (`PromptMovedOn`).
    MovedOn(String),
    /// An answer that doesn't fit the prompt.
    Invalid { field: String, reason: String },
    /// The late answer's message couldn't be sent, or the board failed.
    Fail(Fail),
}

impl AnswerError {
    /// The tag the TypeScript fails with.
    pub fn tag(&self) -> &'static str {
        match self {
            AnswerError::NotFound(_) => "PromptNotFound",
            AnswerError::NotPending(_) => "PromptNotPending",
            AnswerError::MovedOn(_) => "PromptMovedOn",
            AnswerError::Invalid { .. } => "Invalid",
            AnswerError::Fail(_) => "Fail",
        }
    }

    /// As `permissions.answer` answers it.
    pub fn rpc(self) -> Fail {
        use huntaway_protocol::contracts::ConflictReason;
        match self {
            AnswerError::NotFound(id) => Fail::Error(RpcError::not_found("permission request", id)),
            AnswerError::NotPending(_) => Fail::Error(RpcError::Conflict {
                reason: ConflictReason::NotPending,
                detail: "this request is no longer pending".into(),
            }),
            AnswerError::MovedOn(_) => Fail::Error(RpcError::Conflict {
                reason: ConflictReason::MovedOn,
                detail: "the conversation has moved on since this was asked: reply in the thread instead"
                    .into(),
            }),
            AnswerError::Invalid { field, reason } => Fail::Error(RpcError::invalid(&field, reason)),
            AnswerError::Fail(f) => f,
        }
    }
}

impl From<Fail> for AnswerError {
    fn from(f: Fail) -> Self {
        AnswerError::Fail(f)
    }
}

impl From<rusqlite::Error> for AnswerError {
    fn from(e: rusqlite::Error) -> Self {
        AnswerError::Fail(e.into())
    }
}

fn invalid(field: &str, reason: impl Into<String>) -> AnswerError {
    AnswerError::Invalid {
        field: field.to_owned(),
        reason: reason.into(),
    }
}

fn thread_fail(e: ThreadError) -> Fail {
    match e {
        ThreadError::TaskNotFound(id) => Fail::Error(RpcError::not_found("task", id)),
        other => Fail::Defect(other.to_string()),
    }
}

fn store_fail(e: huntaway_store::Error) -> Fail {
    Fail::Defect(format!("database: {e}"))
}

/// Whoever waits on one request id, with the task and call it is for.
struct Waiter {
    task: String,
    call: Option<String>,
    notify: Arc<Notify>,
    count: usize,
}

#[derive(Default)]
struct State {
    waiters: HashMap<String, Waiter>,
    /// The `can_use_tool` calls being asked here.
    inflight: HashSet<String>,
    /// The calls (those, and the board's tools') their agent gave up on, while they go on here: they ask nothing more.
    cancelled: HashSet<String>,
}

/// A clock: now.
pub type Clock = Arc<dyn Fn() -> DateTime<Utc> + Send + Sync>;

/// What raising a prompt needs (`Raise`).
struct Raise<'a> {
    asker: &'a Asker,
    task: &'a Task,
    kind: PromptKind,
    tool: &'a str,
    input: &'a Value,
    tool_use_id: Option<&'a str>,
    attention: String,
    rule: Option<Rule>,
    /// The name the action log gives it.
    logged: String,
    codex: Option<&'a Value>,
    acp: bool,
}

/// The prompts' service. Build it with [`Permissions::new`] behind an `Arc`.
pub struct Permissions {
    db: Arc<Db>,
    threads: Arc<Threads>,
    readers: ThreadReaders,
    changes: Arc<Changes<Change>>,
    rules: Arc<ApprovalRules>,
    data: DataDir,
    link: RwLock<Arc<dyn RunLink>>,
    state: Mutex<State>,
    /// Bumped whenever `state` changes, for [`Permissions::asking`] and [`Permissions::settled`].
    changed: watch::Sender<u64>,
    clock: Clock,
}

/// Takes one waiter off a request id when dropped (the wait ended, or was given up on).
struct Registered<'a> {
    permissions: &'a Permissions,
    id: String,
}

impl Drop for Registered<'_> {
    fn drop(&mut self) {
        self.permissions.edit(|s| {
            if let Some(w) = s.waiters.get_mut(&self.id) {
                w.count -= 1;
                if w.count == 0 {
                    s.waiters.remove(&self.id);
                }
            }
        });
    }
}

/// A `can_use_tool` call being asked here, taken off when dropped.
struct Asking {
    permissions: Arc<Permissions>,
    call: String,
}

impl Drop for Asking {
    fn drop(&mut self) {
        self.permissions.edit(|s| {
            s.inflight.remove(&self.call);
            s.cancelled.remove(&self.call);
        });
    }
}

impl Permissions {
    pub fn new(
        db: Arc<Db>,
        threads: Arc<Threads>,
        changes: Arc<Changes<Change>>,
        rules: Arc<ApprovalRules>,
        data: DataDir,
    ) -> Permissions {
        Permissions {
            readers: ThreadReaders::new(db.clone()),
            db,
            threads,
            changes,
            rules,
            data,
            link: RwLock::new(Arc::new(NoRuns)),
            state: Mutex::default(),
            changed: watch::Sender::new(0),
            clock: Arc::new(Utc::now),
        }
    }

    /// With another clock (a test's): when a routine run's prompt expires.
    pub fn with_clock(mut self, clock: Clock) -> Permissions {
        self.clock = clock;
        self
    }

    /// The runs area's side ([`RunLink`]): from now on decisions are written on runs' inputs through it, and late
    /// answers sent with it.
    pub fn register(&self, link: Arc<dyn RunLink>) {
        *self.link.write().unwrap_or_else(|e| e.into_inner()) = link;
    }

    fn link(&self) -> Arc<dyn RunLink> {
        self.link.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub fn rules(&self) -> &Arc<ApprovalRules> {
        &self.rules
    }

    fn now(&self) -> String {
        huntaway_store::columns::timestamp((self.clock)())
    }

    fn edit<A>(&self, f: impl FnOnce(&mut State) -> A) -> A {
        let out = f(&mut self.state.lock().unwrap_or_else(|e| e.into_inner()));
        self.changed.send_modify(|n| *n += 1);
        out
    }

    fn task(&self, id: &str) -> Result<Option<Task>, Fail> {
        self.db.read(|c| tasks::get(c, id))
    }

    fn row(&self, id: &str) -> Result<Option<PromptRow>, Fail> {
        self.db.read(|c| rows::get(c, id)).map_err(store_fail)
    }

    // ---- the thread's mode ----

    /// The mode a thread inherits: its project's, else the host's default, else Ask.
    fn inherited_in(c: &rusqlite::Connection, task: &Task) -> Result<PermissionMode, Fail> {
        let parse = |s: &str| serde_json::from_value::<PermissionMode>(json!(s)).ok();
        if let Some(p) = &task.project_id
            && let Some(project) = huntaway_store::rows::project::get(c, p)?
            && let Some(m) = project.permission_mode.and_then(|m| parse(m.as_str()))
        {
            return Ok(m);
        }
        Ok(huntaway_store::rows::settings::host_settings(c)?
            .default_permission_mode
            .and_then(|m| parse(m.as_str()))
            .unwrap_or(PermissionMode::Default))
    }

    fn mode_in(c: &rusqlite::Connection, task: &Task) -> Result<PermissionMode, Fail> {
        match task.permission_mode {
            Some(m) => Ok(m),
            None => Self::inherited_in(c, task),
        }
    }

    fn mode_of(&self, task: &Task) -> Result<PermissionMode, Fail> {
        self.db.read(|c| Self::mode_in(c, task))
    }

    // ---- writing ----

    /// Writes the columns `decide` gives on the task in the caller's transaction, emits it, and gives the change for
    /// the reactor.
    fn write_task(
        tx: &mut Tx<'_>,
        id: &str,
        decide: impl FnOnce(&Task) -> Option<TaskColumns>,
        cause: Actor,
    ) -> Result<Option<Change>, Fail> {
        let Some(before) = tasks::get(tx, id)? else {
            return Ok(None);
        };
        let Some(columns) = decide(&before).filter(|c| !c.is_empty()) else {
            return Ok(None);
        };
        let at = huntaway_board::now();
        tasks::write(tx, id, &derive_columns(&before, columns, &at, None), &at)?;
        let after = tasks::get(tx, id)?;
        if let Some(a) = &after {
            let value = serde_json::to_value(a).map_err(|e| Fail::Defect(e.to_string()))?;
            tx.emit("task", [("task".to_owned(), value)]);
        }
        Ok(Some(Change::TaskChanged {
            before: Some(Box::new(before)),
            after: after.map(Box::new),
            cause,
            notes: vec![],
        }))
    }

    fn offer(&self, made: impl IntoIterator<Item = Option<Change>>) {
        for c in made.into_iter().flatten() {
            self.changes.offer(c);
        }
    }

    /// A prompt of the task was settled: back to work if none is left waiting and its agent runs. In the caller's
    /// transaction.
    fn back_to_work(tx: &mut Tx<'_>, task: &str, cause: Actor) -> Result<Option<Change>, Fail> {
        if rows::any_pending(tx, task)? {
            return Ok(None);
        }
        Self::write_task(
            tx,
            task,
            |t| {
                t.running.then(|| TaskColumns {
                    attention_reason: Some(None),
                    status: (t.kind == TaskKind::Task).then_some(if t.merging {
                        Status::ReadyForMerge
                    } else {
                        Status::InProgress
                    }),
                    ..Default::default()
                })
            },
            cause,
        )
    }

    /// One of the board's own approvals as the board lists it (none for a tool prompt, or one whose input doesn't
    /// read).
    pub fn approval_of(row: &PromptRow) -> Option<Approval> {
        if row.kind == "tool" {
            return None;
        }
        // An input stored as it came can nest up to 1024 levels: read, converted and dropped on a stack grown for it.
        let depth = huntaway_store::json_text::depth_of_text(&row.input);
        huntaway_store::json_text::on_stack_for(depth, || {
            let input = parsed(&row.input);
            let v = json!({
                "request_id": row.id,
                "status": row.status.as_str(),
                "note": row.note,
                "task_id": row.task_id,
                "created_at": row.created_at,
                "kind": shown_kind(&row.kind, &input),
                "tool_name": row.tool_name,
                "input": input,
            });
            serde_json::from_value(v).ok()
        })
    }

    fn approval_changed(tx: &mut Tx<'_>, row: &PromptRow, open: bool) {
        if row.kind == "tool" {
            return;
        }
        let approval = if open {
            Self::approval_of(row)
                .and_then(|a| serde_json::to_value(a).ok())
                .unwrap_or(Value::Null)
        } else {
            Value::Null
        };
        tx.emit(
            "approval",
            [
                ("request_id".to_owned(), json!(row.id)),
                ("approval".to_owned(), approval),
            ],
        );
    }

    /// The thread's request rewritten from row `row` (settled with `resolution`), with `extra` card data. In the
    /// caller's transaction.
    fn rewrite(
        &self,
        tx: &mut Tx<'_>,
        row: &PromptRow,
        resolution: Option<RequestResolution>,
        extra: ThreadMetadata,
    ) -> Result<(), Fail> {
        let Some(found) = thread_store::request(tx, &row.task_id, &row.id).map_err(store_fail)?
        else {
            return Ok(());
        };
        let input = parsed(&row.input);
        let mut next = found.request;
        let permission = matches!(next, ThreadRequest::Permission(_));
        let metadata = request_metadata(&mut next);
        let mut m = metadata.take().unwrap_or_default();
        for (k, v) in metadata_of(row, permission, &input) {
            m.insert(k, v);
        }
        for (k, v) in extra {
            m.insert(k, v);
        }
        *metadata = Some(m);
        if let ThreadRequest::Permission(p) = &mut next {
            p.input = input;
        }
        if resolution.is_some() {
            next.set_resolution(resolution);
        }
        // As the TypeScript ignores it: the row is the truth.
        let _ = self
            .threads
            .append_in(tx, &row.task_id, vec![NewEvent::opened(next)]);
        Ok(())
    }

    // ---- waiting ----

    fn wait_on(&self, id: &str, task: &str, call: Option<&str>) -> (Arc<Notify>, Registered<'_>) {
        let notify = self.edit(|s| {
            let w = s.waiters.entry(id.to_owned()).or_insert_with(|| Waiter {
                task: task.to_owned(),
                call: call.map(str::to_owned),
                notify: Arc::new(Notify::new()),
                count: 0,
            });
            w.count += 1;
            w.notify.clone()
        });
        (
            notify,
            Registered {
                permissions: self,
                id: id.to_owned(),
            },
        )
    }

    /// Wakes whoever waits on `id` (they read the row again).
    fn wake(&self, id: &str) {
        let s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(w) = s.waiters.get(id) {
            w.notify.notify_waiters();
        }
    }

    /// Wakes whoever waits on a prompt of `task` (its rows may be gone with it).
    fn wake_task(&self, task: &str) {
        let s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        for w in s.waiters.values().filter(|w| w.task == task) {
            w.notify.notify_waiters();
        }
    }

    /// Waits for the user to decide prompt `id`: None if they allowed it, else why not.
    async fn decision(&self, id: &str, task: &str, call: Option<&str>) -> Option<String> {
        loop {
            // Registered (and enabled) before the row is read, so a decision can't slip in between.
            let (notify, _registered) = self.wait_on(id, task, call);
            let woken = notify.notified();
            tokio::pin!(woken);
            woken.as_mut().enable();
            match self.row(id) {
                // Gone with its thread (or the database failed: it isn't waited on for good).
                Ok(None) | Err(_) => return Some(EXPIRED.to_owned()),
                Ok(Some(r)) if r.status == PromptStatus::Allowed => return None,
                Ok(Some(r)) if r.status != PromptStatus::Pending => {
                    return Some(r.note.unwrap_or_else(|| DENIED.to_owned()));
                }
                Ok(Some(_)) => {}
            }
            woken.await;
        }
    }

    /// What the agent is told once the user allowed prompt `id`: its input as approved, and for a plan the mode it
    /// carries on in.
    fn allowed(&self, id: &str) -> Result<Decision, Fail> {
        let Some(row) = self.row(id)? else {
            return Ok(deny(EXPIRED));
        };
        let input = parsed(&row.input);
        if row.tool_name != EXIT_PLAN {
            return Ok(allow(input));
        }
        // Claude Code leaves plan mode for Ask: another mode it can switch to is set for the rest of the run.
        let mode = match self.task(&row.task_id)? {
            Some(t) => Some(self.mode_of(&t)?),
            None => None,
        };
        Ok(match mode {
            Some(m @ (PermissionMode::AcceptEdits | PermissionMode::Auto)) => Decision::Allow {
                updated_input: input,
                updated_permissions: Some(vec![SetMode {
                    r#type: "setMode",
                    mode: m,
                    destination: "session",
                }]),
            },
            _ => allow(input),
        })
    }

    // ---- raising ----

    /// When a prompt from `run` is denied unanswered: for a routine run in a thread the rules hold for, the profile's
    /// expiry.
    fn expiry(&self, task: &Task, run: &Run) -> Result<Option<String>, Fail> {
        let Some(held) = self.rules.for_task(Ruled::from(task))? else {
            return Ok(None);
        };
        let Some(n) = run.write_no.filter(|_| held.expiry_minutes > 0) else {
            return Ok(None);
        };
        let turn = self.readers.user_message(&task.id, n).map_err(store_fail)?;
        if turn.and_then(|t| t.routine) != Some(true) {
            return Ok(None);
        }
        let at = (self.clock)() + chrono::Duration::minutes(held.expiry_minutes as i64);
        Ok(Some(huntaway_store::columns::timestamp(at)))
    }

    /// The thread's state for linking a prompt to its call.
    fn translator_state(&self, task: &str) -> TranslatorState {
        let Ok(stored) = self.threads.stored(task) else {
            return TranslatorState::default();
        };
        if stored.entries.is_empty() && stored.requests.is_empty() {
            return TranslatorState::default();
        }
        let items: Vec<_> = stored.entries.iter().map(|e| e.item.clone()).collect();
        let metas: HashMap<String, _> = stored
            .entries
            .iter()
            .map(|e| (e.item.id().to_owned(), e.meta.clone()))
            .collect();
        state_from_items(&items, &stored.requests, |id| metas.get(id).cloned())
    }

    /// Why the call can't ask (any more): its agent gave up on it, or its run is no longer the one the board follows
    /// for the task.
    fn refused(&self, c: &rusqlite::Connection, r: &Raise<'_>) -> Result<Option<String>, Fail> {
        if self.given_up(&r.asker.call_id) {
            return Ok(Some(EXPIRED.to_owned()));
        }
        let run = &r.asker.run;
        let latest = huntaway_store::rows::run::latest(c, &r.task.id, None).map_err(store_fail)?;
        let followed = run.is_live() && latest.is_some_and(|l| l.id == run.id && l.is_live());
        Ok((!followed).then(|| "this call's run has ended on the board".to_owned()))
    }

    /// The prompt for the call, raised if it is new (its row, the thread's request and the task's attention in one
    /// transaction), or why it can't ask. That is looked at again in the transaction: the agent may have given up, or
    /// its run ended, while the prompt was made, and whoever expires its prompts then has found none.
    fn raise(&self, r: &Raise<'_>) -> Result<Result<String, String>, Fail> {
        if let Some(existing) = self
            .db
            .read(|c| rows::by_call(c, &r.asker.call_id, r.tool))
            .map_err(store_fail)?
        {
            return Ok(Ok(existing.id));
        }
        if let Some(why) = self.db.read(|c| self.refused(c, r))? {
            return Ok(Err(why));
        }
        let id = uuid::Uuid::new_v4().to_string();
        let expires = self.expiry(r.task, &r.asker.run)?;
        let state = self.translator_state(&r.task.id);
        let created = self.now();
        let request = request_for_prompt(
            &state,
            &Prompt {
                id: id.clone(),
                tool_name: r.tool.to_owned(),
                input: Some(r.input.clone()),
                tool_use_id: r.tool_use_id.map(str::to_owned),
                kind: Some(r.kind.as_str().to_owned()),
                created_at: Some(created.clone()),
                metadata: None,
            },
        )
        .request;
        let mut row = PromptRow {
            id: id.clone(),
            task_id: r.task.id.clone(),
            write_no: 0,
            tool_name: r.tool.to_owned(),
            input: stringify(r.input),
            status: PromptStatus::Pending,
            kind: r.kind.as_str().to_owned(),
            call_id: Some(r.asker.call_id.clone()),
            note: None,
            expires_at: expires,
            rule: r.rule.as_ref().map(|r| r.tool.clone()),
            created_at: created.clone(),
            run_id: Some(r.asker.run.id.clone()),
            control_id: r.asker.control_id.clone(),
            answered: false,
        };
        let made = self
            .db
            .tx(|tx| -> Result<Result<Option<Change>, String>, Fail> {
                if !huntaway_store::rows::thread::task_exists(tx, &r.task.id).map_err(store_fail)? {
                    return Err(Fail::Error(RpcError::not_found("task", &r.task.id)));
                }
                if let Some(why) = self.refused(tx, r)? {
                    return Ok(Err(why));
                }
                let (write_no, _) = self
                    .threads
                    .write_from_run(tx, &r.task.id, |n| {
                        let mut shown = request.clone().unwrap_or_else(|| {
                            ThreadRequest::Permission(
                                huntaway_protocol::thread::PermissionRequest {
                                    id: id.clone(),
                                    tool_call_id: None,
                                    parent_id: None,
                                    resolution: None,
                                    created_at: Some(created.clone()),
                                    metadata: None,
                                    r#type: Default::default(),
                                    name: r.tool.to_owned(),
                                    kind: huntaway_protocol::thread::ToolKind::Other,
                                    server: None,
                                    input: if r.input.is_null() {
                                        json!({})
                                    } else {
                                        r.input.clone()
                                    },
                                    title: None,
                                },
                            )
                        });
                        let permission = matches!(shown, ThreadRequest::Permission(_));
                        let numbered = PromptRow {
                            write_no: n,
                            ..row.clone()
                        };
                        let mut m = metadata_of(&numbered, permission, r.input);
                        m.insert("tool_use_id".into(), json!(r.tool_use_id));
                        if let Some(c) = r.codex {
                            m.insert("codex".into(), c.clone());
                        }
                        if r.acp {
                            m.insert("agent".into(), json!("acp"));
                        }
                        *request_metadata(&mut shown) = Some(m);
                        AgentWrite {
                            events: vec![NewEvent::opened(shown)],
                            metas: ItemMetas::new(),
                        }
                    })
                    .map_err(thread_fail)?;
                row.write_no = write_no;
                rows::insert(tx, &row).map_err(store_fail)?;
                if let Some(rule) = &r.rule {
                    self.rules.record_in(
                        tx,
                        &Entry {
                            task: Ruled::from(r.task),
                            tool: &r.logged,
                            input: r.input,
                            rule: &rule.tool,
                            decision: RuleDecision::Ask,
                            result: Recorded::Asked {
                                request: id.clone(),
                            },
                        },
                    )?;
                }
                Self::approval_changed(tx, &row, true);
                let attention = r.attention.clone();
                Self::write_task(
                    tx,
                    &r.task.id,
                    |t| {
                        Some(TaskColumns {
                            attention_reason: Some(Some(attention)),
                            status: (t.kind == TaskKind::Task).then_some(Status::NeedsAttention),
                            ..Default::default()
                        })
                    },
                    Actor::Board,
                )
                .map(Ok)
            });
        match made {
            Ok(Ok(change)) => {
                self.offer([change]);
                Ok(Ok(id))
            }
            Ok(Err(why)) => Ok(Err(why)),
            // Gone with its thread.
            Err(Fail::Error(RpcError::NotFound { .. })) => Ok(Err(EXPIRED.to_owned())),
            Err(e) => Err(e),
        }
    }

    /// Raises the prompt and waits for the user.
    async fn ask_user(&self, r: Raise<'_>) -> Result<(Decision, Option<String>), Fail> {
        let id = match self.raise(&r)? {
            Ok(id) => id,
            Err(why) => return Ok((deny(why), None)),
        };
        let why = self.decision(&id, &r.task.id, Some(&r.asker.call_id)).await;
        let d = match why {
            None => self.allowed(&id)?,
            Some(why) => deny(why),
        };
        Ok((d, Some(id)))
    }

    // ---- deciding ----

    async fn decide(&self, asker: &Asker, u: &ToolUse) -> Result<(Decision, Option<String>), Fail> {
        let Some(task) = self.task(&asker.run.task_id)? else {
            return Ok((deny(EXPIRED), None));
        };
        let input = &u.input;
        let tool = u.tool_name.as_str();
        let question = is_question(tool);
        let mode = self.mode_of(&task)?;
        // The user's approval rules come first, whatever the mode.
        let rule = self.rules.decide(Ruled::from(&task), tool, mode)?;
        match rule.as_ref().map(|r| r.decision) {
            Some(RuleDecision::Never) => {
                let r = rule.as_ref().expect("a rule");
                self.rules.record(&Entry {
                    task: Ruled::from(&task),
                    tool,
                    input,
                    rule: &r.tool,
                    decision: RuleDecision::Never,
                    result: Recorded::Decided {
                        outcome: "blocked",
                        by: "rule",
                    },
                })?;
                return Ok((deny(blocked_reason(&r.tool)), None));
            }
            Some(RuleDecision::Allow) => return Ok((allow(input.clone()), None)),
            Some(RuleDecision::Ask) => {
                // Don't ask never asks: it's denied, as anything it would have asked is.
                if mode == PermissionMode::DontAsk {
                    let r = rule.as_ref().expect("a rule");
                    self.rules.record(&Entry {
                        task: Ruled::from(&task),
                        tool,
                        input,
                        rule: &r.tool,
                        decision: RuleDecision::Ask,
                        result: Recorded::Decided {
                            outcome: "denied",
                            by: "mode",
                        },
                    })?;
                    return Ok((deny(DONT_ASK_DENIAL), None));
                }
            }
            None => {
                // A labelled task's agent writes its documents in its own folder; an ACP run's pre-approved MCP tools run
                // unasked.
                if !question
                    && (u.pre_approved
                        || task.auto_allow.iter().any(|t| t == tool)
                        || writes_own_folder(&self.data, &task, tool, input))
                {
                    return Ok((allow(input.clone()), None));
                }
                // The run was started under an older mode; honour the one selected now.
                match decision_in(mode) {
                    Some(true) if !question => return Ok((allow(input.clone()), None)),
                    Some(false) => return Ok((deny(DONT_ASK_DENIAL), None)),
                    _ => {}
                }
            }
        }
        let ask_rule = rule.filter(|r| r.decision == RuleDecision::Ask);
        self.ask_user(Raise {
            asker,
            task: &task,
            kind: PromptKind::Tool,
            tool,
            input,
            tool_use_id: u.tool_use_id.as_deref(),
            attention: reason(tool, input),
            rule: ask_rule,
            logged: tool.to_owned(),
            codex: u.codex.as_ref(),
            acp: u.acp,
        })
        .await
    }

    /// An agent wants to use a tool: decided by the rules, the thread's list and folder, its mode, or the user.
    pub async fn ask(&self, asker: &Asker, u: &ToolUse) -> Result<Decision, Fail> {
        Ok(self.decide(asker, u).await?.0)
    }

    /// An approval rule asks about tool call `name`, or (`rule` None) it asks itself: Don't ask denies it, else the
    /// user decides.
    pub async fn ask_rule(
        &self,
        asker: &Asker,
        name: &str,
        input: &Value,
        rule: Option<&Rule>,
    ) -> Result<Decision, Fail> {
        let Some(task) = self.task(&asker.run.task_id)? else {
            return Ok(deny(EXPIRED));
        };
        if self.mode_of(&task)? != PermissionMode::DontAsk {
            return Ok(self
                .ask_user(Raise {
                    asker,
                    task: &task,
                    kind: PromptKind::Tool,
                    tool: name,
                    input,
                    tool_use_id: None,
                    attention: reason(name, input),
                    rule: rule.cloned(),
                    logged: name.to_owned(),
                    codex: None,
                    acp: false,
                })
                .await?
                .0);
        }
        if let Some(r) = rule {
            self.rules.record(&Entry {
                task: Ruled::from(&task),
                tool: name,
                input,
                rule: &r.tool,
                decision: RuleDecision::Ask,
                result: Recorded::Decided {
                    outcome: "denied",
                    by: "mode",
                },
            })?;
        }
        Ok(deny(DONT_ASK_DENIAL))
    }

    /// One of the board's own approvals (a project change, a deletion, an automation or workflow): only the user
    /// decides, whatever the mode. The input they approved (the first asked for this call, if it is retried), or why
    /// not.
    pub async fn approve(
        &self,
        asker: &Asker,
        kind: PromptKind,
        tool: &str,
        input: &Value,
    ) -> Result<Result<Value, String>, Fail> {
        let Some(task) = self.task(&asker.run.task_id)? else {
            return Ok(Err(EXPIRED.to_owned()));
        };
        // An ask rule on the tool doesn't ask again: this request is its asking, and goes in the action log.
        let rule = match self.rules.for_task(Ruled::from(&task))? {
            Some(held) if ASKS_ITSELF.contains(&tool) => board_rule(&held, tool)
                .map(|(_, r)| r)
                .filter(|r| r.decision == RuleDecision::Ask),
            _ => None,
        };
        let (decision, id) = self
            .ask_user(Raise {
                asker,
                task: &task,
                kind,
                tool,
                input,
                tool_use_id: None,
                attention: approval_question(kind, tool, input).to_owned(),
                rule,
                logged: format!("mcp__{BOARD_SERVER}__{tool}"),
                codex: None,
                acp: false,
            })
            .await?;
        if let Decision::Deny { message } = decision {
            return Ok(Err(message));
        }
        Ok(match id.map(|id| self.row(&id)).transpose()?.flatten() {
            Some(row) => Ok(parsed(&row.input)),
            None => Err(EXPIRED.to_owned()),
        })
    }

    /// What board approval call `call` asked the user to approve, if it asked (a retried call carries on with it).
    pub fn asked(&self, call: &str) -> Result<Option<Value>, Fail> {
        Ok(self
            .db
            .read(|c| rows::asked(c, call))
            .map_err(store_fail)?
            .map(|r| parsed(&r.input)))
    }

    // ---- settling ----

    /// Expires pending prompt `row` with `note`; whether it was still pending.
    fn expire_one(
        &self,
        row: &PromptRow,
        note: &str,
        by: &str,
        shown_note: bool,
    ) -> Result<bool, Fail> {
        let taken = self.db.tx(|tx| -> Result<bool, Fail> {
            if !rows::settle(
                tx,
                &row.id,
                PromptStatus::Pending,
                PromptStatus::Expired,
                Some(note),
                &row.input,
            )
            .map_err(store_fail)?
            {
                return Ok(false);
            }
            let now = PromptRow {
                status: PromptStatus::Expired,
                note: shown_note.then(|| note.to_owned()),
                ..row.clone()
            };
            self.rewrite(
                tx,
                &now,
                Some(resolution(RequestResolutionOutcome::Cancel, Some(note))),
                ThreadMetadata::new(),
            )?;
            Self::approval_changed(tx, &now, false);
            Ok(true)
        })?;
        if !taken {
            return Ok(false);
        }
        if row.rule.is_some() {
            self.rules.settle(&row.id, "expired", by, None)?;
        }
        self.wake(&row.id);
        Ok(true)
    }

    /// Expires the pending prompts of `scope`, unanswered ("Request expired").
    pub fn expire_for(&self, scope: &ExpireScope) -> Result<(), Fail> {
        // In the writer's turn: a prompt being raised is there by then, or finds what ended it ([`Self::raise`]).
        let found = self
            .db
            .tx(|tx| rows::pending_in(tx, scope))
            .map_err(store_fail)?;
        for row in &found {
            self.expire_one(row, EXPIRED, "ended", false)?;
        }
        if let ExpireScope::Call(_) = scope {
            let mut seen = HashSet::new();
            for task in found.iter().map(|r| &r.task_id).filter(|t| seen.insert(*t)) {
                let made = self
                    .db
                    .tx(|tx| Self::back_to_work(tx, task, Actor::Board))?;
                self.offer([made]);
            }
        }
        // A thread being deleted takes its rows with it: whoever waits finds them gone.
        if let ExpireScope::Task(task) = scope {
            self.wake_task(task);
        }
        Ok(())
    }

    /// Denies the routine runs' prompts nobody answered by `at` (the sweeper's pass); how many.
    pub fn sweep(&self, at: &str) -> Result<usize, Fail> {
        let mut denied = 0;
        for row in self.db.read(|c| rows::due(c, at)).map_err(store_fail)? {
            if !self.expire_one(&row, EXPIRED_UNANSWERED, "expiry", true)? {
                continue;
            }
            denied += 1;
            let made = self
                .db
                .tx(|tx| Self::back_to_work(tx, &row.task_id, Actor::Board))?;
            self.offer([made]);
        }
        Ok(denied)
    }

    /// The user's (or `by`'s) answer. The first wins; allow-always adds the tool to the thread's list; a plan's
    /// approval changes the thread's mode; a question or plan whose run ended is answered as the user's message,
    /// unless the conversation moved on. `by` is an `AnsweredBy` (`user`, `push`, `mode`…).
    pub fn answer<'a>(
        &'a self,
        id: &'a str,
        a: &'a PermissionAnswer,
        by: &'a str,
    ) -> crate::output::BoxFuture<'a, Result<&'static str, AnswerError>> {
        Box::pin(self.answer_now(id, a, by))
    }

    async fn answer_now(
        &self,
        id: &str,
        a: &PermissionAnswer,
        by: &str,
    ) -> Result<&'static str, AnswerError> {
        let Some(row) = self.row(id)? else {
            return Err(AnswerError::NotFound(id.to_owned()));
        };
        let question = is_question(&row.tool_name);
        let plan = row.tool_name == EXIT_PLAN && row.kind == "tool";
        let allow_it = a.decision != PermissionDecision::Deny;
        // Each approval of the board's own and each question is answered on its own; what a rule asks is asked each
        // time.
        let always = a.decision == PermissionDecision::AllowAlways
            && row.kind == "tool"
            && !only_the_user(&row.tool_name, row.rule.as_deref());
        // A question or plan the agent's run ended on can still be answered, by message.
        let late = row.status == PromptStatus::Expired && (question || plan);
        if row.status != PromptStatus::Pending && !late {
            return Err(AnswerError::NotPending(id.to_owned()));
        }
        if late
            && self
                .readers
                .moved_on(&row.task_id, row.write_no)
                .map_err(store_fail)?
        {
            return Err(AnswerError::MovedOn(id.to_owned()));
        }
        let picked = match (plan && allow_it, &a.mode) {
            (true, Some(Some(m))) => Some(*m),
            _ => None,
        };
        if picked == Some(PermissionMode::Plan) {
            return Err(invalid(
                "mode",
                "mode must be one of the permission modes other than plan",
            ));
        }
        let mut input = parsed(&row.input);
        let mut answers: Option<Vec<Vec<String>>> = None;
        if question
            && allow_it
            && let Some(Some(given)) = &a.answers
        {
            let checked = check_answers(&input, given).map_err(|r| invalid("answers", r))?;
            let mut next = object(&input).cloned().unwrap_or_default();
            next.insert(
                "answers".into(),
                Value::Object(tool_answers(&row.tool_name, &input, &checked)),
            );
            input = Value::Object(next);
            answers = Some(checked);
        }
        let mut edited = false;
        // A tool call allowed as the user edited it (a draft mail): Claude runs it with that input; Codex's approval
        // has none.
        let given = match &a.input {
            Some(Some(m)) => Some(Value::Object(m.clone().into_iter().collect())),
            _ => None,
        };
        let codex = given.is_some()
            && self
                .db
                .read(|c| thread_store::request(c, &row.task_id, &row.id))
                .map_err(store_fail)?
                .is_some_and(|s| {
                    request_metadata_ref(&s.request).is_some_and(|m| m.contains_key("codex"))
                });
        if given.is_some() && (!allow_it || row.kind != "tool" || question || plan || codex) {
            return Err(invalid("input", EDIT_REFUSED));
        }
        let edited_to = given.filter(|g| stringify(g) != stringify(&input));
        if let Some(e) = &edited_to {
            input = e.clone();
        }
        if allow_it
            && row.kind == "automation"
            && let Some(Some(auto)) = &a.automation
        {
            let model = auto.model.as_ref().map(|m| m.as_deref());
            let effort = auto.effort.as_ref().map(|e| e.as_deref());
            match with_model_effort(&input, model, effort) {
                Err(why) => return Err(invalid("automation", why)),
                Ok(Some(made)) => {
                    input = made;
                    edited = true;
                }
                Ok(None) => {}
            }
        }
        let fb = a
            .feedback
            .clone()
            .flatten()
            .map(|f| f.trim().to_owned())
            .unwrap_or_default();
        let feedback = (plan && !allow_it && !fb.is_empty()).then_some(fb);
        let note = match &a.message {
            Some(Some(m)) => Some(m.clone()),
            _ if feedback.is_some() || (plan && !allow_it) => Some(
                huntaway_prompts::texts::common::keep_planning_note(feedback.as_deref()),
            ),
            _ => None,
        };
        let status = if allow_it {
            PromptStatus::Allowed
        } else {
            PromptStatus::Denied
        };
        let settled = PromptRow {
            status,
            note: note.clone(),
            input: stringify(&input),
            ..row.clone()
        };
        let cause = if by == "user" {
            Actor::User
        } else {
            Actor::Board
        };
        let mut extra = ThreadMetadata::new();
        if let Some(list) = &answers {
            extra.insert("answers".into(), json!(shown_answers(&input, list)));
        }
        if let Some(f) = &feedback {
            extra.insert("feedback".into(), json!(f));
        }
        if let Some(m) = picked {
            extra.insert("mode".into(), json!(m));
        }
        if late {
            extra.insert("late".into(), json!(true));
        }
        if edited_to.is_some() {
            extra.insert("edited".into(), json!(true));
        }
        // The thread's request settled as the row now is, in the caller's transaction.
        let shown = |tx: &mut Tx<'_>| -> Result<(), Fail> {
            let stored = thread_store::request(tx, &row.task_id, &row.id).map_err(store_fail)?;
            let qs: Vec<String> = match stored.map(|s| s.request) {
                Some(ThreadRequest::Question(q)) => q.questions.into_iter().map(|q| q.id).collect(),
                _ => vec![],
            };
            let res = if let Some(list) = &answers {
                RequestResolution {
                    outcome: RequestResolutionOutcome::Answer,
                    always: None,
                    message: None,
                    permission_mode: None,
                    answers: Some(
                        list.iter()
                            .enumerate()
                            .map(|(i, l)| {
                                (
                                    qs.get(i).cloned().unwrap_or_else(|| i.to_string()),
                                    l.clone(),
                                )
                            })
                            .collect(),
                    ),
                }
            } else if allow_it {
                RequestResolution {
                    always: always.then_some(true),
                    ..resolution(RequestResolutionOutcome::Allow, None)
                }
            } else {
                resolution(RequestResolutionOutcome::Deny, note.as_deref())
            };
            let mut more = extra.clone();
            if edited {
                more.insert("input".into(), input.clone());
            }
            self.rewrite(tx, &settled, Some(res), more)?;
            Self::approval_changed(tx, &settled, false);
            Ok(())
        };

        struct Done {
            made: Vec<Option<Change>>,
            mode_changed: bool,
            before: Option<Task>,
        }
        let done = self.db.tx(|tx| -> Result<Done, AnswerError> {
            // In one statement, so of two answers at once only one is taken.
            if !rows::settle(tx, id, row.status, status, note.as_deref(), &settled.input)
                .map_err(store_fail)?
            {
                return Err(AnswerError::NotPending(id.to_owned()));
            }
            let task = tasks::get(tx, &row.task_id)?;
            // Approving a plan ends plan mode for this thread, otherwise the next run would plan again.
            let mode = match &task {
                Some(t) if allow_it && plan => {
                    mode_after_plan(t.permission_mode, Self::inherited_in(tx, t)?, picked)
                }
                _ => None,
            };
            let mut made = vec![];
            if let Some(m) = mode {
                made.push(Self::write_task(
                    tx,
                    &row.task_id,
                    |_| {
                        Some(TaskColumns {
                            permission_mode: Some(m),
                            ..Default::default()
                        })
                    },
                    cause.clone(),
                )?);
            }
            if always {
                made.push(Self::write_task(
                    tx,
                    &row.task_id,
                    |t| {
                        (!t.auto_allow.contains(&row.tool_name)).then(|| TaskColumns {
                            auto_allow: Some(
                                t.auto_allow
                                    .iter()
                                    .cloned()
                                    .chain([row.tool_name.clone()])
                                    .collect(),
                            ),
                            ..Default::default()
                        })
                    },
                    cause.clone(),
                )?);
            }
            if !late {
                shown(tx)?;
                made.push(Self::back_to_work(tx, &row.task_id, cause.clone())?);
            }
            Ok(Done {
                made,
                mode_changed: mode.is_some(),
                before: task,
            })
        })?;
        self.offer(done.made);
        // The action log says what was sent, as edited.
        if row.rule.is_some() {
            self.rules
                .settle(id, status.as_str(), by, edited_to.as_ref())?;
        }
        self.wake(id);
        if done.mode_changed {
            self.apply_mode(&row.task_id).await?;
        }
        if !late {
            return Ok(status.as_str());
        }

        // Its run is over: what the user answered goes to the agent as their message.
        let text = if question {
            match (&answers, allow_it) {
                (Some(list), true) => Some(late_answers(&parsed(&row.input), list)),
                _ => None,
            }
        } else if allow_it {
            Some(huntaway_prompts::texts::common::PLAN_APPROVED_LATE.to_owned())
        } else {
            Some(huntaway_prompts::texts::common::keep_planning_late(
                feedback.as_deref(),
            ))
        };
        if let Some(text) = text
            && let Err(e) = self.link().send(&row.task_id, &text, false).await
        {
            // Answerable again, as it was.
            let made = self.db.tx(|tx| -> Result<Option<Change>, Fail> {
                rows::settle(tx, id, status, PromptStatus::Expired, None, &row.input)
                    .map_err(store_fail)?;
                if done.mode_changed
                    && let Some(before) = &done.before
                {
                    let was = before.permission_mode;
                    return Self::write_task(
                        tx,
                        &row.task_id,
                        |_| {
                            Some(TaskColumns {
                                permission_mode: Some(was),
                                ..Default::default()
                            })
                        },
                        cause.clone(),
                    );
                }
                Ok(None)
            })?;
            self.offer([made]);
            return Err(AnswerError::Fail(e));
        }
        self.db.tx(|tx| shown(tx))?;
        Ok(status.as_str())
    }

    /// The user sent the thread a message instead of answering: its prompts still open are skipped, denied with
    /// `SKIPPED` so that the agent reads the message next, but not its questions and plans. How many it skipped.
    pub fn skip_for(&self, task: &str) -> Result<usize, Fail> {
        let mut skipped = 0;
        let open = self
            .db
            .read(|c| rows::pending(c, Some(task), None))
            .map_err(store_fail)?;
        for row in open
            .iter()
            .filter(|r| skipped_by_message(&r.kind, &r.tool_name))
        {
            let taken = self.db.tx(|tx| -> Result<bool, Fail> {
                // In one statement, so an answer given at the same moment either comes first or finds it settled.
                if !rows::settle(
                    tx,
                    &row.id,
                    PromptStatus::Pending,
                    PromptStatus::Skipped,
                    Some(SKIPPED),
                    &row.input,
                )
                .map_err(store_fail)?
                {
                    return Ok(false);
                }
                let now = PromptRow {
                    status: PromptStatus::Skipped,
                    note: Some(SKIPPED.to_owned()),
                    ..row.clone()
                };
                self.rewrite(
                    tx,
                    &now,
                    Some(resolution(RequestResolutionOutcome::Deny, Some(SKIPPED))),
                    ThreadMetadata::new(),
                )?;
                Self::approval_changed(tx, &now, false);
                Ok(true)
            })?;
            if !taken {
                continue;
            }
            skipped += 1;
            if row.rule.is_some() {
                self.rules.settle(&row.id, "skipped", "message", None)?;
            }
            self.wake(&row.id);
        }
        if skipped > 0 {
            let made = self.db.tx(|tx| Self::back_to_work(tx, task, Actor::User))?;
            self.offer([made]);
        }
        Ok(skipped)
    }

    /// Prompts waiting for an answer, oldest first: all, a task's, or a profile's.
    pub fn pending(
        &self,
        task: Option<&str>,
        profile: Option<&str>,
    ) -> Result<Vec<PendingPermission>, Fail> {
        Ok(self
            .db
            .read(|c| rows::pending(c, task, profile))
            .map_err(store_fail)?
            .into_iter()
            .map(|r| PendingPermission {
                input: parsed(&r.input),
                id: r.id,
                task_id: r.task_id,
                tool_name: r.tool_name,
                created_at: r.created_at,
                expires_at: r.expires_at,
                rule: r.rule,
            })
            .collect())
    }

    /// The board's own approvals waiting for the user, oldest first.
    pub fn approvals(&self) -> Result<Vec<Approval>, Fail> {
        Ok(self
            .db
            .read(rows::approvals)
            .map_err(store_fail)?
            .iter()
            .filter_map(Self::approval_of)
            .collect())
    }

    /// The thread's mode changed: Bypass allows, Don't ask denies, what it is waiting on (not questions or what a rule
    /// asked, for Bypass).
    pub async fn apply_mode(&self, task: &str) -> Result<(), Fail> {
        let Some(t) = self.task(task)? else {
            return Ok(());
        };
        let Some(allow_it) = decision_in(self.mode_of(&t)?) else {
            return Ok(());
        };
        let open = self
            .db
            .read(|c| rows::pending(c, Some(task), None))
            .map_err(store_fail)?;
        for r in open
            .iter()
            .filter(|r| r.kind == "tool")
            .filter(|r| !(allow_it && only_the_user(&r.tool_name, r.rule.as_deref())))
        {
            let a = PermissionAnswer {
                decision: if allow_it {
                    PermissionDecision::Allow
                } else {
                    PermissionDecision::Deny
                },
                message: (!allow_it).then(|| Some(DONT_ASK_DENIAL.to_owned())),
                answers: None,
                mode: None,
                feedback: None,
                input: None,
                automation: None,
            };
            // Another client may have answered it in the meantime.
            let _ = self.answer(&r.id, &a, "mode").await;
        }
        Ok(())
    }

    // ---- Claude's can_use_tool, on the run's files ----

    /// Whether the agent gave up on call `call`.
    fn given_up(&self, call: &str) -> bool {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .cancelled
            .contains(call)
    }

    /// `run`'s control request `request_id` is being asked here from now on, so that its cancellation finds it: None
    /// if another delivery of it is (that one answers). Taken before its answering is put in the background.
    fn take(self: &Arc<Self>, run: &Run, request_id: &str) -> Option<Asking> {
        let call = prompt_call_id(&run.id, request_id);
        self.edit(|s| s.inflight.insert(call.clone()))
            .then(|| Asking {
                permissions: self.clone(),
                call,
            })
    }

    /// Asks prompt `u` of `run`'s control request `request_id` and answers it on the run's input, unless it was given
    /// up on.
    async fn answer_control(
        &self,
        asking: Asking,
        run: &Run,
        request_id: &str,
        u: &ToolUse,
    ) -> Result<(), Fail> {
        let call = asking.call.clone();
        let before = self
            .db
            .read(|c| rows::by_call(c, &call, &u.tool_name))
            .map_err(store_fail)?;
        // Answered before: not again.
        if before.is_some_and(|b| b.answered) {
            return Ok(());
        }
        let asker = Asker {
            run: run.clone(),
            call_id: call.clone(),
            control_id: Some(request_id.to_owned()),
        };
        let (decision, id) = self.decide(&asker, u).await?;
        if self.given_up(&call) {
            return Ok(());
        }
        // Codex's request is answered as Codex takes it (R6.1), Claude's with a control response.
        let link = self.link();
        let sent = match &u.codex {
            None => {
                link.respond(
                    run,
                    json!({ "subtype": "success", "request_id": request_id, "response": decision.json() }),
                )
                .await
            }
            Some(ask) => link.respond_codex(run, ask, &decision).await,
        };
        if sent && let Some(id) = id {
            self.db
                .tx(|tx| rows::mark_answered(tx, &id))
                .map_err(store_fail)?;
        }
        Ok(())
    }

    /// A `can_use_tool` control request on `run`'s output (`{type: "control_request", request_id, request: {subtype:
    /// "can_use_tool", tool_name, input, tool_use_id}}`): asked, and answered on its input once decided. What it gives
    /// waits for the user: [`Permissions::spawn_control`] runs it in the background. The request can be cancelled
    /// ([`Permissions::on_cancel`]) once this returns, before that has begun. Safe to read again: a second delivery
    /// while the first is asked does nothing, and one after it was answered isn't answered again.
    pub fn on_control(
        self: &Arc<Self>,
        run: &Run,
        line: &Value,
    ) -> impl Future<Output = Result<(), Fail>> + Send + use<> {
        let request = &line["request"];
        let asked = (request["subtype"] == "can_use_tool")
            .then(|| {
                let request_id = line["request_id"].as_str()?;
                let u = ToolUse {
                    tool_use_id: request["tool_use_id"].as_str().map(str::to_owned),
                    ..ToolUse::new(
                        request["tool_name"].as_str()?,
                        request.get("input").cloned().unwrap_or(Value::Null),
                    )
                };
                Some((self.take(run, request_id)?, request_id.to_owned(), u))
            })
            .flatten();
        let (me, run) = (self.clone(), run.clone());
        async move {
            match asked {
                Some((asking, request_id, u)) => {
                    me.answer_control(asking, &run, &request_id, &u).await
                }
                None => Ok(()),
            }
        }
    }

    /// [`Permissions::on_control`] in the background.
    pub fn spawn_control(self: &Arc<Self>, run: Run, line: Value) {
        let asked = self.on_control(&run, &line);
        tokio::spawn(async move {
            if let Err(e) = asked.await {
                tracing::error!(
                    module = "permissions",
                    "run={} a permission prompt failed: {e:?}",
                    run.id
                );
            }
        });
    }

    /// A Codex approval or question on `run`'s output (R6.1), as `on_control`: `u` is request `request`'s prompt with
    /// `codex` set. An ACP run's call of an MCP tool its launch pre-approved (`acp.json`'s `approved_mcp`, HE-147) is
    /// allowed unasked, if the agent itself named the server.
    pub fn on_codex(
        self: &Arc<Self>,
        run: &Run,
        request: &CodexRequest,
        mut u: ToolUse,
    ) -> impl Future<Output = Result<(), Fail>> + Send + use<> {
        let id = request_id(&request.id);
        let asking = self.take(run, &id);
        let (me, run, request) = (self.clone(), run.clone(), request.clone());
        async move {
            let Some(asking) = asking else {
                return Ok(());
            };
            let link = me.link();
            u.acp = link.is_acp(&run);
            let p = &request.params;
            u.pre_approved = u.acp
                && request.method == "acp/requestPermission"
                && field(p, "server_named") == &Value::Bool(true)
                && link.acp_spec(&run).is_some_and(|spec| {
                    is_approved_mcp(
                        spec.approved_mcp.as_ref(),
                        str_field(p, "server"),
                        str_field(p, "server_tool"),
                    )
                });
            me.answer_control(asking, &run, &id, &u).await
        }
    }

    /// The agent no longer wants control request `request_id` answered: its prompt expires, and it isn't answered.
    pub fn on_cancel(&self, run: &Run, request_id: &str) -> Result<(), Fail> {
        let call = prompt_call_id(&run.id, request_id);
        // Unless it's been answered already.
        let asking = self.edit(|s| {
            let asking = s.inflight.contains(&call);
            if asking {
                s.cancelled.insert(call.clone());
            }
            asking
        });
        if !asking {
            return Ok(());
        }
        self.expire_for(&ExpireScope::Call(call))
    }

    /// The agent gave up on the board's tool call `call`, which is still running: the prompt it raised expires, and it
    /// raises none from now on, until [`Permissions::call_ended`].
    pub fn give_up(&self, call: &str) -> Result<(), Fail> {
        self.edit(|s| s.cancelled.insert(call.to_owned()));
        self.expire_for(&ExpireScope::Call(call.to_owned()))
    }

    /// The call given up on is over.
    pub fn call_ended(&self, call: &str) {
        self.edit(|s| s.cancelled.remove(call));
    }

    /// For Recovery, before runs are re-attached: expires the prompts whose run had already exited (or is gone).
    pub fn expire_orphans(&self) -> Result<(), Fail> {
        for row in self.db.read(rows::orphans).map_err(store_fail)? {
            self.expire_one(&row, EXPIRED, "ended", false)?;
        }
        Ok(())
    }

    /// A run re-attached after a restart: its `can_use_tool` prompts whose answer isn't on its input are waited on
    /// again in the background, and answered there once decided.
    pub fn resume(self: &Arc<Self>, run: &Run) -> Result<(), Fail> {
        for row in self
            .db
            .read(|c| rows::unanswered(c, &run.id))
            .map_err(store_fail)?
        {
            let Some(control) = row.control_id.clone() else {
                continue;
            };
            let Some(asking) = self.take(run, &control) else {
                continue;
            };
            tracing::info!(
                module = "permissions",
                "run={} waiting again on permission prompt {control}",
                run.id
            );
            // The thread's request names the call it is for.
            let stored = self
                .db
                .read(|c| thread_store::request(c, &row.task_id, &row.id))
                .map_err(store_fail)?;
            let meta = stored
                .as_ref()
                .and_then(|s| request_metadata_ref(&s.request));
            let tool_use = meta
                .and_then(|m| m.get("tool_use_id"))
                .and_then(Value::as_str)
                .map(str::to_owned);
            // A Codex request's, to answer it as Codex takes it.
            let codex = meta.and_then(|m| m.get("codex")).filter(|c| {
                c.get("method").is_some_and(Value::is_string)
                    && c.get("id").is_some_and(|i| i.is_string() || i.is_number())
            });
            let u = ToolUse {
                tool_name: row.tool_name.clone(),
                input: parsed(&row.input),
                tool_use_id: tool_use,
                codex: codex.cloned(),
                acp: false,
                pre_approved: false,
            };
            let me = self.clone();
            let run = run.clone();
            tokio::spawn(async move {
                if let Err(e) = me.answer_control(asking, &run, &control, &u).await {
                    tracing::error!(
                        module = "permissions",
                        "run={} a permission prompt failed: {e:?}",
                        run.id
                    );
                }
            });
        }
        Ok(())
    }

    /// `run` ended: what it asked and nobody answered expires: the thread's prompts when no later run has started
    /// (`idle`), else the run's own.
    pub fn ended(&self, run: &Run, idle: bool) -> Result<(), Fail> {
        self.expire_for(&if idle {
            ExpireScope::Task(run.task_id.clone())
        } else {
            ExpireScope::Run(run.id.clone())
        })
    }

    /// The sweeper: denies routine runs' prompts as they expire, at once (for those that expired while the board was
    /// down), then every 15 s, while `self` lives.
    pub fn spawn_sweeper(self: &Arc<Self>) -> tokio::task::JoinHandle<()> {
        let weak = Arc::downgrade(self);
        tokio::spawn(async move {
            let mut every = tokio::time::interval(SWEEP_EVERY);
            loop {
                every.tick().await;
                let Some(me) = weak.upgrade() else { return };
                if let Err(e) = me.sweep(&me.now()) {
                    tracing::warn!(module = "permissions", "expiring prompts failed: {e:?}");
                }
            }
        })
    }

    /// A deleted project's approvals expire (`Approvals.projectsDeleted`): what they would change is gone. The agents
    /// that asked, of other projects' threads too, are told so.
    pub fn spawn_projects_deleted(
        self: &Arc<Self>,
        events: &huntaway_platform::events::Events,
    ) -> tokio::task::JoinHandle<()> {
        let weak = Arc::downgrade(self);
        let mut watch = events.watch(None);
        tokio::spawn(async move {
            while let Some(e) = watch.live.recv().await {
                let Some(id) = e.0.get("id").and_then(Value::as_str) else {
                    continue;
                };
                if e.kind() != "project_deleted" {
                    continue;
                }
                let Some(me) = weak.upgrade() else { return };
                if let Err(e) = me.expire_for(&ExpireScope::Project(id.to_owned())) {
                    tracing::error!(
                        module = "permissions",
                        "project={id} expiring its approvals failed: {e:?}"
                    );
                }
            }
        })
    }

    // ---- for tests ----

    /// Waits until `can_use_tool` call `call` is no longer being asked here (answered, or given up on).
    pub async fn settled(&self, call: &str) {
        let mut rx = self.changed.subscribe();
        loop {
            if !self
                .state
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .inflight
                .contains(call)
            {
                return;
            }
            if rx.changed().await.is_err() {
                return;
            }
        }
    }

    /// Waits until the prompt call `call` raised is being waited on, and gives its id.
    pub async fn asking(&self, call: &str) -> String {
        let mut rx = self.changed.subscribe();
        loop {
            let found = self
                .state
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .waiters
                .iter()
                .find(|(_, w)| w.call.as_deref() == Some(call))
                .map(|(id, _)| id.clone());
            if let Some(id) = found {
                return id;
            }
            if rx.changed().await.is_err() {
                std::future::pending::<()>().await;
            }
        }
    }
}

/// How often the sweeper looks for prompts that have expired.
pub const SWEEP_EVERY: std::time::Duration = std::time::Duration::from_secs(15);

fn resolution(outcome: RequestResolutionOutcome, message: Option<&str>) -> RequestResolution {
    RequestResolution {
        outcome,
        always: None,
        message: message.map(str::to_owned),
        permission_mode: None,
        answers: None,
    }
}

/// A request's metadata, to change.
fn request_metadata(r: &mut ThreadRequest) -> &mut Option<ThreadMetadata> {
    match r {
        ThreadRequest::Permission(p) => &mut p.metadata,
        ThreadRequest::Question(q) => &mut q.metadata,
        ThreadRequest::Plan(p) => &mut p.metadata,
    }
}

fn request_metadata_ref(r: &ThreadRequest) -> Option<&ThreadMetadata> {
    match r {
        ThreadRequest::Permission(p) => p.metadata.as_ref(),
        ThreadRequest::Question(q) => q.metadata.as_ref(),
        ThreadRequest::Plan(p) => p.metadata.as_ref(),
    }
}
