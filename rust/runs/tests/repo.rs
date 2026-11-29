//! The runs table: the cases of apps/server/src/runs/RunRepo.test.ts, and the statements RunRepo.test.ts doesn't
//! reach (idle tasks, automation charges, grants).

mod common;

use common::{AT, TestRuns};
use huntaway_runs::{RunColumns, RunKind, RunPhase, StopState};

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-9
}

#[test]
fn a_run_is_inserted_preparing_and_the_latest_and_later_runs_go_by_the_order_they_started() {
    let t = TestRuns::new();
    let repo = &t.repo;
    let task = t.fake_task();
    let first = t.new_run(&task, RunKind::Prompt);
    assert_eq!(
        (
            first.phase,
            first.out_offset,
            first.stop,
            first.between_turns,
            first.cost_usd
        ),
        (RunPhase::Preparing, 0, StopState::None, false, 0.0)
    );
    assert!(first.is_live() && first.accepts_input());
    let compact = t.new_run(&task, RunKind::Compact);
    assert!(!compact.accepts_input());
    assert!(repo.later_than(&first).unwrap());
    assert!(!repo.later_than(&compact).unwrap());
    assert_eq!(repo.latest(&task, None).unwrap().unwrap().id, compact.id);
    assert_eq!(
        repo.latest(&task, Some(RunKind::Prompt))
            .unwrap()
            .unwrap()
            .id,
        first.id
    );
    let active: Vec<String> = repo.active().unwrap().into_iter().map(|r| r.id).collect();
    assert_eq!(active, [first.id.clone(), compact.id.clone()]);
    repo.set_phase(&first.id, RunPhase::Running).unwrap();
    assert!(repo.end(&first.id, AT).unwrap());
    // Ending it again changes nothing.
    assert!(!repo.end(&first.id, AT).unwrap());
    let ended = repo.get(&first.id).unwrap().unwrap();
    assert_eq!(
        (ended.phase, ended.ended_at.as_deref(), ended.is_live()),
        (RunPhase::Exited, Some(AT), false)
    );
    let active: Vec<String> = repo.active().unwrap().into_iter().map(|r| r.id).collect();
    assert_eq!(active, std::slice::from_ref(&compact.id));
    assert!(repo.has_active(&task).unwrap());
    repo.end(&compact.id, AT).unwrap();
    assert!(!repo.has_active(&task).unwrap());
}

#[test]
fn saves_the_offset_and_the_progress_columns() {
    let t = TestRuns::new();
    let task = t.fake_task();
    let r = t.new_run(&task, RunKind::Prompt);
    assert_eq!(t.repo.save_offset(&r.id, 1234, None).unwrap(), 1234);
    t.repo
        .update(
            &r.id,
            &RunColumns {
                between_turns: Some(true),
                saw_result: Some(true),
                result_error: Some(Some("boom".into())),
                stop: Some(StopState::Requested),
                stop_id: Some(Some("stop-1".into())),
                turn_tokens: Some(Some(99)),
                ..RunColumns::default()
            },
        )
        .unwrap();
    let row = t.repo.get(&r.id).unwrap().unwrap();
    assert_eq!(
        (
            row.out_offset,
            row.between_turns,
            row.saw_result,
            row.result_error.as_deref(),
            row.stop,
            row.stop_id.as_deref(),
            row.turn_tokens,
            row.finished
        ),
        (
            1234,
            true,
            true,
            Some("boom"),
            StopState::Requested,
            Some("stop-1"),
            Some(99),
            false
        )
    );
    // With columns, in one statement; a column given as None is written NULL, one left out is left.
    t.repo
        .save_offset(
            &r.id,
            2000,
            Some(&RunColumns {
                agent_at: Some(Some("m-1".into())),
                result_error: Some(None),
                ..RunColumns::default()
            }),
        )
        .unwrap();
    let row = t.repo.get(&r.id).unwrap().unwrap();
    assert_eq!(
        (
            row.out_offset,
            row.agent_at.as_deref(),
            row.result_error,
            row.stop_id.as_deref()
        ),
        (2000, Some("m-1"), None, Some("stop-1"))
    );
    // Nothing given writes nothing.
    t.repo.update(&r.id, &RunColumns::default()).unwrap();
    // A turn starts only from between turns, on a live run.
    assert!(t.repo.start_turn(&r.id).unwrap());
    assert!(!t.repo.start_turn(&r.id).unwrap());
}

