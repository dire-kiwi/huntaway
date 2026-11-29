//! The board's task tools (mcp/tools/tasks.ts; docs/plan/inventory/03-mcp.md 2.5): `list_tasks`, `get_task`,
//! `get_task_field`, `create_task`, `update_task`, `delete_task` and `send_to_task`. Each handler finds what the
//! agent names with [`super::reach`] and calls the tasks area with the agent as the actor; `delete_task` asks the user
//! first, through the approvals.

use std::collections::HashSet;
use std::sync::Arc;

use huntaway_board::tasks::checks::{Marks, check_marks, merged};
use huntaway_board::tasks::lanes::reaching;
use huntaway_board::tasks::pen_checks::check_pen_name;
use huntaway_board::tasks::reminders::{BAD_REMIND_AT, reminder_time};
use huntaway_board::tasks::repo as task_repo;
use huntaway_board::wire;
use huntaway_protocol::contracts::{NewTask, Pen, Status, Task, TaskKind, TaskPatch, TaskType};
use huntaway_store::rows::{pen as pen_rows, project as project_rows, task as task_rows};
use serde_json::{Map, Value, json};

use super::approvals::{Asker, DeletionRequest};
use super::common::{
    MAX_HOPS, agent, bool_arg, given, next_hops, str_arg, strings_arg, told, too_many_hops,
};
use super::links::SendFail;
use super::task_json::{TASK_FIELD_DEFAULT_LIMIT, field, overview};
use super::{Board, object, tool};
use crate::servers::RegisteredTool;
use crate::tool::{Caller, ToolError};

/// What an agent is told when it asked for a task to start on a host where agents can't.
pub const NOT_STARTED: &str = "The task wasn't started: this host can't run agents (it has no claude or codex CLI, or no ia-shim).";

/// Whether `create_task` starts its new task's agent when it's given no `start`.
pub fn starts_by_default(status: Option<&str>) -> bool {
    matches!(status, None | Some("todo") | Some("in_progress"))
}

/// Whether a task is a lasting thread (`lastingOf` not null).
fn lasting(t: &Task) -> bool {
    if t.kind == TaskKind::Task && matches!(t.task_type, Some(TaskType::Stack | TaskType::Learning))
    {
        return true;
    }
    if t.kind != TaskKind::Task || t.project_id.is_some() {
        return false;
    }
    matches!(
        t.task_type,
        Some(TaskType::Assistant | TaskType::Pens | TaskType::Pen | TaskType::Routine)
    )
}

fn store(e: impl std::fmt::Display) -> ToolError {
    super::common::store_told(e)
}

/// `starred`, `remind_at` and `reminder` as the agent gave them, with the time made absolute.
fn marks_of(args: &Map<String, Value>) -> Result<Map<String, Value>, ToolError> {
    let mut patch = Map::new();
    if let Some(s) = bool_arg(args, "starred") {
        patch.insert("starred".into(), json!(s));
    }
    if let Some(r) = str_arg(args, "reminder") {
        patch.insert("reminder".into(), json!(r));
    }
    if let Some(at) = str_arg(args, "remind_at") {
        let Some(t) = reminder_time(at, chrono::Utc::now(), &chrono::Local) else {
            return Err(ToolError::other(BAD_REMIND_AT));
        };
        patch.insert("remind_at".into(), json!(t));
    }
    Ok(patch)
}

fn decode<T: serde::de::DeserializeOwned>(what: &str, v: Value) -> Result<T, ToolError> {
    serde_json::from_value(v)
        .map_err(|e| ToolError::defect(format!("Error: {what} that doesn't decode: {e}")))
}

impl Board {
    /// The pen whose own thread the caller is: where its new tasks go, and whose tasks it lists, by default.
    fn own_pen(&self, caller: &Caller, profile: Option<&str>) -> Result<Option<Pen>, ToolError> {
        let Some(t) = &caller.task else {
            return Ok(None);
        };
        if profile.is_some() || t.task_type != Some(huntaway_store::rows::json::TaskType::Pen) {
            return Ok(None);
        }
        self.db.read(|c| {
            for row in pen_rows::all(c).map_err(store)? {
                if row.thread_id.as_deref() == Some(t.id.as_str()) {
                    return wire::wire_pen(&row).map(Some).map_err(told);
                }
            }
            Ok(None)
        })
    }

