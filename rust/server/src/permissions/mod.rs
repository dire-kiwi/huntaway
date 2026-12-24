//! What an agent asks before it does it, and the answers (docs/plan/06-agents.md): by the thread's permission mode, the
//! user's approval rules, or the user.

pub mod prompts;
pub mod questions;
pub mod repo;
pub mod requests;

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use rusqlite::Connection;
use serde_json::{Value, json};

use self::prompts::*;
use self::repo::{Row, Scope};
use crate::agents::approvals::{self, Came};
use crate::agents::claude::requests::{EXIT_PLAN, Prompt, request_for};
use crate::agents::claude::state::State as Translator;
use crate::agents::rules::{self, ASKS_ITSELF};
use crate::app::{App, Inner};
use crate::contract::types::*;
use crate::error::{Error, Res, conflict, invalid, not_found};
use crate::platform::changes::Actor;
use crate::platform::db::Tx;
use crate::platform::text::{some, uuid};
use crate::platform::time;
use crate::prompts::plan_answer::{PLAN_APPROVED_LATE, keep_planning_late, keep_planning_note};
use crate::runs::queue::Outgoing;
use crate::runs::run::{self, Run};
use crate::tasks::kind::{self, Thread};
use crate::tasks::repo::{self as tasks, Edit, put};
use crate::threads::store::Written;
use crate::threads::{self, readers, store};

const SWEEP_EVERY: Duration = Duration::from_secs(15);

/// What the server remembers of the prompts that wait.
pub struct State {
    /// Moves on whenever one is settled, so that what waits for one looks again.
    settled: tokio::sync::watch::Sender<u64>,
    /// The calls that wait for the user, each with its request.
    asking: Mutex<HashMap<String, String>>,
    /// The requests of the agents' CLIs that are being answered, and the ones that were taken back.
    answering: Mutex<HashSet<String>>,
    cancelled: Mutex<HashSet<String>>,
}
impl Default for State {
    fn default() -> Self {
        Self { settled: tokio::sync::watch::channel(0).0, asking: Mutex::default(), answering: Mutex::default(), cancelled: Mutex::default() }
    }
}
fn held<T>(lock: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    lock.lock().unwrap_or_else(PoisonError::into_inner)
}
impl State {
    fn wake(&self) {
        self.settled.send_modify(|n| *n += 1);
    }
    /// The request a call waits for the answer of.
    pub fn asking(&self, call: &str) -> Option<String> {
        held(&self.asking).get(call).cloned()
    }
}

/// Who asks: a run, by the id of its call, and the request of its CLI that takes the answer.
#[derive(Clone, Debug)]
pub struct Asker {
    pub run: Run,
    pub call: String,
    pub control: Option<String>,
}

/// A tool that an agent wants to use.
#[derive(Clone, Debug, Default)]
pub struct Use {
    pub tool: String,
    pub input: Value,
    pub tool_use_id: Option<String>,
    /// How Codex, or an ACP agent, takes the answer.
    pub codex: Option<Value>,
    pub acp: bool,
    /// It was said beforehand that the agent may.
    pub approved: bool,
}

/// The mode of the threads of a task's project, or of this computer's.
fn inherited(c: &Connection, task: &Task) -> Res<PermissionMode> {
    let project = task.project_id.as_deref().map(|id| crate::projects::repo::get(c, id)).transpose()?.flatten();
    match project.and_then(|p| p.permission_mode) {
        Some(mode) => Ok(mode),
        None => Ok(crate::settings::host::get(c)?.default_permission_mode.unwrap_or_default()),
    }
}
pub fn mode_of(c: &Connection, task: &Task) -> Res<PermissionMode> {
    task.permission_mode.map_or_else(|| inherited(c, task), Ok)
}

// Files an agent may write without asking: its thread's own.

