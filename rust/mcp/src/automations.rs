//! The automation tools (apps/server/src/mcp/tools/automations.ts): listing, creating, changing, deleting and running a
//! project's automations, or with `routines` the caller's own profile's routines. Creating, changing (but for turning
//! one off or renaming it) and deleting ask the user first (`huntaway_flow::automations::approvals`). Each is a board
//! tool for an agent on this host (an agent on another host is refused, as thread tools are).
//!
//! What a call names is resolved as mcp/resolve.ts does for these tools: a project by id, key, name or former key on
//! the boards the caller can use (its own profile's, then those that let its agents in); a message's task by id or by
//! `KEY-n` in a project. Not here: `G-`, `S-` and `A-` keys (a message's task is a project's anyway), and asking
//! linked hosts (M7).

use std::sync::Arc;

use huntaway_flow::automations::approvals::{
    AutomationApprovals, ChangeRequest, CreationRequest, DeletionRequest, GuardsGiven, ToolFail,
    ToolOwner,
};
use huntaway_flow::automations::{Automations, Stored};
use huntaway_platform::db::Db;
use huntaway_protocol::contracts::{ActionInput, ActiveHoursInput, TriggerInput};
use huntaway_runs::permissions::Asker;
use huntaway_store::rows::json::{TaskKind, TaskType};
use huntaway_store::rows::profile::ProfileRow;
use huntaway_store::rows::project::ProjectRow;
use serde_json::{Map, Value, json};

use crate::params;
use crate::servers::{McpServers, RegisteredTool, ToolDef};
use crate::tool::{BOARD_SERVER, Caller, ToolError, own_thread};

fn told(e: ToolFail) -> ToolError {
    match e {
        ToolFail::NotFound(m) => ToolError::not_found(m),
        ToolFail::Other(m) => ToolError::other(m),
        ToolFail::Defect(m) => ToolError::defect(m),
    }
}

fn board_told(e: huntaway_board::Fail) -> ToolError {
    told(e.into())
}

fn lower(s: &str) -> String {
    s.to_ascii_lowercase()
}

fn same_text(a: &str, b: &str) -> bool {
    lower(a) == lower(b)
}

