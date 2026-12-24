//! The tasks' rows.

use std::collections::{HashMap, HashSet};

use rusqlite::types::Value as Sql;
use rusqlite::{Connection, params, params_from_iter};
use serde::Deserialize;
use serde_json::Value;

use crate::contract::types::{Task, TaskFilter, TaskKind};
use crate::error::{Res, defect, not_found};
use crate::platform::db::Tx;
use crate::platform::row::{Cols, Rows, json};

/// A task's columns that are not of the `Task` as it is told, or are worked out here.
const OUR_OWN: &[&str] = &["key", "queued_message", "steering", "detail_omitted", "restack"];

/// The letter a task's key starts with when it has no project (`tasks::kind` says the same of a task).
const LETTER: &str = "CASE WHEN t.kind = 'review' THEN 'T' WHEN t.task_type IN ('assistant', 'routine') THEN 'A'
  WHEN t.task_type IN ('pens', 'pen', 'learning', 'scratch') THEN 'S' WHEN t.task_type = 'stack' OR t.work_dir IS NOT NULL THEN 'T'
  WHEN t.project_id IS NOT NULL THEN 'T' WHEN t.group_name IS NULL THEN 'S' ELSE 'G' END";

const TOLD: &str = "COALESCE(p.key, {LETTER}) || '-' || t.number AS key, CASE WHEN t.restack IN ('due', 'conflict') THEN t.restack END AS restack,
  (SELECT group_concat(q.text, char(10) || char(10)) FROM (SELECT text FROM task_queue WHERE task_id = t.id AND text != '' ORDER BY seq) q) AS queued_message,
  (SELECT json_group_array(json_object('id', s.id, 'text', s.text, 'run_id', s.run_id, 'written', json(iif(s.written, 'true', 'false')),
    'from_agent', json(iif(s.source IN ('agent', 'routine') OR (s.source = 'automation' AND trim(s.text, char(9, 10, 13, 32)) != ''), 'true', 'false')),
    'routine_runs', iif(s.automation_run_id IS NULL, json('null'), json_array(s.automation_run_id)),
    'routine', iif(s.source IN ('routine', 'automation'), json('true'), json('null'))))
    FROM (SELECT * FROM task_steers WHERE task_id = t.id ORDER BY seq) s) AS steering";

fn select() -> &'static str {
    static SELECT: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    SELECT.get_or_init(|| {
        let task = serde_json::to_value(Task::default()).unwrap_or_default();
        let mut names: Vec<&str> = task.as_object().into_iter().flatten().map(|(k, _)| k.as_str()).filter(|k| !OUR_OWN.contains(k)).collect();
        // The ones a default task leaves out.
        names.extend(["learning_subject_id", "assistant_project_id", "lead_id", "review_unread", "settled_at"]);
        names.sort_unstable();
        names.dedup();
        let columns = names.iter().map(|n| format!("t.{n}")).collect::<Vec<_>>().join(", ");
        format!("SELECT {columns}, {} FROM tasks t LEFT JOIN projects p ON p.id = t.project_id", TOLD.replace("{LETTER}", LETTER))
    })
}

const IN_ALL: &str = "(t.project_id IS NOT NULL OR t.task_type IS NOT 'routine')";
const ALL_ORDER: &str = "ORDER BY t.project_id, t.position, t.created_at";

/// The tasks for which this holds; what follows the condition may order them.
pub fn wanted(c: &Connection, rest: &str, with: impl rusqlite::Params) -> Res<Vec<Task>> {
    c.rows(&format!("{} WHERE {rest}", select()), with)
}