/// Where a path leads, as far as it exists; none when that can't be told.
fn resolved(path: &Path) -> Option<std::path::PathBuf> {
    let mut rest = vec![];
    let mut at = path;
    loop {
        if let Ok(real) = at.canonicalize() {
            return Some(rest.iter().rev().fold(real, |p, name| p.join(name)));
        }
        if at.read_link().is_ok() {
            return None;
        }
        rest.push(at.file_name()?);
        at = at.parent()?;
    }
}
fn writes_own_folder(app: &Inner, task: &Task, tool: &str, input: &Value) -> bool {
    use Thread::{Assistant, Document, Learning, Pen, PensRoot, Scratch};
    let own = matches!(kind::of(task), Scratch | Assistant | PensRoot | Pen | Learning | Document) || !task.labels.is_empty();
    if task.kind != TaskKind::Task || !own || !["Write", "Edit", "MultiEdit", "NotebookEdit"].contains(&tool) {
        return false;
    }
    let file = [&input["file_path"], &input["notebook_path"]].into_iter().find(|v| !v.is_null()).and_then(Value::as_str);
    let Some(file) = file.filter(|f| f.starts_with('/') && !f.split('/').any(|p| p == "..")).and_then(|f| resolved(Path::new(f))) else { return false };
    let workspace = task.work_dir.as_ref().filter(|_| kind::is_assistants(task)).map(|d| app.dir.file(d));
    [Some(app.dir.documents(&task.id)), workspace].into_iter().flatten().any(|own| resolved(&own).is_some_and(|own| file.starts_with(own)))
}

// Asking.

/// Puts a task back to work once nothing it asked waits any more.
fn back_to_work(t: &Tx<'_>, task: &str, cause: &Actor) -> Res<()> {
    if repo::any_pending(t, task)? {
        return Ok(());
    }
    change(t, task, cause, |t| {
        t.running.then(|| {
            let mut edit = Edit::of(t);
            put!(edit.attention_reason = None);
            if t.kind == TaskKind::Task {
                put!(edit.status = if t.merging { Status::ReadyForMerge } else { Status::InProgress });
            }
            edit
        })
    })
}
fn change(t: &Tx<'_>, task: &str, cause: &Actor, edit: impl FnOnce(&Task) -> Option<Edit>) -> Res<()> {
    if tasks::exists(t, task)? { crate::tasks::change_in(t, task, cause, edit).map(drop) } else { Ok(()) }
}

fn approval_changed(t: &Tx<'_>, row: &Row, open: bool) {
    if !row.is_tool() {
        t.emit(json!({"type": "approval", "request_id": row.id, "approval": if open { row.approval() } else { None }}));
    }
}

/// Writes what a prompt has become to its request in the thread.
fn rewrite(t: &Tx<'_>, row: &Row, resolution: Value, extra: Value) -> Res<()> {
    let Some(mut request) = store::request(t, &row.task_id, &row.id)? else { return Ok(()) };
    let input = row.input();
    let of = request["type"].as_str().unwrap_or_default().to_owned();
    if of == "permission" {
        request["input"] = input.clone();
    }
    if !request["metadata"].is_object() {
        request["metadata"] = json!({});
    }
    for more in [row.metadata(&of, &input), extra] {
        for (k, v) in more.as_object().into_iter().flatten() {
            request["metadata"][k] = v.clone();
        }
    }
    request["resolution"] = resolution;
    threads::append(t, &row.task_id, vec![json!({"type": "request.opened", "request": request})].into()).map(drop)
}

/// When a prompt of a routine's expires, by the rules' time: nobody may be there to answer it.
fn expiry(t: &Tx<'_>, task: &Task, run: &Run) -> Res<Option<String>> {
    let (Some(held), Some(write_no)) = (approvals::for_task(t, task)?, run.write_no) else { return Ok(None) };
    let routine = readers::user_message(t, &task.id, write_no)?.is_some_and(|m| m.meta.routine);
    Ok((routine && held.expiry_minutes > 0).then(|| time::iso(time::now_ms() + held.expiry_minutes * 60_000)))
}

fn translator(t: &Tx<'_>, task: &str) -> Res<Translator> {
    let entries = store::entries(t, task)?;
    let items: Vec<_> = entries.iter().map(|e| (&e.item, Some(&e.meta))).collect();
    Ok(Translator::from_items(&items, store::requests(t, task)?))
}