/// A string argument, or None when it's left out or blank (`given`).
fn given(args: &Map<String, Value>, k: &str) -> Option<String> {
    args.get(k)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

fn flag(args: &Map<String, Value>, k: &str) -> bool {
    args.get(k) == Some(&Value::Bool(true))
}

/// Who the caller is and what it may reach (mcp/resolve.ts, as far as these tools use it).
pub(crate) struct Reach {
    pub(crate) db: Arc<Db>,
    pub(crate) host_name: String,
}

impl Reach {
    fn profiles(&self) -> Result<Vec<ProfileRow>, ToolError> {
        self.db
            .read(huntaway_store::rows::profile::list)
            .map_err(|e| ToolError::defect(e.to_string()))
    }

    /// The boards the caller can use on this host: its own profile's first, then those that let its agents in.
    fn boards(&self, caller: &Caller) -> Result<Vec<ProfileRow>, ToolError> {
        let own = caller.profile.id.as_deref();
        let name = &caller.profile.name;
        let usable: Vec<ProfileRow> = self
            .profiles()?
            .into_iter()
            .filter(|p| {
                Some(p.id.as_str()) == own
                    || p.name == *name
                    || p.agent_access.iter().any(|n| n == "*" || n == name)
            })
            .collect();
        let (mut mine, others): (Vec<_>, Vec<_>) =
            usable.into_iter().partition(|p| Some(p.id.as_str()) == own);
        mine.extend(others);
        Ok(mine)
    }

    fn pick_boards(
        &self,
        caller: &Caller,
        profile: Option<&str>,
    ) -> Result<Vec<ProfileRow>, ToolError> {
        let all = self.boards(caller)?;
        let Some(profile) = profile.filter(|p| *p != "all") else {
            return Ok(all);
        };
        let named = |p: &ProfileRow| same_text(&p.name, profile) || p.id == profile;
        if let Some(found) = all.iter().find(|p| named(p)) {
            return Ok(vec![found.clone()]);
        }
        let exists = self.profiles()?.iter().any(named);
        Err(ToolError::not_found(if exists {
            format!(
                "profile {profile}'s board on {} doesn't let agents in profile {} use it. Ask the user: they can allow it in Settings → Profiles (edit {profile}, \"Agents from other profiles\")",
                self.host_name, caller.profile.name
            )
        } else {
            format!("profile {profile}")
        }))
    }

    fn split_ref<'a>(&self, r: &'a str) -> Result<(Option<&'a str>, &'a str), ToolError> {
        let Some(colon) = r.find(':').filter(|c| *c > 0) else {
            return Ok((None, r));
        };
        let prefix = &r[..colon];
        let is_profile = prefix == "all"
            || self
                .profiles()?
                .iter()
                .any(|p| same_text(&p.name, prefix) || p.id == prefix);
        Ok(if is_profile {
            (Some(prefix), &r[colon + 1..])
        } else {
            (None, r)
        })
    }

    fn projects_of(&self, board: &ProfileRow) -> Result<Vec<ProjectRow>, ToolError> {
        self.db
            .read(|c| huntaway_store::rows::project::list(c, &board.id))
            .map_err(|e| ToolError::defect(e.to_string()))
    }

    fn pick_one<A: Clone>(
        caller: &Caller,
        what: &str,
        found: &[(ProfileRow, A)],
        qualified: impl Fn(&ProfileRow) -> String,
    ) -> Result<A, ToolError> {
        if let Some((_, a)) = found
            .iter()
            .find(|(b, _)| Some(b.id.as_str()) == caller.profile.id.as_deref())
        {
            return Ok(a.clone());
        }
        match found {
            [] => Err(ToolError::not_found(what)),
            [(_, one)] => Ok(one.clone()),
            more => Err(ToolError::other(format!(
                "{what} is on more than one profile's board: name one of {} (or pass profile)",
                more.iter()
                    .map(|(b, _)| qualified(b))
                    .collect::<Vec<_>>()
                    .join(", ")
            ))),
        }
    }

    /// A project named by an agent: its id, key, name or former key, optionally as `<profile>:<key>`.
    pub(crate) fn project(
        &self,
        caller: &Caller,
        r: &str,
        profile: Option<&str>,
    ) -> Result<ProjectRow, ToolError> {
        if r.contains(':')
            && let Ok(picked) = self.pick_boards(caller, profile)
        {
            let mut found = vec![];
            for b in picked {
                if let Some(p) = self
                    .projects_of(&b)?
                    .into_iter()
                    .find(|p| same_text(&p.name, r))
                {
                    found.push((b, p));
                }
            }
            if !found.is_empty() {
                return Reach::pick_one(caller, &format!("project {r}"), &found, |b| {
                    format!("{}:{r}", b.name)
                });
            }
        }
        let (prefix, key) = self.split_ref(r)?;
        let boards = self.pick_boards(caller, prefix.or(profile))?;
        if let Some(p) = self
            .db
            .read(|c| huntaway_store::rows::project::get(c, key))
            .map_err(|e| ToolError::defect(e.to_string()))?
            && boards.iter().any(|b| b.id == p.profile_id)
        {
            return Ok(p);
        }
        let mut found = vec![];
        for b in boards {
            let list = self.projects_of(&b)?;
            let p = list
                .iter()
                .find(|x| same_text(&x.key, key) || same_text(&x.name, key))
                .or_else(|| {
                    list.iter()
                        .find(|x| x.former_keys.iter().any(|f| same_text(f, key)))
                })
                .cloned();
            if let Some(p) = p {
                found.push((b, p));
            }
        }
        Reach::pick_one(caller, &format!("project {r}"), &found, |b| {
            format!("{}:{key}", b.name)
        })
    }

    /// The project an agent names, or (none named) the caller's own.
    pub(crate) fn project_or_own(
        &self,
        caller: &Caller,
        r: Option<&str>,
        profile: Option<&str>,
    ) -> Result<ProjectRow, ToolError> {
        if let Some(r) = r {
            return self.project(caller, r, profile);
        }
        let own = if profile.is_none() {
            caller.task.as_ref().and_then(|t| t.project_id.clone())
        } else {
            None
        };
        let Some(own) = own else {
            return Err(ToolError::other(
                "project_id is required (use list_projects)",
            ));
        };
        self.db
            .read(|c| huntaway_store::rows::project::get(c, &own))
            .map_err(|e| ToolError::defect(e.to_string()))?
            .ok_or_else(|| ToolError::not_found(format!("project {own}")))
    }

    /// A task named by an agent: its id or a project key like `ABC-12`, optionally as `<profile>:ABC-12`.
    pub(crate) fn task(
        &self,
        caller: &Caller,
        r: &str,
        profile: Option<&str>,
    ) -> Result<String, ToolError> {
        let (prefix, rest) = self.split_ref(r)?;
        let rest = huntaway_prompts::js::trim(rest);
        let boards = self.pick_boards(caller, prefix.or(profile))?;
        let not_found = || ToolError::not_found(format!("task {r}"));
        let read = |id: &str| {
            self.db
                .read(|c| huntaway_store::rows::task::get(c, id))
                .map_err(|e| ToolError::defect(e.to_string()))
        };
        if let Some(t) = read(rest)?
            && boards.iter().any(|b| b.id == t.profile_id)
            && t.kind == TaskKind::Task
        {
            return Ok(t.id);
        }
        let Some(dash) = rest.rfind('-').filter(|d| *d > 0) else {
            return Err(not_found());
        };
        let (key, n) = (&rest[..dash], &rest[dash + 1..]);
        let Ok(n) = n.trim_start_matches('+').parse::<i64>() else {
            return Err(not_found());
        };
        let mut found: Vec<(ProfileRow, String)> = vec![];
        for b in &boards {
            for p in self.projects_of(b)? {
                if !(same_text(&p.key, key) || p.former_keys.iter().any(|f| same_text(f, key))) {
                    continue;
                }
                let id: Option<String> = self
                    .db
                    .read(|c| {
                        use rusqlite::OptionalExtension;
                        c.query_row(
                            "SELECT id FROM tasks WHERE project_id = ?1 AND number = ?2 AND kind = 'task' LIMIT 1",
                            rusqlite::params![p.id, n],
                            |row| row.get(0),
                        )
                        .optional()
                    })
                    .map_err(|e| ToolError::defect(e.to_string()))?;
                if let Some(id) = id {
                    found.push((b.clone(), id));
                }
            }
        }
        if let Some((_, id)) = found
            .iter()
            .find(|(b, _)| Some(b.id.as_str()) == caller.profile.id.as_deref())
        {
            return Ok(id.clone());
        }
        match found.as_slice() {
            [] => Err(not_found()),
            [(_, one)] => Ok(one.clone()),
            more => Err(ToolError::other(format!(
                "task {r} is on more than one profile's board: name one of {} (or pass profile)",
                more.iter()
                    .map(|(b, _)| format!("{}:{rest}", b.name))
                    .collect::<Vec<_>>()
                    .join(", ")
            ))),
        }
    }
}

