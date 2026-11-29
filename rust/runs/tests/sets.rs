//! apps/server/src/runs/sets.test.ts, case for case: a set's lead's runs (HE-118): which followers a run is given, and
//! what its end does with them, as tables.

mod wire_task;

use huntaway_board::tasks::columns::TaskColumns;
use huntaway_protocol::contracts::{Status, Task, TaskKind, WorktreeState};
use huntaway_runs::finish::FinishDecision;
use huntaway_runs::sets::{
    FollowerMove, awaits_lead, decide_followers, is_lead, lead_finished, takes_grant,
};

const LEAD: &str = "lead";

/// A decision with these columns, `review` and `work_done`, the rest empty.
fn decision(status: Option<Status>, review: bool, work_done: bool) -> FinishDecision {
    FinishDecision {
        notices: vec![],
        columns: TaskColumns {
            running: Some(false),
            status,
            ..Default::default()
        },
        send_queued: false,
        nudge: None,
        work_done,
        merge_finished: false,
        review,
    }
}

/// The ends of a lead's run, and whether each finished its work.
fn ends() -> Vec<(&'static str, FinishDecision, bool)> {
    vec![
        (
            "to In review",
            decision(Some(Status::InReview), false, false),
            true,
        ),
        (
            "held in In progress for its review (HE-66)",
            decision(Some(Status::InProgress), true, false),
            true,
        ),
        (
            "handed to its workflow's column",
            decision(None, false, true),
            true,
        ),
        (
            "a question, a failure or a stop",
            decision(Some(Status::NeedsAttention), false, false),
            false,
        ),
        (
            "held in In progress to finish its todo list",
            decision(None, false, false),
            false,
        ),
        (
            "back in the merge queue",
            decision(Some(Status::ReadyForMerge), false, false),
            false,
        ),
        ("a compaction", decision(None, false, false), false),
    ]
}

fn follower(id: &str, status: Status, running: bool) -> Task {
    wire_task::task(|t| {
        t.id = id.into();
        t.lead_id = Some(Some(LEAD.into()));
        t.status = status;
        t.running = running;
    })
}

#[test]
fn leads_when_it_has_the_sets_branch_and_no_lead_a_follower_waits_for_it_in_to_do_with_no_run_of_its_own()
 {
    let lead = |kind, lead_id: Option<&str>, set_branch: Option<&str>| {
        wire_task::task(|t| {
            t.kind = kind;
            t.lead_id = Some(lead_id.map(Into::into));
            t.set_branch = Some(set_branch.map(Into::into));
        })
    };
    assert!(is_lead(&lead(TaskKind::Task, None, Some("ia/api-1-x"))));
    assert!(!is_lead(&lead(
        TaskKind::Task,
        Some(LEAD),
        Some("ia/api-1-x")
    )));
    assert!(!is_lead(&lead(TaskKind::Task, None, None)));
    assert!(!is_lead(&lead(TaskKind::Review, None, Some("ia/api-1-x"))));
    let f = wire_task::task(|t| {
        t.lead_id = Some(Some(LEAD.into()));
        t.status = Status::Todo;
        t.running = false;
        t.worktree_state = WorktreeState::Ready;
        t.worktree_path = Some("/w/1".into());
    });
    let cases = [
        f.clone(),
        Task {
            running: true,
            ..f.clone()
        },
        Task {
            status: Status::InReview,
            ..f.clone()
        },
        Task {
            worktree_state: WorktreeState::Error,
            ..f.clone()
        },
        Task {
            lead_id: Some(None),
            ..f.clone()
        },
    ];
    assert_eq!(
        cases
            .iter()
            .map(|t| [awaits_lead(t), takes_grant(t)])
            .collect::<Vec<_>>(),
        [
            [true, true],
            [false, false],
            [false, false],
            [true, false],
            [false, false],
        ]
    );
}

#[test]
fn finishes_its_work_wherever_it_would_have_gone_to_in_review_before_he_66s_hold() {
    for (name, decision, finished) in ends() {
        assert_eq!(lead_finished(&decision), finished, "{name}");
    }
}

#[test]
fn moves_the_followers_waiting_for_it_on_their_work_only_when_it_ends_with_its_work_finished() {
    let rows = [
        (follower("commits", Status::Todo, false), true),
        // An agent often leaves its edits uncommitted: `has_work_to_merge` counts them, and they're the set's work too.
        (follower("uncommitted", Status::Todo, false), true),
        (follower("nothing", Status::Todo, false), false),
        // Past To do, or with a run of its own: its own run's end moves it.
        (follower("reviewed", Status::InReview, false), true),
        (follower("own run", Status::Todo, true), true),
        (follower("closed", Status::Done, false), false),
    ];
    let followers: Vec<(&Task, bool)> = rows.iter().map(|(t, work)| (t, *work)).collect();
    for (name, decision, finished) in ends() {
        let expected = if finished {
            vec![
                FollowerMove::Review("commits".into()),
                FollowerMove::Review("uncommitted".into()),
                FollowerMove::Close("nothing".into()),
            ]
        } else {
            vec![]
        };
        assert_eq!(decide_followers(&decision, &followers), expected, "{name}");
    }
    // Each later run that ends with its work finished decides again, for those still waiting.
    assert_eq!(decide_followers(&ends()[0].1, &[]), vec![]);
}