struct Raise<'a> {
    asker: &'a Asker,
    task: &'a Task,
    kind: &'a str,
    usage: &'a Use,
    attention: String,
    rule: Option<ApprovalRule>,
    /// The tool as the log of the rules has it.
    logged: String,
}

/// Puts a prompt in the thread and answers its id; or why there is nobody to ask for.
fn raise(app: &App, r: &Raise<'_>) -> Res<Result<String, String>> {
    app.tx(|t| {
        if let Some(had) = repo::by_call(t, &r.asker.call, &r.usage.tool)? {
            return Ok(Ok(had.id));
        }
        if !tasks::exists(t, &r.task.id)? {
            return Ok(Err(EXPIRED.into()));
        }
        let run = &r.asker.run;
        if !run::latest(t, &r.task.id)?.is_some_and(|latest| latest.id == run.id && latest.is_live()) {
            return Ok(Err("this call's run has ended on the board".into()));
        }
        let mut row = Row {
            id: uuid(),
            task_id: r.task.id.clone(),
            tool_name: r.usage.tool.clone(),
            input: r.usage.input.to_string(),
            kind: r.kind.into(),
            call_id: Some(r.asker.call.clone()),
            expires_at: expiry(t, r.task, run)?,
            rule: r.rule.as_ref().map(|r| r.tool.clone()),
            created_at: time::now(),
            run_id: Some(run.id.clone()),
            control_id: r.asker.control.clone(),
            ..Row::default()
        };
        let prompt = Prompt {
            id: row.id.clone(),
            tool_name: row.tool_name.clone(),
            input: r.usage.input.clone(),
            tool_use_id: r.usage.tool_use_id.clone(),
            kind: Some(r.kind.into()),
            created_at: Some(row.created_at.clone()),
            metadata: None,
        };
        let shown = request_for(&mut translator(t, &r.task.id)?, &prompt).0;
        let mut shown = shown.unwrap_or_else(|| {
            let input = if r.usage.input.is_null() { json!({}) } else { r.usage.input.clone() };
            json!({"id": row.id, "type": "permission", "kind": "other", "name": row.tool_name, "input": input, "created_at": row.created_at})
        });
        let (n, _) = threads::write(t, &r.task.id, |n, _| {
            row.write_no = n;
            let mut metadata = row.metadata(shown["type"].as_str().unwrap_or_default(), &r.usage.input);
            metadata["tool_use_id"] = json!(r.usage.tool_use_id);
            if let Some(codex) = &r.usage.codex {
                metadata["codex"] = codex.clone();
            }
            if r.usage.acp {
                metadata["agent"] = json!("acp");
            }
            shown["metadata"] = metadata;
            Written::from(vec![json!({"type": "request.opened", "request": shown})])
        })?;
        row.write_no = n;
        repo::insert(t, &row)?;
        if let Some(rule) = &r.rule {
            approvals::record(t, r.task, &r.logged, &r.usage.input, rule, Came::Asked(row.id.clone()))?;
        }
        approval_changed(t, &row, true);
        change(t, &r.task.id, &Actor::Board, |t| {
            let mut edit = Edit::of(t);
            put!(edit.attention_reason = Some(r.attention.clone()));
            if t.kind == TaskKind::Task {
                put!(edit.status = Status::NeedsAttention);
            }
            Some(edit)
        })?;
        Ok(Ok(row.id))
    })
}

/// Waits for the answer to a prompt: none when it is a yes, else why not.
async fn answer_to(app: &App, id: &str, call: &str) -> Res<Option<String>> {
    struct Asking<'a>(&'a State, &'a str);
    impl Drop for Asking<'_> {
        fn drop(&mut self) {
            held(&self.0.asking).remove(self.1);
        }
    }
    let _asking = Asking(&app.asks, call);
    held(&app.asks.asking).insert(call.to_owned(), id.to_owned());
    let mut settled = app.asks.settled.subscribe();
    loop {
        settled.borrow_and_update();
        match app.read(|t| repo::get(t, id))? {
            None => return Ok(Some(EXPIRED.into())),
            Some(row) => match row.status {
                ActionOutcome::Pending => {}
                ActionOutcome::Allowed => return Ok(None),
                _ => return Ok(Some(row.note.unwrap_or_else(|| DENIED.into()))),
            },
        }
        // The board holds the sender, so this ends only by one being settled.
        let _ = settled.changed().await;
    }
}

