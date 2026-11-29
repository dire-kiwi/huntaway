//! merge/decide.test.ts: what the merge queue starts, a stack merging as one run, and sets landing together (its lanes'
//! and stacks' cases are huntaway-board's `lanes` tests).

use super::*;
use crate::merge::stack_threads::test_rows::row;
use huntaway_board::tasks::lanes::{StackState, held_reason_of, stack_state};
use huntaway_protocol::contracts::{Resolution, StartFrom, TaskRestack};

type F<'a> = &'a dyn Fn(&mut Task);

pub(crate) fn task(id: &str, overs: &[F]) -> Task {
    row(id, |t| {
        for o in overs {
            o(t);
        }
    })
}
pub(crate) fn queued(t: &mut Task) {
    t.status = Status::ReadyForMerge;
    t.merging = true;
}
pub(crate) fn merging(t: &mut Task) {
    queued(t);
    t.running = true;
}
pub(crate) fn merged_(t: &mut Task) {
    t.status = Status::Done;
    t.resolution = Some(Resolution::Done);
}
pub(crate) fn closed(t: &mut Task) {
    t.status = Status::Done;
    t.resolution = Some(Resolution::NotDone);
}
pub(crate) fn into(id: &'static str) -> impl Fn(&mut Task) {
    move |t: &mut Task| {
        t.merges_into = Some(id.into());
        t.start_from = Some(StartFrom::Task { task_id: id.into() });
    }
}
pub(crate) fn on(id: &'static str) -> impl Fn(&mut Task) {
    move |t: &mut Task| {
        t.start_from = Some(StartFrom::Task { task_id: id.into() });
        t.base_branch = Some(format!("ia/x-{id}"));
    }
}
fn at(p: f64) -> impl Fn(&mut Task) {
    move |t: &mut Task| t.position = p
}
fn approval(a: Option<TaskMergeApproval>) -> impl Fn(&mut Task) {
    move |t: &mut Task| t.merge_approval = a
}

#[derive(Debug, PartialEq, Default)]
struct Plan {
    leave_run: Vec<String>,
    summarise: Vec<String>,
    start: Vec<String>,
}

fn plan_with(tasks: &[Task], archived: bool, approval_required: bool, sets: &[Task]) -> Plan {
    let finished = HashSet::new();
    let p = decide_lanes(&LaneFacts {
        tasks,
        finished: &finished,
        archived,
        approval_required,
        sets,
    });
    Plan {
        leave_run: p
            .leave_run
            .iter()
            .map(|l| format!("{}{}", l.id, if l.said { "!" } else { "" }))
            .collect(),
        summarise: p.summarise.iter().map(|t| t.id.clone()).collect(),
        start: p.start.iter().map(|t| t.id.clone()).collect(),
    }
}
fn plan(tasks: &[Task]) -> Plan {
    plan_with(tasks, false, false, &[])
}
fn strings(ids: &[&str]) -> Vec<String> {
    ids.iter().map(|s| s.to_string()).collect()
}
fn starts(ids: &[&str]) -> Plan {
    Plan {
        start: strings(ids),
        ..Default::default()
    }
}
fn summarises(ids: &[&str]) -> Plan {
    Plan {
        summarise: strings(ids),
        ..Default::default()
    }
}
fn none() -> Plan {
    Plan::default()
}
fn nothing(_: &mut Task) {}

#[test]
fn one_at_a_time_per_lane_in_column_order() {
    let t = task("t", &[]);
    let a = task("a", &[&queued, &into("t")]);
    let b = task("b", &[&queued, &into("t")]);
    let o = task("o", &[&queued]);
    assert_eq!(
        plan(&[t.clone(), a, b.clone(), o.clone()]),
        starts(&["a", "o"])
    );
    // A merging: B waits; O goes.
    let a_merging = task("a", &[&merging, &into("t")]);
    assert_eq!(plan(&[t.clone(), a_merging, b.clone(), o]), starts(&["o"]));
    // A done: B goes.
    assert_eq!(
        plan(&[t, task("a", &[&into("t"), &merged_]), b]),
        starts(&["b"])
    );
    // Column order, not age.
    assert_eq!(
        plan(&[
            task("c", &[&queued, &at(1.0)]),
            task("d", &[&queued, &at(0.0)])
        ]),
        starts(&["d"])
    );
}

