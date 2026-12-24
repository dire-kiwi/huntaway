//! A stack's own title and description, kept on its bottom task: written by a small model as the stack changes, or by
//! the user, who pins them.

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex, PoisonError};
use std::time::Duration;

use rusqlite::{Connection, params};
use tokio::task::AbortHandle;

use super::titles::{ask, head, stack_reply};
use crate::app::App;
use crate::contract::types::{StartFrom, Status, Task, TaskFilter, TaskKind};
use crate::error::{Res, invalid};
use crate::platform::changes::Actor;
use crate::platform::db::Tx;
use crate::platform::row::Rows;
use crate::platform::text::some;
use crate::prompts::stack_title::STACK_TITLE;
use crate::tasks::lanes::{stack_of, stacked_below, stacked_on};
use crate::tasks::repo::{self, Edit, put};
use crate::tasks::{self, unless_gone};
use crate::warn;

const DEBOUNCE: Duration = Duration::from_secs(5);
const RESUME: Duration = Duration::from_secs(60);
const LEVELS: usize = 30;
const DESCRIPTION_CHARS: usize = 1000;

/// What the bottom of a stack keeps for it.
#[derive(Clone, Debug, Default, PartialEq)]
struct Fields {
    title: Option<String>,
    description: Option<String>,
    pinned: bool,
    /// What the title was last written from.
    input: Option<String>,
}
impl Fields {
    fn is_any(&self) -> bool {
        *self != Self::default()
    }
}

fn input_of(c: &Connection, id: &str) -> Res<Option<String>> {
    c.one("SELECT stack_input FROM tasks WHERE id = ?", [id])
}
fn set_input(c: &Connection, id: &str, input: Option<&str>) -> Res<()> {
    c.run("UPDATE tasks SET stack_input = ? WHERE id = ?", params![input, id]).map(drop)
}
fn fields_of(c: &Connection, t: &Task) -> Res<Fields> {
    Ok(Fields { title: t.stack_title.clone(), description: t.stack_description.clone(), pinned: t.stack_pinned, input: input_of(c, &t.id)? })
}
/// The tasks a stack of this one's could be of.
fn rows_of(c: &Connection, t: &Task) -> Res<Vec<Task>> {
    let all = match &t.project_id {
        Some(project) => repo::project_tasks(c, project)?,
        None => repo::list(
            c,
            &TaskFilter::Projectless { profile_id: t.profile_id.clone(), include_assistant: None, include_pens: None, include_pen_threads: None },
        )?,
    };
    Ok(all.into_iter().filter(|x| x.kind == TaskKind::Task && x.profile_id == t.profile_id && x.project_id == t.project_id).collect())
}
fn write(t: &Tx<'_>, id: &str, f: &Fields) -> Res<Option<Task>> {
    let after = unless_gone(tasks::change_in(t, id, &Actor::Board, |now| {
        let mut edit = Edit::of(now);
        put!(edit.stack_title = f.title.clone());
        put!(edit.stack_description = f.description.clone());
        put!(edit.stack_pinned = f.pinned);
        Some(edit)
    }))?;
    set_input(t, id, f.input.as_deref())?;
    Ok(after)
}

/// Brings what is kept for a stack to its bottom task, which this gives; what a task that left it kept goes to `dropped`.
fn settle(t: &Tx<'_>, task: &Task, dropped: Option<&mut Fields>) -> Res<Option<Task>> {
    let rows = rows_of(t, task)?;
    let now = rows.iter().find(|x| x.id == task.id).unwrap_or(task);
    let Some(stack) = stack_of(&rows, now) else {
        let own = fields_of(t, now)?;
        if own.is_any() {
            write(t, &now.id, &Fields::default())?;
            if let Some(dropped) = dropped {
                *dropped = own;
            }
        }
        return Ok(None);
    };
    let bottom = stack.bottom;
    let own = fields_of(t, bottom)?;
    let mut others = vec![];
    for x in stack.levels.iter().filter(|x| x.id != bottom.id) {
        let f = fields_of(t, x)?;
        if f.is_any() {
            write(t, &x.id, &Fields::default())?;
            others.push(f);
        }
    }
    let from = if own.pinned { None } else { others.iter().find(|f| f.pinned).or_else(|| others.first().filter(|_| !own.is_any())) };
    let moved = from.map_or(Ok(None), |f| write(t, &bottom.id, f))?;
    Ok(Some(moved.unwrap_or_else(|| bottom.clone())))
}
fn hand_on(t: &Tx<'_>, bottom: &Task, dropped: &mut Fields) -> Res<()> {
    if dropped.is_any() && !fields_of(t, bottom)?.is_any() {
        write(t, &bottom.id, &std::mem::take(dropped))?;
    }
    Ok(())
}