/// The yes to a prompt, with the input as the user left it.
fn allowed(app: &App, id: &str) -> Res<Value> {
    app.read(|t| {
        let Some(row) = repo::get(t, id)? else { return Ok(deny(EXPIRED)) };
        let mut yes = allow(&row.input());
        if row.tool_name == EXIT_PLAN
            && let Some(task) = tasks::get(t, &row.task_id)?
        {
            let mode = mode_of(t, &task)?;
            if matches!(mode, PermissionMode::AcceptEdits | PermissionMode::Auto) {
                yes["updatedPermissions"] = json!([{"type": "setMode", "mode": mode, "destination": "session"}]);
            }
        }
        Ok(yes)
    })
}

/// Asks the user, and waits: the decision, and the request it was.
async fn ask_user(app: &App, r: Raise<'_>) -> Res<(Value, Option<String>)> {
    let id = match raise(app, &r)? {
        Ok(id) => id,
        Err(why) => return Ok((deny(why), None)),
    };
    let decision = match answer_to(app, &id, &r.asker.call).await? {
        None => allowed(app, &id)?,
        Some(why) => deny(why),
    };
    Ok((decision, Some(id)))
}

fn as_ask(rule: Option<&ApprovalRule>) -> Option<ApprovalRule> {
    rule.filter(|r| r.decision == RuleDecision::Ask).cloned()
}
fn refused_by_mode(t: &Tx<'_>, task: &Task, tool: &str, input: &Value, rule: Option<&ApprovalRule>) -> Res<Value> {
    if let Some(rule) = rule {
        approvals::record(t, task, tool, input, rule, Came::Settled(ActionOutcome::Denied, AnsweredBy::Mode))?;
    }
    Ok(deny(DONT_ASK))
}

/// The task that asks, and the rule that wants the user asked.
type AskWith = (Box<Task>, Option<ApprovalRule>);
/// What is decided without asking the user, else what to ask them with.
fn decide_alone(app: &App, asker: &Asker, u: &Use) -> Res<Result<Value, AskWith>> {
    let own_folder = |task: &Task| writes_own_folder(app, task, &u.tool, &u.input);
    app.tx(|t| {
        let Some(task) = tasks::get(t, &asker.run.task_id)? else { return Ok(Ok(deny(EXPIRED))) };
        let question = is_question(&u.tool);
        let mode = mode_of(t, &task)?;
        let held = approvals::for_task(t, &task)?.map(|r| rules::for_mode(&r.rules, mode)).unwrap_or_default();
        let rule = rules::decide(&held, &u.tool);
        Ok(match rule.map(|r| r.decision) {
            Some(RuleDecision::Never) => {
                let rule = rule.cloned().unwrap_or_default();
                approvals::record(t, &task, &u.tool, &u.input, &rule, Came::Settled(ActionOutcome::Blocked, AnsweredBy::Rule))?;
                Ok(deny(rules::blocked_reason(&rule.tool)))
            }
            Some(RuleDecision::Allow) => Ok(allow(&u.input)),
            Some(RuleDecision::Ask) if mode == PermissionMode::DontAsk => Ok(refused_by_mode(t, &task, &u.tool, &u.input, rule)?),
            Some(RuleDecision::Ask) => Err((Box::new(task), rule.cloned())),
            None if !question && (u.approved || task.auto_allow.contains(&u.tool) || own_folder(&task)) => Ok(allow(&u.input)),
            None => match decision_in(mode) {
                Some(true) if !question => Ok(allow(&u.input)),
                Some(false) => Ok(deny(DONT_ASK)),
                _ => Err((Box::new(task), None)),
            },
        })
    })
}

