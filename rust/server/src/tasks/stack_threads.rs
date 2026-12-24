//! The thread that looks after a stack, kept under the stack's lowest level as its tasks move, land and go.

use std::collections::HashSet;

use super::lanes::{Link, stack_of, stack_state, stacked_on};
use super::repo::{self, Edit, Family, NewRow, put};
use super::unless_gone;
use crate::app::App;
use crate::contract::types::{StartFrom, Status, Task, TaskKind, TaskType};
use crate::error::{Res, invalid};
use crate::platform::changes::Actor;
use crate::platform::db::Tx;
use crate::platform::text::{some, uuid};
use crate::platform::time;

pub fn is_stack_thread(t: &Task) -> bool {
    t.kind == TaskKind::Task && t.task_type == Some(TaskType::Stack)
}

/// The thread of a stack of these levels.
pub fn of<'a>(rows: &'a [Task], levels: &[&Task]) -> Option<&'a Task> {
    let at = |t: &Task| levels.iter().position(|l| Some(&l.id) == t.parent_id.as_ref());
    rows.iter().filter(|t| is_stack_thread(t)).filter_map(|t| Some((at(t)?, t))).min_by_key(|(n, _)| *n).map(|(_, t)| t)
}

/// Whether a task is all that is left of a stack, held until the user says where it goes.
pub fn is_held(rows: &[Task], t: &Task) -> bool {
    t.status != Status::Done && matches!(stack_state(rows, t), Link::Deleted | Link::Closed)
}

fn group<'a>(rows: &'a [Task], t: &'a Task) -> Option<Vec<&'a Task>> {
    stack_of(rows, t).map(|s| s.levels).or_else(|| is_held(rows, t).then(|| vec![t]))
}
fn under<'a>(rows: &'a [Task], levels: &[&Task]) -> Vec<&'a Task> {
    let mut all: Vec<&Task> = rows.iter().filter(|t| is_stack_thread(t) && levels.iter().any(|l| Some(&l.id) == t.parent_id.as_ref())).collect();
    all.sort_by(|a, b| oldest(a, b));
    all
}
fn oldest(a: &Task, b: &Task) -> std::cmp::Ordering {
    (&a.created_at, &a.id).cmp(&(&b.created_at, &b.id))
}

/// The level that a stack's thread belongs under, for the stack that a task is of.
fn home(rows: &[Task], id: &str) -> Option<String> {
    let level = rows.iter().find(|r| r.id == id && !is_stack_thread(r))?;
    stack_of(rows, level).map(|s| s.bottom.id.clone()).or_else(|| is_held(rows, level).then(|| level.id.clone()))
}
fn all_done(rows: &[Task], home: &str) -> bool {
    rows.iter().find(|r| r.id == home).and_then(|l| group(rows, l)).is_none_or(|g| g.iter().all(|t| t.status == Status::Done))
}

/// Where the threads of stacks go after a task changed, and the ones that are left without a stack.
#[derive(Debug, Default, PartialEq)]
pub struct Plan {
    pub moves: Vec<(String, String)>,
    pub drops: Vec<String>,
}

pub fn plan(rows: &[Task], before: Option<&Task>, after: Option<&Task>) -> Plan {
    let mut out = Plan::default();
    let Some(changed) = after.or(before).filter(|t| !is_stack_thread(t)) else { return out };
    let mut parents: Vec<(String, Option<String>)> = rows.iter().filter(|t| is_stack_thread(t)).map(|t| (t.id.clone(), t.parent_id.clone())).collect();
    let mut touched: Vec<String> = vec![];
    let touch = |touched: &mut Vec<String>, home: &String| {
        if !touched.contains(home) {
            touched.push(home.clone());
        }
    };
    let mut place = |out: &mut Plan, id: &str, to: &str| {
        if let Some((_, parent)) = parents.iter_mut().find(|(t, _)| t == id).filter(|(_, p)| p.as_deref() != Some(to)) {
            *parent = Some(to.to_owned());
            out.moves.push((id.to_owned(), to.to_owned()));
        }
    };

    let then: Vec<Task> = rows.iter().filter(|r| r.id != changed.id).chain(before).cloned().collect();
    if let Some(old) = before.and_then(|b| group(&then, b)) {
        let mut homes: Vec<String> = vec![];
        for level in &old {
            homes.extend(home(rows, &level.id).filter(|h| !homes.contains(h)));
        }
        // The stacks that still have work first.
        homes.sort_by_key(|h| all_done(rows, h));
        let mut claimed: HashSet<String> = HashSet::new();
        for t in under(rows, &old) {
            let own = t.parent_id.as_deref().and_then(|p| home(rows, p));
            let better = |own: &String| all_done(rows, own) && homes.iter().any(|h| h != own && !all_done(rows, h));
            let keep = own.filter(|own| !claimed.contains(own) && !better(own));
            match keep.or_else(|| homes.iter().find(|h| !claimed.contains(*h)).cloned()) {
                None => out.drops.push(t.id.clone()),
                Some(home) => {
                    place(&mut out, &t.id, &home);
                    touch(&mut touched, &home);
                    claimed.insert(home);
                }
            }
        }
    }
    if let Some(now) = after.and_then(|a| home(rows, &a.id)) {
        touch(&mut touched, &now);
    }
    for at in &touched {
        let is_here = |id: &String, out: &Plan| {
            let moved = out.moves.iter().rev().find(|(m, _)| m == id).map(|(_, to)| to.clone());
            let parent = moved.or_else(|| rows.iter().find(|r| r.id == *id).and_then(|r| r.parent_id.clone()));
            !out.drops.contains(id) && parent.and_then(|p| home(rows, &p)).as_ref() == Some(at)
        };
        let mut here: Vec<&Task> = rows.iter().filter(|t| is_stack_thread(t) && is_here(&t.id, &out)).collect();
        here.sort_by(|a, b| oldest(a, b));
        out.drops.extend(here.iter().skip(1).map(|t| t.id.clone()));
        if let Some(first) = here.first() {
            place(&mut out, &first.id, at);
        }
    }
    let drops = &out.drops;
    out.moves.retain(|(id, _)| !drops.contains(id));
    out
}

