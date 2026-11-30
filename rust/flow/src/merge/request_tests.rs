//! merge/request.test.ts: what a merge request says.

use super::*;
use crate::merge::stack_threads::test_rows::row;
use huntaway_protocol::contracts::{Carries, Resolution};

/// Task `n` (`t<n>`, WEB-n, "Task n" on `ia/web-n`), in In review.
fn task(n: u8, over: impl FnOnce(&mut Task)) -> Task {
    row(&((b'a' + n - 1) as char).to_string(), |t| {
        t.id = format!("t{n}");
        t.key = format!("WEB-{n}");
        t.title = format!("Task {n}");
        t.branch = Some(format!("ia/web-{n}"));
        over(t);
    })
}

fn text(rows: &[Task], t: &Task, base: Option<&str>) -> String {
    match merge_request_text(
        rows,
        &MergeRequestInput {
            task: t,
            merge_prompt: None,
            base,
            workflow_instructions: None,
            workflow_finish: None,
        },
    ) {
        Ok(s) => s,
        Err(e) => format!("failed: {e}"),
    }
}

fn on(below: &str, base: &str) -> impl FnOnce(&mut Task) {
    let (below, base) = (below.to_owned(), base.to_owned());
    move |t: &mut Task| {
        t.start_from = Some(StartFrom::Task { task_id: below });
        t.base_branch = Some(base);
    }
}

#[test]
fn asks_to_merge_the_branch_with_instructions_stepping_out_and_saying_its_merged() {
    let t = task(1, |t| {
        t.status = Status::ReadyForMerge;
        t.merging = true;
    });
    let said = text(std::slice::from_ref(&t), &t, Some("main"));
    assert!(
        said.starts_with(
            "The user moved this task to \"Ready for merge\". Merge branch `ia/web-1` into `main`.\n\n"
        ),
        "{said}"
    );
    assert!(said.contains("If you can't merge, call `request_user_input` explaining why. Once it is merged, call `update_task` to set this task's status to `done`."), "{said}");
    assert!(said.contains("with `remerge` true"));
    let approved = task(1, |t| t.merge_approval = Some(TaskMergeApproval::Approved));
    assert!(text(&[t], &approved, Some("main")).contains("The user approved the merge."));
}

#[test]
fn a_stacked_task_targets_the_branch_below_until_merged_then_where_it_went() {
    let first = task(1, |_| {});
    let second = task(2, on("t1", "ia/web-1"));
    let failed = stacked_merge(&[first, second.clone()], &second, Some("ia/web-1"));
    assert!(
        failed
            .as_ref()
            .unwrap_err()
            .starts_with("WEB-1, which this task lands after, isn't merged yet"),
        "{failed:?}"
    );
    let merged = task(1, |t| {
        t.status = Status::Done;
        t.resolution = Some(Resolution::Done);
    });
    let said = stacked_merge(&[merged.clone(), second.clone()], &second, Some("main")).unwrap();
    assert!(
        said.contains(
            "if its pull request still targets `ia/web-1`, change its base to `main` first"
        ),
        "{said}"
    );
    let restacked = task(2, |t| {
        on("t1", "main")(t);
        t.github_stack = Some(7);
    });
    let told = stacked_merge(&[merged, restacked.clone()], &restacked, Some("main")).unwrap();
    assert!(
        told.contains("its branch was restacked onto `main` (by GitHub"),
        "{told}"
    );
    let wont = task(1, |t| {
        t.status = Status::Done;
        t.resolution = Some(Resolution::WontFix);
    });
    let closed = stacked_merge(&[wont, second.clone()], &second, Some("ia/web-1"));
    assert!(
        closed
            .unwrap_err()
            .ends_with("was closed without being merged: choose where it merges now")
    );
    let first = task(1, |_| {});
    assert_eq!(
        stacked_merge(std::slice::from_ref(&first), &first, Some("main")),
        Ok(String::new())
    );
}

#[test]
fn a_task_merging_into_another_merges_onto_its_branch_then_where_it_went() {
    let target = task(1, |_| {});
    let a = task(2, |t| {
        t.merges_into = Some("t1".into());
        t.base_branch = Some("ia/web-1".into());
    });
    assert!(
        text(&[target, a.clone()], &a, Some("ia/web-1")).contains(
            "This task merges into WEB-1 (\"Task 1\", in review): its work goes onto WEB-1's branch `ia/web-1`"
        ),
        "{}",
        text(&[task(1, |_| {}), a.clone()], &a, Some("ia/web-1"))
    );
    let merged = task(1, |t| {
        t.status = Status::Done;
        t.resolution = Some(Resolution::Done);
    });
    assert!(
        text(&[merged, a.clone()], &a, Some("main")).contains(
            "This task merges into WEB-1, which is merged already, so merge it into `main`"
        )
    );
    let not_done = task(1, |t| {
        t.status = Status::Done;
        t.resolution = Some(Resolution::NotDone);
    });
    assert_eq!(
        text(&[not_done, a.clone()], &a, Some("main")),
        "failed: the task it merges into was closed without being merged, or deleted: choose where it merges now"
    );
}

#[test]
fn a_targets_merge_asks_about_tasks_merging_into_it() {
    let target = task(1, |t| {
        t.status = Status::ReadyForMerge;
        t.merging = true;
    });
    let a = task(2, |t| {
        t.merges_into = Some("t1".into());
        t.status = Status::Todo;
    });
    let said = text(&[target.clone(), a], &target, Some("main"));
    assert!(
        said.contains(
            "Other tasks merge into this one's branch, and some of them aren't done yet: WEB-2 (Task 2, todo). Ask the user"
        ),
        "{said}"
    );
    let done = task(2, |t| {
        t.merges_into = Some("t1".into());
        t.status = Status::Done;
        t.resolution = Some(Resolution::Done);
    });
    assert!(
        text(&[target.clone(), done], &target, Some("main"))
            .contains("Other tasks were merged into this one's branch: bring it up to date first")
    );
}

#[test]
fn a_task_sent_elsewhere_from_a_closed_target_is_asked_about_its_commits() {
    let b = task(2, |t| {
        t.carries = Some(Carries {
            key: Some("WEB-1".into()),
            commit: Some("abc123".into()),
        })
    });
    let said = text(std::slice::from_ref(&b), &b, Some("master"));
    assert!(said.contains("This task's branch started on top of WEB-1's, which was closed without being merged, so it may still have WEB-1's commits"), "{said}");
    assert!(said.contains("before commit `abc123`"));
    assert!(said.contains("`git log master..ia/web-2`"));
    assert!(said.contains("(`git rebase --onto master abc123`, then force-push the branch)"));
}

#[test]
fn a_level_of_a_run_is_told_how_many_levels_follow_it() {
    let run = |t: &mut Task| t.stack_run = Some("r1".into());
    let a = task(1, run);
    let b = task(2, |t| {
        run(t);
        on("t1", "ia/web-1")(t);
    });
    let c = task(3, |t| {
        run(t);
        on("t2", "ia/web-2")(t);
    });
    assert!(
        text(&[a.clone(), b.clone(), c], &a, Some("main")).contains(
            "The user is merging this task's whole stack at once: the 2 levels above it merge right after this one"
        )
    );
    assert!(
        text(&[a.clone(), b], &a, Some("main"))
            .contains("the level above it merges right after this one")
    );
}
