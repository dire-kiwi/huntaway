//! Sets of tasks across repositories (HE-117; apps/server/src/tasks/sets.ts): one task per repository, made together,
//! the first the set's lead, all on one branch name. The rules, as plain functions.

use huntaway_protocol::contracts::{
    NewTask, StartFromInput, Status, Task, TaskKind, TaskMergeApproval,
};
use huntaway_protocol::errors::RpcError;

use super::checks::is_merged;
use super::columns::lead_id;

/// How many other projects a set can take: eight repositories in all.
pub const SET_OTHERS_MAX: usize = 7;

/// How far a taken branch name is counted on (`-2` up to this).
pub const BRANCH_SUFFIX_MAX: usize = 50;

/// The longest a pen's name is (penChecks.ts `PEN_NAME_MAX`, which `pen_checks` has too).
const PEN_NAME_MAX: usize = 60;

fn refuse(field: &str, reason: impl Into<String>) -> RpcError {
    RpcError::invalid(field, reason)
}

fn given(v: Option<&str>) -> bool {
    v.is_some_and(|v| !v.trim().is_empty())
}

/// A title as a folder or branch name: lowercase ASCII letters and digits, a dash between runs of anything else, at
/// most `max` long (apps/server/src/platform/slug.ts, shared with the git area).
pub fn slugify(s: &str, max: usize) -> String {
    let mut out = String::new();
    let mut dash = false;
    for c in s.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
            dash = false;
        } else if !dash && !out.is_empty() {
            out.push('-');
            dash = true;
        }
        if out.len() >= max {
            break;
        }
    }
    out.trim_matches('-').to_owned()
}

/// Whether `input` (with `also_in`) can be a set: a task in a project, with a worktree, starting from its project's base
/// branch and merging into it, and with a title to name the set's tasks and pen after.
pub fn check_set(input: &NewTask, also: &[String]) -> Result<(), RpcError> {
    let why = "a set of tasks across repositories";
    if matches!(input.task_type, Some(Some(_))) {
        return Err(refuse(
            "also_in",
            format!("a scratch task can't be {why}: it has no worktree or branch"),
        ));
    }
    if input.group.is_some() {
        return Err(refuse(
            "also_in",
            format!(
                "a group task can't be {why}: it plans across the group's projects, with no worktree"
            ),
        ));
    }
    if input.project_id.is_none() {
        return Err(refuse(
            "also_in",
            format!("{why} starts in a project: give project_id"),
        ));
    }
    if input.use_worktree == Some(Some(false)) {
        return Err(refuse(
            "also_in",
            format!("{why} works in a worktree in each repository: leave use_worktree on"),
        ));
    }
    if given(input.merges_into.as_ref().and_then(|m| m.as_deref())) {
        return Err(refuse(
            "also_in",
            format!(
                "{why} can't merge into another task: each of its tasks merges into its own project's base branch"
            ),
        ));
    }
    let elsewhere = match input.start_from.as_ref().and_then(|s| s.as_ref()) {
        None => false,
        Some(StartFromInput::String(s)) => !s.trim().is_empty(),
        Some(StartFromInput::StartFrom(_)) => true,
    };
    if elsewhere {
        return Err(refuse(
            "also_in",
            format!(
                "{why} can't start from elsewhere: each of its worktrees starts from its own project's base branch"
            ),
        ));
    }
    if input.title.as_deref().unwrap_or("").trim().is_empty() {
        return Err(refuse(
            "title",
            format!("{why} needs a title: its tasks and its pen are named after it"),
        ));
    }
    if also.len() > SET_OTHERS_MAX {
        return Err(refuse(
            "also_in",
            format!("{why} takes {SET_OTHERS_MAX} other projects at most"),
        ));
    }
    Ok(())
}

/// The branch a set led by `lead_key` (e.g. "HE-7") and titled `title` is named for, before it's made free.
pub fn set_branch_base(lead_key: &str, title: &str) -> String {
    let slug = slugify(title, 40);
    let lead = lead_key.to_lowercase();
    if slug.is_empty() {
        format!("ia/{lead}")
    } else {
        format!("ia/{lead}-{slug}")
    }
}

/// Whether branch `name` can't be made beside branch `other`: the same, or one a folder of the other.
fn clashes(name: &str, other: &str) -> bool {
    name == other
        || other.starts_with(&format!("{name}/"))
        || name.starts_with(&format!("{other}/"))
}