fn moves_stacks(before: Option<&Task>, after: Option<&Task>) -> bool {
    let (Some(a), Some(b)) = (before, after) else { return true };
    let start = |t: &Task| match &t.start_from {
        Some(StartFrom::Task { task_id }) => Some(task_id.clone()),
        _ => None,
    };
    start(a) != start(b)
        || (&a.merges_into, a.kind, &a.project_id, &a.profile_id) != (&b.merges_into, b.kind, &b.project_id, &b.profile_id)
        || (a.status == Status::Done) != (b.status == Status::Done)
}

/// The tasks a stack is made of: the ones of the same project and profile.
fn rows_of(t: &Tx<'_>, task: &Task) -> Res<Vec<Task>> {
    let Some(project) = &task.project_id else { return Ok(vec![]) };
    let mut rows = repo::project_tasks(t, project)?;
    rows.retain(|x| x.kind == TaskKind::Task && x.profile_id == task.profile_id);
    Ok(rows)
}

async fn move_under(app: &App, id: &str, to: &str) -> Res<()> {
    let to = to.to_owned();
    let edit = |t: &Task| {
        (t.parent_id.as_ref() != Some(&to)).then(|| {
            let mut e = Edit::of(t);
            put!(e.parent_id = Some(to));
            e
        })
    };
    unless_gone(super::change(app, id, Actor::Board, edit).await).map(|_| ())
}

/// Moves the threads of the stacks that a change moved, and says which have no stack any more, to be deleted.
pub async fn settle(app: &App, before: Option<&Task>, after: Option<&Task>) -> Res<Vec<String>> {
    let is_task = |t: Option<&Task>| t.is_some_and(|t| t.kind == TaskKind::Task);
    if !(is_task(after) || is_task(before)) || !moves_stacks(before, after) {
        return Ok(vec![]);
    }
    let mut places: Vec<&Task> = vec![];
    let same = |a: &Task, b: &Task| a.project_id == b.project_id && a.profile_id == b.profile_id;
    for t in after.into_iter().chain(before).filter(|t| t.project_id.is_some()) {
        if !places.iter().any(|p| same(p, t)) {
            places.push(t);
        }
    }
    let mut drops = vec![];
    for place in places {
        let rows = app.read(|t| rows_of(t, place))?;
        if !rows.iter().any(is_stack_thread) {
            continue;
        }
        let here = |t: Option<&Task>| t.filter(|t| same(t, place)).cloned();
        let plan = plan(&rows, here(before).as_ref(), here(after).as_ref());
        for (id, to) in &plan.moves {
            move_under(app, id, to).await?;
        }
        drops.extend(plan.drops);
    }
    Ok(drops)
}

