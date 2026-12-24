//! Pens: groups of a profile's tasks, each with a thread of its own.

use rusqlite::{Connection, params};
use serde_json::json;

use super::kind;
use super::repo::{self, Edit, Family, NewRow, put};
use crate::app::App;
use crate::contract::types::{ConflictReason, NewPen, Pen, PenColor, PenPatch, Status, Task, TaskPatch, TaskType};
use crate::error::{Error, Res, conflict, invalid, not_found};
use crate::platform::changes::{Actor, Change};
use crate::platform::db::Tx;
use crate::platform::row::{Cols, Rows};
use crate::platform::text::{some, uuid};
use crate::platform::time;

pub const NAME_MAX: usize = 60;

const SELECT: &str = "SELECT p.id, p.profile_id, p.name, p.position, p.active, p.thread_id, p.color, p.created_at, p.updated_at,
  (SELECT COUNT(*) FROM tasks t WHERE t.pen_id = p.id AND t.kind = 'task') AS task_count
  FROM (SELECT *, iif(color IN ('blue', 'orange', 'green', 'pink', 'violet', 'teal', 'amber', 'red', 'lime', 'indigo'), color, 'blue') AS hue FROM pens) p";

fn read(c: &Connection, rest: &str, with: impl rusqlite::Params) -> Res<Vec<Pen>> {
    c.rows(&format!("{} {rest}", SELECT.replace("p.color,", "p.hue AS color,")), with)
}
pub fn all(c: &Connection) -> Res<Vec<Pen>> {
    read(c, "ORDER BY p.profile_id, p.position, p.created_at", [])
}
pub fn of_profile(c: &Connection, profile: &str) -> Res<Vec<Pen>> {
    read(c, "WHERE p.profile_id = ? ORDER BY p.position, p.created_at", [profile])
}
pub fn get(c: &Connection, id: &str) -> Res<Option<Pen>> {
    Ok(read(c, "WHERE p.id = ?", [id])?.into_iter().next())
}
fn need(c: &Connection, id: &str) -> Res<Pen> {
    get(c, id)?.ok_or_else(|| not_found("pen", id))
}
pub fn by_name(c: &Connection, profile: &str, name: &str) -> Res<Option<Pen>> {
    Ok(read(c, "WHERE p.profile_id = ? AND p.name = ? COLLATE NOCASE", [profile, name.trim()])?.into_iter().next())
}

pub fn check_name(name: &str) -> Res<String> {
    let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
    if name.is_empty() {
        return Err(invalid("name", "a pen's name must be a non-empty string"));
    }
    if name.chars().count() > NAME_MAX { Err(invalid("name", format!("a pen's name can be {NAME_MAX} characters at most"))) } else { Ok(name) }
}

/// The colour that the fewest pens have.
fn next_color(pens: &[Pen]) -> PenColor {
    let used = |c: &&PenColor| pens.iter().filter(|p| p.color == **c).count();
    PenColor::ALL.iter().min_by_key(used).copied().unwrap_or(PenColor::Blue)
}

fn changed(t: &Tx<'_>, profile: &str) -> Res<()> {
    t.emit(json!({"type": "pens", "profile_id": profile, "pens": of_profile(t, profile)?}));
    Ok(())
}

fn insert(t: &Tx<'_>, profile: &str, name: &str, active: bool, color: Option<PenColor>) -> Res<String> {
    let id = uuid();
    let color = color.unwrap_or(next_color(&of_profile(t, profile)?));
    t.run(
        "INSERT INTO pens (id, profile_id, name, position, active, color, created_at, updated_at)
          VALUES (?1, ?2, ?3, (SELECT COALESCE(MAX(position), 0) + 1 FROM pens WHERE profile_id = ?2), ?4, ?5, ?6, ?6)",
        params![id, profile, name, active, color, time::now()],
    )?;
    changed(t, profile)?;
    Ok(id)
}

