//! The board's reads for the RPCs this server answers, over `huntaway-store`'s rows: tasks (apps/server/src/tasks/
//! TaskRepo.ts, TaskRefs.ts), pens (PenRepo.ts), projects (projects/ProjectRepo.ts), profiles and agent configs
//! (profiles/ProfileRepo.ts, AgentConfigs.ts), host settings (settings/HostSettings.ts), usage (profiles/Usage.ts), the
//! board's approvals (permissions/Permissions.ts), and the snapshot over them all (board/Board.ts).
//!
//! The SQL is the store's (`huntaway_store::rows`); what is here is how a row becomes its wire type. A row serializes
//! as its columns by name, which are the wire type's field names: what the wire adds (a task's `key`, its
//! `queued_message` and `steering`) or reads otherwise (a null list column as `[]`) is changed in that JSON, and the
//! wire type is decoded from it. So this module depends on the protocol's types only by their JSON, the contract's.
//!
//! These reads move to `huntaway-board` with R1.4.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use huntaway_board::usage::Usages;
use huntaway_platform::db::Db;
use huntaway_platform::events::Events;
use huntaway_protocol::domain::approval::fits;
use huntaway_protocol::domain::{
    AgentConfig, Approval, BoardSnapshot, HostSettings, Profile, Project, ProjectsGet,
    ProjectsList, Task, TaskFilter, Usage,
};
use huntaway_protocol::errors::RpcError;
use huntaway_store::rows::json::{Agent, Status, TaskKind};
use huntaway_store::rows::task::{Family, QueueRow, SteerRow, TaskRow};
use huntaway_store::rows::{agent_config, pen, permission, profile, project, settings, task};
use rusqlite::Connection;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value, json};

/// Why a read failed: an error a method answers with (`NotFound`), or a defect (a database that can't be read, a row
/// that doesn't decode), which the RPC answers with as a `Die`.
#[derive(Debug, Clone, PartialEq)]
pub enum Fail {
    Error(RpcError),
    Defect(String),
}

impl From<rusqlite::Error> for Fail {
    fn from(e: rusqlite::Error) -> Self {
        Fail::Defect(format!("database: {e}"))
    }
}

impl From<huntaway_store::Error> for Fail {
    fn from(e: huntaway_store::Error) -> Self {
        Fail::Defect(format!("database: {e}"))
    }
}

impl From<RpcError> for Fail {
    fn from(e: RpcError) -> Self {
        Fail::Error(e)
    }
}

/// The board's reads, over the server's database.
pub struct Board {
    db: Arc<Db>,
    /// The home folder `~` in a config's folder stands for (`settings_api_url`); none for a test's database, which
    /// reads no config folder.
    home: Option<PathBuf>,
    /// The configs' subscription usage (`Usage`): fetched for `host.usage`, what's known in the snapshot.
    pub usage: Arc<Usages>,
}

impl Board {
    pub fn new(db: Arc<Db>, home: Option<PathBuf>) -> Board {
        let usage = Arc::new(Usages::new(db.clone(), home.clone().unwrap_or_default()));
        Board { db, home, usage }
    }

    /// A database in memory made from `sql` (a `sqlite3 .dump`), for tests. It reads no config folder: every
    /// `settings_api_url` is null.
    pub fn from_sql(sql: &str) -> Result<Board, Fail> {
        let conn = Connection::open_in_memory()?;
        conn.execute_batch(sql)?;
        let db = Db::new(conn, None, Arc::new(Events::new()));
        Ok(Board::new(Arc::new(db), None))
    }

    fn read<A>(&self, f: impl FnOnce(&Connection) -> Result<A, Fail>) -> Result<A, Fail> {
        self.db.read(|c| f(c))
    }

    /// Everything the board holds for this host, read in one transaction, as at `seq` (`Board.snapshot`).
    pub fn snapshot(&self, seq: i64) -> Result<BoardSnapshot, Fail> {
        self.read(|c| {
            let tx = c.unchecked_transaction()?;
            let profiles = profiles(c)?;
            let mut projects = vec![];
            let mut archived_projects = vec![];
            for p in &profiles {
                for project in projects_of(c, &p.id)? {
                    if project.archived_at.is_some() {
                        archived_projects.push(project);
                    } else {
                        projects.push(project);
                    }
                }
            }
            let configs = agent_config::list(c)?;
            let snapshot = BoardSnapshot {
                r#type: Default::default(),
                seq,
                profiles,
                usage: self.usage.snapshot(&configs),
                configs: wire_configs(&configs, self.home.as_deref())?,
                projects,
                archived_projects,
                tasks: tasks(c, task::on_board(c)?)?,
                pens: pen::all(c)?
                    .iter()
                    .map(|p| wire("pen", p))
                    .collect::<Result<_, _>>()?,
                settings: host_settings(c)?,
                approvals: approvals(c)?,
            };
            tx.finish()?;
            Ok(snapshot)
        })
    }

