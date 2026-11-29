//! apps/server/src/runs/finish.test.ts, case for case: the end of a run's decision (huntaway's runner/output.ts
//! `on_exit` and `finish`, runner/todos.ts), first match wins. The cases that need merges, workflows, reviews or a
//! plan's checkpoints are here as facts that are false until those areas give them.

mod wire_task;

use huntaway_board::tasks::columns::TaskColumns;
use huntaway_platform::changes::RunExitStatus;
use huntaway_protocol::contracts::{
    Status, Task, TaskKind, TaskMergeApproval, TaskType, Todo, TodoStatus, WorktreeState,
};
use huntaway_protocol::thread::NoticeLevel;
use huntaway_runs::finish::{
    APPROVAL, EndNotice, FinishDecision, FinishDue, FinishFacts, PLAN_READY, decide_finish, nudged,
    outcome_from, review_due, todo_reason,
};
use huntaway_runs::{Outcome, RunKind, StopState};

/// finish.test.ts's `task`: In progress, in no project.
fn task(over: impl FnOnce(&mut Task)) -> Task {
    wire_task::task(|t| {
        t.status = Status::InProgress;
        over(t);
    })
}

/// finish.test.ts's `facts(over)`, on `task`.
fn facts(task: &Task, over: impl FnOnce(&mut FinishFacts)) -> FinishDecision {
    let mut f = FinishFacts {
        outcome: Outcome::Ok,
        run_kind: RunKind::Prompt,
        attention: None,
        finished: false,
        task,
        limit_ahead: false,
        limit_wait: false,
        config_name: "Work".into(),
        merge_held: None,
        merges_to_done: false,
        finish_due: None,
        plan_only: false,
        nudged: false,
        end_of_merge_queue: 9.0,
        review_due: false,
    };
    over(&mut f);
    decide_finish(&f)
}

/// `facts()` on the default task.
fn plain(over: impl FnOnce(&mut FinishFacts)) -> FinishDecision {
    facts(&task(|_| {}), over)
}

fn failed(reason: &str) -> Outcome {
    Outcome::Failed {
        reason: reason.into(),
    }
}

fn todo(text: &str, status: TodoStatus) -> Todo {
    Todo {
        text: text.into(),
        status,
    }
}

fn exit(code: Option<i32>, signal: Option<i32>) -> RunExitStatus {
    RunExitStatus {
        code,
        signal,
        error: None,
    }
}

fn note(level: NoticeLevel, text: &str, detail: Option<&str>) -> EndNotice {
    EndNotice {
        level,
        text: text.into(),
        detail: detail.map(Into::into),
    }
}

/// `{ running: false, attention_reason: reason, status }`.
fn attention(reason: &str, status: Status) -> TaskColumns {
    TaskColumns {
        running: Some(false),
        attention_reason: Some(Some(reason.into())),
        status: Some(status),
        ..Default::default()
    }
}

/// `{ running: false, attention_reason: null }`.
fn stays() -> TaskColumns {
    TaskColumns {
        running: Some(false),
        attention_reason: Some(None),
        ..Default::default()
    }
}

#[test]
fn outcome_a_stop_is_cancelled_the_last_turns_error_fails_it_exit_0_after_a_result_is_ok_else_how_it_exited_with_err_log()
 {
    let ok = exit(Some(0), None);
    assert_eq!(
        outcome_from(StopState::Interrupted, None, true, &ok, "", false),
        Outcome::Cancelled
    );
    assert_eq!(
        outcome_from(StopState::None, Some("boom"), true, &ok, "", false),
        failed("boom")
    );
    assert_eq!(
        outcome_from(StopState::None, None, true, &ok, "", false),
        Outcome::Ok
    );
    assert_eq!(
        outcome_from(StopState::None, None, false, &ok, "", false),
        failed("the agent exited with code 0")
    );
    assert_eq!(
        outcome_from(
            StopState::None,
            None,
            true,
            &exit(None, Some(9)),
            " oops \n",
            false
        ),
        failed("the agent was killed by signal 9\noops")
    );
    assert_eq!(
        outcome_from(
            StopState::None,
            None,
            true,
            &RunExitStatus {
                code: None,
                signal: None,
                error: Some("the run's folder was removed".into()),
            },
            "",
            false
        ),
        failed("the run's folder was removed")
    );
}