/// The profile's pen of this name, made when there is none.
pub fn named(t: &Tx<'_>, profile: &str, name: &str) -> Res<String> {
    match by_name(t, profile, name)? {
        Some(pen) => Ok(pen.id),
        None => insert(t, profile, name, true, None),
    }
}

const ON_BOARD: &str = "only a task on the board can be in a pen";

/// The name of the pen a new task is wanted in.
pub fn of_new(task: &Task, name: Option<&String>) -> Res<Option<String>> {
    let Some(name) = name.and_then(|n| some(n)) else { return Ok(None) };
    if kind::of(task).can_be_in_pen() { check_name(&name).map(Some) } else { Err(invalid("pen", ON_BOARD)) }
}

/// The pen a change puts a task in: none when it leaves that alone.
pub fn of_patch(t: &Tx<'_>, task: &Task, patch: &TaskPatch) -> Res<Option<Option<String>>> {
    let can = kind::of(task).can_be_in_pen();
    if let Some(name) = &patch.pen {
        let Some(name) = name.as_ref().and_then(|n| some(n)) else { return Ok(Some(None)) };
        if !can {
            return Err(invalid("pen", ON_BOARD));
        }
        return named(t, &task.profile_id, &check_name(&name)?).map(|id| Some(Some(id)));
    }
    let Some(id) = &patch.pen_id else { return Ok(None) };
    let Some(id) = id.as_ref().and_then(|i| some(i)) else { return Ok(Some(None)) };
    if !can {
        return Err(invalid("pen_id", ON_BOARD));
    }
    match get(t, &id)? {
        Some(pen) if pen.profile_id == task.profile_id => Ok(Some(Some(pen.id))),
        _ => Err(not_found("pen", &id)),
    }
}

fn taken(name: &str) -> Error {
    conflict(ConflictReason::DuplicateName, format!("there's a pen named {name} already"))
}

pub fn list(app: &App, profile: &str) -> Res<Vec<Pen>> {
    app.read(|t| {
        crate::profiles::need(t, profile)?;
        of_profile(t, profile)
    })
}

pub fn create(app: &App, input: &NewPen) -> Res<Pen> {
    let name = check_name(&input.name)?;
    app.tx(|t| {
        crate::profiles::need(t, &input.profile_id)?;
        if by_name(t, &input.profile_id, &name)?.is_some() {
            return Err(taken(&name));
        }
        let id = insert(t, &input.profile_id, &name, input.active.unwrap_or(true), input.color.flatten())?;
        need(t, &id)
    })
}

fn thread_title(name: &str) -> String {
    format!("Pen: {name}")
}

pub async fn update(app: &App, id: &str, patch: &PenPatch) -> Res<Pen> {
    let name = patch.name.as_deref().map(check_name).transpose()?;
    let (before, after) = app.tx(|t| {
        let before = need(t, id)?;
        if let Some(name) = &name
            && by_name(t, &before.profile_id, name)?.is_some_and(|other| other.id != id)
        {
            return Err(taken(name));
        }
        let mut cols = Cols::new().set("updated_at", time::now());
        cols.put_given("name", &name);
        cols.put_given("active", &patch.active);
        cols.put_given("color", &patch.color);
        t.update("pens", id, &cols)?;
        if let Some(index) = patch.index {
            let mut order: Vec<String> = of_profile(t, &before.profile_id)?.into_iter().map(|p| p.id).filter(|p| p != id).collect();
            order.insert(usize::try_from(index).unwrap_or(0).min(order.len()), id.to_owned());
            for (i, pen) in order.iter().enumerate() {
                t.run("UPDATE pens SET position = ? WHERE id = ?", params![i64::try_from(i + 1).unwrap_or(0), pen])?;
            }
        }
        changed(t, &before.profile_id)?;
        let after = need(t, id)?;
        Ok((before, after))
    })?;
    if let Some(thread) = after.thread_id.as_ref().filter(|_| after.name != before.name) {
        let title = thread_title(&after.name);
        let rename = |t: &Task| {
            let mut edit = Edit::of(t);
            put!(edit.title = title.clone());
            (t.title != title).then_some(edit)
        };
        super::unless_gone(super::change(app, thread, Actor::Board, rename).await)?;
    }
    Ok(after)
}