async fn decide(app: &App, asker: &Asker, u: &Use) -> Res<(Value, Option<String>)> {
    match decide_alone(app, asker, u)? {
        Ok(decision) => Ok((decision, None)),
        Err((task, rule)) => {
            let attention = reason(&u.tool, &u.input);
            ask_user(app, Raise { asker, task: &task, kind: TOOL, usage: u, attention, rule, logged: u.tool.clone() }).await
        }
    }
}

/// Whether an agent may use a tool, as its CLI takes it: `{"behavior": "allow" | "deny", …}`.
pub async fn ask(app: &App, asker: &Asker, u: &Use) -> Res<Value> {
    Ok(decide(app, asker, u).await?.0)
}

/// Asks about one of the board's own tools, which a rule of the user's is about.
pub async fn ask_rule(app: &App, asker: &Asker, tool: &str, input: &Value, rule: Option<&ApprovalRule>) -> Res<Value> {
    let alone = app.tx(|t| {
        let Some(task) = tasks::get(t, &asker.run.task_id)? else { return Ok(Ok(deny(EXPIRED))) };
        if mode_of(t, &task)? == PermissionMode::DontAsk { Ok(Ok(refused_by_mode(t, &task, tool, input, rule)?)) } else { Ok(Err(task)) }
    })?;
    match alone {
        Ok(decision) => Ok(decision),
        Err(task) => {
            let usage = Use { tool: tool.into(), input: input.clone(), ..Use::default() };
            let r = Raise { asker, task: &task, kind: TOOL, usage: &usage, attention: reason(tool, input), rule: rule.cloned(), logged: tool.into() };
            Ok(ask_user(app, r).await?.0)
        }
    }
}

/// Asks for one of the board's own approvals: what the user approved, as they left it, or why they didn't.
pub async fn approve(app: &App, asker: &Asker, kind: &str, tool: &str, input: &Value) -> Res<Result<Value, String>> {
    let (task, rule) = app.read(|t| {
        let Some(task) = tasks::get(t, &asker.run.task_id)? else { return Ok((None, None)) };
        let held = approvals::for_task(t, &task)?.filter(|_| ASKS_ITSELF.contains(&tool));
        Ok((Some(task), held.and_then(|h| as_ask(rules::decide_board(&h.rules, tool)))))
    })?;
    let Some(task) = task else { return Ok(Err(EXPIRED.into())) };
    let usage = Use { tool: tool.into(), input: input.clone(), ..Use::default() };
    let attention = approval_question(kind, tool, input).to_owned();
    let (decision, id) = ask_user(app, Raise { asker, task: &task, kind, usage: &usage, attention, rule, logged: rules::board_tool(tool) }).await?;
    if decision["behavior"] == "deny" {
        return Ok(Err(decision["message"].as_str().unwrap_or(DENIED).to_owned()));
    }
    let row = id.map(|id| app.read(|t| repo::get(t, &id))).transpose()?.flatten();
    Ok(row.map(|r| r.input()).ok_or_else(|| EXPIRED.to_owned()))
}

// Settling.

/// Settles an open prompt without the user; answers false when it was settled already.
fn settle(t: &Tx<'_>, row: &Row, status: ActionOutcome, note: &str, outcome: &str, by: AnsweredBy, show: bool) -> Res<bool> {
    if !repo::settle(t, &row.id, ActionOutcome::Pending, status, Some(note), &row.input)? {
        return Ok(false);
    }
    let now = Row { status, note: show.then(|| note.to_owned()), ..row.clone() };
    rewrite(t, &now, json!({"outcome": outcome, "message": note}), json!({}))?;
    approval_changed(t, &now, false);
    if row.rule.is_some() {
        approvals::settle(t, &row.id, status, by, None)?;
    }
    Ok(true)
}