#[test]
fn a_merge_that_needs_changes_lets_the_queue_go_and_rejoins_at_the_back() {
    let b = task("b", &[&queued, &at(2.0)]);
    assert_eq!(plan(&[task("a", &[&merging, &at(1.0)]), b.clone()]), none());
    let stepped = |t: &mut Task| {
        t.status = Status::InProgress;
        t.remerge = true;
        t.running = true;
    };
    assert_eq!(
        plan(&[task("a", &[&stepped, &at(1.0)]), b.clone()]),
        starts(&["b"])
    );
    let waiting = |t: &mut Task| {
        t.status = Status::NeedsAttention;
        t.remerge = true;
    };
    assert_eq!(
        plan(&[task("a", &[&waiting, &at(1.0)]), b.clone()]),
        starts(&["b"])
    );
    assert_eq!(
        plan(&[
            task("a", &[&queued, &at(3.0)]),
            task("b", &[&merging, &at(2.0)])
        ]),
        none()
    );
    let rows = [task("a", &[&queued, &at(3.0)]), b];
    let ids: Vec<&str> = queued_merges(&rows, None, false)
        .iter()
        .map(|t| t.id.as_str())
        .collect();
    assert_eq!(ids, ["b", "a"]);
}

#[test]
fn a_merge_waiting_on_the_user_holds_its_lane() {
    let b = task("b", &[&queued]);
    let asked = |t: &mut Task| {
        t.status = Status::NeedsAttention;
        t.merging = true;
        t.attention_reason = Some("Which way?".into());
    };
    assert_eq!(plan(&[task("a", &[&asked]), b.clone()]), none());
    let limited = |t: &mut Task| {
        t.status = Status::NeedsAttention;
        t.merging = true;
        t.limit_reset_at = Some("2026-11-01T10:00:00.000Z".into());
    };
    assert_eq!(plan(&[task("a", &[&limited]), b]), none());
}

#[test]
fn an_archived_projects_merges_wait() {
    assert_eq!(
        plan_with(&[task("a", &[&queued])], true, false, &[]),
        none()
    );
}

#[test]
fn a_merge_needing_approval_is_summarised_whatever_the_slot() {
    let rows = [task("a", &[&merging]), task("b", &[&queued])];
    assert_eq!(plan_with(&rows, false, true, &[]), summarises(&["b"]));
    let pending = approval(Some(TaskMergeApproval::Pending));
    let approved = approval(Some(TaskMergeApproval::Approved));
    let rows = [
        task("b", &[&merging, &pending]),
        task("c", &[&queued, &approved]),
    ];
    assert_eq!(plan_with(&rows, false, true, &[]), starts(&["c"]));
    let rows = [task("b", &[&queued, &approved])];
    assert_eq!(plan_with(&rows, false, true, &[]), starts(&["b"]));
    // A merge already under way when the setting was turned on carries on.
    assert_eq!(plan_with(&rows, false, false, &[]), starts(&["b"]));
}

#[test]
fn closing_or_deleting_the_target_holds_the_tasks_merging_into_it() {
    let a = task("a", &[&queued, &into("t")]);
    assert_eq!(plan(&[task("t", &[&closed]), a.clone()]), none());
    assert_eq!(plan(std::slice::from_ref(&a)), none());
    assert_eq!(
        held_reason_of(&[task("t", &[&closed]), a.clone()], &a).as_deref(),
        Some(
            "X-t, which this task merges into, was closed without being merged: choose where it merges now"
        )
    );
    assert_eq!(
        held_reason_of(std::slice::from_ref(&a), &a).as_deref(),
        Some("The task this one merges into was deleted: choose where it merges now")
    );
    let x = task("x", &[&queued, &into("b")]);
    let chain = [
        task("c", &[&closed]),
        task("b", &[&into("c"), &merged_]),
        x.clone(),
    ];
    assert_eq!(
        held_reason_of(&chain, &x).as_deref(),
        Some(
            "X-c, which this task merges into, was closed without being merged: choose where it merges now"
        )
    );
    assert_eq!(plan(&[task("t", &[&merged_]), a]), starts(&["a"]));
}