/// Deletes a pen, its tasks staying where they are. Answers which they were.
pub async fn delete(app: &App, id: &str, by: Actor) -> Res<Vec<String>> {
    let (thread, left) = app.tx(|t| {
        let pen = need(t, id)?;
        if let (Actor::Agent(Some(task)), Some(thread)) = (&by, &pen.thread_id)
            && task == thread
        {
            return Err(conflict(ConflictReason::InUse, "a pen's thread can't delete its pen: the user does that from the board"));
        }
        let left: Vec<String> = t.list("UPDATE tasks SET pen_id = NULL WHERE pen_id = ? RETURNING id", [id])?;
        t.run("DELETE FROM pens WHERE id = ?", [id])?;
        for after in repo::many(t, &left)? {
            repo::told(t, &after);
            let before = Task { pen_id: Some(id.to_owned()), ..after.clone() };
            t.change(Change::Task { before: Some(Box::new(before)), after: Some(Box::new(after)), cause: by.clone(), notes: vec![] });
        }
        changed(t, &pen.profile_id)?;
        let thread = pen.thread_id.as_deref().map(|id| repo::get(t, id)).transpose()?.flatten();
        Ok((thread.filter(|t| t.task_type == Some(TaskType::Pen)), left))
    })?;
    if let Some(thread) = thread {
        match super::delete(app, &thread.id, by).await {
            Err(Error::NotFound { .. } | Error::Conflict { .. }) | Ok(()) => {}
            Err(e) => return Err(e),
        }
    }
    Ok(left)
}

/// The config a thread of the profile's own starts with.
pub fn thread_config(t: &Tx<'_>, profile: &str) -> Res<Option<String>> {
    let picked = crate::profiles::need(t, profile)?.threads_config_id;
    let configs = repo::configs(t, profile, None)?;
    Ok(crate::profiles::picked(&configs, picked.as_deref()).map(str::to_owned))
}

fn insert_thread(t: &Tx<'_>, profile: &str, task_type: TaskType, title: String) -> Res<Task> {
    let mut edit = Edit::of(&Task { profile_id: profile.to_owned(), ..Task::default() });
    put!(edit.title = title);
    put!(edit.description = String::new());
    put!(edit.status = Status::Todo);
    put!(edit.use_worktree = false);
    put!(edit.task_type = Some(task_type));
    put!(edit.title_pinned = true);
    put!(edit.claude_config_id = thread_config(t, profile)?);
    let task = repo::insert(t, &uuid(), &NewRow { family: Family::Scratch, edit, generate_title: false }, &time::now())?;
    repo::told(t, &task);
    Ok(task)
}

/// The thread for all of a profile's pens.
pub fn root_thread(app: &App, profile: &str) -> Res<Task> {
    let find = |t: &Tx<'_>| -> Res<Option<Task>> {
        Ok(repo::wanted(t, "t.profile_id = ? AND t.project_id IS NULL AND t.kind = 'task' AND t.task_type = 'pens' ORDER BY t.position LIMIT 1", [profile])?
            .pop())
    };
    if let Some(task) = app.read(find)? {
        return Ok(task);
    }
    app.tx(|t| match find(t)? {
        Some(task) => Ok(task),
        None => insert_thread(t, profile, TaskType::Pens, "Pens".into()),
    })
}

/// A pen's own thread.
pub fn pen_thread(app: &App, id: &str) -> Res<Task> {
    app.tx(|t| {
        let pen = need(t, id)?;
        if let Some(thread) = pen.thread_id.as_deref().map(|id| repo::get(t, id)).transpose()?.flatten() {
            return Ok(thread);
        }
        let task = insert_thread(t, &pen.profile_id, TaskType::Pen, thread_title(&pen.name))?;
        t.update("pens", id, &Cols::new().set("thread_id", &task.id).set("updated_at", time::now()))?;
        changed(t, &pen.profile_id)?;
        Ok(task)
    })
}