/// The first of `base`, `base-2` … `base-50` that no name in `taken` clashes with; None if all are taken.
pub fn free_branch_name(base: &str, taken: &[String]) -> Option<String> {
    (1..=BRANCH_SUFFIX_MAX)
        .map(|n| {
            if n == 1 {
                base.to_owned()
            } else {
                format!("{base}-{n}")
            }
        })
        .find(|name| !taken.iter().any(|t| clashes(name, t)))
}

/// The pen a set goes in when it's given none: named after its title, cut to a pen name's length (60 UTF-16 code
/// units, as JavaScript's `slice`; a character it would split is left out).
pub fn set_pen_name(title: &str) -> String {
    let words: Vec<&str> = title.split_whitespace().collect();
    let joined = words.join(" ");
    let mut out = String::new();
    let mut units = 0;
    for c in joined.chars() {
        units += c.len_utf16();
        if units > PEN_NAME_MAX {
            break;
        }
        out.push(c);
    }
    out.trim().to_owned()
}

// ---- landing together and leaving the set (HE-119) ------------------------------------------------------------

/// The id of the lead of the set `t` is in: its own when it leads one, or is in none.
pub fn lead_of(t: &Task) -> &str {
    lead_id(t).unwrap_or(&t.id)
}

/// The tasks of `t`'s set among `rows`, `t` too, in the order of `rows`. Just `t` for a task in no set.
pub fn set_of<'a>(rows: &'a [Task], t: &'a Task) -> Vec<&'a Task> {
    let lead = lead_of(t);
    let mut set: Vec<&Task> = rows
        .iter()
        .filter(|x| x.kind == TaskKind::Task && lead_of(x) == lead)
        .collect();
    if !set.iter().any(|x| x.id == t.id) {
        set.push(t);
    }
    set
}

/// Whether `t` counts as landing for its set: in Ready for merge and not waiting for the user's approval of its merge.
pub fn ready_to_land(t: &Task) -> bool {
    t.status == Status::ReadyForMerge && t.merge_approval != Some(TaskMergeApproval::Pending)
}

/// The tasks of its set that `t`'s merge waits for: every other open task that isn't in Ready for merge yet.
pub fn set_waits_for<'a>(set: &[&'a Task], t: &Task) -> Vec<&'a Task> {
    set.iter()
        .copied()
        .filter(|x| {
            x.id != t.id
                && x.kind == TaskKind::Task
                && x.status != Status::Done
                && !ready_to_land(x)
        })
        .collect()
}

/// Whether `t` was closed without being merged: done as not done or won't fix.
pub fn closed_unmerged(t: &Task) -> bool {
    t.status == Status::Done && !is_merged(t.status, t.resolution)
}

/// How a set's task left it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Gone {
    Deleted,
    Closed,
}

