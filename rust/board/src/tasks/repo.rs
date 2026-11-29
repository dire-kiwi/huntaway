//! The task rows the rules and the service read and write (apps/server/src/tasks/TaskRepo.ts): single statements over
//! a connection (inside `Db::tx` it is the transaction's). Writes store a change's columns as `columnsToSql` does:
//! booleans as 0/1, lists and objects as their JSON text, the rest as they are; `updated_at` with them.

use huntaway_protocol::contracts::{Status, Task};
use huntaway_store::rows::json::TaskKind;
use huntaway_store::rows::{project, task};
use rusqlite::types::Value as Sql;
use rusqlite::{Connection, OptionalExtension, params, params_from_iter};
use serde_json::{Map, Value};

use super::columns::TaskColumns;
use super::facts::{NewRow, NumberFamily, ProjectFacts};
use crate::{Fail, wire};

/// A column's value as SQLite keeps it.
pub fn to_sql(v: &Value) -> Sql {
    match v {
        Value::Null => Sql::Null,
        Value::Bool(b) => Sql::Integer(i64::from(*b)),
        Value::Number(n) => match n.as_i64() {
            Some(i) => Sql::Integer(i),
            None => Sql::Real(n.as_f64().unwrap_or(0.0)),
        },
        Value::String(s) => Sql::Text(s.clone()),
        other => Sql::Text(other.to_string()),
    }
}

/// The task by id.
pub fn get(c: &Connection, id: &str) -> Result<Option<Task>, Fail> {
    match task::get(c, id)? {
        Some(row) => Ok(Some(wire::one_task(c, row)?)),
        None => Ok(None),
    }
}

/// The task by id, which is there (read again in the transaction that wrote it).
pub fn load(c: &Connection, id: &str) -> Result<Task, Fail> {
    get(c, id)?.ok_or_else(|| Fail::Defect(format!("task {id} is gone")))
}

/// Whether the task is there, without reading it.
pub fn exists(c: &Connection, id: &str) -> Result<bool, Fail> {
    Ok(
        c.prepare_cached("SELECT EXISTS(SELECT 1 FROM tasks WHERE id = ?1)")?
            .query_row([id], |r| r.get::<_, i64>(0))?
            == 1,
    )
}

/// The tasks of these ids that are there (in no particular order, as `sql.in` gives them).
pub fn get_many(c: &Connection, ids: &[String]) -> Result<Vec<Task>, Fail> {
    let mut rows = vec![];
    for id in ids {
        if let Some(r) = task::get(c, id)? {
            if !rows.iter().any(|x: &task::TaskRow| x.id == r.id) {
                rows.push(r);
            }
        }
    }
    wire::tasks(c, rows)
}

/// A project's tasks (not its review threads), in board order.
pub fn project_tasks(c: &Connection, project_id: &str) -> Result<Vec<Task>, Fail> {
    wire::tasks(c, task::of_project(c, project_id, TaskKind::Task)?)
}

