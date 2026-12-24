//! What a task's branch starts from when it is on another task's.

use rusqlite::Connection;

use crate::contract::types::{Project, StartFrom, Status, Task};
use crate::error::Res;
use crate::platform::text::some;
use crate::tasks::lanes::is_merged;
use crate::tasks::repo::get;

/// How many tasks are followed, in case they go round.
const DEPTH: usize = 16;

/// The branch a task's work is compared with and lands on: that of the task it merges into or is stacked on, else its
/// own or the project's.
pub fn base(c: &Connection, task: &Task, project: Option<&Project>) -> Res<Option<String>> {
    let mut t = task.clone();
    for _ in 0..DEPTH {
        if let Some(into) = &t.merges_into {
            match get(c, into)? {
                Some(target) if is_merged(&target) => t = target,
                Some(Task { status, branch: Some(branch), .. }) if status != Status::Done => return Ok(Some(branch)),
                _ => break,
            }
        } else if let Some(StartFrom::Task { task_id }) = &t.start_from {
            match get(c, task_id)? {
                Some(other) if is_merged(&other) => t = other,
                _ => break,
            }
        } else {
            break;
        }
    }
    let own = t.base_branch.or_else(|| project.and_then(|p| p.base_branch.clone()));
    Ok(own.and_then(|b| some(&b)))
}

/// The task whose branch it starts from, while that one's work hasn't landed.
pub fn stacked_base(c: &Connection, task: &Task) -> Res<Option<Task>> {
    let mut t = task.clone();
    for _ in 0..DEPTH {
        if let Some(into) = &t.merges_into {
            match get(c, into)? {
                Some(target) if is_merged(&target) => t = target,
                target => return Ok(target.filter(|x| x.status != Status::Done && x.branch.is_some())),
            }
        } else if let Some(StartFrom::Task { task_id }) = &t.start_from {
            match get(c, task_id)? {
                Some(other) if is_merged(&other) => t = other,
                other => return Ok(other.filter(|x| x.branch.is_some() && x.branch == t.base_branch)),
            }
        } else {
            return Ok(None);
        }
    }
    Ok(None)
}
