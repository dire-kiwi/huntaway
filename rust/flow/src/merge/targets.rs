//! Where tasks go when what they merge into (or land after) was closed or deleted, and which stack levels a
//! whole-stack merge moves (apps/server/src/merge/targets.ts; huntaway's api/incoming.ts `set_merge_target`,
//! `set_stack_target`, `unflag`, `onward_of`, and api/stack_merge.ts `stack_to_merge`): plain functions of the
//! project's rows. `MergeTargets` reads git and writes.

use std::collections::HashMap;

use huntaway_board::tasks::checks::{index_tasks, is_scratch, merged};
use huntaway_board::tasks::columns::TaskColumns;
use huntaway_board::tasks::decide::retarget_columns;
use huntaway_board::tasks::lanes::{
    StackState, TargetState, first_target, is_held_reason, merge_held, reaching, stack_line,
    stack_state, stacked_below, stacked_levels, target_state,
};
use huntaway_protocol::contracts::{Carries, ReviewState, StartFrom, Status, Task, TaskRestack};

/// Where the open tasks merging into (or stacked on) the same closed or deleted task go now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Choice {
    Onward,
    Close,
    Heir(String),
}

/// `onward`, `close`, or a task's id.
pub fn choice_of(to: &str) -> Option<Choice> {
    let t = to.trim();
    match t {
        "" => None,
        "onward" => Some(Choice::Onward),
        "close" => Some(Choice::Close),
        id => Some(Choice::Heir(id.to_owned())),
    }
}

/// What a choice is about: the task that held `t`'s merge, and the open tasks sharing it.
#[derive(Debug, Clone, PartialEq)]
pub struct Held {
    /// A target (`merges_into`) closed or deleted (false), or the level below (true).
    pub stacked: bool,
    pub gone_id: String,
    /// None once deleted.
    pub gone: Option<Task>,
    pub siblings: Vec<Task>,
}

/// What held `t`'s merge, or None when nothing does (its target and the level below are open, merged or none).
pub fn held_by(rows: &[Task], t: &Task) -> Option<Held> {
    let st = target_state(rows, t);
    if matches!(st, TargetState::Closed | TargetState::Deleted) {
        let f = first_target(rows, t)?;
        return Some(Held {
            stacked: false,
            gone_id: f.id.to_owned(),
            gone: f.task.cloned(),
            siblings: reaching(rows, f.id).into_iter().cloned().collect(),
        });
    }
    let stack = stack_state(rows, t);
    if matches!(stack, StackState::Closed | StackState::Deleted)
        && let Some(below) = stacked_below(rows, t)
    {
        return Some(Held {
            stacked: true,
            gone_id: below.id.to_owned(),
            gone: below.task.cloned(),
            siblings: stacked_levels(rows, below.id)
                .into_iter()
                .cloned()
                .collect(),
        });
    }
    None
}

/// Out of Needs attention if a held merge put it there, back to where its work stands.
pub fn unflag(x: &Task) -> TaskColumns {
    if x.status == Status::NeedsAttention && is_held_reason(x.attention_reason.as_deref()) {
        TaskColumns {
            status: Some(if x.session_id.is_some() || x.branch.is_some() {
                Status::InReview
            } else {
                Status::Todo
            }),
            attention_reason: Some(None),
            merging: Some(false),
            remerge: Some(false),
            ..Default::default()
        }
    } else {
        TaskColumns::default()
    }
}

/// The open task those merging into `t` go to once it's merged: what it merges into, past those merged since; or none.
pub fn onward_of<'a>(rows: &'a [Task], t: &Task) -> Option<&'a Task> {
    let find = |id: Option<&str>| id.and_then(|id| rows.iter().find(|x| x.id == id));
    let mut next = find(t.merges_into.as_deref());
    for _ in 0..16 {
        match next {
            Some(n) if merged(n) => next = find(n.merges_into.as_deref()),
            _ => break,
        }
    }
    next.filter(|n| n.status != Status::Done)
}

/// A change to one of the tasks a choice moves: its columns, and what its thread is told.
#[derive(Debug, Clone, PartialEq)]
pub struct Moved {
    pub task: Task,
    pub columns: TaskColumns,
    pub said: String,
}