    fn dependency_ids(
        &self,
        caller: &Caller,
        refs: Option<Vec<String>>,
        profile: Option<&str>,
    ) -> Result<Option<Vec<String>>, ToolError> {
        let Some(refs) = refs else { return Ok(None) };
        refs.iter()
            .map(|r| self.reach.task(caller, r, profile).map(|t| t.id))
            .collect::<Result<Vec<_>, _>>()
            .map(Some)
    }

    /// The task a `merges_into` names, as its id; `Some(None)` for none (blank).
    fn merge_target(
        &self,
        caller: &Caller,
        v: Option<&str>,
        profile: Option<&str>,
    ) -> Result<Option<Option<String>>, ToolError> {
        match v {
            None => Ok(None),
            Some(v) if v.trim().is_empty() => Ok(Some(None)),
            Some(v) => Ok(Some(Some(self.reach.task(caller, v.trim(), profile)?.id))),
        }
    }

    /// A subproject named by an agent: there are none any more, so only "not a subproject".
    fn subproject(&self, caller: &Caller, r: &str, profile: Option<&str>) -> ToolError {
        match self.reach.task(caller, r, profile) {
            Err(e) => e,
            Ok(_) => ToolError::other(format!("{r} is not a subproject")),
        }
    }

    /// Which tasks are in pen `name` on the boards `profile` picks (None: in no pen).
    fn pen_filter(
        &self,
        caller: &Caller,
        name: &str,
        profile: Option<&str>,
    ) -> Result<Option<HashSet<String>>, ToolError> {
        if name.to_lowercase() == "none" {
            return Ok(None);
        }
        let mut ids = HashSet::new();
        for b in self.reach.pick_boards(caller, profile)? {
            let p = self.db.read(|c| -> Result<_, ToolError> {
                Ok(match pen_rows::get(c, name).map_err(store)? {
                    Some(p) => Some(p),
                    None => pen_rows::by_name(c, &b.id, name).map_err(store)?,
                })
            })?;
            if let Some(p) = p
                && p.profile_id == b.id
            {
                ids.insert(p.id);
            }
        }
        if ids.is_empty() {
            return Err(ToolError::not_found(format!("pen {name}")));
        }
        Ok(Some(ids))
    }

    async fn list_tasks(
        &self,
        args: Map<String, Value>,
        caller: Caller,
    ) -> Result<Value, ToolError> {
        let profile = given(&args, "profile");
        let profile = profile.as_deref();
        let project_id = given(&args, "project_id");
        let sp = given(&args, "subproject");
        if let Some(sp) = sp.as_deref()
            && sp != "all"
            && sp != "none"
        {
            return Err(self.subproject(&caller, sp, profile));
        }
        let own = self.own_pen(&caller, profile)?;
        let pen_name = given(&args, "pen").or_else(|| match &own {
            Some(p) if project_id.is_none() && sp.is_none() => Some(p.id.clone()),
            _ => None,
        });
        let pid = project_id.clone().or_else(|| {
            if pen_name.is_some() || profile.is_some() {
                None
            } else {
                caller.task.as_ref().and_then(|t| t.project_id.clone())
            }
        });
        let mut list: Vec<Task> = match pid.as_deref() {
            None | Some("all") => {
                let mut found = vec![];
                for b in self.reach.own_boards(&caller, profile)? {
                    let assistant = bool_arg(&args, "include_assistant") == Some(true)
                        && caller.profile.id.as_deref() == Some(b.id.as_str());
                    let tasks = self.db.read(|c| -> Result<Vec<Task>, ToolError> {
                        let archived: HashSet<String> = project_rows::list(c, &b.id)
                            .map_err(store)?
                            .into_iter()
                            .filter(|p| p.archived_at.is_some())
                            .map(|p| p.id)
                            .collect();
                        let rows = task_rows::of_profile(c, &b.id, assistant).map_err(store)?;
                        let rows = rows
                            .into_iter()
                            .filter(|t| t.project_id.as_ref().is_none_or(|p| !archived.contains(p)))
                            .collect();
                        wire::tasks(c, rows).map_err(told)
                    })?;
                    found.extend(tasks);
                }
                found
            }
            Some(pid) => {
                let p = self.reach.project(&caller, pid, profile)?;
                self.db
                    .read(|c| task_repo::project_tasks(c, &p.id).map_err(told))?
            }
        };
        if let Some(name) = &pen_name {
            match self.pen_filter(&caller, name, profile)? {
                None => list.retain(|t| t.pen_id.is_none()),
                Some(ids) => list.retain(|t| t.pen_id.as_ref().is_some_and(|p| ids.contains(p))),
            }
        }
        let status = str_arg(&args, "status");
        let mut out = vec![];
        for t in list
            .iter()
            .filter(|t| status.is_none_or(|s| t.status.as_str() == s))
        {
            out.push(object(self.summarize(t)?));
        }
        Ok(Value::Array(out))
    }

