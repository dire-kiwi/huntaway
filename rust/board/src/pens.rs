//! Pens (apps/server/src/tasks/Pens.ts; docs/plan/inventory/02-agent-support.md 2.9): a profile's named sets of tasks,
//! from any of its projects and none, which its board shows as tabs. A task is in one pen at most (`tasks.pen_id`, set
//! by the task's update). Each change emits `pens` with the profile's pens, inside the transaction that made it.

use huntaway_platform::changes::{Actor, Change};
use huntaway_platform::db::Tx;
use huntaway_platform::keyed_lock::LockKey;
use huntaway_protocol::contracts::{NewPen, Pen, PenPatch, Task, TaskKind, TaskType};
use huntaway_protocol::errors::RpcError;
use huntaway_store::rows::pen::{self, PenColumns};
use huntaway_store::rows::{profile, task};
use rusqlite::Connection;
use serde_json::json;

use crate::tasks::columns::TaskColumns;
use crate::tasks::facts::{NewRow, NumberFamily};
use crate::tasks::pen_checks::{check_pen_name, next_pen_color, reordered};
use crate::tasks::repo;
use crate::{Areas, Fail, new_id, now, wire};

/// A pen's own thread's title.
pub fn pen_thread_title(name: &str) -> String {
    format!("Pen: {name}")
}

fn pen_not_found(id: &str) -> Fail {
    Fail::Error(RpcError::not_found("pen", id))
}

fn profile_not_found(id: &str) -> Fail {
    Fail::Error(RpcError::not_found("profile", id))
}

fn taken(name: &str) -> Fail {
    Fail::Error(RpcError::Conflict {
        reason: huntaway_protocol::contracts::ConflictReason::DuplicateName,
        detail: format!("there's a pen named {name} already"),
    })
}

fn load(c: &Connection, id: &str) -> Result<Pen, Fail> {
    match pen::get(c, id)? {
        Some(row) => wire::wire_pen(&row),
        None => Err(pen_not_found(id)),
    }
}

/// Tells the boards the profile's pens changed (after the commit).
fn changed(tx: &mut Tx<'_>, profile_id: &str) -> Result<(), Fail> {
    let pens = wire::pens_of(tx, profile_id)?;
    tx.emit(
        "pens",
        [
            ("profile_id".to_owned(), json!(profile_id)),
            (
                "pens".to_owned(),
                serde_json::to_value(pens).unwrap_or_default(),
            ),
        ],
    );
    Ok(())
}

fn emit_task(tx: &mut Tx<'_>, task: &Task) {
    tx.emit(
        "task",
        [(
            "task".to_owned(),
            serde_json::to_value(task).unwrap_or_default(),
        )],
    );
}

/// The tasks of `ids` as `TaskRepo.getMany` reads them: in the order SQLite gives `t.id IN (…)`.
fn get_many(c: &Connection, ids: &[String]) -> Result<Vec<Task>, Fail> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    let marks: Vec<String> = (1..=ids.len()).map(|i| format!("?{i}")).collect();
    let sql = format!(
        "SELECT t.id FROM tasks t LEFT JOIN projects p ON p.id = t.project_id WHERE t.id IN ({})",
        marks.join(", ")
    );
    let order = c
        .prepare(&sql)?
        .query_map(rusqlite::params_from_iter(ids), |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut rows = vec![];
    for id in order {
        if let Some(r) = task::get(c, &id)? {
            rows.push(r);
        }
    }
    wire::tasks(c, rows)
}

/// The config a new pens thread starts with (`threadConfig`): the one its profile picks for its pens' threads, if
/// still one of its configs, else its first.
fn thread_config(c: &Connection, profile_id: &str) -> Result<Option<String>, Fail> {
    let picked = profile::get(c, profile_id)?.and_then(|p| p.threads_config_id);
    let configs = repo::configs(c, profile_id, None)?;
    Ok(configs
        .iter()
        .find(|c| Some(*c) == picked.as_ref())
        .or(configs.first())
        .cloned())
}

/// Adds a lasting thread of the profile's in no project, numbered among its scratch tasks (`insertThread`).
fn insert_thread(
    c: &Connection,
    id: &str,
    profile_id: &str,
    kind: TaskType,
    title: &str,
    config: Option<String>,
) -> Result<Task, Fail> {
    let row = NewRow {
        family: NumberFamily::Scratch,
        profile_id: profile_id.to_owned(),
        project_id: None,
        generate_title: false,
        // Its title stays: it isn't renamed after the user's prompts (a pen's is renamed with its pen).
        columns: TaskColumns {
            title: Some(title.to_owned()),
            description: Some(String::new()),
            status: Some(huntaway_protocol::contracts::Status::Todo),
            use_worktree: Some(false),
            task_type: Some(Some(kind)),
            title_pinned: Some(true),
            claude_config_id: Some(config),
            ..Default::default()
        },
    };
    repo::insert(c, id, &row, &now())?;
    repo::get(c, id)?.ok_or_else(|| Fail::Defect("the thread's row is gone".into()))
}

