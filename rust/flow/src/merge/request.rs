//! What the agent of a task whose turn in the merge queue has come is asked (apps/server/src/merge/request.ts;
//! huntaway's agent/runner/merge.ts `request_merge`, `into_merge`, `stacked_merge`): plain functions of the project's
//! rows. A request that can't be made (what it merges into was closed, a level below isn't merged) fails with why, and
//! the task needs attention.

use huntaway_board::tasks::checks::{is_scratch, merged};
use huntaway_board::tasks::lanes::{
    merge_held, merging_into, reaching, stack_run_tasks, stack_waits,
};
use huntaway_prompts::build::project::project_merge;
use huntaway_prompts::texts::merge::{
    MERGE_DONE, MERGE_MERGED_INTO, MergeCarries, MergeRequestFacts, merge_carries, merge_incoming,
    merge_into_merged, merge_into_open, merge_listed, merge_request, merge_stack_run,
    merge_what_into, stacked_on_merged, stacked_on_pull_request, stacked_restacked,
};
use huntaway_protocol::contracts::{StartFrom, Status, Task, TaskMergeApproval};

fn find<'a>(rows: &'a [Task], id: &str) -> Option<&'a Task> {
    rows.iter().find(|t| t.id == id)
}

/// A status as the TypeScript writes it in a prompt (`in_review`).
fn status_text(s: Status) -> String {
    serde_json::to_value(s)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_default()
}

/// What a merge request says of a task that merges into another task: into that task's branch while it's open, into
/// where it went (`base`) once it's merged.
pub fn into_merge(rows: &[Task], task: &Task, base: Option<&str>) -> Result<String, String> {
    let target = task.merges_into.as_deref().and_then(|id| find(rows, id));
    let Some(target) = target.filter(|_| !merge_held(rows, task)) else {
        return Err("the task it merges into was closed without being merged, or deleted: choose where it merges now".into());
    };
    let them = &target.key;
    if merged(target) {
        return Ok(merge_into_merged(them, base));
    }
    if target.status == Status::Done {
        return Err(format!(
            "{them}, which this task merges into, was closed without being merged: choose where it merges now"
        ));
    }
    let Some(branch) = &target.branch else {
        return Err(format!(
            "{them}, which this task merges into, has no branch yet: start it (or set up its worktree) first"
        ));
    };
    Ok(merge_into_open(
        them,
        &target.title,
        &status_text(target.status),
        branch,
    ))
}

/// What a merge request says of a task stacked on another task's or a pull request's branch: a stack level only merges
/// once the task below is merged, into where that went (`base`), restacked there by the board or, if that didn't
/// happen, by its agent as it merges. One stacked on a pull request merges into its branch while that's open.
pub fn stacked_merge(rows: &[Task], task: &Task, base: Option<&str>) -> Result<String, String> {
    let (Some(b), Some(_)) = (&task.base_branch, &task.branch) else {
        return Ok(String::new());
    };
    match &task.start_from {
        Some(StartFrom::Task { task_id }) => {
            let Some(other) = find(rows, task_id) else {
                return Ok(String::new());
            };
            let them = &other.key;
            if stack_waits(rows, task) {
                return Err(format!(
                    "{them}, which this task lands after, isn't merged yet (or it's still to be restacked): it merges after that"
                ));
            }
            // Restacked by the board onto where the level below went once that was merged.
            if other.branch.as_deref() != Some(b.as_str()) {
                return Ok(match base {
                    Some(base) if task.merges_into.is_none() && merged(other) => {
                        stacked_restacked(them, base, task.github_stack.is_some())
                    }
                    _ => String::new(),
                });
            }
            if merged(other) {
                return Ok(stacked_on_merged(them, base, b));
            }
            Err(format!(
                "{them}, which this task lands after, was closed without being merged: choose where it merges now"
            ))
        }
        Some(StartFrom::PullRequest { number, .. }) => Ok(stacked_on_pull_request(*number, b)),
        _ => Ok(String::new()),
    }
}

/// What the request is made of besides the rows.
pub struct MergeRequestInput<'a> {
    pub task: &'a Task,
    /// The project's `merge_prompt`.
    pub merge_prompt: Option<&'a str>,
    /// Where its work goes (`TaskBase.taskBase`).
    pub base: Option<&'a str>,
    /// 6.6: its project's workflow's Ready for merge prompt, in place of the project's merge prompt
    /// (`WorkflowFacts.mergeInstructions`).
    pub workflow_instructions: Option<String>,
    /// 6.6: how the agent says it's merged when the workflow moves it to Done (`WorkflowFacts.mergeFinish`).
    pub workflow_finish: Option<String>,
}

/// The merge request (`merge_request` and what follows it), or why it can't be made.
pub fn merge_request_text(rows: &[Task], input: &MergeRequestInput<'_>) -> Result<String, String> {
    let task = input.task;
    let stacked = if task.merges_into.is_some() {
        into_merge(rows, task, input.base)?
    } else {
        stacked_merge(rows, task, input.base)?
    };
    let mut text = merge_request(&MergeRequestFacts {
        approved: task.merge_approval == Some(TaskMergeApproval::Approved),
        what: merge_what_into(task.branch.as_deref(), input.base),
        stacked,
        // A project's workflow that moves a merged task to Done has its own prompt and finish (6.6).
        instructions: input
            .workflow_instructions
            .clone()
            .unwrap_or_else(|| project_merge(input.merge_prompt)),
        merged: input
            .workflow_finish
            .clone()
            .unwrap_or_else(|| MERGE_DONE.to_owned()),
    });
    // A level of a stack merging as one run: the lane is the stack's until its last level.
    if let Some(run) = &task.stack_run {
        let above = stack_run_tasks(rows, run)
            .iter()
            .filter(|t| t.status != Status::Done && t.id != task.id)
            .count();
        if above > 0 {
            text += &merge_stack_run(above as i64);
        }
    }
    let incoming: Vec<&Task> = reaching(rows, &task.id)
        .into_iter()
        .filter(|t| !is_scratch(t))
        .collect();
    if !incoming.is_empty() {
        let listed: Vec<String> = incoming
            .iter()
            .map(|t| merge_listed(&t.key, &t.title, &status_text(t.status)))
            .collect();
        text += &merge_incoming(&listed);
    } else if !merging_into(rows, &task.id).is_empty() {
        text += MERGE_MERGED_INTO;
    }
    // Its branch may still have the commits of a task it built on that was closed without being merged (HA-295).
    if let (Some(carries), Some(branch)) = (&task.carries, &task.branch) {
        text += &merge_carries(&MergeCarries {
            key: carries.key.clone(),
            commit: carries.commit.clone(),
            base: input.base.map(str::to_owned),
            branch: branch.clone(),
        });
    }
    Ok(text)
}

#[cfg(test)]
#[path = "request_tests.rs"]
mod tests;