#[test]
fn cancelled_failed_a_question_done() {
    let stopped = plain(|f| f.outcome = Outcome::Cancelled);
    assert_eq!(
        stopped.columns,
        attention("Stopped by user", Status::NeedsAttention)
    );
    assert_eq!(
        stopped.notices,
        [note(NoticeLevel::Warning, "Run stopped", None)]
    );
    let failure = plain(|f| f.outcome = failed("no login\nmore"));
    assert_eq!(
        failure.columns,
        attention("Run failed: no login", Status::NeedsAttention)
    );
    assert_eq!(
        failure.notices,
        [note(
            NoticeLevel::Error,
            "Run failed",
            Some("no login\nmore")
        )]
    );
    assert_eq!(
        plain(|f| f.attention = Some("Which one?".into())).columns,
        attention("Which one?", Status::NeedsAttention)
    );
    assert_eq!(
        facts(&task(|t| t.status = Status::Done), |_| {}).columns,
        stays()
    );
}

#[test]
fn out_of_usage_waits_for_the_reset_or_needs_attention_and_keeps_what_is_queued() {
    let limited = task(|t| t.limit_reset_at = Some("2026-11-12T17:00:00.000Z".into()));
    let out = |f: &mut FinishFacts| {
        f.outcome = failed("You've hit your limit · resets 5pm");
        f.limit_ahead = true;
    };
    let waits = facts(&limited, |f| {
        out(f);
        f.limit_wait = true;
    });
    assert_eq!(
        waits.columns,
        TaskColumns {
            running: Some(false),
            attention_reason: Some(None),
            waiting: Some(true),
            status: Some(Status::InProgress),
            ..Default::default()
        }
    );
    assert_eq!(
        waits
            .notices
            .iter()
            .map(|n| n.text.as_str())
            .collect::<Vec<_>>(),
        [
            "Work is out of usage",
            "Waiting for Work's usage limit to reset"
        ]
    );
    assert!(!waits.send_queued);
    assert_eq!(
        facts(&limited, out).columns,
        attention("You've hit your limit · resets 5pm", Status::NeedsAttention)
    );
    // A merging task doesn't wait.
    let merging = Task {
        merging: true,
        ..limited.clone()
    };
    assert_eq!(
        facts(&merging, |f| {
            out(f);
            f.limit_wait = true;
        })
        .columns
        .status,
        Some(Status::NeedsAttention)
    );
}

#[test]
fn merging_the_approval_a_merge_said_to_be_finished_one_not_stepping_out_rejoins_the_queue_at_its_end()
 {
    let merging = task(|t| t.merging = true);
    let pending = Task {
        merge_approval: Some(TaskMergeApproval::Pending),
        ..merging.clone()
    };
    assert_eq!(
        facts(&pending, |_| {}).columns.attention_reason,
        Some(Some(APPROVAL.into()))
    );
    assert_eq!(
        facts(&merging, |f| {
            f.merges_to_done = true;
            f.finished = true;
        })
        .columns,
        TaskColumns {
            merging: Some(false),
            ..stays()
        }
    );
    assert_eq!(
        facts(&merging, |_| {}).columns.attention_reason,
        Some(Some(
            "The agent finished without marking the task merged".into()
        ))
    );
    let back = facts(&task(|t| t.remerge = true), |_| {});
    assert_eq!(
        back.columns,
        TaskColumns {
            status: Some(Status::ReadyForMerge),
            merging: Some(true),
            remerge: Some(false),
            position: Some(9.0),
            ..stays()
        }
    );
    assert_eq!(
        back.notices,
        [note(NoticeLevel::Info, "Back in the merge queue", None)]
    );
    // Held until the user says where it merges now: out of the merge queue.
    assert_eq!(
        facts(&merging, |f| {
            f.merge_held = Some("WEB-3 was closed: choose where it merges now".into());
        })
        .columns,
        TaskColumns {
            merging: Some(false),
            remerge: Some(false),
            merge_approval: Some(None),
            ..attention(
                "WEB-3 was closed: choose where it merges now",
                Status::NeedsAttention
            )
        }
    );
}