/// Lets go of the prompts whose reason is gone.
pub fn expire(app: &App, scope: Scope<'_>) -> Res<()> {
    app.tx(|t| {
        let rows = repo::pending_in(t, scope)?;
        for row in &rows {
            settle(t, row, ActionOutcome::Expired, EXPIRED, "cancel", AnsweredBy::Ended, false)?;
        }
        if let (Scope::Call(_), Some(row)) = (scope, rows.first()) {
            back_to_work(t, &row.task_id, &Actor::Board)?;
        }
        Ok(())
    })?;
    app.asks.wake();
    Ok(())
}
pub fn expire_orphans(app: &App) -> Res<()> {
    app.tx(|t| {
        for row in repo::orphans(t)? {
            settle(t, &row, ActionOutcome::Expired, EXPIRED, "cancel", AnsweredBy::Ended, false)?;
        }
        Ok(())
    })?;
    app.asks.wake();
    Ok(())
}
/// Denies the prompts that nobody answered in time, and says how many.
pub fn sweep(app: &App) -> Res<usize> {
    let denied = app.tx(|t| {
        let mut denied = 0;
        for row in repo::due(t, &time::now())? {
            if settle(t, &row, ActionOutcome::Expired, EXPIRED_UNANSWERED, "cancel", AnsweredBy::Expiry, true)? {
                denied += 1;
                back_to_work(t, &row.task_id, &Actor::Board)?;
            }
        }
        Ok(denied)
    })?;
    if denied > 0 {
        app.asks.wake();
    }
    Ok(denied)
}
pub async fn sweeping(app: App) -> Res<()> {
    loop {
        if let Err(e) = sweep(&app) {
            crate::warn!("permissions", "expiring prompts failed: {e}");
        }
        tokio::time::sleep(SWEEP_EVERY).await;
    }
}
/// The user sent a message instead of answering: that is a no to what waits, but not to a question or a plan.
pub fn skip(app: &App, task: &str) -> Res<usize> {
    let skipped = app.tx(|t| {
        let mut skipped = 0;
        for row in repo::pending(t, Some(task), None)?.iter().filter(|r| skipped_by_message(&r.kind, &r.tool_name)) {
            skipped += usize::from(settle(t, row, ActionOutcome::Skipped, SKIPPED, "deny", AnsweredBy::Message, true)?);
        }
        if skipped > 0 {
            back_to_work(t, task, &Actor::User)?;
        }
        Ok(skipped)
    })?;
    app.asks.wake();
    Ok(skipped)
}

/// What an answer was, checked against what was asked.
struct Answer {
    allow: bool,
    always: bool,
    /// The run that asked is over, so that the answer goes as a message.
    late: bool,
    plan: bool,
    picked: Option<PermissionMode>,
    answers: Option<Vec<Vec<String>>>,
    input: Value,
    edited_to: Option<Value>,
    /// The input shows another model.
    model_changed: bool,
    feedback: Option<String>,
    note: Option<String>,
}

fn read_answer(t: &Tx<'_>, row: &Row, a: &PermissionAnswer) -> Res<Answer> {
    let question = is_question(&row.tool_name);
    let plan = row.tool_name == EXIT_PLAN && row.is_tool();
    let allow = a.decision != PermissionAnswerDecision::Deny;
    let late = row.status == ActionOutcome::Expired && (question || plan);
    if row.status != ActionOutcome::Pending && !late {
        return Err(not_pending());
    }
    if late && store::moved_on(t, &row.task_id, row.write_no)? {
        return Err(moved_on());
    }
    let picked = a.mode.filter(|_| plan && allow);
    if picked == Some(PermissionMode::Plan) {
        return Err(invalid("mode", "mode must be one of the permission modes other than plan"));
    }
    let mut input = row.input();
    let answers = match a.answers.as_ref().filter(|_| question && allow) {
        Some(given) => {
            let checked = check_answers(&input, given).map_err(|why| invalid("answers", why))?;
            if !input.is_object() {
                input = json!({});
            }
            input["answers"] = tool_answers(&row.tool_name, &row.input(), &checked);
            Some(checked)
        }
        None => None,
    };
    let mut edited_to = None;
    if let Some(given) = &a.input {
        let codex = store::request(t, &row.task_id, &row.id)?.is_some_and(|r| !r["metadata"]["codex"].is_null());
        if !allow || !row.is_tool() || question || plan || codex {
            return Err(invalid("input", EDIT_REFUSED));
        }
        let given = json!(given);
        if given != input {
            input = given.clone();
            edited_to = Some(given);
        }
    }
    let mut model_changed = false;
    if let Some(edit) = a.automation.as_ref().filter(|_| allow && row.kind == "automation")
        && let Some(made) = with_model_effort(&input, edit).map_err(|why| invalid("automation", why))?
    {
        input = made;
        model_changed = true;
    }
    let feedback = a.feedback.as_deref().filter(|_| plan && !allow).and_then(some);
    let note = a.message.clone().or_else(|| (plan && !allow).then(|| keep_planning_note(&feedback)));
    let always = a.decision == PermissionAnswerDecision::AllowAlways && row.is_tool() && !only_the_user(&row.tool_name, row.rule.as_deref());
    Ok(Answer { allow, always, late, plan, picked, answers, input, edited_to, model_changed, feedback, note })
}
fn not_pending() -> Error {
    conflict(ConflictReason::NotPending, "this request is no longer pending")
}
fn moved_on() -> Error {
    conflict(ConflictReason::MovedOn, "the conversation has moved on since this was asked: reply in the thread instead")
}