    /// Task `t`, just made and given no pen, in the caller's own pen if it's on the same board.
    async fn put_in_own_pen(
        &self,
        caller: &Caller,
        t: Task,
        given_pen: bool,
        profile: Option<&str>,
    ) -> Result<Task, ToolError> {
        let own = self.own_pen(caller, profile)?;
        match own {
            Some(p) if !given_pen && p.profile_id == t.profile_id => {
                let patch: TaskPatch = decode("a task patch", json!({ "pen_id": p.id }))?;
                self.areas
                    .tasks_update(&t.id, &patch, &agent(caller))
                    .await
                    .map_err(told)
            }
            _ => Ok(t),
        }
    }

    async fn create_task(
        &self,
        args: Map<String, Value>,
        caller: Caller,
    ) -> Result<Value, ToolError> {
        let profile = given(&args, "profile");
        let profile = profile.as_deref();
        let status = str_arg(&args, "status");
        let start = bool_arg(&args, "start").unwrap_or_else(|| starts_by_default(status));
        let marks = marks_of(&args)?;
        let m = Marks {
            starred: marks.get("starred").and_then(Value::as_bool),
            remind_at: marks.get("remind_at").map(|v| v.as_str()),
            reminder: marks.get("reminder").map(|v| v.as_str()),
        };
        check_marks(None, m).map_err(super::common::rpc_told)?;
        let pen_name = match str_arg(&args, "pen") {
            None | Some("") => None,
            Some(p) => Some(check_pen_name(p).map_err(super::common::rpc_told)?),
        };
        let mut fields = Map::new();
        fields.insert("title".into(), json!(str_arg(&args, "title").unwrap_or("")));
        fields.insert(
            "description".into(),
            json!(str_arg(&args, "description").unwrap_or("")),
        );
        for k in ["status", "resolution"] {
            if let Some(v) = args.get(k) {
                fields.insert(k.into(), v.clone());
            }
        }
        fields.insert(
            "model".into(),
            given(&args, "model")
                .map(Value::String)
                .unwrap_or(Value::Null),
        );
        fields.insert(
            "effort".into(),
            args.get("effort").cloned().unwrap_or(Value::Null),
        );
        if let Some(l) = args.get("labels") {
            fields.insert("labels".into(), l.clone());
        }
        if let Some(p) = &pen_name {
            fields.insert("pen".into(), json!(p));
        }
        if let Some(a) = args.get("also_in") {
            fields.insert("also_in".into(), a.clone());
        }
        let sp = given(&args, "subproject");
        let scratch = str_arg(&args, "type") == Some("scratch")
            && given(&args, "project_id").is_none()
            && sp.as_deref().is_none_or(|s| s == "none");
        if scratch {
            let boards = self.reach.pick_boards(&caller, profile)?;
            let board = if profile.is_none() {
                boards
                    .iter()
                    .find(|b| caller.profile.id.as_deref() == Some(b.id.as_str()))
                    .or(boards.first())
            } else {
                boards.first()
            };
            let Some(board) = board else {
                return Err(ToolError::not_found("your profile's board"));
            };
            fields.insert("profile_id".into(), json!(board.id));
            fields.insert("task_type".into(), json!("scratch"));
        } else {
            if let Some(sp) = sp.as_deref().filter(|s| *s != "none") {
                return Err(self.subproject(&caller, sp, profile));
            }
            let project = self.reach.project_or_own(
                &caller,
                given(&args, "project_id").as_deref(),
                profile,
            )?;
            let depends_on =
                self.dependency_ids(&caller, strings_arg(&args, "depends_on"), profile)?;
            let into = self.merge_target(&caller, str_arg(&args, "merges_into"), profile)?;
            fields.insert("project_id".into(), json!(project.id));
            if let Some(t) = args.get("type") {
                fields.insert("task_type".into(), t.clone());
            }
            if let Some(u) = args.get("use_worktree") {
                fields.insert("use_worktree".into(), u.clone());
            }
            if let Some(d) = depends_on {
                fields.insert("depends_on".into(), json!(d));
            }
            if let Some(s) = args.get("start_from") {
                fields.insert("start_from".into(), s.clone());
            }
            if let Some(into) = into {
                fields.insert("merges_into".into(), json!(into));
            }
        }
        let input: NewTask = decode("a new task", Value::Object(fields))?;
        let by = agent(&caller);
        let mut t = self.areas.tasks_create(&input, &by).await.map_err(told)?;
        if !marks.is_empty() {
            let patch: TaskPatch = decode("a task patch", Value::Object(marks))?;
            t = self
                .areas
                .tasks_update(&t.id, &patch, &by)
                .await
                .map_err(told)?;
        }
        let also = strings_arg(&args, "also_in").unwrap_or_default();
        if pen_name.is_none() && also.is_empty() {
            t = self
                .put_in_own_pen(&caller, t, args.contains_key("pen"), profile)
                .await?;
        }
        let mut note: Option<String> = None;
        let hops = next_hops(&caller);
        if start && hops > MAX_HOPS {
            note = Some(too_many_hops(
                "The task was made, but its agent wasn't started",
            ));
        } else if start {
            match self.links.send(&self.areas, &t.id, "", hops).await {
                Ok(sent) => t = sent,
                Err(SendFail::Refused { reason, detail }) => {
                    note = Some(if reason == "no_agents" {
                        NOT_STARTED.to_owned()
                    } else {
                        format!("The task was made, but not started: {detail}")
                    });
                }
                Err(SendFail::Failed(e)) => return Err(e),
            }
        }
        let mut v = self.summarize(&t)?;
        if let Some(n) = note {
            v.insert("note".into(), json!(n));
        }
        Ok(object(v))
    }