/// What the tools are built over.
pub struct AutomationTools {
    automations: Arc<Automations>,
    approvals: AutomationApprovals,
    reach: Reach,
}

fn missing(what: &str, name: &str) -> ToolError {
    ToolError::other(format!("{what}: missing field `{name}`"))
}

/// A trigger as the agent gives it, as a request has it.
fn trigger_of(t: &Map<String, Value>) -> Result<TriggerInput, ToolError> {
    let kind = t.get("kind").and_then(Value::as_str).unwrap_or("webhook");
    let need = |k: &str| t.get(k).cloned().ok_or_else(|| missing("trigger", k));
    let mut v = Map::new();
    v.insert("kind".into(), json!(kind));
    match kind {
        "interval" => {
            v.insert("every_minutes".into(), need("every_minutes")?);
        }
        "daily" => {
            v.insert("time".into(), need("time")?);
            v.insert(
                "weekdays".into(),
                t.get("weekdays").cloned().unwrap_or(json!([])),
            );
        }
        "cron" => {
            v.insert("expr".into(), need("expr")?);
        }
        "at" => {
            v.insert("at".into(), need("at")?);
        }
        _ => {
            v.insert("kind".into(), json!("webhook"));
            for k in ["filters", "coalesce_seconds", "coalesce_key"] {
                if let Some(x) = t.get(k) {
                    v.insert(k.into(), x.clone());
                }
            }
        }
    }
    serde_json::from_value(Value::Object(v)).map_err(|e| ToolError::other(format!("trigger: {e}")))
}