    /// `tasks.list`: `NotFound("project", id)` for a project that isn't here.
    pub fn tasks_list(&self, filter: &TaskFilter) -> Result<Vec<Task>, Fail> {
        let on = |b: &Option<bool>| *b == Some(true);
        self.read(|c| {
            let rows = match filter {
                TaskFilter::ByProject { project_id, kind } => {
                    if project::get(c, project_id)?.is_none() {
                        return Err(RpcError::not_found("project", project_id.as_str()).into());
                    }
                    let kind = match kind {
                        Some(k) => {
                            let text = serde_json::to_value(k).unwrap_or(Value::Null);
                            text.as_str()
                                .and_then(TaskKind::parse)
                                .unwrap_or(TaskKind::Task)
                        }
                        None => TaskKind::Task,
                    };
                    task::of_project(c, project_id, kind)?
                }
                TaskFilter::ByProfile {
                    profile_id,
                    include_assistant,
                } => task::of_profile(c, profile_id, on(include_assistant))?,
                TaskFilter::Projectless {
                    profile_id,
                    include_assistant,
                    include_pens,
                    include_pen_threads,
                } => task::projectless(
                    c,
                    profile_id,
                    on(include_assistant),
                    on(include_pens),
                    on(include_pen_threads),
                )?,
            };
            tasks(c, rows)
        })
    }

    /// `tasks.get`: by id; by key (`HE-2`, any case), the project's or one it had before, or `G-n`, `S-n`, `A-n` for a
    /// profile's tasks in no project; either as `<profile>:<ref>` (`TaskRefs.resolve`). `NotFound("task", ref)` when
    /// none, or when a key names tasks on several boards.
    pub fn tasks_get(&self, reference: &str) -> Result<Task, Fail> {
        self.read(|c| resolve(c, reference))
    }

    /// `profiles.list`: oldest first.
    pub fn profiles_list(&self) -> Result<Vec<Profile>, Fail> {
        self.read(profiles)
    }

    /// `configs.list`: as the snapshot has them.
    pub fn configs_list(&self) -> Result<Vec<AgentConfig>, Fail> {
        self.read(|c| wire_configs(&agent_config::list(c)?, self.home.as_deref()))
    }

    /// `host.settings`.
    pub fn host_settings(&self) -> Result<HostSettings, Fail> {
        self.read(host_settings)
    }

    /// `host.usage`: every config that shows its usage, those not fetched lately fetched first.
    pub async fn usage(&self, refresh: bool) -> Result<Vec<Usage>, Fail> {
        Ok(self.usage.list(refresh).await)
    }

    /// `projects.list`: a profile's projects by name, its archived ones with `archived: true`. `NotFound("profile",
    /// id)` for a profile that isn't here.
    pub fn projects_list(&self, payload: &ProjectsList) -> Result<Vec<Project>, Fail> {
        self.read(|c| {
            if profile::get(c, &payload.profile_id)?.is_none() {
                return Err(RpcError::not_found("profile", payload.profile_id.as_str()).into());
            }
            let archived = payload.archived == Some(true);
            Ok(projects_of(c, &payload.profile_id)?
                .into_iter()
                .filter(|p| p.archived_at.is_some() == archived)
                .collect())
        })
    }

    /// `projects.get`, as stored. (The TS server looks at the folder again first, `is_git` and `has_commits`, and
    /// writes a change; this server doesn't yet.)
    pub fn projects_get(&self, payload: &ProjectsGet) -> Result<Project, Fail> {
        self.read(|c| match project::get(c, &payload.id)? {
            Some(row) => wire_project(&row),
            None => Err(RpcError::not_found("project", payload.id.as_str()).into()),
        })
    }
}

// ---- rows to the wire ------------------------------------------------------------------------------------------

/// A row's columns as JSON, by name.
fn columns(row: &impl Serialize) -> Result<Map<String, Value>, Fail> {
    match serde_json::to_value(row) {
        Ok(Value::Object(map)) => Ok(map),
        Ok(_) => Err(Fail::Defect("a row that isn't an object".into())),
        Err(e) => Err(Fail::Defect(format!("a row that doesn't encode: {e}"))),
    }
}