/// Where each task merging into a closed or deleted target goes (`Onward` or `Heir`): into the heir (the others) or
/// where that one was going, with a branch made from that task's keeping where it started and being asked about its
/// commits (`carries`). `starts`: each task's start ref's commit, if it has one.
pub fn retargets(
    rows: &[Task],
    held: &Held,
    heir: Option<&Task>,
    starts: &HashMap<String, Option<String>>,
    base: Option<&str>,
) -> Vec<Moved> {
    let gone_key = held
        .gone
        .as_ref()
        .map(|g| g.key.clone())
        .unwrap_or_else(|| "the deleted task it merged into".into());
    let onward = held.gone.as_ref().and_then(|g| onward_of(rows, g));
    let index = index_tasks(rows);
    held.siblings
        .iter()
        .map(|x| {
            let to = match heir {
                Some(h) if x.id != h.id => Some(h),
                _ => onward,
            };
            let start = starts.get(&x.id).cloned().flatten();
            let mut columns = retarget_columns(x, to, &index, start.as_deref());
            columns.merge(unflag(x));
            // A branch made from that task's (or one merged into it) may still have its commits, which its merge
            // asks about.
            if x.branch.is_some() && matches!(x.start_from, Some(StartFrom::Task { .. })) {
                columns.carries = Some(Some(Carries {
                    key: held.gone.as_ref().map(|g| g.key.clone()),
                    commit: start.clone(),
                }));
            }
            let where_ = to
                .map(|t| t.key.clone())
                .or_else(|| base.map(str::to_owned))
                .unwrap_or_else(|| "the base branch".into());
            let said = if heir.is_some_and(|h| h.id == x.id) {
                format!("Takes {gone_key}'s place: merges into {where_} now")
            } else {
                format!("Merges into {where_} now, instead of {gone_key}")
            };
            Moved {
                task: x.clone(),
                columns,
                said,
            }
        })
        .collect()
}

/// Where each stack level on a closed or deleted level goes (`Onward` or `Heir`): stacked on the heir (the others), or
/// where that one was going (stacked on the level below it while that's open, else into the task it merges into, else
/// to where it went, `went`), from the commit where its own work starts; those with a branch are restacked there.
pub fn restacks(
    rows: &[Task],
    held: &Held,
    heir: Option<&Task>,
    starts: &HashMap<String, Option<String>>,
    went: Option<&str>,
) -> Vec<Moved> {
    let gone_key = held
        .gone
        .as_ref()
        .map(|g| g.key.clone())
        .unwrap_or_else(|| "the deleted task it was stacked on".into());
    let under = held
        .gone
        .as_ref()
        .and_then(|g| stacked_below(rows, g))
        .and_then(|b| b.task);
    let below = under.filter(|u| u.status != Status::Done);
    let into = match (&held.gone, below) {
        (Some(g), None) => onward_of(rows, g),
        _ => None,
    };
    held.siblings
        .iter()
        .map(|x| {
            let to = match heir {
                Some(h) if x.id != h.id => Some(h),
                _ => below,
            };
            let (mut columns, text) = if let Some(to) = to {
                (
                    TaskColumns {
                        start_from: Some(Some(StartFrom::Task {
                            task_id: to.id.clone(),
                        })),
                        base_branch: Some(if x.branch.is_some() {
                            to.branch.clone()
                        } else {
                            None
                        }),
                        ..Default::default()
                    },
                    format!("is stacked on {} now", to.key),
                )
            } else {
                // Its own work starts where it did, whatever it starts from from now on.
                let kept = starts.get(&x.id).cloned().flatten();
                let from = kept.map(|c| StartFrom::Commit { commit: c });
                if let Some(into) = into {
                    (
                        TaskColumns {
                            start_from: Some(from),
                            merges_into: Some(Some(into.id.clone())),
                            base_branch: Some(if x.branch.is_some() {
                                into.branch.clone()
                            } else {
                                None
                            }),
                            ..Default::default()
                        },
                        format!("merges into {} now", into.key),
                    )
                } else {
                    (
                        TaskColumns {
                            start_from: Some(from),
                            base_branch: Some(if x.branch.is_some() {
                                went.map(str::to_owned)
                            } else {
                                None
                            }),
                            ..Default::default()
                        },
                        format!("goes to {} now", went.unwrap_or("the base branch")),
                    )
                }
            };
            // Restacked there, without that one's commits.
            if x.branch.is_some() {
                columns.restack = Some(Some(TaskRestack::Due));
            }
            columns.merge(unflag(x));
            let said = if heir.is_some_and(|h| h.id == x.id) {
                format!("Takes {gone_key}'s place: {text}")
            } else {
                format!("Instead of {gone_key}, it {text}")
            };
            Moved {
                task: x.clone(),
                columns,
                said,
            }
        })
        .collect()
}