// HA-238: a thread goes on in the folder its conversation started in.
#[test]
fn a_session_s_folder_is_its_first_run_s() {
    let t = TestRuns::new();
    let repo = &t.repo;
    let task = t.fake_task();
    let first = t.new_run(&task, RunKind::Prompt);
    repo.update(
        &first.id,
        &RunColumns {
            config_dir: Some(Some("/a".into())),
            session_id: Some(Some("s1".into())),
            board_tools: Some(true),
            code_mode: Some(true),
            ..RunColumns::default()
        },
    )
    .unwrap();
    // A later run that resumed it somewhere else doesn't move it.
    let later = t.new_run(&task, RunKind::Prompt);
    repo.update(
        &later.id,
        &RunColumns {
            config_dir: Some(Some("/b".into())),
            session_id: Some(Some("s1".into())),
            ..RunColumns::default()
        },
    )
    .unwrap();
    let fresh = t.new_run(&task, RunKind::Prompt);
    repo.update(
        &fresh.id,
        &RunColumns {
            config_dir: Some(Some(String::new())),
            session_id: Some(Some("s2".into())),
            ..RunColumns::default()
        },
    )
    .unwrap();
    assert_eq!(
        repo.session_config_dir(&task, "s1").unwrap().as_deref(),
        Some("/a")
    );
    assert_eq!(
        repo.session_config_dir(&task, "s2").unwrap().as_deref(),
        Some("")
    );
    // A session from before runs kept their folder.
    assert_eq!(repo.session_config_dir(&task, "s3").unwrap(), None);
    assert_eq!(
        repo.session_started_by(&task, "s1").unwrap(),
        Some(first.id.clone())
    );
    assert_eq!(
        (
            repo.session_board_tools(&task, "s1").unwrap(),
            repo.session_board_tools(&task, "s2").unwrap()
        ),
        (true, false)
    );
    // HE-107: Code Mode is the session's first run's, and a session not known works without.
    assert_eq!(
        [
            repo.session_code_mode(&task, "s1").unwrap(),
            repo.session_code_mode(&task, "s2").unwrap(),
            repo.session_code_mode(&task, "s3").unwrap()
        ],
        [true, false, false]
    );
}

// HA-108: Claude Code's total for a session it resumes goes on from what the session's earlier runs cost.
#[test]
fn a_run_that_resumes_a_session_is_charged_only_what_it_adds() {
    let t = TestRuns::new();
    let repo = &t.repo;
    let task = t.fake_task();
    let cost = |r: &str| repo.get(r).unwrap().unwrap().cost_usd;
    let charged = |r: &str, session: Option<&str>, total: f64, counted: bool| {
        repo.add_cost(r, session, total, counted).unwrap()
    };

    // Two turns of a session.
    let first = t.new_run(&task, RunKind::Prompt);
    assert!(close(charged(&first.id, Some("s1"), 1.0, true), 1.0));
    assert!(close(charged(&first.id, Some("s1"), 1.5, true), 0.5));
    assert!(close(cost(&first.id), 1.5));
    // A run that resumes it: its first total goes on from 1.5.
    let resumed = t.new_run(&task, RunKind::Compact);
    assert!(close(charged(&resumed.id, Some("s1"), 1.75, true), 0.25));
    let again = t.new_run(&task, RunKind::Prompt);
    charged(&again.id, Some("s1"), 2.0, true);
    charged(&again.id, Some("s1"), 2.5, true);
    assert!(close(cost(&again.id), 0.75));
    // A turn that failed before the model counted anything says a total of 0: it charges nothing, and the next run goes
    // on from the last total.
    let failed = t.new_run(&task, RunKind::Prompt);
    assert_eq!(charged(&failed.id, Some("s1"), 0.0, false), 0.0);
    assert_eq!(cost(&failed.id), 0.0);
    let next = t.new_run(&task, RunKind::Prompt);
    assert!(close(charged(&next.id, Some("s1"), 2.75, true), 0.25));

    // A new session starts from nothing, even after a run that started it and ended before its first result.
    let killed = t.new_run(&task, RunKind::Prompt);
    repo.update(
        &killed.id,
        &RunColumns {
            session_id: Some(Some("s2".into())),
            ..RunColumns::default()
        },
    )
    .unwrap();
    let fresh = t.new_run(&task, RunKind::Prompt);
    assert!(close(charged(&fresh.id, Some("s2"), 3.0, true), 3.0));
    // So does a session whose total went down: Claude Code started counting again.
    let lower = t.new_run(&task, RunKind::Prompt);
    assert!(close(charged(&lower.id, Some("s2"), 0.5, true), 0.5));
    assert!(close(charged(&lower.id, Some("s2"), 0.75, true), 0.25));
    assert!(close(cost(&lower.id), 0.75));
    // The next run of the session goes on from its last total.
    let after = t.new_run(&task, RunKind::Prompt);
    assert!(close(charged(&after.id, Some("s2"), 1.2, true), 0.45));
    // A result with no session (a run that never said its init) goes on from the run's own last total.
    let unnamed = t.new_run(&task, RunKind::Prompt);
    assert!(close(charged(&unnamed.id, None, 0.3, true), 0.3));
    assert!(close(charged(&unnamed.id, None, 0.4, true), 0.1));
    assert_eq!(
        repo.get(&unnamed.id).unwrap().unwrap().session_cost,
        Some(0.4)
    );
}

#[test]
fn tasks_marked_running_with_no_live_run_and_a_run_s_grants() {
    let t = TestRuns::new();
    let repo = &t.repo;
    let idle = t.fake_task();
    let busy = t.fake_task();
    let ended = t.new_run(&idle, RunKind::Prompt);
    repo.end(&ended.id, AT).unwrap();
    let live = t.new_run(&busy, RunKind::Prompt);
    assert_eq!(repo.idle_running().unwrap(), std::slice::from_ref(&idle));
    repo.grant(&live.id, &idle).unwrap();
    repo.grant(&live.id, &busy).unwrap();
    repo.grant(&live.id, &idle).unwrap();
    assert_eq!(
        repo.granted(&live.id).unwrap(),
        [idle.clone(), busy.clone()]
    );
    // No automation runs: nothing to charge.
    repo.charge_automation_runs(&live.id, &[]).unwrap();
    repo.charge_automation_runs(&live.id, &["none".into()])
        .unwrap();
}