/// The wire type `T` from its fields' JSON.
fn decode<T: DeserializeOwned>(what: &str, fields: Map<String, Value>) -> Result<T, Fail> {
    serde_json::from_value(Value::Object(fields))
        .map_err(|e| Fail::Defect(format!("{what} doesn't fit the contract: {e}")))
}

fn wire<T: DeserializeOwned>(what: &str, row: &impl Serialize) -> Result<T, Fail> {
    decode(what, columns(row)?)
}

/// A null list column reads as an empty list (`JsonColumn(…, [])`).
fn empty_lists(fields: &mut Map<String, Value>, names: &[&str]) {
    for name in names {
        if let Some(v) = fields.get_mut(*name)
            && v.is_null()
        {
            *v = json!([]);
        }
    }
}

/// Whether a message counts as another agent's rather than the user's (`fromAgent`).
fn from_agent(source: &str, text: &str) -> bool {
    source == "agent" || source == "routine" || (source == "automation" && !text.trim().is_empty())
}

fn steer(s: &SteerRow) -> Value {
    let source = s.source.as_str();
    let mut fields = Map::new();
    fields.insert("id".into(), json!(s.id));
    fields.insert("text".into(), json!(s.text));
    fields.insert("from_agent".into(), json!(from_agent(source, &s.text)));
    fields.insert("run_id".into(), json!(s.run_id));
    fields.insert("written".into(), json!(s.written));
    if let Some(run) = &s.automation_run_id {
        fields.insert("routine_runs".into(), json!([run]));
    }
    if source == "routine" || source == "automation" {
        fields.insert("routine".into(), json!(true));
    }
    Value::Object(fields)
}

/// The wire `Task` of a row (`toTask`): its key from its project's key and number, `queued_message` the queue's texts
/// joined with a blank line, and `steering` the steer rows.
fn wire_task(
    row: &TaskRow,
    project_key: Option<&str>,
    queue: &[QueueRow],
    steers: &[SteerRow],
) -> Result<Task, Fail> {
    let mut fields = columns(row)?;
    empty_lists(
        &mut fields,
        &["external_links", "todos", "tracked", "servers"],
    );
    fields.insert("key".into(), json!(task::key(row, project_key)));
    fields.insert("queued_message".into(), json!(task::queued_message(queue)));
    fields.insert(
        "steering".into(),
        Value::Array(steers.iter().map(steer).collect()),
    );
    decode("task", fields)
}

/// Rows as wire tasks, with their projects' keys, queues and steers read once for all of them.
fn tasks(c: &Connection, rows: Vec<TaskRow>) -> Result<Vec<Task>, Fail> {
    if rows.is_empty() {
        return Ok(vec![]);
    }
    let keys = project::keys(c)?;
    let (queues, steers) = if rows.len() == 1 {
        let id = &rows[0].id;
        (
            HashMap::from([(id.clone(), task::queued(c, id)?)]),
            HashMap::from([(id.clone(), task::steers(c, id)?)]),
        )
    } else {
        (task::all_queued(c)?, task::all_steers(c)?)
    };
    rows.iter()
        .map(|t| {
            let key = t
                .project_id
                .as_ref()
                .and_then(|p| keys.get(p))
                .map(String::as_str);
            wire_task(
                t,
                key,
                queues.get(&t.id).map(Vec::as_slice).unwrap_or(&[]),
                steers.get(&t.id).map(Vec::as_slice).unwrap_or(&[]),
            )
        })
        .collect()
}

fn one_task(c: &Connection, row: TaskRow) -> Result<Task, Fail> {
    Ok(tasks(c, vec![row])?.remove(0))
}

/// `status_scripts`: a script per status; a stored value that isn't one (a script that isn't text) reads as `{}`,
/// and keys that aren't statuses are dropped.
fn status_scripts(stored: &Map<String, Value>) -> Map<String, Value> {
    let mut out = Map::new();
    for (k, v) in stored {
        if Status::parse(k).is_none() {
            continue;
        }
        if !v.is_string() {
            return Map::new();
        }
        out.insert(k.clone(), v.clone());
    }
    out
}

fn wire_project(row: &project::ProjectRow) -> Result<Project, Fail> {
    let mut fields = columns(row)?;
    empty_lists(&mut fields, &["reviewers", "summarizers"]);
    fields.insert(
        "status_scripts".into(),
        Value::Object(status_scripts(&row.status_scripts)),
    );
    decode("project", fields)
}