/// Whether a call is about the caller's routines: it says so, its action wakes the assistant, or it's the
/// assistant's and names no project.
fn wants_routines(caller: &Caller, args: &Map<String, Value>) -> bool {
    let assistants = caller.task.as_ref().is_some_and(|t| {
        t.kind == TaskKind::Task
            && matches!(t.task_type, Some(TaskType::Assistant | TaskType::Routine))
    });
    flag(args, "routines")
        || args
            .get("action")
            .and_then(|a| a.get("kind"))
            .and_then(Value::as_str)
            == Some("message_assistant")
        || (given(args, "project_id").is_none() && assistants)
}

/// The guards an agent gives: left out keeps, null clears.
fn guards_of(args: &Map<String, Value>) -> Result<GuardsGiven, ToolError> {
    let mut g = GuardsGiven::default();
    if let Some(h) = args.get("active_hours") {
        g.active_hours = Some(if h.is_null() {
            None
        } else {
            Some(
                serde_json::from_value::<ActiveHoursInput>(h.clone())
                    .map_err(|e| ToolError::other(format!("active_hours: {e}")))?,
            )
        });
    }
    if let Some(p) = args.get("precheck") {
        g.precheck = Some(p.as_str().map(str::to_owned));
    }
    if let Some(b) = args.get("budget_usd") {
        g.budget_usd = Some(b.as_f64());
    }
    Ok(g)
}

/// Null clears a guard; any other null is "not given".
fn keep_guard_nulls(args: Map<String, Value>) -> Map<String, Value> {
    args.into_iter()
        .filter(|(k, v)| {
            !v.is_null() || matches!(k.as_str(), "active_hours" | "precheck" | "budget_usd")
        })
        .collect()
}

fn drop_nulls(args: Map<String, Value>) -> Map<String, Value> {
    args.into_iter().filter(|(_, v)| !v.is_null()).collect()
}

impl AutomationTools {
    fn own_profile(&self, caller: &Caller) -> Result<ProfileRow, ToolError> {
        let Some((_, task)) = caller.local() else {
            return Err(ToolError::not_found(format!(
                "profile {}",
                caller.profile.name
            )));
        };
        self.reach
            .db
            .read(|c| huntaway_store::rows::profile::get(c, &task.profile_id))
            .map_err(|e| ToolError::defect(e.to_string()))?
            .ok_or_else(|| ToolError::not_found(format!("profile {}", caller.profile.name)))
    }

    /// The caller's own profile, whose routines it can see and change.
    fn own_routines(
        &self,
        caller: &Caller,
        profile: Option<&str>,
    ) -> Result<ProfileRow, ToolError> {
        let own = self.own_profile(caller)?;
        if let Some(p) = profile
            && !same_text(p, &own.name)
            && p != own.id
        {
            return Err(ToolError::other(format!(
                "an agent can only use its own profile's routines ({})",
                own.name
            )));
        }
        Ok(own)
    }

    fn owner_of(&self, caller: &Caller, args: &Map<String, Value>) -> Result<ToolOwner, ToolError> {
        if wants_routines(caller, args) {
            let p = self.own_routines(caller, given(args, "profile").as_deref())?;
            return Ok(ToolOwner::Profile {
                id: p.id,
                name: p.name,
            });
        }
        let p = self.reach.project_or_own(
            caller,
            given(args, "project_id").as_deref(),
            given(args, "profile").as_deref(),
        )?;
        Ok(ToolOwner::Project {
            id: p.id,
            key: p.key,
            name: p.name,
        })
    }