/// The profile's pens thread, if it has one (`findPensThread`).
fn find_pens_thread(c: &Connection, profile_id: &str) -> Result<Option<Task>, Fail> {
    let all = task::projectless(c, profile_id, false, true, false)?;
    match all
        .into_iter()
        .find(|t| t.task_type == Some(huntaway_store::rows::json::TaskType::Pens))
    {
        Some(row) => Ok(Some(wire::one_task(c, row)?)),
        None => Ok(None),
    }
}

impl Areas {
    /// `pens.list`: a profile's pens, in their tabs' order, each with how many tasks it has.
    pub fn pens_list(&self, profile_id: &str) -> Result<Vec<Pen>, Fail> {
        self.db.read(|c| {
            if profile::get(c, profile_id)?.is_none() {
                return Err(profile_not_found(profile_id));
            }
            wire::pens_of(c, profile_id)
        })
    }

    /// `pens.create`: a new pen at the end of the profile's tabs, with a colour its other pens don't have unless one is
    /// given. Emits `pens`.
    pub fn pens_create(&self, input: &NewPen) -> Result<Pen, Fail> {
        let name = check_pen_name(&input.name)?;
        let id = new_id();
        let at = now();
        self.db.tx(|tx| {
            if profile::get(tx, &input.profile_id)?.is_none() {
                return Err(profile_not_found(&input.profile_id));
            }
            if pen::by_name(tx, &input.profile_id, &name)?.is_some() {
                return Err(taken(&name));
            }
            let color = match input.color.flatten() {
                Some(c) => c,
                None => {
                    let used: Vec<&'static str> = pen::of_profile(tx, &input.profile_id)?
                        .iter()
                        .map(|p| p.color.as_str())
                        .collect();
                    next_pen_color(&used)
                }
            };
            pen::insert_last(
                tx,
                &id,
                &input.profile_id,
                &name,
                input.active.unwrap_or(true),
                color.as_str(),
                &at,
            )?;
            changed(tx, &input.profile_id)?;
            load(tx, &id)
        })
    }

    /// `pens.update`: renames, recolours, marks active or inactive, or moves its tab (`index`, from 0). Its thread is
    /// renamed with it. Emits `pens`.
    pub async fn pens_update(&self, id: &str, patch: &PenPatch) -> Result<Pen, Fail> {
        let name = match &patch.name {
            Some(n) => Some(check_pen_name(n)?),
            None => None,
        };
        let at = now();
        let (before, after) = self.db.tx(|tx| {
            let was = load(tx, id)?;
            if let Some(name) = &name
                && let Some(other) = pen::by_name(tx, &was.profile_id, name)?
                && other.id != id
            {
                return Err(taken(name));
            }
            let columns = PenColumns {
                name: name.clone(),
                active: patch.active,
                color: patch.color.map(|c| c.as_str().to_owned()),
                thread_id: None,
            };
            pen::update_columns(tx, id, &columns, &at)?;
            if let Some(index) = patch.index {
                let pens = pen::of_profile(tx, &was.profile_id)?;
                let ids: Vec<String> = reordered(&pens, |p| &p.id, id, index as f64)
                    .into_iter()
                    .map(|p| p.id)
                    .collect();
                pen::order(tx, &ids)?;
            }
            changed(tx, &was.profile_id)?;
            let after = load(tx, id)?;
            Ok::<_, Fail>((was, after))
        })?;
        // Its thread is named after it.
        if let Some(thread) = &after.thread_id
            && after.name != before.name
        {
            self.retitle_thread(thread, &pen_thread_title(&after.name))
                .await?;
        }
        Ok(after)
    }

    /// `Tasks.change(thread, t => t.title === title ? null : { title }, Board)`, a missing task ignored. The title is
    /// the only column, so nothing follows from it (`deriveColumns`).
    // The parent's Tasks service (`tasks_change`) replaces this.
    async fn retitle_thread(&self, thread: &str, title: &str) -> Result<(), Fail> {
        let _held = self.locks.lock(LockKey::Task(thread.to_owned())).await;
        let at = now();
        let done = self.db.tx(|tx| {
            let Some(before) = repo::get(tx, thread)? else {
                return Ok(None);
            };
            if before.title == title {
                return Ok(None);
            }
            let columns = TaskColumns {
                title: Some(title.to_owned()),
                ..Default::default()
            };
            repo::write(tx, thread, &columns, &at)?;
            let after = repo::load(tx, thread)?;
            emit_task(tx, &after);
            Ok::<_, Fail>(Some((before, after)))
        })?;
        if let Some((before, after)) = done {
            self.changes.offer(Change::TaskChanged {
                before: Some(Box::new(before)),
                after: Some(Box::new(after)),
                cause: Actor::Board,
                notes: vec![],
            });
        }
        Ok(())
    }