/// Writes an answer to its request in the thread.
fn show_answer(t: &Tx<'_>, row: &Row, a: &Answer) -> Res<()> {
    let mut extra = json!({});
    let mut add = |key: &str, value: Option<Value>| {
        if let Some(value) = value {
            extra[key] = value;
        }
    };
    add("answers", a.answers.as_ref().map(|x| json!(shown_answers(&a.input, x))));
    add("feedback", a.feedback.as_ref().map(|f| json!(f)));
    add("mode", a.picked.map(|m| json!(m)));
    add("late", a.late.then_some(Value::Bool(true)));
    add("edited", a.edited_to.as_ref().map(|_| json!(true)));
    add("input", a.model_changed.then(|| a.input.clone()));
    let resolution = if let Some(answers) = &a.answers {
        let asked = store::request(t, &row.task_id, &row.id)?.unwrap_or_default();
        let id = |i: usize| asked["questions"][i]["id"].as_str().map_or_else(|| i.to_string(), str::to_owned);
        json!({"outcome": "answer", "answers": answers.iter().enumerate().map(|(i, list)| (id(i), json!(list))).collect::<serde_json::Map<_, _>>()})
    } else if a.allow {
        if a.always { json!({"outcome": "allow", "always": true}) } else { json!({"outcome": "allow"}) }
    } else {
        a.note.as_ref().map_or_else(|| json!({"outcome": "deny"}), |note| json!({"outcome": "deny", "message": note}))
    };
    rewrite(t, row, resolution, extra)?;
    approval_changed(t, row, false);
    Ok(())
}

fn set_mode(t: &Tx<'_>, task: &str, mode: Option<PermissionMode>, cause: &Actor) -> Res<()> {
    change(t, task, cause, |t| {
        let mut edit = Edit::of(t);
        put!(edit.permission_mode = mode);
        Some(edit)
    })
}

/// The row as it was, as it is now, the answer, and the task's mode before when the answer changed it.
struct Settled {
    row: Row,
    now: Row,
    answer: Answer,
    #[allow(clippy::option_option, reason = "unchanged, or it was none")]
    mode_was: Option<Option<PermissionMode>>,
}