    fn owner_of_stored(
        &self,
        caller: &Caller,
        a: &Stored,
        r: &str,
    ) -> Result<ToolOwner, ToolError> {
        let Some(project) = &a.row.project_id else {
            let Some((_, task)) = caller.local() else {
                return Err(ToolError::not_found(format!("automation {r}")));
            };
            if a.row.profile_id != task.profile_id {
                return Err(ToolError::not_found(format!("automation {r}")));
            }
            let p = self.own_profile(caller)?;
            return Ok(ToolOwner::Profile {
                id: p.id,
                name: p.name,
            });
        };
        match self.reach.project(caller, project, None) {
            Ok(p) => Ok(ToolOwner::Project {
                id: p.id,
                key: p.key,
                name: p.name,
            }),
            Err(_) => Err(ToolError::not_found(format!("automation {r}"))),
        }
    }

    /// The automation a call names: by id, or by name among the caller's routines or a project's automations.
    fn resolve(
        &self,
        caller: &Caller,
        args: &Map<String, Value>,
    ) -> Result<(Stored, ToolOwner), ToolError> {
        let r = huntaway_prompts::js::trim(
            args.get("automation_id")
                .and_then(Value::as_str)
                .unwrap_or(""),
        )
        .to_owned();
        if let Some(a) = self.automations.get_row(&r).map_err(board_told)? {
            let owner = self.owner_of_stored(caller, &a, &r)?;
            return Ok((a, owner));
        }
        if wants_routines(caller, args) {
            let own = self.own_routines(caller, given(args, "profile").as_deref())?;
            let named: Vec<Stored> = self
                .automations
                .routines_stored(&own.id)
                .map_err(board_told)?
                .into_iter()
                .filter(|a| same_text(&a.row.name, &r))
                .collect();
            return match named.as_slice() {
                [] => Err(ToolError::not_found(format!(
                    "routine {r} (use list_automations with routines=true)"
                ))),
                [one] => Ok((
                    one.clone(),
                    ToolOwner::Profile {
                        id: own.id,
                        name: own.name,
                    },
                )),
                _ => Err(ToolError::other(format!(
                    "there are several routines named {r}; give its id (see list_automations)"
                ))),
            };
        }
        let project = self.reach.project_or_own(
            caller,
            given(args, "project_id").as_deref(),
            given(args, "profile").as_deref(),
        )?;
        let named: Vec<Stored> = self
            .automations
            .list_stored(&project.id)
            .map_err(board_told)?
            .into_iter()
            .filter(|a| same_text(&a.row.name, &r))
            .collect();
        let key = project.key.clone();
        match named.as_slice() {
            [] => Err(ToolError::not_found(format!(
                "automation {r} in {key} (use list_automations)"
            ))),
            [one] => Ok((
                one.clone(),
                ToolOwner::Project {
                    id: project.id,
                    key: project.key,
                    name: project.name,
                },
            )),
            _ => Err(ToolError::other(format!(
                "{key} has several automations named {r}; give its id (see list_automations)"
            ))),
        }
    }