fn input(rows: &[Task], levels: &[&Task]) -> String {
    let mut out = "<stack>\n".to_owned();
    if levels.len() > LEVELS {
        out += &format!("({} later tasks left out)\n", levels.len() - LEVELS);
    }
    for (i, t) in levels.iter().take(LEVELS).enumerate() {
        let below = stacked_below(rows, t).and_then(|l| l.task).and_then(|b| levels.iter().position(|x| x.id == b.id));
        let after = below.filter(|b| i > 0 && b + 1 != i).map(|b| format!(" lands_after=\"{}\"", b + 1)).unwrap_or_default();
        out += &format!("<task n=\"{}\"{after}>\n<title>{}</title>\n", i + 1, t.title.trim());
        if let Some(d) = some(&t.description) {
            out += &format!("<description>\n{}\n</description>\n", head(&d, DESCRIPTION_CHARS));
        }
        out += "</task>\n";
    }
    out + "</stack>"
}

async fn generate(app: &App, id: &str, force: bool) -> Res<()> {
    let asked = app.tx(|t| {
        let Some(task) = repo::get(t, id)? else { return Ok(None) };
        let Some(bottom) = settle(t, &task, None)?.filter(|b| !b.stack_pinned) else { return Ok(None) };
        let rows = rows_of(t, &bottom)?;
        let Some(stack) = stack_of(&rows, &bottom).filter(|s| force || s.levels.iter().any(|x| x.status != Status::Done)) else { return Ok(None) };
        let text = input(&rows, &stack.levels);
        let is_same = !force && input_of(t, &bottom.id)?.as_ref() == Some(&text);
        Ok((!is_same).then_some((bottom, text)))
    })?;
    let Some((bottom, text)) = asked else { return Ok(()) };
    let mut got = None;
    for _ in 0..2 {
        if got.is_none() {
            got = ask(app, &bottom, STACK_TITLE, &text).await.ok().and_then(|reply| stack_reply(&reply));
        }
    }
    let Some((title, description)) = got else {
        warn!("titles", "task {}: no stack title in the model's reply", bottom.id);
        return Ok(());
    };
    let still = app.read(|t| {
        let Some(now) = repo::get(t, &bottom.id)? else { return Ok(None) };
        Ok(stack_of(&rows_of(t, &now)?, &now).map(|s| s.bottom.id.clone()))
    })?;
    match still {
        Some(now) if now == bottom.id => {}
        Some(other) => {
            schedule(app, other);
            return Ok(());
        }
        None => return Ok(()),
    }
    let _held = app.lock(crate::platform::lock::Lock::Task, &bottom.id).await;
    app.tx(|t| {
        let mut saved = false;
        unless_gone(tasks::change_in(t, &bottom.id, &Actor::Board, |x| {
            saved = !x.stack_pinned;
            let mut edit = Edit::of(x);
            put!(edit.stack_title = Some(title));
            put!(edit.stack_description = description);
            saved.then_some(edit)
        }))?;
        if saved { set_input(t, &bottom.id, Some(&text)) } else { Ok(()) }
    })
}

static TIMERS: LazyLock<Mutex<HashMap<String, AbortHandle>>> = LazyLock::new(Mutex::default);
/// One stack is named at a time.
static ONE: LazyLock<tokio::sync::Mutex<()>> = LazyLock::new(tokio::sync::Mutex::default);

fn write_later(app: &App, id: String, force: bool) {
    let app = app.clone();
    tokio::spawn(async move {
        let _one = ONE.lock().await;
        if let Err(e) = generate(&app, &id, force).await {
            warn!("titles", "task {id}: writing its stack's title failed: {e}");
        }
    });
}
/// Names a stack in a while, once it is left alone.
fn schedule(app: &App, id: String) {
    let (own, name) = (app.clone(), id.clone());
    let timer = tokio::spawn(async move {
        tokio::time::sleep(DEBOUNCE).await;
        write_later(&own, name, false);
    });
    let mut all = TIMERS.lock().unwrap_or_else(PoisonError::into_inner);
    all.retain(|_, t| !t.is_finished());
    if let Some(before) = all.insert(id, timer.abort_handle()) {
        before.abort();
    }
}