/// A profile's projects, archived ones too, by name whatever its case (`ProjectRepo.list`).
fn projects_of(c: &Connection, profile_id: &str) -> Result<Vec<Project>, Fail> {
    project::list(c, profile_id)?
        .iter()
        .map(wire_project)
        .collect()
}

/// Every profile, oldest first (`ProfileRepo.list`).
pub(crate) fn profiles(c: &Connection) -> Result<Vec<Profile>, Fail> {
    profile::list(c)?
        .iter()
        .map(|p| {
            let mut fields = columns(p)?;
            empty_lists(&mut fields, &["reviewers", "summarizers"]);
            decode("profile", fields)
        })
        .collect()
}

/// Every agent config as the wire has it (`AgentConfigs.list`): a command only for an ACP config, the proxy URL only
/// for Claude Code's, and its folder's settings.json's `ANTHROPIC_BASE_URL`; whether it has keys, not the keys.
pub(crate) fn wire_configs(
    configs: &[agent_config::AgentConfigRow],
    home: Option<&Path>,
) -> Result<Vec<AgentConfig>, Fail> {
    configs
        .iter()
        .map(|c| {
            let claude = c.agent == Agent::Claude;
            let acp = c.agent == Agent::Acp;
            let fields = json!({
                "id": c.id,
                "name": c.name,
                "config_dir": c.config_dir,
                "agent": c.agent,
                "command": if acp { c.command.clone() } else { None },
                "show_usage": c.show_usage,
                "restart_window": c.restart_window,
                "api_url": if claude { c.api_url.clone() } else { None },
                "has_api_key": c.api_key.is_some(),
                "has_management_key": c.management_key.is_some(),
                "settings_api_url": if claude { home.and_then(|h| settings_base_url(&c.config_dir, h)) } else { None },
                "created_at": c.created_at,
            });
            match fields {
                Value::Object(map) => decode("agent config", map),
                _ => unreachable!("a json! object"),
            }
        })
        .collect()
}

/// `~` and `~/…` as the home folder (`expandTilde`).
fn expand_tilde(path: &str, home: &Path) -> PathBuf {
    let p = path.trim();
    if p == "~" {
        return home.to_path_buf();
    }
    match p.strip_prefix("~/") {
        Some(rest) => home.join(rest),
        None => PathBuf::from(p),
    }
}

/// The http(s) `env.ANTHROPIC_BASE_URL` of the config folder's settings.json, without trailing slashes
/// (`settingsBaseUrl`); null when there is none or the file doesn't read.
fn settings_base_url(config_dir: &str, home: &Path) -> Option<String> {
    let dir = if config_dir.trim().is_empty() {
        "~/.claude"
    } else {
        config_dir
    };
    let text =
        huntaway_platform::files::read_text(expand_tilde(dir, home).join("settings.json")).ok()?;
    let value: Value = huntaway_protocol::json_text::from_str(&text).ok()?;
    let url = match value.get("env")?.get("ANTHROPIC_BASE_URL") {
        Some(Value::String(s)) => s.trim(),
        _ => return None,
    };
    let lower = url.to_ascii_lowercase();
    let after = lower
        .strip_prefix("https://")
        .or_else(|| lower.strip_prefix("http://"))?;
    if after.is_empty() || after.starts_with('/') {
        return None;
    }
    Some(url.trim_end_matches('/').to_owned())
}

/// The host's settings (`HostSettings.get`): stored values read leniently, one that doesn't fit ignored.
pub(crate) fn host_settings(c: &Connection) -> Result<HostSettings, Fail> {
    let s = settings::host_settings(c)?;
    let fields = json!({
        "default_model": s.default_model,
        "default_effort": s.default_effort,
        "default_permission_mode": s.default_permission_mode,
        "scratch_host": s.scratch_host,
        "terminal_tools": s.terminal_tools,
        "public_url": s.public_url,
        "release_prereleases": s.release_prereleases,
        "socks_proxy": s.socks_proxy,
        "settings_sync": s.settings_sync,
        "experiments": s.experiments,
        "role": s.role,
    });
    match fields {
        Value::Object(map) => decode("host settings", map),
        _ => unreachable!("a json! object"),
    }
}