    async fn update_task(
        &self,
        args: Map<String, Value>,
        caller: Caller,
    ) -> Result<Value, ToolError> {
        let profile = given(&args, "profile");
        let profile = profile.as_deref();
        let found = self
            .reach
            .task(&caller, str_arg(&args, "task_id").unwrap_or(""), profile)?;
        let mut patch = Map::new();
        for k in [
            "title",
            "description",
            "status",
            "resolution",
            "preview_url",
            "pr_url",
            "remerge",
            "labels",
            "start_from",
        ] {
            if let Some(v) = args.get(k) {
                patch.insert(k.into(), v.clone());
            }
        }
        for k in ["model", "effort"] {
            if let Some(v) = args.get(k) {
                patch.insert(k.into(), if v == "" { Value::Null } else { v.clone() });
            }
        }
        if let Some(d) = self.dependency_ids(&caller, strings_arg(&args, "depends_on"), profile)? {
            patch.insert("depends_on".into(), json!(d));
        }
        patch.extend(marks_of(&args)?);
        if let Some(p) = args.get("pen") {
            patch.insert("pen".into(), p.clone());
        }
        if let Some(into) = self.merge_target(&caller, str_arg(&args, "merges_into"), profile)? {
            patch.insert("merges_into".into(), json!(into));
        }
        let typed: TaskPatch = decode("a task patch", Value::Object(patch))?;
        let mut t = self
            .areas
            .tasks_update(&found.id, &typed, &agent(&caller))
            .await
            .map_err(told)?;
        let starts = str_arg(&args, "status") == Some("in_progress")
            && matches!(found.status, Status::Todo | Status::Backlog)
            && t.kind == TaskKind::Task
            && !lasting(&t)
            && t.session_id.is_none()
            && t.status == Status::InProgress
            && !t.waiting
            && caller.task.as_ref().is_none_or(|c| c.id != t.id)
            && !self.links.is_running(&t.id);
        let hops = next_hops(&caller);
        let held = starts && hops > MAX_HOPS;
        if starts && !held {
            match self.links.send(&self.areas, &t.id, "", hops).await {
                Ok(sent) => t = sent,
                Err(SendFail::Refused { reason, .. }) if reason == "no_agents" => {}
                Err(SendFail::Refused { detail, .. }) => return Err(ToolError::other(detail)),
                Err(SendFail::Failed(e)) => return Err(e),
            }
        }
        let mut v = self.summarize(&t)?;
        if held {
            v.insert(
                "note".into(),
                json!(too_many_hops(
                    "It's in in_progress, but its agent wasn't started"
                )),
            );
        }
        if t.status == Status::Done
            && !merged(&t)
            && let Some(p) = &t.project_id
        {
            let all = self
                .db
                .read(|c| task_repo::project_tasks(c, p).map_err(told))?;
            let waiting = reaching(&all, &t.id);
            if !waiting.is_empty() {
                v.insert(
                    "note".into(),
                    json!(format!(
                        "Tasks merge into this one and aren't done: {}. Their merges wait until the user says where they go now (where this task was going, one of them in its place, or closed too): ask the user with request_user_input, then set merges_into on each with update_task, or leave it to them on the board.",
                        waiting.iter().map(|x| x.key.as_str()).collect::<Vec<_>>().join(", ")
                    )),
                );
            }
        }
        Ok(object(v))
    }