pub fn get(c: &Connection, id: &str) -> Res<Option<Task>> {
    Ok(wanted(c, "t.id = ?", [id])?.into_iter().next())
}
pub fn need(c: &Connection, id: &str) -> Res<Task> {
    get(c, id)?.ok_or_else(|| not_found("task", id))
}
pub fn exists(c: &Connection, id: &str) -> Res<bool> {
    Ok(c.count("SELECT EXISTS(SELECT 1 FROM tasks WHERE id = ?)", [id])? == 1)
}
/// So many question marks, for an `IN`.
pub fn marks(n: usize) -> String {
    vec!["?"; n].join(", ")
}
pub fn many(c: &Connection, ids: &[String]) -> Res<Vec<Task>> {
    if ids.is_empty() { Ok(vec![]) } else { wanted(c, &format!("t.id IN ({})", marks(ids.len())), params_from_iter(ids)) }
}

pub fn all(c: &Connection) -> Res<Vec<Task>> {
    wanted(c, &format!("{IN_ALL} {ALL_ORDER}"), [])
}

pub fn of_project(c: &Connection, project: &str, kind: TaskKind) -> Res<Vec<Task>> {
    wanted(c, "t.project_id = ? AND t.kind = ? ORDER BY t.position, t.created_at", params![project, kind])
}
pub fn project_tasks(c: &Connection, project: &str) -> Res<Vec<Task>> {
    of_project(c, project, TaskKind::Task)
}

pub fn list(c: &Connection, filter: &TaskFilter) -> Res<Vec<Task>> {
    let on = |b: &Option<bool>| b.unwrap_or(false);
    match filter {
        TaskFilter::ByProject { project_id, kind } => of_project(c, project_id, kind.unwrap_or(TaskKind::Task)),
        TaskFilter::ByProfile { profile_id, include_assistant } => wanted(
            c,
            "t.profile_id = ? AND t.kind = 'task' AND (? OR t.task_type IS NOT 'assistant') AND t.task_type IS NOT 'routine'
              AND t.task_type IS NOT 'pens' AND t.task_type IS NOT 'pen' ORDER BY t.project_id, t.position",
            params![profile_id, on(include_assistant)],
        ),
        TaskFilter::Projectless { profile_id, include_assistant, include_pens, include_pen_threads } => wanted(
            c,
            "t.profile_id = ? AND t.project_id IS NULL AND t.kind = 'task' AND (? OR t.task_type IS NOT 'assistant') AND t.task_type IS NOT 'routine'
              AND (? OR t.task_type IS NOT 'pens') AND (? OR t.task_type IS NOT 'pen') ORDER BY t.position",
            params![profile_id, on(include_assistant), on(include_pens), on(include_pen_threads)],
        ),
    }
}

/// What a task's number counts among.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Family {
    Project,
    Group,
    Scratch,
    Assistant,
}
impl Family {
    fn which(self) -> &'static str {
        match self {
            Self::Project => "t.project_id IS NOT NULL",
            Self::Group => "t.group_name IS NOT NULL",
            Self::Scratch => "t.task_type IN ('scratch', 'pens', 'pen', 'learning')",
            Self::Assistant => "t.task_type IN ('assistant', 'routine')",
        }
    }
}

pub fn by_number(c: &Connection, project: &str, n: i64) -> Res<Option<Task>> {
    Ok(wanted(c, "t.project_id = ? AND t.kind = 'task' AND t.number = ? ORDER BY t.position, t.created_at LIMIT 1", params![project, n])?.into_iter().next())
}
pub fn projectless_by_number(c: &Connection, profile: &str, family: Family, n: i64) -> Res<Option<Task>> {
    let rest = format!("t.profile_id = ? AND t.project_id IS NULL AND t.kind = 'task' AND {} AND t.number = ?", family.which());
    Ok(wanted(c, &rest, params![profile, n])?.into_iter().next())
}

pub fn end_position(c: &Connection, project: Option<&str>, status: impl rusqlite::ToSql) -> Res<f64> {
    let last: Option<f64> = c.one(
        "SELECT CAST(COALESCE(MAX(position), 0) + 1 AS REAL) FROM tasks WHERE project_id IS ? AND status = ? AND kind = 'task'",
        params![project, status],
    )?;
    Ok(last.unwrap_or(1.0))
}