fn settle_answer(app: &App, id: &str, a: &PermissionAnswer, by: AnsweredBy) -> Res<Settled> {
    let cause = if by == AnsweredBy::User { Actor::User } else { Actor::Board };
    let done = app.tx(|t| {
        let row = repo::get(t, id)?.ok_or_else(|| not_found("permission request", id))?;
        let answer = read_answer(t, &row, a)?;
        let status = if answer.allow { ActionOutcome::Allowed } else { ActionOutcome::Denied };
        let now = Row { status, note: answer.note.clone(), input: answer.input.to_string(), ..row.clone() };
        if !repo::settle(t, id, row.status, status, now.note.as_deref(), &now.input)? {
            return Err(not_pending());
        }
        let mut mode_was = None;
        if let Some(task) = tasks::get(t, &row.task_id)?.filter(|_| answer.allow && answer.plan)
            && let Some(mode) = mode_after_plan(task.permission_mode, inherited(t, &task)?, answer.picked)
        {
            set_mode(t, &row.task_id, mode, &cause)?;
            mode_was = Some(task.permission_mode);
        }
        if answer.always {
            change(t, &row.task_id, &cause, |t| {
                let mut edit = Edit::of(t);
                put!(edit.auto_allow = [t.auto_allow.clone(), vec![row.tool_name.clone()]].concat());
                (!t.auto_allow.contains(&row.tool_name)).then_some(edit)
            })?;
        }
        if !answer.late {
            show_answer(t, &now, &answer)?;
            back_to_work(t, &row.task_id, &cause)?;
        }
        if row.rule.is_some() {
            approvals::settle(t, id, status, by, answer.edited_to.as_ref())?;
        }
        Ok(Settled { row, now, answer, mode_was })
    })?;
    app.asks.wake();
    if done.mode_was.is_some() {
        apply_mode(app, &done.row.task_id)?;
    }
    Ok(done)
}

/// The user's answer to a prompt. One to a run that is over goes to the agent as a message.
pub async fn answer(app: &App, id: &str, a: &PermissionAnswer, by: AnsweredBy) -> Res<ActionOutcome> {
    let done = settle_answer(app, id, a, by)?;
    let Settled { row, now, answer, mode_was } = &done;
    if !answer.late {
        return Ok(now.status);
    }
    let text = if is_question(&row.tool_name) {
        answer.answers.as_ref().map(|x| late_answers(&row.input(), x))
    } else if answer.allow {
        Some(PLAN_APPROVED_LATE.to_owned())
    } else {
        Some(keep_planning_late(&answer.feedback))
    };
    if let Some(text) = text
        && let Err(e) = crate::runs::send(app, &row.task_id, Outgoing::user(text)).await
    {
        // It can be answered again.
        app.tx(|t| {
            repo::settle(t, id, now.status, ActionOutcome::Expired, None, &row.input)?;
            match mode_was {
                Some(was) => set_mode(t, &row.task_id, *was, &if by == AnsweredBy::User { Actor::User } else { Actor::Board }),
                None => Ok(()),
            }
        })?;
        return Err(e);
    }
    app.tx(|t| show_answer(t, now, answer))?;
    Ok(now.status)
}

/// Answers what waits by the thread's mode, where that decides it now.
pub fn apply_mode(app: &App, task: &str) -> Res<()> {
    let (yes, rows) = app.read(|t| {
        let mode = tasks::get(t, task)?.map(|x| mode_of(t, &x)).transpose()?;
        Ok((mode.and_then(decision_in), repo::pending(t, Some(task), None)?))
    })?;
    let Some(yes) = yes else { return Ok(()) };
    for row in rows.iter().filter(|r| r.is_tool() && !(yes && only_the_user(&r.tool_name, r.rule.as_deref()))) {
        let decision = if yes { PermissionAnswerDecision::Allow } else { PermissionAnswerDecision::Deny };
        let a = PermissionAnswer { decision, message: (!yes).then(|| DONT_ASK.into()), ..PermissionAnswer::default() };
        if let Err(e) = settle_answer(app, &row.id, &a, AnsweredBy::Mode) {
            crate::info!("permissions", "task={task} prompt {} wasn't answered by the mode: {e}", row.id);
        }
    }
    Ok(())
}

pub fn pending(app: &App, task: Option<&str>, profile: Option<&str>) -> Res<Vec<PendingPermission>> {
    let one = |r: Row| PendingPermission {
        input: r.input(),
        id: r.id,
        task_id: r.task_id,
        tool_name: r.tool_name,
        created_at: r.created_at,
        expires_at: r.expires_at,
        rule: r.rule,
    };
    Ok(app.read(|t| repo::pending(t, task, profile))?.into_iter().map(one).collect())
}
/// The board's own approvals that wait.
pub fn approvals(c: &Connection) -> Res<Vec<Value>> {
    Ok(repo::approvals(c)?.iter().filter_map(Row::approval).collect())
}

#[cfg(test)]
mod tests;
