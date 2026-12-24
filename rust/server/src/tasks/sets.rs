//! Sets: one piece of work across several repositories, as a task in each with the same branch, led by the first.

use super::lanes::is_merged;
use crate::contract::types::{AssistantTaskMergeApproval, NewTask, Status, Task, TaskKind};
use crate::error::{Res, invalid};
use crate::platform::text::{slug, some};

const OTHERS_MAX: usize = 7;
pub const BRANCH_SUFFIX_MAX: usize = 50;

pub fn check(input: &NewTask, also: &[String]) -> Res<()> {
    let why = "a set of tasks across repositories";
    let no = |reason: String| Err(invalid("also_in", reason));
    if input.task_type.as_ref().and_then(Option::as_deref) == Some("scratch") {
        return no(format!("a scratch task can't be {why}: it has no worktree or branch"));
    }
    if input.group.is_some() {
        return no(format!("a group task can't be {why}: it plans across the group's projects, with no worktree"));
    }
    if input.project_id.is_none() {
        return no(format!("{why} starts in a project: give project_id"));
    }
    if input.use_worktree == Some(Some(false)) {
        return no(format!("{why} works in a worktree in each repository: leave use_worktree on"));
    }
    if input.merges_into.clone().flatten().is_some_and(|m| some(&m).is_some()) {
        return no(format!("{why} can't merge into another task: each of its tasks merges into its own project's base branch"));
    }
    if input.start_from.clone().flatten().is_some_and(|from| from.as_str().is_none_or(|s| some(s).is_some())) {
        return no(format!("{why} can't start from elsewhere: each of its worktrees starts from its own project's base branch"));
    }
    if input.title.as_deref().and_then(some).is_none() {
        return Err(invalid("title", format!("{why} needs a title: its tasks and its pen are named after it")));
    }
    if also.len() > OTHERS_MAX { no(format!("{why} takes {OTHERS_MAX} other projects at most")) } else { Ok(()) }
}

pub fn branch_base(lead_key: &str, title: &str) -> String {
    let slug = slug(title, 40);
    format!("ia/{}{}{slug}", lead_key.to_lowercase(), if slug.is_empty() { "" } else { "-" })
}

/// The first of `base`, `base-2`… that git can have beside these.
pub fn free_branch(base: &str, taken: &[String]) -> Option<String> {
    let clashes = |name: &str, other: &str| name == other || other.starts_with(&format!("{name}/")) || name.starts_with(&format!("{other}/"));
    (1..=BRANCH_SUFFIX_MAX).map(|n| if n == 1 { base.to_owned() } else { format!("{base}-{n}") }).find(|name| !taken.iter().any(|t| clashes(name, t)))
}

pub fn pen_name(title: &str) -> String {
    let words = title.split_whitespace().collect::<Vec<_>>().join(" ");
    crate::platform::text::head(&words, super::pens::NAME_MAX).trim().to_owned()
}

pub fn lead_of(t: &Task) -> &str {
    t.lead_id.as_deref().unwrap_or(&t.id)
}
/// The tasks of a task's set, itself among them.
pub fn set_of<'a>(rows: &'a [Task], t: &'a Task) -> Vec<&'a Task> {
    let mut set: Vec<&Task> = rows.iter().filter(|x| x.kind == TaskKind::Task && lead_of(x) == lead_of(t)).collect();
    if !set.iter().any(|x| x.id == t.id) {
        set.push(t);
    }
    set
}

pub fn ready_to_land(t: &Task) -> bool {
    t.status == Status::ReadyForMerge && t.merge_approval != Some(AssistantTaskMergeApproval::Pending)
}
/// The others of its set that have to be ready before it can merge.
pub fn waits_for<'a>(set: &[&'a Task], t: &Task) -> Vec<&'a Task> {
    set.iter().copied().filter(|x| x.id != t.id && x.kind == TaskKind::Task && x.status != Status::Done && !ready_to_land(x)).collect()
}
pub fn closed_unmerged(t: &Task) -> bool {
    t.status == Status::Done && !is_merged(t)
}

/// Who leads a set's tasks once its lead is gone: each task with its new lead, those that change.
pub fn hand_on(set: &[Task], gone: &Task, deleted: bool) -> Vec<(String, Option<String>)> {
    if gone.lead_id.is_some() {
        return vec![];
    }
    let rest: Vec<&Task> = set.iter().filter(|x| x.id != gone.id && lead_of(x) == gone.id).collect();
    let Some(heir) = rest.iter().find(|x| x.status != Status::Done).or_else(|| rest.first().filter(|_| deleted)) else { return vec![] };
    let lead = |x: &Task| (x.id != heir.id).then(|| heir.id.clone());
    let all = rest.iter().copied().chain((!deleted).then_some(gone));
    all.filter(|x| x.lead_id != lead(x)).map(|x| (x.id.clone(), lead(x))).collect()
}

#[cfg(test)]
mod tests {
    use super::super::lanes::tests::task;
    use super::*;

    #[test]
    fn a_branch_that_is_free_in_every_repository() {
        assert_eq!(branch_base("HE-1", "Fix it!"), "ia/he-1-fix-it");
        let taken = ["ia/x".to_owned(), "ia/x-2/deeper".to_owned()];
        assert_eq!(free_branch("ia/x", &taken).as_deref(), Some("ia/x-3"));
        assert_eq!(free_branch("ia/x", &["ia".to_owned()]), None);
    }

    #[test]
    fn a_set_gets_another_lead() {
        let follower = |id: &str| Task { lead_id: Some("a".into()), ..task(id) };
        let set = [task("a"), Task { status: Status::Done, ..follower("b") }, follower("c")];
        assert_eq!(hand_on(&set, &set[0], true), [("b".into(), Some("c".into())), ("c".into(), None)]);
        assert_eq!(hand_on(&set, &set[0], false).len(), 3);
        assert!(hand_on(&set, &set[1], true).is_empty());
    }
}