/// What a task's stack was, for its thread to be found another home once the task is gone.
#[derive(Debug, Default)]
pub struct Before {
    thread: Option<String>,
    on: Vec<String>,
}
pub fn before_delete(t: &Tx<'_>, task: &Task) -> Res<Before> {
    let rows = rows_of(t, task)?;
    let own = rows.iter().find(|x| is_stack_thread(x) && x.parent_id.as_ref() == Some(&task.id));
    let group = if is_stack_thread(task) { None } else { group(&rows, task) };
    let thread = own.or_else(|| under(&rows, &group?).first().copied()).map(|x| x.id.clone());
    let on = stacked_on(&rows, &task.id).into_iter().filter(|x| x.merges_into.is_none() && !is_stack_thread(x)).map(|x| x.id.clone()).collect();
    Ok(Before { thread, on })
}
/// Finds a deleted task's stack's thread another home; without one the thread is to be deleted, and this is its id.
pub async fn rehome(app: &App, task: &Task, before: &Before) -> Res<Option<String>> {
    let mut rows = app.read(|t| rows_of(t, task))?;
    rows.retain(|t| t.id != task.id);
    let Some(thread) = rows.iter().find(|t| Some(&t.id) == before.thread.as_ref()) else { return Ok(None) };
    let homes: Vec<String> = before.on.iter().filter_map(|id| home(&rows, id)).collect();
    let open = homes.iter().find(|h| !all_done(&rows, h)).cloned();
    let own = thread.parent_id.as_deref().and_then(|p| home(&rows, p)).filter(|own| open.is_none() || !all_done(&rows, own));
    match own.or(open).or_else(|| homes.first().cloned()) {
        None => Ok((thread.parent_id.as_ref() == Some(&task.id)).then(|| thread.id.clone())),
        Some(home) => {
            move_under(app, &thread.id, &home).await?;
            Ok(None)
        }
    }
}

/// The thread of a task's stack, made when there is none yet.
pub fn thread(app: &App, id: &str) -> Res<Task> {
    app.tx(|t| thread_in(t, id))
}
fn thread_in(t: &Tx<'_>, id: &str) -> Res<Task> {
    let asked = repo::need(t, id)?;
    if is_stack_thread(&asked) {
        return Ok(asked);
    }
    let rows = rows_of(t, &asked)?;
    let stack = stack_of(&rows, &asked).ok_or_else(|| invalid("id", "the task isn't in a stack"))?;
    if let Some(had) = of(&rows, &stack.levels) {
        return Ok(had.clone());
    }
    let bottom = stack.bottom;
    let configs = repo::configs(t, &bottom.profile_id, bottom.project_id.as_deref())?;
    let mut edit = Edit::of(&Task { profile_id: bottom.profile_id.clone(), project_id: bottom.project_id.clone(), ..Task::default() });
    put!(edit.title = format!("Stack: {}", bottom.stack_title.as_deref().and_then(some).unwrap_or_else(|| bottom.title.clone())));
    put!(edit.title_pinned = true);
    put!(edit.description = String::new());
    put!(edit.status = Status::Todo);
    put!(edit.task_type = Some(TaskType::Stack));
    put!(edit.parent_id = Some(bottom.id.clone()));
    put!(edit.use_worktree = false);
    put!(edit.claude_config_id = configs.first().cloned());
    let made = repo::insert(t, &uuid(), &NewRow { family: Family::Project, edit, generate_title: false }, &time::now())?;
    repo::told(t, &made);
    Ok(made)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tasks::lanes::tests::task;

    fn on(id: &str, below: &str) -> Task {
        Task { start_from: Some(StartFrom::Task { task_id: below.into() }), ..task(id) }
    }
    fn thread(id: &str, under: &str) -> Task {
        Task { task_type: Some(TaskType::Stack), parent_id: Some(under.into()), ..task(id) }
    }

    #[test]
    fn a_stacks_thread_stays_with_it() {
        let rows = [task("a"), on("b", "a"), on("c", "b"), thread("t", "a")];
        let stack = stack_of(&rows, &rows[2]).unwrap();
        assert_eq!(of(&rows, &stack.levels).map(|t| t.id.as_str()), Some("t"));
        // `a` leaves the stack: the thread goes under `b`, now the lowest.
        let alone = [task("a"), task("b"), on("c", "b"), thread("t", "a")];
        let got = plan(&alone, Some(&rows[1]), Some(&alone[1]));
        assert_eq!(got, Plan { moves: vec![("t".into(), "b".into())], drops: vec![] });
        // Nothing is left of the stack.
        let gone = [task("a"), task("b"), thread("t", "a")];
        assert_eq!(plan(&gone, Some(&on("b", "a")), Some(&gone[1])), Plan { moves: vec![], drops: vec!["t".into()] });
    }

    #[test]
    fn two_stacks_made_one_keep_the_older_thread() {
        let rows = [task("a"), on("b", "a"), on("c", "b"), on("d", "c"), thread("s", "a"), thread("t", "c")];
        let got = plan(&rows, Some(&task("c")), Some(&rows[2]));
        assert_eq!(got.drops, ["t"]);
        assert!(got.moves.is_empty());
    }
}