#[test]
fn a_stack_level_waits_for_the_level_below_then_its_restack() {
    let level = |o: F| task("l", &[&queued, &on("b"), o]);
    let due = |t: &mut Task| t.restack = Some(TaskRestack::Due);
    let conflict = |t: &mut Task| t.restack = Some(TaskRestack::Conflict);
    let rows = [task("b", &[]), level(&nothing)];
    assert_eq!(stack_state(&rows, &rows[1]), StackState::Open);
    assert_eq!(plan(&rows), none());
    assert_eq!(plan(&[task("b", &[&merged_]), level(&due)]), none());
    assert_eq!(plan(&[task("b", &[&merged_]), level(&conflict)]), none());
    assert_eq!(
        plan(&[task("b", &[&merged_]), level(&nothing)]),
        starts(&["l"])
    );
    assert_eq!(plan(&[task("b", &[&closed]), level(&nothing)]), none());
    let l = level(&nothing);
    assert_eq!(
        held_reason_of(&[task("b", &[&closed]), l.clone()], &l).as_deref(),
        Some(
            "X-b, which this task lands after, was closed without being merged: choose where it merges now"
        )
    );
    assert_eq!(
        held_reason_of(std::slice::from_ref(&l), &l).as_deref(),
        Some("The task this one lands after was deleted: choose where it merges now")
    );
}

// ---- a stack merging as one run ----

fn in_run(t: &mut Task) {
    t.stack_run = Some("run1".into());
}
fn bottom(o: F) -> Task {
    task("a", &[&queued, &in_run, &at(5.0), o])
}
fn middle(o: F) -> Task {
    task("b", &[&queued, &on("a"), &in_run, &at(6.0), o])
}
fn top(o: F) -> Task {
    task("c", &[&queued, &on("b"), &in_run, &at(7.0), o])
}
fn other() -> Task {
    task("o", &[&queued, &at(1.0)])
}

#[test]
fn a_run_merges_bottom_first_with_nothing_between_its_levels() {
    assert_eq!(
        plan(&[other(), bottom(&nothing), middle(&nothing), top(&nothing)]),
        starts(&["o"])
    );
    let running = |t: &mut Task| t.running = true;
    assert_eq!(plan(&[other(), bottom(&running)]), none());
    let due = |t: &mut Task| t.restack = Some(TaskRestack::Due);
    let rows = [other(), bottom(&merged_), middle(&due), top(&nothing)];
    assert_eq!(plan(&rows), none());
    assert_eq!(
        stack_run_lanes(&rows).get("").map(String::as_str),
        Some("run1")
    );
    assert_eq!(
        plan(&[other(), bottom(&merged_), middle(&nothing), top(&nothing)]),
        starts(&["b"])
    );
    assert_eq!(
        plan(&[other(), bottom(&merged_), middle(&merged_), top(&merged_)]),
        Plan {
            leave_run: strings(&["a", "b", "c"]),
            summarise: vec![],
            start: strings(&["o"]),
        }
    );
}

#[test]
fn a_level_that_steps_out_takes_those_above_out_of_the_run() {
    let out = |t: &mut Task| {
        t.status = Status::InProgress;
        t.merging = false;
        t.remerge = true;
        t.stack_run = None;
    };
    let rows = [other(), bottom(&merged_), middle(&out), top(&nothing)];
    assert_eq!(
        settle_stack_runs(&rows),
        vec![
            LeaveRun {
                id: "a".into(),
                said: false
            },
            LeaveRun {
                id: "c".into(),
                said: true
            },
        ]
    );
    assert_eq!(
        plan(&rows),
        Plan {
            leave_run: strings(&["a", "c!"]),
            summarise: vec![],
            start: strings(&["o"]),
        }
    );
}

#[test]
fn a_runs_levels_are_all_summarised_before_the_first_merges() {
    let rows = [bottom(&nothing), middle(&nothing), top(&nothing)];
    assert_eq!(
        plan_with(&rows, false, true, &[]),
        summarises(&["b", "c", "a"])
    );
    let approved = approval(Some(TaskMergeApproval::Approved));
    let waiting_on = |t: &mut Task| {
        t.merge_approval = Some(TaskMergeApproval::Pending);
        t.status = Status::NeedsAttention;
    };
    let waiting = [bottom(&approved), middle(&waiting_on), top(&approved)];
    assert!(awaits_approvals(&waiting, &bottom(&approved), true));
    assert_eq!(plan_with(&waiting, false, true, &[]), none());
    let all = [bottom(&approved), middle(&approved), top(&approved)];
    assert_eq!(plan_with(&all, false, true, &[]), starts(&["a"]));
}

// ---- sets across repositories (HE-119) ----

fn follower(id: &str, o: F) -> Task {
    let set = |t: &mut Task| {
        t.project_id = Some("other".into());
        t.lead_id = Some(Some("a".into()));
    };
    task(id, &[&set, o])
}