/// What a set's task leaving it writes on the others (`set`: the set's rows in the order they were made, `gone` among
/// them as it was): each `(id, lead_id)` to write.
pub fn hand_on_set(set: &[Task], gone: &Task, how: Gone) -> Vec<(String, Option<String>)> {
    if lead_id(gone).is_some() {
        return vec![];
    }
    let rest: Vec<&Task> = set
        .iter()
        .filter(|x| x.id != gone.id && lead_of(x) == gone.id)
        .collect();
    let heir = rest
        .iter()
        .find(|x| x.status != Status::Done)
        .or(if how == Gone::Deleted {
            rest.first()
        } else {
            None
        });
    let Some(heir) = heir else {
        return vec![];
    };
    let mut others = rest.clone();
    if how == Gone::Closed {
        others.push(gone);
    }
    others
        .into_iter()
        .filter_map(|x| {
            let lead = (x.id != heir.id).then(|| heir.id.clone());
            (lead_id(x).map(str::to_owned) != lead).then(|| (x.id.clone(), lead))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tasks::testing::row as task;
    use huntaway_protocol::contracts::{Resolution, StartFrom};

    const BASE: &str = "ia/he-7-api-and-client";

    #[test]
    fn a_sets_branch_name() {
        let many = |up_to: usize| -> Vec<String> {
            std::iter::once(BASE.to_owned())
                .chain((2..=up_to).map(|i| format!("{BASE}-{i}")))
                .collect()
        };
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        let cases: Vec<(&str, Vec<String>, Option<String>)> = vec![
            ("nothing taken", vec![], Some(BASE.into())),
            (
                "other branches only",
                s(&["main", "ia/he-6-other", "ia/he-70-api-and-client"]),
                Some(BASE.into()),
            ),
            ("taken", s(&[BASE]), Some(format!("{BASE}-2"))),
            (
                "taken with -2",
                vec![BASE.into(), format!("{BASE}-2")],
                Some(format!("{BASE}-3")),
            ),
            (
                "a folder of it taken",
                vec![format!("{BASE}/x")],
                Some(format!("{BASE}-2")),
            ),
            (
                "a branch it would be a folder of",
                s(&["ia/he-7-api-and-client-2/deep"]),
                Some(BASE.into()),
            ),
            ("one it would sit in", s(&["ia"]), None),
            (
                "one that only starts the same",
                vec![format!("{BASE}x"), format!("{BASE}-2x")],
                Some(BASE.into()),
            ),
            (
                "taken, and -2 nests with another",
                vec![BASE.into(), format!("{BASE}-2/y")],
                Some(format!("{BASE}-3")),
            ),
            ("taken up to -49", many(49), Some(format!("{BASE}-50"))),
            ("taken up to -50", many(50), None),
        ];
        for (what, taken, expected) in cases {
            assert_eq!(free_branch_name(BASE, &taken), expected, "{what}");
        }
    }

    #[test]
    fn is_the_leads_key_and_its_titles_slug() {
        assert_eq!(set_branch_base("HE-7", "API and client!"), BASE);
        assert_eq!(set_branch_base("HE-7", "!!!"), "ia/he-7");
        assert_eq!(
            set_branch_base("WEB-12", &"x".repeat(60)),
            format!("ia/web-12-{}", "x".repeat(40))
        );
    }

    #[test]
    fn a_sets_pen() {
        assert_eq!(set_pen_name("  API   and client "), "API and client");
        assert_eq!(
            set_pen_name(&format!("{}end", "word ".repeat(12))),
            "word ".repeat(12).trim()
        );
    }

    fn new(f: impl FnOnce(&mut NewTask)) -> NewTask {
        let mut t: NewTask = serde_json::from_str("{}").unwrap();
        f(&mut t);
        t
    }

    fn refusal(input: &NewTask, others: &[&str]) -> String {
        let others: Vec<String> = others.iter().map(|s| s.to_string()).collect();
        match check_set(input, &others) {
            Ok(()) => "ok".into(),
            Err(RpcError::Invalid { field, reason }) => format!("{field}: {reason}"),
            Err(e) => format!("{e:?}"),
        }
    }

    #[test]
    fn what_can_be_a_set() {
        let ok = |t: &mut NewTask| {
            t.project_id = Some("p".into());
            t.title = Some("API and client".into());
        };
        let why = "a set of tasks across repositories";
        let elsewhere = format!(
            "also_in: {why} can't start from elsewhere: each of its worktrees starts from its own project's base branch"
        );
        let cases: Vec<(&str, NewTask, String)> = vec![
            ("a task in a project", new(ok), "ok".into()),
            (
                "one starting from its base branch, said outright",
                new(|t| {
                    ok(t);
                    t.start_from = Some(Some(StartFromInput::String("".into())));
                    t.merges_into = Some(Some(" ".into()));
                }),
                "ok".into(),
            ),
            (
                "a scratch task",
                new(|t| {
                    ok(t);
                    t.task_type = Some(Some(Default::default()));
                }),
                format!("also_in: a scratch task can't be {why}: it has no worktree or branch"),
            ),
            (
                "a group task",
                new(|t| {
                    t.group = Some("Shop".into());
                    t.title = Some("Plan".into());
                }),
                format!(
                    "also_in: a group task can't be {why}: it plans across the group's projects, with no worktree"
                ),
            ),
            (
                "one in no project",
                new(|t| t.title = Some("Notes".into())),
                format!("also_in: {why} starts in a project: give project_id"),
            ),
            (
                "one without a worktree",
                new(|t| {
                    ok(t);
                    t.use_worktree = Some(Some(false));
                }),
                format!(
                    "also_in: {why} works in a worktree in each repository: leave use_worktree on"
                ),
            ),
            (
                "one merging into another task",
                new(|t| {
                    ok(t);
                    t.merges_into = Some(Some("HE-3".into()));
                }),
                format!(
                    "also_in: {why} can't merge into another task: each of its tasks merges into its own project's base branch"
                ),
            ),
            (
                "one starting from elsewhere",
                new(|t| {
                    ok(t);
                    t.start_from = Some(Some(StartFromInput::String("branch:dev".into())));
                }),
                elsewhere.clone(),
            ),
            (
                "one starting from a commit",
                new(|t| {
                    ok(t);
                    t.start_from = Some(Some(StartFromInput::StartFrom(StartFrom::Commit {
                        commit: "abc".into(),
                    })));
                }),
                elsewhere,
            ),
            (
                "one with only a description",
                new(|t| {
                    t.project_id = Some("p".into());
                    t.description = Some("Do it".into());
                }),
                format!("title: {why} needs a title: its tasks and its pen are named after it"),
            ),
        ];
        for (what, input, expected) in cases {
            assert_eq!(refusal(&input, &["API"]), expected, "{what}");
        }
        let ok_task = new(ok);
        assert_eq!(
            refusal(&ok_task, &["A", "B", "C", "D", "E", "F", "G"]),
            "ok"
        );
        assert_eq!(
            refusal(&ok_task, &["A", "B", "C", "D", "E", "F", "G", "H"]),
            format!("also_in: {why} takes 7 other projects at most")
        );
    }

    fn follower(id: &str, over: impl FnOnce(&mut Task)) -> Task {
        task(id, |t| {
            t.lead_id = Some(Some("a".into()));
            over(t);
        })
    }
    fn done(t: &mut Task) {
        t.status = Status::Done;
        t.resolution = Some(Resolution::NotDone);
    }
    fn write(rows: Vec<(String, Option<String>)>) -> Vec<String> {
        rows.into_iter()
            .map(|(id, lead)| format!("{id}→{}", lead.as_deref().unwrap_or("null")))
            .collect()
    }

    #[test]
    fn leaving_a_set() {
        let lead = || task("a", |_| {});
        let f = |id: &str| follower(id, |_| {});
        let d = |id: &str| follower(id, done);
        type Case<'a> = (&'a str, Vec<Task>, &'a str, Gone, Vec<&'a str>);
        let cases: Vec<Case> = vec![
            (
                "the lead deleted: the next by creation leads",
                vec![lead(), f("b"), f("c"), f("d")],
                "a",
                Gone::Deleted,
                vec!["b→null", "c→b", "d→b"],
            ),
            (
                "the lead closed: the next leads, and the closed lead follows it",
                vec![lead(), f("b"), f("c")],
                "a",
                Gone::Closed,
                vec!["b→null", "c→b", "a→b"],
            ),
            (
                "the next is closed: the next open one leads",
                vec![lead(), d("b"), f("c"), f("d")],
                "a",
                Gone::Deleted,
                vec!["b→c", "c→null", "d→c"],
            ),
            (
                "none open, deleted: the next leads all the same",
                vec![lead(), d("b"), d("c")],
                "a",
                Gone::Deleted,
                vec!["b→null", "c→b"],
            ),
            (
                "none open, closed: it still leads",
                vec![lead(), d("b")],
                "a",
                Gone::Closed,
                vec![],
            ),
            (
                "two left, the lead deleted: the other is an ordinary task",
                vec![lead(), f("b")],
                "a",
                Gone::Deleted,
                vec!["b→null"],
            ),
            (
                "two left, the lead closed: the other leads, the lead follows",
                vec![lead(), f("b")],
                "a",
                Gone::Closed,
                vec!["b→null", "a→b"],
            ),
            (
                "a follower deleted: nobody's changes",
                vec![lead(), f("b"), f("c")],
                "b",
                Gone::Deleted,
                vec![],
            ),
            (
                "a follower closed: nobody's changes",
                vec![lead(), f("b")],
                "b",
                Gone::Closed,
                vec![],
            ),
            ("a task in no set", vec![lead()], "a", Gone::Deleted, vec![]),
        ];
        for (what, set, gone, how, expected) in cases {
            let g = set.iter().find(|t| t.id == gone).unwrap();
            assert_eq!(write(hand_on_set(&set, g, how)), expected, "{what}");
        }
    }

    #[test]
    fn what_a_sets_merge_waits_for() {
        let rfm = |t: &mut Task| {
            t.status = Status::ReadyForMerge;
            t.merging = true;
        };
        let leading = task("a", rfm);
        let set = vec![
            leading.clone(),
            follower("b", |t| t.status = Status::InReview),
            follower("c", rfm),
            follower("d", |t| {
                rfm(t);
                t.merge_approval = Some(TaskMergeApproval::Pending);
            }),
            follower("e", done),
            follower("f", |t| {
                t.status = Status::Done;
                t.resolution = Some(Resolution::Done);
            }),
        ];
        let refs: Vec<&Task> = set.iter().collect();
        let ids = |v: Vec<&Task>| v.iter().map(|t| t.id.clone()).collect::<Vec<_>>();
        assert_eq!(ids(set_waits_for(&refs, &leading)), ["b", "d"]);
        let mut with_x = set.clone();
        with_x.push(task("x", |_| {}));
        let c = follower("c", |_| {});
        assert_eq!(ids(set_of(&with_x, &c)), ["a", "b", "c", "d", "e", "f"]);
        let x = task("x", |_| {});
        assert_eq!(ids(set_of(&set, &x)), ["x"]);
    }
}