    async fn send_to_task(
        &self,
        args: Map<String, Value>,
        caller: Caller,
    ) -> Result<Value, ToolError> {
        let hops = next_hops(&caller);
        if hops > MAX_HOPS {
            return Err(ToolError::other(too_many_hops("The message wasn't sent")));
        }
        let found = self.reach.task(
            &caller,
            str_arg(&args, "task_id").unwrap_or(""),
            given(&args, "profile").as_deref(),
        )?;
        if caller.task.as_ref().is_some_and(|c| c.id == found.id) {
            return Err(ToolError::other("cannot send a message to your own task"));
        }
        let message = str_arg(&args, "message").unwrap_or("");
        match self.links.send(&self.areas, &found.id, message, hops).await {
            Ok(t) => Ok(object(self.summarize(&t)?)),
            Err(SendFail::Refused { detail, .. }) => Err(ToolError::other(detail)),
            Err(SendFail::Failed(e)) => Err(e),
        }
    }
}

/// The task tools' handlers, in the order runs are shown them.
pub fn tools(board: &Arc<Board>) -> Vec<RegisteredTool> {
    vec![
        tool(board, "list_tasks", false, |b, args, caller| async move {
            b.list_tasks(args, caller).await
        }),
        tool(board, "get_task", false, |b, args, caller| async move {
            let t = b.reach.task(
                &caller,
                str_arg(&args, "task_id").unwrap_or(""),
                given(&args, "profile").as_deref(),
            )?;
            Ok(object(overview(&b.details(&caller, &t)?)))
        }),
        // A null offset or limit is refused, as before, rather than read as the default.
        tool(
            board,
            "get_task_field",
            true,
            |b, args, caller| async move {
                let t = b.reach.task(
                    &caller,
                    str_arg(&args, "task_id").unwrap_or(""),
                    given(&args, "profile").as_deref(),
                )?;
                let offset = args.get("offset").and_then(Value::as_i64).unwrap_or(0);
                let limit = args
                    .get("limit")
                    .and_then(Value::as_i64)
                    .unwrap_or(TASK_FIELD_DEFAULT_LIMIT);
                Ok(object(field(
                    &b.details(&caller, &t)?,
                    str_arg(&args, "field").unwrap_or(""),
                    offset,
                    limit,
                )?))
            },
        ),
        tool(board, "create_task", false, |b, args, caller| async move {
            b.create_task(args, caller).await
        }),
        tool(board, "update_task", false, |b, args, caller| async move {
            b.update_task(args, caller).await
        }),
        tool(board, "delete_task", false, |b, args, caller| async move {
            let asker = caller.run.as_ref().map(|run| Asker {
                run,
                call_id: &caller.call_id,
            });
            let request = || -> Result<DeletionRequest, ToolError> {
                Ok(DeletionRequest {
                    task: b.reach.task(
                        &caller,
                        str_arg(&args, "task_id").unwrap_or(""),
                        given(&args, "profile").as_deref(),
                    )?,
                    delete_branch: bool_arg(&args, "delete_branch") == Some(true),
                    reason: given(&args, "reason"),
                })
            };
            b.approve_delete_task(asker, request).await
        }),
        tool(board, "send_to_task", false, |b, args, caller| async move {
            b.send_to_task(args, caller).await
        }),
    ]
}