    /// The action an agent gives: a message's task named by key, and only one of the project's.
    fn action_of(
        &self,
        caller: &Caller,
        owner: &ToolOwner,
        a: &Map<String, Value>,
        profile: Option<&str>,
    ) -> Result<ActionInput, ToolError> {
        let kind = a
            .get("kind")
            .and_then(Value::as_str)
            .unwrap_or("message_assistant");
        let mut v = Map::new();
        v.insert("kind".into(), json!(kind));
        match kind {
            "create_task" => {
                if !a.contains_key("title") {
                    return Err(missing("action", "title"));
                }
                for k in [
                    "title",
                    "description",
                    "task_type",
                    "labels",
                    "claude_config_id",
                    "model",
                    "effort",
                    "status",
                    "start",
                ] {
                    if let Some(x) = a.get(k) {
                        v.insert(k.into(), x.clone());
                    }
                }
            }
            "send_to_task" => {
                let Some(task) = a.get("task_id").and_then(Value::as_str) else {
                    return Err(missing("action", "task_id"));
                };
                let Some(message) = a.get("message") else {
                    return Err(missing("action", "message"));
                };
                let mut task_id = huntaway_prompts::js::trim(task).to_owned();
                if let ToolOwner::Project { key, .. } = owner {
                    task_id = self.reach.task(caller, &task_id, profile).map_err(|e| {
                        if e.not_found {
                            ToolError::other(format!("task {task} not found in {key}"))
                        } else {
                            e
                        }
                    })?;
                }
                v.insert("task_id".into(), json!(task_id));
                v.insert("message".into(), message.clone());
            }
            _ => {
                v.insert("kind".into(), json!("message_assistant"));
                let Some(message) = a.get("message") else {
                    return Err(missing("action", "message"));
                };
                v.insert("message".into(), message.clone());
                if let Some(m) = a.get("mode") {
                    v.insert("mode".into(), m.clone());
                }
            }
        }
        serde_json::from_value(Value::Object(v))
            .map_err(|e| ToolError::other(format!("action: {e}")))
    }

    fn asker(caller: &Caller) -> Result<Asker, ToolError> {
        let (run, _) = caller.local().ok_or_else(|| ToolError::other("no run"))?;
        Ok(Asker::new(run.clone(), caller.call_id.clone()))
    }

    async fn list(&self, args: Map<String, Value>, caller: Caller) -> Result<Value, ToolError> {
        let owner = self.owner_of(&caller, &args)?;
        let json_of = |found: Vec<Stored>| -> Result<Vec<Value>, ToolError> {
            found
                .iter()
                .map(|a| {
                    self.approvals
                        .json(a)
                        .map(Value::Object)
                        .map_err(board_told)
                })
                .collect()
        };
        let zone = serde_json::to_value(self.automations.time_zone()).unwrap_or(Value::Null);
        Ok(match owner {
            ToolOwner::Profile { id, name } => {
                let found = self.automations.routines_stored(&id).map_err(board_told)?;
                json!({"profile": name, "routines": json_of(found)?, "time_zone": zone})
            }
            ToolOwner::Project { id, key, name } => {
                let found = self.automations.list_stored(&id).map_err(board_told)?;
                json!({"project": {"id": id, "key": key, "name": name}, "automations": json_of(found)?, "time_zone": zone})
            }
        })
    }

    async fn create(&self, args: Map<String, Value>, caller: Caller) -> Result<Value, ToolError> {
        let asker = Self::asker(&caller)?;
        let out = self
            .approvals
            .create(&asker, || {
                let owner = self.owner_of(&caller, &args).map_err(tool_fail)?;
                let trigger = args
                    .get("trigger")
                    .and_then(Value::as_object)
                    .cloned()
                    .unwrap_or_default();
                let action = args
                    .get("action")
                    .and_then(Value::as_object)
                    .cloned()
                    .unwrap_or_default();
                Ok(CreationRequest {
                    name: args.get("name").and_then(Value::as_str).map(str::to_owned),
                    trigger: Some(trigger_of(&trigger).map_err(tool_fail)?),
                    action: Some(
                        self.action_of(
                            &caller,
                            &owner,
                            &action,
                            given(&args, "profile").as_deref(),
                        )
                        .map_err(tool_fail)?,
                    ),
                    enabled: args.get("enabled").and_then(Value::as_bool),
                    guards: guards_of(&args).map_err(tool_fail)?,
                    generate_secret: flag(&args, "generate_secret"),
                    reason: given(&args, "reason"),
                    owner,
                })
            })
            .await
            .map_err(told)?;
        Ok(Value::Object(out))
    }