#[test]
fn the_assistant_and_the_pens_wait_for_the_next_message_a_routine_is_done_a_task_goes_to_review_or_its_plan_waits()
 {
    let of_type = |task_type| task(|t| t.task_type = Some(task_type));
    assert_eq!(
        facts(&of_type(TaskType::Assistant), |_| {}).columns.status,
        Some(Status::Todo)
    );
    assert_eq!(
        facts(&of_type(TaskType::Pen), |_| {}).columns.status,
        Some(Status::Todo)
    );
    assert_eq!(
        facts(&of_type(TaskType::Routine), |_| {}).columns.status,
        Some(Status::Done)
    );
    assert_eq!(plain(|_| {}).columns.status, Some(Status::InReview));
    assert_eq!(
        plain(|f| f.plan_only = true).columns,
        attention(PLAN_READY, Status::NeedsAttention)
    );
    // A review thread's run only stops running: its outcome is the review's.
    assert_eq!(
        facts(&task(|t| t.kind = TaskKind::Review), |_| {}).columns,
        stays()
    );
}

#[test]
fn an_unfinished_todo_list_holds_the_task_in_progress_and_asks_its_agent_once_then_it_needs_attention()
 {
    let todos = vec![
        todo("one", TodoStatus::Completed),
        todo("two", TodoStatus::InProgress),
        todo("three", TodoStatus::Pending),
    ];
    let listed = task(|t| t.todos = todos.clone());
    let first = facts(&listed, |_| {});
    assert_eq!(first.columns, stays());
    assert_eq!(
        first
            .nudge
            .as_ref()
            .map(|n| n.iter().map(|x| x.text.as_str()).collect::<Vec<_>>()),
        Some(vec!["two", "three"])
    );
    let again = facts(&listed, |f| f.nudged = true);
    assert_eq!(
        again.columns,
        attention(
            &todo_reason(&[todos[1].clone(), todos[2].clone()]),
            Status::NeedsAttention
        )
    );
    assert_eq!(again.nudge, None);
    // Not the assistant's, and not a run that needs attention anyway.
    let assistant = Task {
        task_type: Some(TaskType::Assistant),
        ..listed.clone()
    };
    assert_eq!(facts(&assistant, |_| {}).nudge, None);
    assert_eq!(
        facts(&listed, |f| f.outcome = Outcome::Cancelled).nudge,
        None
    );
    assert!(nudged(Some((
        "Your todo list still has unfinished items, so…",
        true
    ))));
    assert!(!nudged(Some((
        "Your todo list still has unfinished items",
        false
    ))));
}

#[test]
fn a_compaction_never_moves_the_card_and_says_when_it_stopped_or_failed() {
    let compact = |f: &mut FinishFacts| f.run_kind = RunKind::Compact;
    assert_eq!(
        plain(compact),
        FinishDecision {
            notices: vec![],
            columns: TaskColumns {
                running: Some(false),
                ..Default::default()
            },
            send_queued: true,
            nudge: None,
            work_done: false,
            merge_finished: false,
            review: false,
        }
    );
    assert_eq!(
        plain(|f| {
            compact(f);
            f.outcome = failed("x");
        })
        .notices,
        [note(NoticeLevel::Error, "Compacting failed", Some("x"))]
    );
    assert_eq!(
        plain(|f| {
            compact(f);
            f.outcome = Outcome::Cancelled;
        })
        .notices,
        [note(NoticeLevel::Warning, "Compacting stopped", None)]
    );
}

// 6.6: the workflow column whose work this was takes the task on (huntaway's runner/output.ts `finish_due`).
#[test]
fn a_workflow_column_holds_the_task_for_its_run_or_needs_attention_when_the_agent_didnt_say_its_work_was_done()
 {
    let due = || FinishDue {
        status: Status::InProgress,
        asks_finish: false,
    };
    let held = plain(|f| f.finish_due = Some(due()));
    assert_eq!(
        (
            held.columns.status,
            held.columns.attention_reason,
            held.work_done
        ),
        (None, Some(None), true)
    );
    // One that waits for finish_work: without it, Needs attention; with it, held.
    let asks = || FinishDue {
        asks_finish: true,
        ..due()
    };
    let unfinished = plain(|f| f.finish_due = Some(asks()));
    assert_eq!(
        (
            unfinished.columns.status,
            unfinished.columns.attention_reason,
            unfinished.work_done
        ),
        (
            Some(Status::NeedsAttention),
            Some(Some(
                "The agent ended its turn without saying its work in In progress is done (with finish_work)"
                    .into()
            )),
            false
        )
    );
    assert!(
        plain(|f| {
            f.finish_due = Some(asks());
            f.finished = true;
        })
        .work_done
    );
    // A plan that waits for the user isn't the work yet; a todo list held over it asks its agent first.
    let plan = plain(|f| {
        f.finish_due = Some(asks());
        f.plan_only = true;
    });
    assert_eq!(
        (
            plan.columns.status,
            plan.columns.attention_reason,
            plan.work_done
        ),
        (
            Some(Status::NeedsAttention),
            Some(Some(PLAN_READY.into())),
            false
        )
    );
    let todos = facts(
        &task(|t| t.todos = vec![todo("Add tests", TodoStatus::Pending)]),
        |f| f.finish_due = Some(due()),
    );
    assert_eq!(
        (
            todos.columns.status,
            todos.work_done,
            todos.nudge.as_ref().map(Vec::len)
        ),
        (None, false, Some(1))
    );
    // A failure or a question isn't the work done.
    assert!(
        !plain(|f| {
            f.finish_due = Some(due());
            f.outcome = failed("x");
        })
        .work_done
    );
    assert!(
        !plain(|f| {
            f.finish_due = Some(due());
            f.attention = Some("Which one?".into());
        })
        .work_done
    );
}

