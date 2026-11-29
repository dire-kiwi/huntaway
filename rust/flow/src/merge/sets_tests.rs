//! merge/sets.test.ts: which changes of a set's task are its merge failing.

use super::*;
use crate::merge::stack_threads::test_rows::row;
use huntaway_protocol::contracts::Resolution;

fn merging(t: &mut Task) {
    t.status = Status::ReadyForMerge;
    t.merging = true;
    t.running = true;
}

#[test]
fn a_sets_tasks_merge_failing() {
    type F = Box<dyn Fn(&mut Task)>;
    let cases: Vec<(&str, F, F, bool)> = vec![
        (
            "its merge needs attention",
            Box::new(merging),
            Box::new(|t| {
                t.status = Status::NeedsAttention;
                t.running = false;
                t.attention_reason = Some("Merge conflict".into());
            }),
            true,
        ),
        (
            "moved out of the merge by the user",
            Box::new(merging),
            Box::new(|t| {
                t.status = Status::InReview;
                t.merging = false;
                t.running = false;
            }),
            true,
        ),
        (
            "closed as not done while merging",
            Box::new(merging),
            Box::new(|t| {
                t.status = Status::Done;
                t.resolution = Some(Resolution::NotDone);
                t.merging = false;
                t.running = false;
            }),
            true,
        ),
        (
            "merged",
            Box::new(merging),
            Box::new(|t| {
                t.status = Status::Done;
                t.resolution = Some(Resolution::Done);
                t.merging = false;
                t.running = false;
            }),
            false,
        ),
        (
            "merged and handed to its project's workflow",
            Box::new(merging),
            Box::new(|t| {
                t.status = Status::ReadyForMerge;
                t.merging = false;
                t.running = false;
            }),
            false,
        ),
        (
            "stepped out to make changes",
            Box::new(merging),
            Box::new(|t| {
                t.status = Status::InProgress;
                t.merging = false;
                t.remerge = true;
            }),
            false,
        ),
        (
            "its summary ended, waiting for approval",
            Box::new(|t| {
                merging(t);
                t.merge_approval = Some(TaskMergeApproval::Pending);
            }),
            Box::new(|t| {
                t.status = Status::NeedsAttention;
                t.running = false;
                t.merge_approval = Some(TaskMergeApproval::Pending);
            }),
            false,
        ),
        (
            "already needing attention, then moved",
            Box::new(|t| {
                merging(t);
                t.status = Status::NeedsAttention;
                t.running = false;
            }),
            Box::new(|t| {
                t.status = Status::InReview;
                t.merging = false;
            }),
            false,
        ),
        (
            "not merging",
            Box::new(|t| t.status = Status::InReview),
            Box::new(|t| t.status = Status::NeedsAttention),
            false,
        ),
    ];
    for (what, before, after, failed) in cases {
        let b = row("b", |t| before(t));
        let a = row("b", |t| {
            before(t);
            after(t);
        });
        assert_eq!(merge_failed(&b, &a), failed, "{what}");
    }
}

#[test]
fn the_lead_is_told_which_merged_and_why() {
    let failed = row("b", |t| {
        t.status = Status::NeedsAttention;
        t.attention_reason = Some("Merge conflict".into());
    });
    let merged = row("c", |_| {});
    assert_eq!(
        set_merge_failed_text(&failed, &[&merged]),
        "X-b couldn't merge, after X-c of its set has merged: Merge conflict. The set's tasks not merged yet wait until it's in Ready for merge again; settle it with X-b, or close it as not done"
    );
    let moved = row("b", |t| t.status = Status::InReview);
    assert!(
        set_merge_failed_text(&moved, &[&merged, &merged]).contains(
            "have merged: it left the merge without being merged (it's in In review now)"
        )
    );
}