/// The board's own approvals (not tool prompts) still pending, oldest first (`Permissions.approvals`). A workflow's
/// is stored as an `automation` whose input names a workflow. One whose input doesn't read as an object, or whose
/// tool doesn't fit its kind, is left out, as the contract's decoding leaves it out.
fn approvals(c: &Connection) -> Result<Vec<Approval>, Fail> {
    let mut out = vec![];
    for row in permission::pending_approvals(c)? {
        // An input stored as it came can nest up to 1024 levels: read, converted and dropped on a stack grown for it.
        let depth = huntaway_store::json_text::depth_of_text(&row.input);
        let approval = huntaway_store::json_text::on_stack_for(
            depth,
            || -> Result<Option<Approval>, Fail> {
                let input: Value = huntaway_store::json_text::from_str(&row.input)
                    .unwrap_or(Value::String(row.input.clone()));
                let kind = if row.kind == "automation"
                    && input.get("workflow").is_some_and(|w| !w.is_null())
                {
                    "workflow".to_owned()
                } else {
                    row.kind.clone()
                };
                if kind == "tool" || !input.is_object() || !fits(&kind, &row.tool_name) {
                    return Ok(None);
                }
                let fields = json!({
                    "request_id": row.id,
                    "status": row.status,
                    "note": row.note,
                    "task_id": row.task_id,
                    "created_at": row.created_at,
                    "kind": kind,
                    "tool_name": row.tool_name,
                    "input": input,
                });
                match fields {
                    Value::Object(map) => decode("approval", map).map(Some),
                    _ => Ok(None),
                }
            },
        )?;
        out.extend(approval);
    }
    Ok(out)
}

// ---- task references -------------------------------------------------------------------------------------------

/// `TaskRefs.resolve` with no caller's profile (every board reached, the RPC's case).
fn resolve(c: &Connection, reference: &str) -> Result<Task, Fail> {
    let not_found = || Fail::Error(RpcError::not_found("task", reference));
    let text = reference.trim();
    // The boards: every profile, oldest first, or the one named before a colon.
    let all: Vec<(String, String)> = profile::list(c)?
        .into_iter()
        .map(|p| (p.id, p.name))
        .collect();
    let mut boards = all.clone();
    let mut rest = text;
    if let Some(colon) = text.find(':').filter(|&i| i > 0) {
        let name = &text[..colon];
        if let Some(named) = all.iter().find(|(id, n)| same_text(n, name) || id == name) {
            rest = text[colon + 1..].trim();
            boards.retain(|(id, _)| id == &named.0);
        }
    }
    if let Some(t) = task::get(c, rest)?
        && boards.iter().any(|(id, _)| id == &t.profile_id)
    {
        return one_task(c, t);
    }
    let Some(dash) = rest.rfind('-').filter(|&d| d > 0) else {
        return Err(not_found());
    };
    let (key, n) = (&rest[..dash], &rest[dash + 1..]);
    let Some(n) = js_integer(n) else {
        return Err(not_found());
    };
    let mut found = vec![];
    for (board, _) in &boards {
        if let Some(t) = on_board(c, board, key, n)? {
            found.push(t);
        }
    }
    if found.len() == 1 {
        one_task(c, found.remove(0))
    } else {
        Err(not_found())
    }
}

/// What `Number(n)` gives for text matching `/^[+-]?\d+$/`, as a whole number.
fn js_integer(n: &str) -> Option<f64> {
    let digits = n.strip_prefix(['+', '-']).unwrap_or(n);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    n.parse::<f64>().ok()
}

fn same_text(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

/// The task with key `key-n` on board `profile` (`TaskRefs.onBoard`). Two found by a key two projects once shared
/// are a guess either way: none.
fn on_board(c: &Connection, profile: &str, key: &str, n: f64) -> Result<Option<TaskRow>, Fail> {
    for (letter, family) in [
        ("G", Family::Group),
        ("S", Family::Scratch),
        ("A", Family::Assistant),
    ] {
        if same_text(key, letter) {
            return Ok(task::numbered_projectless(c, profile, family, n)?);
        }
    }
    let mut here = vec![];
    for p in project::by_age(c, profile)? {
        if !same_text(&p.key, key) && !p.former_keys.iter().any(|f| same_text(f, key)) {
            continue;
        }
        here.extend(task::numbered(c, &p.id, n)?);
    }
    if here.len() > 1 {
        return Err(Fail::Error(RpcError::not_found(
            "task",
            format!("{key}-{}", js_number_text(n)),
        )));
    }
    Ok(here.into_iter().next())
}

/// A whole number as JavaScript writes it in a template string.
fn js_number_text(n: f64) -> String {
    if n.fract() == 0.0 && n.abs() < 1e21 {
        format!("{}", n as i64)
    } else {
        format!("{n}")
    }
}