    /// `pens.delete`: its tasks are in no pen after (a `task` event each), then `pens`, then its own thread is deleted.
    /// A pen's thread can't delete its own pen. The tasks it left.
    pub async fn pens_delete(&self, id: &str, by: &Actor) -> Result<Vec<String>, Fail> {
        let (gone, left) = self.db.tx(|tx| {
            let gone = load(tx, id)?;
            if let Actor::Agent {
                task_id: Some(task),
            } = by
                && gone.thread_id.as_deref() == Some(task)
            {
                return Err(Fail::Error(RpcError::Conflict {
                    reason: huntaway_protocol::contracts::ConflictReason::InUse,
                    detail:
                        "a pen's thread can't delete its pen: the user does that from the board"
                            .into(),
                }));
            }
            let ids = pen::delete(tx, id)?;
            let out = get_many(tx, &ids)?;
            for t in &out {
                emit_task(tx, t);
            }
            changed(tx, &gone.profile_id)?;
            Ok::<_, Fail>((gone, out))
        })?;
        for after in &left {
            let mut before = after.clone();
            before.pen_id = Some(id.to_owned());
            self.changes.offer(Change::TaskChanged {
                before: Some(Box::new(before)),
                after: Some(Box::new(after.clone())),
                cause: by.clone(),
                notes: vec![],
            });
        }
        // Its own thread has no pen to work on.
        if let Some(thread) = &gone.thread_id {
            let found = self.db.read(|c| repo::get(c, thread))?;
            if let Some(t) = found
                && t.kind == TaskKind::Task
                && t.task_type == Some(TaskType::Pen)
            {
                // A thread gone meanwhile, or one that can't be deleted, is left.
                match self.delete_pen_thread(&t.id, by).await {
                    Ok(()) | Err(Fail::Error(_)) => {}
                    Err(e) => return Err(e),
                }
            }
        }
        Ok(left.iter().map(|t| t.id.clone()).collect())
    }

    /// `Tasks.delete` for a pen's thread (in no project, never a set's lead, with no stack or dependants): its review
    /// threads and itself go, `task_deleted` for each.
    // The parent's tasks_delete replaces this.
    async fn delete_pen_thread(&self, id: &str, by: &Actor) -> Result<(), Fail> {
        let _held = self.locks.lock(LockKey::Task(id.to_owned())).await;
        let gone = self.db.tx(|tx| {
            let Some(gone) = repo::get(tx, id)? else {
                return Err(Fail::Error(RpcError::not_found("task", id)));
            };
            let reviews = repo::review_threads(tx, id)?;
            repo::delete(tx, id)?;
            for r in reviews.iter().chain([&gone]) {
                tx.emit(
                    "task_deleted",
                    [
                        ("id".to_owned(), json!(r.id)),
                        ("project_id".to_owned(), json!(r.project_id)),
                    ],
                );
            }
            Ok::<_, Fail>(gone)
        })?;
        self.changes.offer(Change::TaskChanged {
            before: Some(Box::new(gone)),
            after: None,
            cause: by.clone(),
            notes: vec![],
        });
        Ok(())
    }

    /// `pens.thread`: the profile's pens thread, made the first time it's asked for (a `task` event when made).
    pub fn pens_thread(&self, profile_id: &str) -> Result<Task, Fail> {
        if let Some(had) = self.db.read(|c| find_pens_thread(c, profile_id))? {
            return Ok(had);
        }
        let config = self.db.read(|c| {
            if profile::get(c, profile_id)?.is_none() {
                return Err(profile_not_found(profile_id));
            }
            thread_config(c, profile_id)
        })?;
        let id = new_id();
        // Looked for again in the transaction that makes it, so two first opens make one.
        let (made, task) = self.db.tx(|tx| {
            if let Some(there) = find_pens_thread(tx, profile_id)? {
                return Ok::<_, Fail>((false, there));
            }
            Ok((
                true,
                insert_thread(tx, &id, profile_id, TaskType::Pens, "Pens", config.clone())?,
            ))
        })?;
        if made {
            self.db.events().emit(
                "task",
                [(
                    "task".to_owned(),
                    serde_json::to_value(&task).unwrap_or_default(),
                )],
            );
        }
        Ok(task)
    }

    /// `pens.penThread`: the pen's own thread, made the first time it's asked for or again once it was deleted
    /// (`task` and `pens` events when made).
    pub fn pen_thread(&self, pen_id: &str) -> Result<Task, Fail> {
        let pen = self.db.read(|c| load(c, pen_id))?;
        if let Some(thread) = &pen.thread_id
            && let Some(had) = self.db.read(|c| repo::get(c, thread))?
        {
            return Ok(had);
        }
        let config = self.db.read(|c| thread_config(c, &pen.profile_id))?;
        let id = new_id();
        let at = now();
        self.db.tx(|tx| {
            let was = load(tx, pen_id)?;
            if let Some(thread) = &was.thread_id
                && let Some(there) = repo::get(tx, thread)?
            {
                return Ok(there);
            }
            let task = insert_thread(
                tx,
                &id,
                &was.profile_id,
                TaskType::Pen,
                &pen_thread_title(&was.name),
                config.clone(),
            )?;
            pen::update_columns(
                tx,
                pen_id,
                &PenColumns {
                    thread_id: Some(Some(id.clone())),
                    ..Default::default()
                },
                &at,
            )?;
            emit_task(tx, &task);
            changed(tx, &was.profile_id)?;
            Ok(task)
        })
    }
}

#[cfg(test)]
mod tests;