// ---- a whole stack's merge --------------------------------------------------------------------------------------

/// A level as a refusal names it: by its title, as the stack card does.
pub fn named(t: &Task) -> String {
    format!("\"{}\"", t.title)
}

/// Why level `t` isn't through review, if it isn't: only one in In review, idle, with no review or one that passed is.
fn not_through(t: &Task) -> Option<String> {
    if t.status == Status::ReadyForMerge {
        return None;
    }
    if t.status != Status::InReview {
        let where_ = match t.status {
            Status::Todo | Status::Backlog => "isn't started".to_owned(),
            Status::InProgress => "is in progress".to_owned(),
            Status::NeedsAttention => "needs attention".to_owned(),
            other => format!(
                "is {}",
                serde_json::to_value(other)
                    .ok()
                    .and_then(|v| v.as_str().map(|s| s.replace('_', " ")))
                    .unwrap_or_default()
            ),
        };
        return Some(format!("{} {where_}", named(t)));
    }
    if t.running {
        return Some(format!("{}'s agent is still running", named(t)));
    }
    match t.review.as_ref().map(|r| r.state) {
        None | Some(ReviewState::Passed) => None,
        Some(ReviewState::Running) => Some(format!("{} is being reviewed", named(t))),
        Some(ReviewState::Issues) => Some(format!("{}'s review found issues", named(t))),
        Some(_) => Some(format!("{}'s review didn't finish", named(t))),
    }
}

/// Why a stack can't merge: the task isn't in one (`invalid`), or what holds it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StackRefused {
    pub invalid: bool,
    pub reason: String,
}

/// The open levels of the stack `t` is in that a stack merge moves, bottom first (its main line: tasks landing beside
/// it aren't part of it), or why it can't merge as one yet.
pub fn stack_to_merge(rows: &[Task], t: &Task) -> Result<Vec<Task>, StackRefused> {
    let refuse = |invalid, reason: &str| StackRefused {
        invalid,
        reason: reason.to_owned(),
    };
    let line = stack_line(rows, t);
    if line.len() < 2 {
        return Err(refuse(true, "the task isn't in a stack"));
    }
    if !line.iter().any(|x| x.id == t.id) {
        return Err(refuse(
            true,
            "the task lands beside its stack, not in it: it merges on its own",
        ));
    }
    let open: Vec<&Task> = line
        .iter()
        .copied()
        .filter(|x| x.status != Status::Done)
        .collect();
    if open.is_empty() {
        return Err(refuse(false, "every level of the stack is done already"));
    }
    let mut why: Vec<String> = vec![];
    for x in &open {
        if let Some(reason) = not_through(x) {
            why.push(reason);
        }
        let below = stacked_below(rows, x);
        // Below it: nothing (the bottom), a merged level, or an open one that merges with it.
        match below {
            Some(b) if b.task.is_none() => why.push(format!(
                "the task {} landed after was deleted: choose where it goes first",
                named(x)
            )),
            Some(b) if b.task.is_some_and(|bt| bt.status == Status::Done && !merged(bt)) => {
                why.push(format!(
                    "{}, which {} lands after, was closed without being merged: choose where it goes first",
                    named(b.task.unwrap_or(x)),
                    named(x)
                ))
            }
            _ => {
                if x.merges_into.is_none() && merge_held(rows, x) {
                    why.push(format!(
                        "{}'s merge waits for you to choose where it goes",
                        named(x)
                    ));
                }
            }
        }
        let incoming = reaching(rows, &x.id)
            .into_iter()
            .filter(|i| !is_scratch(i))
            .count();
        if incoming > 0 {
            why.push(format!(
                "{} merging into {} {} done",
                if incoming == 1 {
                    "a task".to_owned()
                } else {
                    format!("{incoming} tasks")
                },
                named(x),
                if incoming == 1 { "isn't" } else { "aren't" }
            ));
        }
    }
    if why.is_empty() && !open.iter().any(|x| x.status == Status::InReview) {
        why.push("its levels are in Ready for merge already".into());
    }
    if !why.is_empty() {
        return Err(StackRefused {
            invalid: false,
            reason: format!("The stack can't merge yet: {}", why.join("; ")),
        });
    }
    Ok(open.into_iter().cloned().collect())
}