fn next_number(c: &Connection, family: Family, profile: &str, project: Option<&str>) -> Res<i64> {
    let n = if family == Family::Project {
        c.one("UPDATE projects SET next_number = next_number + 1 WHERE id = ? RETURNING next_number - 1", [project])?
    } else {
        let sql = format!(
            "SELECT COALESCE(MAX(t.number), 0) + 1 FROM tasks t WHERE t.profile_id = ? AND t.project_id IS NULL AND t.kind = 'task' AND {}",
            family.which()
        );
        c.one(&sql, [profile])?
    };
    n.ok_or_else(|| defect("no number for the task"))
}

/// A task with some of its fields changed, and which those are: one that is set to what it was is changed too.
#[derive(Clone, Debug)]
pub struct Edit {
    pub task: Task,
    given: Vec<&'static str>,
}

/// Changes a field of an `Edit`: `put!(edit.status = Status::Done)`.
macro_rules! put {
    ($edit:ident . $field:ident = $value:expr) => {{
        $edit.task.$field = $value;
        $edit.mark(stringify!($field));
    }};
}
pub(crate) use put;

impl Edit {
    pub fn of(task: &Task) -> Self {
        Self { task: task.clone(), given: vec![] }
    }
    pub fn mark(&mut self, field: &'static str) {
        if !self.has(field) {
            self.given.push(field);
        }
    }
    pub fn unmark(&mut self, field: &str) {
        self.given.retain(|f| *f != field);
    }
    pub fn has(&self, field: &str) -> bool {
        self.given.contains(&field)
    }
    pub fn any(&self, fields: &[&str]) -> bool {
        fields.iter().any(|f| self.has(f))
    }
    pub fn is_empty(&self) -> bool {
        self.given.is_empty()
    }
    /// The same fields changed on the task as it is by now.
    pub fn onto(&self, now: &Task) -> Res<Self> {
        let (mut to, own) = (serde_json::to_value(now)?, serde_json::to_value(&self.task)?);
        for field in &self.given {
            to[*field] = own[*field].clone();
        }
        Ok(Self { task: serde_json::from_value(to)?, given: self.given.clone() })
    }
    /// The changed fields as their columns.
    pub fn cols(&self) -> Res<Cols> {
        let all = serde_json::to_value(&self.task)?;
        let mut cols = Cols::new();
        for field in &self.given {
            cols.put(field, column(&all[*field]));
        }
        Ok(cols)
    }
}

fn column(value: &Value) -> Sql {
    match value {
        Value::Null => Sql::Null,
        Value::Bool(b) => Sql::Integer(i64::from(*b)),
        Value::Number(n) => n.as_i64().map_or_else(|| Sql::Real(n.as_f64().unwrap_or_default()), Sql::Integer),
        Value::String(s) => Sql::Text(s.clone()),
        other => Sql::Text(other.to_string()),
    }
}

/// A new task's row: the task as it is wanted, and what its number counts among.
#[derive(Clone, Debug)]
pub struct NewRow {
    pub family: Family,
    pub edit: Edit,
    pub generate_title: bool,
}

pub fn insert(c: &Connection, id: &str, row: &NewRow, now: &str) -> Res<Task> {
    let task = &row.edit.task;
    let project = task.project_id.as_deref();
    let number = next_number(c, row.family, &task.profile_id, project)?;
    let position = if row.edit.has("position") { task.position } else { end_position(c, project, task.status)? };
    let mut cols = row.edit.cols()?;
    for name in ["last_activity_at", "created_at", "updated_at"] {
        cols.put(name, now);
    }
    let cols = cols
        .set("id", id)
        .set("profile_id", &task.profile_id)
        .set("project_id", project)
        .set("kind", TaskKind::Task)
        .set("number", number)
        .set("position", position);
    c.insert("tasks", &cols)?;
    need(c, id)
}

pub fn write(c: &Connection, id: &str, edit: &Edit, now: &str) -> Res<()> {
    c.update("tasks", id, &edit.cols()?.set("updated_at", now))?;
    Ok(())
}