fn ids_where(c: &Connection, sql: &str, p: impl rusqlite::Params) -> Result<Vec<String>, Fail> {
    let mut s = c.prepare_cached(sql)?;
    let ids = s
        .query_map(p, |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(ids)
}

fn tasks_by_ids(c: &Connection, ids: Vec<String>) -> Result<Vec<Task>, Fail> {
    let mut rows = vec![];
    for id in ids {
        if let Some(r) = task::get(c, &id)? {
            rows.push(r);
        }
    }
    wire::tasks(c, rows)
}

/// A set across repositories (HE-117): its lead, then the tasks naming it in `lead_id` in the order they were made.
pub fn in_set(c: &Connection, lead: &str) -> Result<Vec<Task>, Fail> {
    let ids = ids_where(
        c,
        "SELECT id FROM tasks t WHERE t.id = ?1 OR t.lead_id = ?1 ORDER BY t.lead_id IS NOT NULL, t.created_at, t.rowid",
        [lead],
    )?;
    tasks_by_ids(c, ids)
}

/// HE-118: the set's lead whose live run was given `task`'s worktree as it started, or None.
pub fn held_by(c: &Connection, task_id: &str) -> Result<Option<Task>, Fail> {
    let ids = ids_where(
        c,
        "SELECT r.task_id FROM run_grants g JOIN runs r ON r.id = g.run_id
          WHERE g.task_id = ?1 AND r.status != 'exited' ORDER BY r.seq LIMIT 1",
        [task_id],
    )?;
    Ok(tasks_by_ids(c, ids)?.into_iter().next())
}

/// The review, summary and workflow-step threads under a task.
pub fn review_threads(c: &Connection, id: &str) -> Result<Vec<Task>, Fail> {
    let ids = ids_where(
        c,
        "SELECT id FROM tasks t WHERE t.parent_id = ?1 AND t.kind = 'review' ORDER BY t.created_at",
        [id],
    )?;
    tasks_by_ids(c, ids)
}

/// A position after every task in a column.
pub fn end_position(c: &Connection, project: Option<&str>, status: Status) -> Result<f64, Fail> {
    Ok(c
        .prepare_cached(
            "SELECT COALESCE(MAX(position), 0) + 1 AS n FROM tasks WHERE project_id IS ?1 AND status = ?2 AND kind = 'task'",
        )?
        .query_row(params![project, status.as_str()], |r| r.get::<_, f64>(0))?)
}

/// A project's next number, kept on the project so numbers are never reused; else the next of the task's family
/// among the profile's tasks in no project (a deleted highest number is used again).
fn next_number(c: &Connection, row: &NewRow) -> Result<i64, Fail> {
    let which = match row.family {
        NumberFamily::Project => {
            let id = row.project_id.as_deref().unwrap_or("");
            return Ok(c
                .prepare_cached(
                    "UPDATE projects SET next_number = next_number + 1 WHERE id = ?1 RETURNING next_number - 1 AS n",
                )?
                .query_row([id], |r| r.get::<_, i64>(0))
                .optional()?
                .unwrap_or(0));
        }
        NumberFamily::Group => "group_name IS NOT NULL",
        NumberFamily::Scratch => "task_type IN ('scratch', 'pens', 'pen', 'learning')",
        NumberFamily::Assistant => "task_type IN ('assistant', 'routine')",
    };
    Ok(c.query_row(
        &format!(
            "SELECT COALESCE(MAX(number), 0) + 1 AS n FROM tasks
              WHERE profile_id = ?1 AND project_id IS NULL AND kind = 'task' AND {which}"
        ),
        [&row.profile_id],
        |r| r.get(0),
    )?)
}

/// Adds a task, numbered and placed last in its column (or where its columns say).
pub fn insert(c: &Connection, id: &str, row: &NewRow, now: &str) -> Result<(), Fail> {
    let number = next_number(c, row)?;
    let position = match row.columns.position {
        Some(p) => p,
        None => end_position(
            c,
            row.project_id.as_deref(),
            row.columns.status.unwrap_or(Status::Todo),
        )?,
    };
    let mut values: Map<String, Value> = row.columns.json();
    values.insert("id".into(), Value::String(id.into()));
    values.insert("profile_id".into(), Value::String(row.profile_id.clone()));
    values.insert(
        "project_id".into(),
        row.project_id.clone().map_or(Value::Null, Value::String),
    );
    values.insert("kind".into(), Value::String("task".into()));
    values.insert("number".into(), Value::from(number));
    values.insert(
        "position".into(),
        serde_json::Number::from_f64(position).map_or(Value::Null, Value::Number),
    );
    for k in ["last_activity_at", "created_at", "updated_at"] {
        values.insert(k.into(), Value::String(now.into()));
    }
    let names: Vec<&str> = values.keys().map(String::as_str).collect();
    let marks: Vec<String> = (1..=names.len()).map(|i| format!("?{i}")).collect();
    let sql = format!(
        "INSERT INTO tasks ({}) VALUES ({})",
        names.join(", "),
        marks.join(", ")
    );
    c.execute(&sql, params_from_iter(values.values().map(to_sql)))?;
    Ok(())
}

/// Writes columns, and `updated_at`.
pub fn write(c: &Connection, id: &str, columns: &TaskColumns, now: &str) -> Result<(), Fail> {
    let mut values = columns.json();
    values.insert("updated_at".into(), Value::String(now.into()));
    let sets: Vec<String> = values
        .keys()
        .enumerate()
        .map(|(i, k)| format!("{k} = ?{}", i + 2))
        .collect();
    let sql = format!("UPDATE tasks SET {} WHERE id = ?1", sets.join(", "));
    let mut bound = vec![Sql::Text(id.into())];
    bound.extend(values.values().map(to_sql));
    c.execute(&sql, params_from_iter(bound))?;
    Ok(())
}

/// Deletes the task's queue and steer rows, then the row (the database cascades to its threads, runs and the rest).
pub fn delete(c: &Connection, id: &str) -> Result<(), Fail> {
    c.execute("DELETE FROM task_queue WHERE task_id = ?1", [id])?;
    c.execute("DELETE FROM task_steers WHERE task_id = ?1", [id])?;
    c.execute("DELETE FROM tasks WHERE id = ?1", [id])?;
    Ok(())
}

fn project_facts(row: &project::ProjectRow) -> ProjectFacts {
    ProjectFacts {
        id: row.id.clone(),
        profile_id: row.profile_id.clone(),
        name: row.name.clone(),
        key: row.key.clone(),
        former_keys: row.former_keys.clone(),
        archived: row.archived_at.is_some(),
        base_branch: row.base_branch.clone(),
        use_worktrees: row.use_worktrees,
        is_git: row.is_git,
        pr_preview_url: row.pr_preview_url.clone(),
        claude_config_ids: row.claude_config_ids.clone(),
    }
}

/// A project as a task's rules read it.
pub fn project(c: &Connection, id: &str) -> Result<Option<ProjectFacts>, Fail> {
    Ok(project::get(c, id)?.as_ref().map(project_facts))
}

/// Every project, oldest first.
pub fn projects(c: &Connection) -> Result<Vec<ProjectFacts>, Fail> {
    let ids = ids_where(c, "SELECT id FROM projects ORDER BY created_at", [])?;
    let mut out = vec![];
    for id in ids {
        if let Some(p) = project(c, &id)? {
            out.push(p);
        }
    }
    Ok(out)
}

/// A profile as a task's rules read it: its id, name and configs.
#[derive(Debug, Clone, PartialEq)]
pub struct ProfileRef {
    pub id: String,
    pub name: String,
    pub claude_config_ids: Vec<String>,
}

pub fn profile(c: &Connection, id: &str) -> Result<Option<ProfileRef>, Fail> {
    Ok(
        huntaway_store::rows::profile::get(c, id)?.map(|p| ProfileRef {
            id: p.id,
            name: p.name,
            claude_config_ids: p.claude_config_ids,
        }),
    )
}

/// The configs a thread may use: its project's if it has any, else its profile's, that exist.
pub fn configs(
    c: &Connection,
    profile_id: &str,
    of: Option<&ProjectFacts>,
) -> Result<Vec<String>, Fail> {
    let own = of
        .and_then(|p| p.claude_config_ids.clone())
        .unwrap_or_default();
    let ids = if own.is_empty() {
        profile(c, profile_id)?
            .map(|p| p.claude_config_ids)
            .unwrap_or_default()
    } else {
        own
    };
    let mut out = vec![];
    for id in ids {
        if huntaway_store::rows::agent_config::get(c, &id)?.is_some() {
            out.push(id);
        }
    }
    Ok(out)
}

/// How many of a profile's projects that aren't archived are in a group.
pub fn group_projects(c: &Connection, profile_id: &str, group: &str) -> Result<i64, Fail> {
    Ok(c.query_row(
        "SELECT COUNT(*) FROM projects WHERE profile_id = ?1 AND group_name = ?2 AND archived_at IS NULL",
        params![profile_id, group],
        |r| r.get(0),
    )?)
}