fn starts_from(t: &Task) -> Option<&String> {
    if let Some(StartFrom::Task { task_id, .. }) = &t.start_from { Some(task_id) } else { None }
}
fn is_watched(a: &Task, b: &Task) -> bool {
    (&a.title, &a.description, a.status, a.kind, &a.merges_into, starts_from(a)) != (&b.title, &b.description, b.status, b.kind, &b.merges_into, starts_from(b))
}
/// A task changed, came or went: the stacks it is or was of keep their titles, and are named anew if they need it.
pub fn changed(app: &App, before: Option<&Task>, after: Option<&Task>) -> Res<()> {
    let is_task = |t: &&Task| t.kind == TaskKind::Task;
    let bottoms: Vec<String> = app.tx(|t| {
        let mut dropped = Fields::default();
        let mut out = vec![];
        let below = |rows: &[Task], t: &Task| stacked_below(rows, t).and_then(|l| l.task).map(|b| b.id.clone());
        match (before, after) {
            (Some(gone), None) if gone.kind == TaskKind::Task => {
                dropped = Fields { input: None, ..fields_of(t, gone)? };
                let rows = rows_of(t, gone)?;
                if let Some(under) = below(&rows, gone).map_or(Ok(None), |id| repo::get(t, &id))? {
                    out.extend(settle(t, &under, Some(&mut dropped))?.map(|b| b.id));
                }
                for level in stacked_on(&rows, &gone.id).into_iter().filter(|x| below(&rows, x).as_ref() == Some(&gone.id)) {
                    if let Some(bottom) = settle(t, level, None)? {
                        hand_on(t, &bottom, &mut dropped)?;
                        out.push(bottom.id);
                    }
                }
            }
            (before, Some(after)) if is_task(&after) && before.is_none_or(|b| is_watched(b, after)) => {
                let rows = rows_of(t, after)?;
                let was = before.and_then(|b| below(&rows, b)).filter(|was| Some(was) != below(&rows, after).as_ref());
                if let Some(was) = was.map_or(Ok(None), |id| repo::get(t, &id))? {
                    out.extend(settle(t, &was, Some(&mut dropped))?.map(|b| b.id));
                }
                if let Some(bottom) = repo::get(t, &after.id)?.map_or(Ok(None), |now| settle(t, &now, None))? {
                    hand_on(t, &bottom, &mut dropped)?;
                    out.push(bottom.id);
                }
            }
            _ => {}
        }
        Ok(out)
    })?;
    bottoms.into_iter().for_each(|id| schedule(app, id));
    Ok(())
}

/// The user's own title or description of a stack, or `regenerate` to have it written again.
pub async fn update(app: &App, id: &str, title: Option<&str>, description: Option<&str>, regenerate: bool) -> Res<Task> {
    let is_edit = title.is_some() || description.is_some();
    if regenerate && is_edit {
        return Err(invalid("regenerate", "give a title or description, or regenerate, not both"));
    }
    if !regenerate && !is_edit {
        return Err(invalid("title", "give a title, a description or regenerate: true"));
    }
    let is_long = |s: Option<&str>, max: usize| s.is_some_and(|s| s.trim().chars().count() > max);
    if is_long(title, 200) {
        return Err(invalid("title", "title: at most 200 characters"));
    }
    if is_long(description, 2000) {
        return Err(invalid("description", "description: at most 2000 characters"));
    }
    let updated = app.tx(|t| {
        let bottom = settle(t, &repo::need(t, id)?, None)?;
        let bottom = bottom.ok_or_else(|| invalid("id", "the task isn't in a stack: nothing lands after it, and it lands after nothing"))?;
        let updated = tasks::change_in(t, &bottom.id, &Actor::User, |now| {
            let mut edit = Edit::of(now);
            put!(edit.stack_pinned = !regenerate);
            if let Some(title) = title {
                put!(edit.stack_title = some(title));
            }
            if let Some(description) = description {
                put!(edit.stack_description = some(description));
            }
            Some(edit)
        })?;
        if regenerate {
            set_input(t, &bottom.id, None)?;
        }
        Ok(updated)
    })?;
    if regenerate {
        write_later(app, updated.id.clone(), true);
    }
    Ok(updated)
}

/// Names the stacks that changed while the server was off.
pub async fn resuming(app: App) -> Res<()> {
    tokio::time::sleep(RESUME).await;
    let bottoms = app.read(|t| {
        let open: Vec<String> = t.list(
            "SELECT id FROM tasks WHERE kind = 'task' AND status != 'done' AND merges_into IS NULL AND start_from IS NOT NULL
                 AND json_valid(start_from) AND json_extract(start_from, '$.type') = 'task' ORDER BY created_at",
            [],
        )?;
        let mut out: Vec<String> = vec![];
        for task in repo::many(t, &open)? {
            let bottom = stack_of(&rows_of(t, &task)?, &task).map(|s| s.bottom.id.clone());
            out.extend(bottom.filter(|b| !out.contains(b)));
        }
        Ok(out)
    })?;
    bottoms.into_iter().for_each(|id| write_later(&app, id, false));
    Ok(())
}