pub fn delete(c: &Connection, id: &str) -> Res<()> {
    c.run("DELETE FROM task_queue WHERE task_id = ?", [id])?;
    c.run("DELETE FROM task_steers WHERE task_id = ?", [id])?;
    c.run("DELETE FROM tasks WHERE id = ?", [id])?;
    Ok(())
}

/// A set's tasks, its lead first.
pub fn in_set(c: &Connection, lead: &str) -> Res<Vec<Task>> {
    wanted(c, "t.id = ?1 OR t.lead_id = ?1 ORDER BY t.lead_id IS NOT NULL, t.created_at, t.rowid", [lead])
}
/// The task whose run works in this one's worktree.
pub fn held_by(c: &Connection, task: &str) -> Res<Option<Task>> {
    let rest = "t.id = (SELECT r.task_id FROM run_grants g JOIN runs r ON r.id = g.run_id WHERE g.task_id = ? AND r.status != 'exited' ORDER BY r.seq LIMIT 1)";
    Ok(wanted(c, rest, [task])?.into_iter().next())
}
pub fn review_threads(c: &Connection, task: &str) -> Res<Vec<Task>> {
    wanted(c, "t.parent_id = ? AND t.kind = 'review' ORDER BY t.created_at", [task])
}

/// The project's tasks whose last run came to its end.
pub fn finished_last(c: &Connection, project: &str) -> Res<HashSet<String>> {
    let ids = c.list(
        "SELECT t.id FROM tasks t WHERE t.project_id = ? AND t.kind = 'task'
          AND (SELECT r.finished FROM runs r WHERE r.task_id = t.id ORDER BY r.seq DESC LIMIT 1) = 1",
        [project],
    )?;
    Ok(ids.into_iter().collect())
}

/// The configs a thread of this profile, or of this project of it, may use: those that are still there.
pub fn configs(c: &Connection, profile: &str, project: Option<&str>) -> Res<Vec<String>> {
    let ids = |sql: &str, id: &str| -> Res<Vec<String>> {
        let text: Option<String> = c.one(sql, [id])?;
        Ok(text.and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default())
    };
    let mut own = match project {
        Some(id) => ids("SELECT claude_config_ids FROM projects WHERE id = ?", id)?,
        None => vec![],
    };
    if own.is_empty() {
        own = ids("SELECT claude_config_ids FROM profiles WHERE id = ?", profile)?;
    }
    let there = crate::profiles::configs::ids(c)?;
    own.retain(|id| there.contains(id));
    Ok(own)
}

pub fn group_projects(c: &Connection, profile: &str, group: &str) -> Res<i64> {
    c.count("SELECT COUNT(*) FROM projects WHERE profile_id = ? AND group_name = ? AND archived_at IS NULL", [profile, group])
}

/// A message that waits for its task's agent.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct Queued {
    pub text: String,
    pub source: String,
    pub automation_run_id: Option<String>,
    #[serde(default)]
    pub hops: i64,
}

/// Whether a message is an agent's or a routine's, rather than the user's.
pub fn from_agent(source: &str, text: &str) -> bool {
    source == "agent" || source == "routine" || (source == "automation" && !text.trim().is_empty())
}

pub fn queued(c: &Connection, task: &str) -> Res<Vec<Queued>> {
    c.rows("SELECT text, source, automation_run_id, hops FROM task_queue WHERE task_id = ? ORDER BY seq", [task])
}
pub fn enqueue(c: &Connection, task: &str, row: &Queued, now: &str) -> Res<()> {
    c.run(
        "INSERT INTO task_queue (task_id, text, source, automation_run_id, hops, created_at) VALUES (?, ?, ?, ?, ?, ?)",
        params![task, row.text, row.source, row.automation_run_id, row.hops, now],
    )?;
    Ok(())
}
pub fn take_queued(c: &Connection, task: &str) -> Res<Vec<Queued>> {
    let rows = queued(c, task)?;
    c.run("DELETE FROM task_queue WHERE task_id = ?", [task])?;
    Ok(rows)
}
/// Puts these before what waits already.
pub fn queue_ahead(c: &Connection, task: &str, rows: &[Queued], now: &str) -> Res<()> {
    if rows.is_empty() {
        return Ok(());
    }
    let later = take_queued(c, task)?;
    rows.iter().chain(&later).try_for_each(|row| enqueue(c, task, row, now))
}