    async fn update(&self, args: Map<String, Value>, caller: Caller) -> Result<Value, ToolError> {
        let asker = Self::asker(&caller)?;
        let out = self
            .approvals
            .update(&asker, || {
                let (automation, owner) = self.resolve(&caller, &args).map_err(tool_fail)?;
                let trigger = match args.get("trigger").and_then(Value::as_object) {
                    None => None,
                    Some(t) => Some(trigger_of(t).map_err(tool_fail)?),
                };
                let action = match args.get("action").and_then(Value::as_object) {
                    None => None,
                    Some(a) => Some(
                        self.action_of(&caller, &owner, a, given(&args, "profile").as_deref())
                            .map_err(tool_fail)?,
                    ),
                };
                Ok(ChangeRequest {
                    automation,
                    name: args.get("name").and_then(Value::as_str).map(str::to_owned),
                    trigger,
                    action,
                    enabled: args.get("enabled").and_then(Value::as_bool),
                    guards: guards_of(&args).map_err(tool_fail)?,
                    generate_secret: flag(&args, "generate_secret"),
                    remove_secret: flag(&args, "remove_secret"),
                    rotate_url: flag(&args, "rotate_url"),
                    reason: given(&args, "reason"),
                    owner,
                })
            })
            .await
            .map_err(told)?;
        Ok(Value::Object(out))
    }

    async fn delete(&self, args: Map<String, Value>, caller: Caller) -> Result<Value, ToolError> {
        let asker = Self::asker(&caller)?;
        let out = self
            .approvals
            .delete(&asker, || {
                let (automation, owner) = self.resolve(&caller, &args).map_err(tool_fail)?;
                Ok(DeletionRequest {
                    automation,
                    owner,
                    reason: given(&args, "reason"),
                })
            })
            .await
            .map_err(told)?;
        Ok(Value::Object(out))
    }

    async fn run(&self, args: Map<String, Value>, caller: Caller) -> Result<Value, ToolError> {
        let (a, _) = self.resolve(&caller, &args)?;
        let run = self
            .automations
            .run_now(a.id(), args.get("payload").cloned(), given(&args, "event"))
            .await
            .map_err(board_told)?;
        serde_json::to_value(run).map_err(|e| ToolError::defect(e.to_string()))
    }
}

fn tool_fail(e: ToolError) -> ToolFail {
    if e.not_found {
        ToolFail::NotFound(e.message)
    } else if e.defect {
        ToolFail::Defect(e.message)
    } else {
        ToolFail::Other(e.message)
    }
}

/// Puts the automation tools in their stubs' places on the board's server.
pub fn register(
    servers: &McpServers,
    automations: Arc<Automations>,
    permissions: Arc<huntaway_runs::permissions::Permissions>,
    host_name: &str,
) {
    let tools = Arc::new(AutomationTools {
        approvals: AutomationApprovals {
            automations: automations.clone(),
            permissions,
            host_name: host_name.to_owned(),
        },
        reach: Reach {
            db: automations.db.clone(),
            host_name: host_name.to_owned(),
        },
        automations,
    });
    let mut out = vec![];
    for name in [
        "list_automations",
        "create_automation",
        "update_automation",
        "delete_automation",
        "run_automation",
    ] {
        let Some(mut def) = ToolDef::built_in(BOARD_SERVER, name) else {
            continue;
        };
        // The arguments are tidied (nulls dropped, but for the guards' on a create or update) before they're decoded,
        // as `boardTool` does: so the decoding is the handler's.
        let node = def.params.take();
        let tools = tools.clone();
        out.push(RegisteredTool::new(def, move |args, caller| {
            let tools = tools.clone();
            let node = node.clone();
            async move {
                let args = if matches!(name, "create_automation" | "update_automation") {
                    keep_guard_nulls(args)
                } else {
                    drop_nulls(args)
                };
                if let Some(node) = &node
                    && let Err(why) = params::decode(node, &Value::Object(args.clone()))
                {
                    return Err(ToolError::other(format!(
                        "{name}'s arguments don't fit its schema: {why}"
                    )));
                }
                own_thread(&caller, name)?;
                match name {
                    "list_automations" => tools.list(args, caller).await,
                    "create_automation" => tools.create(args, caller).await,
                    "update_automation" => tools.update(args, caller).await,
                    "delete_automation" => tools.delete(args, caller).await,
                    _ => tools.run(args, caller).await,
                }
            }
        }));
    }
    servers.add(BOARD_SERVER, out);
}