#[test]
fn a_sets_task_merges_once_its_set_is_in_ready_for_merge() {
    let wait = |t: &mut Task| t.status = Status::InReview;
    let pending = |t: &mut Task| {
        queued(t);
        t.merge_approval = Some(TaskMergeApproval::Pending);
    };
    let todo = |t: &mut Task| t.status = Status::Todo;
    let wont = |t: &mut Task| {
        t.status = Status::Done;
        t.resolution = Some(Resolution::WontFix);
    };
    let ready_merging = |t: &mut Task| {
        merging(t);
        t.running = false;
    };
    let approved = |t: &mut Task| {
        queued(t);
        t.merge_approval = Some(TaskMergeApproval::Approved);
    };
    let failed = |t: &mut Task| {
        merging(t);
        t.status = Status::NeedsAttention;
        t.running = false;
    };
    let stepped = |t: &mut Task| {
        t.status = Status::InProgress;
        t.remerge = true;
    };
    type Case<'a> = (
        &'a str,
        F<'a>,
        F<'a>,
        F<'a>,
        bool,
        &'a [&'a str],
        &'a [&'a str],
    );
    let cases: Vec<Case> = vec![
        (
            "the whole set in Ready for merge",
            &queued,
            &queued,
            &queued,
            false,
            &["a"],
            &[],
        ),
        (
            "one still in review",
            &queued,
            &queued,
            &wait,
            false,
            &[],
            &[],
        ),
        ("one in To do", &queued, &todo, &queued, false, &[], &[]),
        (
            "one closed as not done",
            &queued,
            &closed,
            &queued,
            false,
            &["a"],
            &[],
        ),
        (
            "one closed as won't fix",
            &queued,
            &wont,
            &queued,
            false,
            &["a"],
            &[],
        ),
        (
            "one merged already",
            &queued,
            &merged_,
            &queued,
            false,
            &["a"],
            &[],
        ),
        (
            "the others merging in their own projects",
            &queued,
            &merging,
            &ready_merging,
            false,
            &["a"],
            &[],
        ),
        (
            "one waiting for the user's approval",
            &queued,
            &pending,
            &queued,
            false,
            &[],
            &[],
        ),
        (
            "one approved",
            &queued,
            &approved,
            &queued,
            false,
            &["a"],
            &[],
        ),
        (
            "one whose merge failed",
            &queued,
            &failed,
            &queued,
            false,
            &[],
            &[],
        ),
        (
            "one that stepped out to make changes",
            &queued,
            &stepped,
            &queued,
            false,
            &[],
            &[],
        ),
        (
            "a follower waits for its lead too",
            &wait,
            &queued,
            &queued,
            false,
            &[],
            &[],
        ),
        (
            "waiting, its merge is still summarised",
            &queued,
            &wait,
            &queued,
            true,
            &[],
            &["a"],
        ),
    ];
    for (what, a, c, d, approval_required, start, summarise) in cases {
        let a = task("a", &[a]);
        let sets = [a.clone(), follower("c", c), follower("d", d)];
        assert_eq!(
            plan_with(&[a], false, approval_required, &sets),
            Plan {
                leave_run: vec![],
                summarise: strings(summarise),
                start: strings(start),
            },
            "{what}"
        );
    }
}

#[test]
fn a_waiting_sets_task_lets_the_next_in_its_lane_merge() {
    let a = task("a", &[&queued, &at(1.0)]);
    let b = task("b", &[&queued, &at(2.0)]);
    let wait = |t: &mut Task| t.status = Status::InReview;
    let sets = [a.clone(), follower("c", &wait)];
    assert_eq!(plan_with(&[a, b], false, false, &sets).start, ["b"]);
}

#[test]
fn a_follower_here_merges_once_its_lead_elsewhere_is_there() {
    let led = |t: &mut Task| t.lead_id = Some(Some("a".into()));
    let c = task("c", &[&queued, &led]);
    let elsewhere = |t: &mut Task| t.project_id = Some("other".into());
    let a = task("a", &[&queued, &elsewhere]);
    assert_eq!(
        plan_with(std::slice::from_ref(&c), false, false, &[a, c.clone()]).start,
        ["c"]
    );
    let a = task("a", &[&elsewhere]);
    assert!(
        plan_with(std::slice::from_ref(&c), false, false, &[a, c.clone()])
            .start
            .is_empty()
    );
}

#[test]
fn a_task_in_no_set_doesnt_wait() {
    let wait = |t: &mut Task| t.status = Status::InReview;
    let sets = [task("a", &[&wait]), follower("c", &wait)];
    assert_eq!(
        plan_with(&[task("x", &[&queued])], false, false, &sets).start,
        ["x"]
    );
}