/// A message given to an agent while it works.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct Steered {
    pub id: String,
    pub run_id: String,
    pub text: String,
    pub source: String,
    pub automation_run_id: Option<String>,
    pub hops: i64,
    pub written: bool,
}
pub fn steers(c: &Connection, task: &str, run: Option<&str>) -> Res<Vec<Steered>> {
    c.rows(
        "SELECT id, run_id, text, source, automation_run_id, hops, written FROM task_steers WHERE task_id = ?1 AND (?2 IS NULL OR run_id = ?2) ORDER BY seq",
        params![task, run],
    )
}
pub fn add_steer(c: &Connection, task: &str, row: &Steered, now: &str) -> Res<()> {
    c.run(
        "INSERT INTO task_steers (id, seq, task_id, run_id, text, source, automation_run_id, hops, written, created_at)
          VALUES (?1, (SELECT COALESCE(MAX(seq), 0) + 1 FROM task_steers WHERE task_id = ?2), ?2, ?3, ?4, ?5, ?6, ?7, 0, ?8)",
        params![row.id, task, row.run_id, row.text, row.source, row.automation_run_id, row.hops, now],
    )?;
    Ok(())
}
pub fn steer_written(c: &Connection, id: &str) -> Res<()> {
    c.run("UPDATE task_steers SET written = 1 WHERE id = ?", [id])?;
    Ok(())
}
pub fn take_steer(c: &Connection, task: &str, id: &str) -> Res<Option<Steered>> {
    let found = steers(c, task, None)?.into_iter().find(|s| s.id == id);
    if found.is_some() {
        c.run("DELETE FROM task_steers WHERE id = ?", [id])?;
    }
    Ok(found)
}
pub fn take_steers(c: &Connection, task: &str, run: Option<&str>) -> Res<Vec<Steered>> {
    let rows = steers(c, task, run)?;
    c.run("DELETE FROM task_steers WHERE task_id = ?1 AND (?2 IS NULL OR run_id = ?2)", params![task, run])?;
    Ok(rows)
}

/// Work an agent left running in the background, which was lost when its run ended.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, Deserialize)]
pub struct Lost {
    pub kind: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub running: Option<bool>,
}
pub fn lost_background(c: &Connection, task: &str) -> Res<Vec<Lost>> {
    let text: Option<String> = c.one("SELECT lost_background FROM tasks WHERE id = ?", [task])?;
    Ok(text.and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default())
}
pub fn set_lost_background(c: &Connection, task: &str, lost: &[Lost]) -> Res<()> {
    let last = &lost[lost.len().saturating_sub(10)..];
    let text = if last.is_empty() { None } else { json(&last) };
    c.run("UPDATE tasks SET lost_background = ? WHERE id = ?", params![text, task])?;
    Ok(())
}

/// Commits a change of a task, and tells the board of it.
pub fn commit(t: &Tx<'_>, id: &str, edit: &Edit, now: &str) -> Res<Task> {
    write(t, id, edit, now)?;
    let after = need(t, id)?;
    told(t, &after);
    Ok(after)
}
pub fn told(t: &Tx<'_>, task: &Task) {
    t.emit(serde_json::json!({"type": "task", "task": task}));
}

pub type Index<'a> = HashMap<&'a str, &'a Task>;
pub fn index(tasks: &[Task]) -> Index<'_> {
    tasks.iter().map(|t| (t.id.as_str(), t)).collect()
}