#[test]
fn a_merge_its_workflow_moves_to_done_finished_leaves_the_queue_for_it_not_said_it_needs_attention()
{
    let merging = task(|t| {
        t.status = Status::ReadyForMerge;
        t.merging = true;
    });
    let said = facts(&merging, |f| {
        f.merges_to_done = true;
        f.finished = true;
    });
    assert_eq!(
        (
            said.columns.status,
            said.columns.merging,
            said.merge_finished
        ),
        (None, Some(false), true)
    );
    let not = facts(&merging, |f| f.merges_to_done = true);
    assert_eq!(
        (
            not.columns.status,
            not.columns.attention_reason,
            not.merge_finished
        ),
        (
            Some(Status::NeedsAttention),
            Some(Some(
                "The agent finished without saying the task is merged (with finish_work)".into()
            )),
            false
        )
    );
}

#[test]
fn a_task_its_project_reviews_stays_in_in_progress_for_its_review_he_66_but_not_one_going_elsewhere()
 {
    let reviewed = plain(|f| f.review_due = true);
    assert_eq!(
        (
            reviewed.columns.status,
            reviewed.columns.attention_reason,
            reviewed.review
        ),
        (Some(Status::InProgress), Some(None), true)
    );
    assert_eq!(
        (plain(|_| {}).columns.status, plain(|_| {}).review),
        (Some(Status::InReview), false)
    );
    // A failure, a question, a plan, a merge step out, an unfinished list or a workflow's column go where they go.
    assert!(
        !plain(|f| {
            f.review_due = true;
            f.outcome = failed("x");
        })
        .review
    );
    assert!(
        !plain(|f| {
            f.review_due = true;
            f.attention = Some("Which one?".into());
        })
        .review
    );
    assert!(
        !plain(|f| {
            f.review_due = true;
            f.plan_only = true;
        })
        .review
    );
    assert!(!facts(&task(|t| t.remerge = true), |f| f.review_due = true).review);
    assert!(
        !facts(
            &task(|t| t.todos = vec![todo("Add tests", TodoStatus::Pending)]),
            |f| f.review_due = true
        )
        .review
    );
    assert!(
        !plain(|f| {
            f.review_due = true;
            f.finish_due = Some(FinishDue {
                status: Status::InProgress,
                asks_finish: false,
            });
        })
        .review
    );
}

#[test]
fn review_due_a_task_with_a_ready_worktree_on_a_branch_in_a_project_that_reviews_automatically_where_agents_run()
 {
    let t = task(|t| {
        t.worktree_state = WorktreeState::Ready;
        t.worktree_path = Some("/w".into());
        t.branch = Some("b".into());
    });
    // (auto_review, use_workflows)
    let p = Some((true, false));
    assert!(review_due(&t, p, false));
    assert!(!review_due(&t, p, true));
    assert!(!review_due(&t, None, false));
    assert!(!review_due(&t, Some((false, false)), false));
    assert!(!review_due(&t, Some((true, true)), false));
    assert!(!review_due(
        &Task {
            worktree_state: WorktreeState::None,
            ..t.clone()
        },
        p,
        false
    ));
    assert!(!review_due(
        &Task {
            branch: None,
            ..t.clone()
        },
        p,
        false
    ));
    assert!(!review_due(
        &Task {
            kind: TaskKind::Review,
            ..t.clone()
        },
        p,
        false
    ));
}
