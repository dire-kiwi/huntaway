//! What the agent of a task whose turn to merge has come is asked, or why it can't be. Plain functions.

use crate::contract::types::*;
use crate::prompts::merge::*;
use crate::prompts::project_defaults::DEFAULT_MERGE;
use crate::tasks::kind::is_scratch;
use crate::tasks::lanes::{is_merged, merge_held, merging_into, reaching, stack_run_tasks, stack_waits};

fn find<'a>(rows: &'a [Task], id: &str) -> Option<&'a Task> {
    rows.iter().find(|t| t.id == id)
}

/// Of a task that merges into another: into that one's branch while it is open, into where it went once it's merged.
fn into_task(rows: &[Task], task: &Task, base: &Option<String>) -> Result<String, String> {
    let target = task.merges_into.as_deref().and_then(|id| find(rows, id)).filter(|_| !merge_held(rows, task));
    let target = target.ok_or("the task it merges into was closed without being merged, or deleted: choose where it merges now")?;
    let them = &target.key;
    if is_merged(target) {
        return Ok(merge_into_merged(them, base));
    }
    if target.status == Status::Done {
        return Err(format!("{them}, which this task merges into, was closed without being merged: choose where it merges now"));
    }
    let Some(branch) = &target.branch else {
        return Err(format!("{them}, which this task merges into, has no branch yet: start it (or set up its worktree) first"));
    };
    Ok(merge_into_open(them, &target.title, &target.status.as_str().to_owned(), branch))
}

/// Of a task that started from another's branch, or a pull request's. A level of a stack merges once the one below has,
/// into where that went.
fn stacked(rows: &[Task], task: &Task, base: &Option<String>) -> Result<String, String> {
    let (Some(on), true) = (&task.base_branch, task.branch.is_some()) else { return Ok(String::new()) };
    let other = match &task.start_from {
        Some(StartFrom::PullRequest { number, .. }) => return Ok(stacked_on_pull_request(*number, on)),
        Some(StartFrom::Task { task_id }) => find(rows, task_id),
        _ => None,
    };
    let Some(other) = other else { return Ok(String::new()) };
    let them = &other.key;
    if stack_waits(rows, task) {
        return Err(format!("{them}, which this task lands after, isn't merged yet (or it's still to be restacked): it merges after that"));
    }
    if other.branch.as_ref() != Some(on) {
        // Restacked by the board onto where the level below went.
        let restacked = base.as_ref().filter(|_| task.merges_into.is_none() && is_merged(other));
        return Ok(restacked.map(|base| stacked_restacked(them, base, task.github_stack.is_some())).unwrap_or_default());
    }
    if is_merged(other) {
        return Ok(stacked_on_merged(them, base, on));
    }
    Err(format!("{them}, which this task lands after, was closed without being merged: choose where it merges now"))
}

/// The request. `instructions` and `finish` are its project's workflow's, in place of the project's own.
pub fn text(
    rows: &[Task],
    task: &Task,
    project: Option<&Project>,
    base: Option<String>,
    instructions: Option<String>,
    finish: Option<String>,
) -> Result<String, String> {
    let own = || project.and_then(|p| p.merge_prompt.clone()).filter(|m| !m.trim().is_empty()).unwrap_or_else(|| DEFAULT_MERGE.to_owned());
    let mut text = merge_request(&MergeRequestFacts {
        approved: task.merge_approval == Some(AssistantTaskMergeApproval::Approved),
        what: merge_what_into(&task.branch, &base),
        stacked: if task.merges_into.is_some() { into_task(rows, task, &base)? } else { stacked(rows, task, &base)? },
        instructions: instructions.unwrap_or_else(own),
        merged: finish.unwrap_or_else(|| MERGE_DONE.to_owned()),
    });
    if let Some(run) = &task.stack_run {
        let above = stack_run_tasks(rows, run).iter().filter(|t| t.status != Status::Done && t.id != task.id).count();
        if above > 0 {
            text += &merge_stack_run(i64::try_from(above).unwrap_or(i64::MAX));
        }
    }
    let listed = |t: &&Task| merge_listed(&t.key, &t.title, &t.status.as_str().to_owned());
    let incoming: Vec<String> = reaching(rows, &task.id).iter().filter(|t| !is_scratch(t)).map(listed).collect();
    if !incoming.is_empty() {
        text += &merge_incoming(&incoming);
    } else if !merging_into(rows, &task.id).is_empty() {
        text += MERGE_MERGED_INTO;
    }
    // Its branch may still have the commits of a task it built on that was closed without being merged.
    if let Some((carries, branch)) = task.carries.as_ref().zip(task.branch.clone()) {
        text += &merge_carries(&MergeCarriesFacts { key: carries.key.clone(), commit: carries.commit.clone(), base, branch });
    }
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tasks::lanes::tests::task;

    #[test]
    fn a_request_says_where_the_work_goes() {
        let main = || Some("origin/main".to_owned());
        let of = |rows: &[Task], base: Option<String>| text(rows, &rows[0], None, base, None, None);
        let a = Task { branch: Some("a".into()), base_branch: Some("b".into()), ..task("a") };
        let plain = of(&[Task { base_branch: None, ..a.clone() }], main()).unwrap();
        assert!(plain.contains("Merge branch `a` into `origin/main`.") && plain.contains(DEFAULT_MERGE) && plain.contains(MERGE_DONE), "{plain}");

        let on = Task { start_from: Some(StartFrom::Task { task_id: "b".into() }), ..a.clone() };
        let below = Task { branch: Some("b".into()), status: Status::InReview, ..task("b") };
        assert!(of(&[on.clone(), below.clone()], main()).unwrap_err().contains("T-b, which this task lands after, isn't merged yet"));
        let merged = Task { status: Status::Done, ..below.clone() };
        assert!(of(&[on, merged.clone()], main()).unwrap().contains("This task lands after T-b, which is merged already"));

        let into = Task { merges_into: Some("b".into()), base_branch: None, ..a };
        assert!(of(&[into.clone(), below.clone()], main()).unwrap().contains("T-b's branch `b`"));
        assert!(of(&[into.clone(), merged], main()).unwrap().contains("This task merges into T-b, which is merged already"));
        assert!(of(std::slice::from_ref(&into), main()).unwrap_err().contains("choose where it merges now"));
        let open = Task { title: "Child".into(), ..into };
        assert!(of(&[below, open], main()).unwrap().contains("T-a (Child, todo)"));
    }
}
