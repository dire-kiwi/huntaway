//! apps/server/src/runs/queue.test.ts, case for case: what happens to a message (huntaway's runner/send.ts and
//! queue.ts), as plain functions: the decisions the service tests then see carried out.

use huntaway_protocol::contracts::{TaskKind, TaskMergeApproval, TaskType};
use huntaway_runs::queue::{
    Combined, LiveRun, Outgoing, OutputStyleCommand, Refusal, SendDecision, SendFacts, SendTask,
    Take, combine, decide_send, is_compact, new_command, output_style_command, plain_ahead,
    reaches_agent, taken_at_start,
};
use huntaway_runs::{RunKind, RunPhase};
use huntaway_store::rows::task::{MessageSource, Queued};

fn task() -> SendTask {
    SendTask {
        kind: TaskKind::Task,
        task_type: None,
        merging: false,
        merge_approval: None,
        session_id: Some("s1".into()),
        queued_message: None,
    }
}

/// queue.test.ts's `facts(over)`.
fn facts(over: impl FnOnce(&mut SendFacts)) -> SendFacts {
    let mut f = SendFacts {
        task: task(),
        message: Some(Outgoing::user("go")),
        plan: false,
        project: None,
        active_merge: None,
        live: None,
        agents: true,
        unmet: vec![],
        held_by: None,
    };
    over(&mut f);
    f
}

fn send(over: impl FnOnce(&mut SendFacts)) -> SendDecision {
    decide_send(&facts(over))
}

fn live() -> LiveRun {
    LiveRun {
        kind: RunKind::Prompt,
        phase: RunPhase::Running,
        accepts_input: true,
        between_turns: false,
        writes_documents: false,
    }
}

fn start(kind: RunKind, take: Take) -> SendDecision {
    SendDecision::Start { kind, take }
}

fn is_start(d: &SendDecision) -> bool {
    matches!(d, SendDecision::Start { .. })
}

#[test]
fn doesnt_start_a_conversation_that_has_no_message_he_105() {
    let fresh = SendTask {
        session_id: None,
        ..task()
    };
    for task_type in [
        TaskType::Stack,
        TaskType::Pen,
        TaskType::Pens,
        TaskType::Assistant,
    ] {
        let t = SendTask {
            task_type: Some(task_type),
            ..fresh.clone()
        };
        let t2 = t.clone();
        assert_eq!(
            send(|f| {
                f.task = t;
                f.message = Some(Outgoing::user(" "));
            }),
            SendDecision::Nothing
        );
        assert!(is_start(&send(|f| f.task = t2)));
    }
    // A task starts on its own description.
    assert!(is_start(&send(|f| {
        f.task = fresh;
        f.message = Some(Outgoing::user(""));
    })));
}

#[test]
fn starts_a_run_taking_what_is_queued_ahead_of_the_message() {
    assert_eq!(send(|_| {}), start(RunKind::Prompt, Take::Ahead));
    // What is queued, alone.
    assert_eq!(
        send(|f| {
            f.message = None;
            f.task.queued_message = Some("later".into());
        }),
        start(RunKind::Prompt, Take::Only)
    );
    // The board's own message takes nothing.
    assert_eq!(
        send(|f| f.message = Some(Outgoing::board("go"))),
        start(RunKind::Prompt, Take::No)
    );
    // A review round.
    assert_eq!(
        send(|f| {
            f.message = Some(Outgoing {
                review: true,
                ..Outgoing::board("review")
            });
        }),
        start(RunKind::Review, Take::No)
    );
}

#[test]
fn steers_into_a_live_run_that_takes_input_or_one_being_prepared_and_queues_for_one_that_cant() {
    assert_eq!(send(|f| f.live = Some(live())), SendDecision::Steer);
    assert_eq!(
        send(|f| {
            f.live = Some(LiveRun {
                phase: RunPhase::Preparing,
                accepts_input: false,
                ..live()
            });
        }),
        SendDecision::Steer
    );
    // Started by an older build, whose agents read only their prompt, or a compaction.
    assert_eq!(
        send(|f| {
            f.live = Some(LiveRun {
                accepts_input: false,
                ..live()
            });
        }),
        SendDecision::Queue
    );
    assert_eq!(
        send(|f| {
            f.live = Some(LiveRun {
                kind: RunKind::Compact,
                ..live()
            });
        }),
        SendDecision::Queue
    );
    // `/compact` can't go into a turn; `/plan` only into a run that can write the plan.
    assert_eq!(
        send(|f| {
            f.live = Some(live());
            f.message = Some(Outgoing::user("/compact"));
        }),
        SendDecision::Queue
    );
    assert_eq!(
        send(|f| {
            f.live = Some(live());
            f.plan = true;
            f.message = Some(Outgoing::user("/plan it"));
        }),
        SendDecision::Queue
    );
    assert_eq!(
        send(|f| {
            f.live = Some(LiveRun {
                writes_documents: true,
                ..live()
            });
            f.plan = true;
            f.message = Some(Outgoing::user("/plan it"));
        }),
        SendDecision::Steer
    );
    // An empty message has nothing to send.
    assert_eq!(
        send(|f| {
            f.live = Some(live());
            f.message = Some(Outgoing::user("  "));
        }),
        SendDecision::Nothing
    );
    // The board's own message never joins a run: it is refused while one goes.
    assert_eq!(
        send(|f| {
            f.live = Some(live());
            f.message = Some(Outgoing::board("go"));
        }),
        SendDecision::Refuse(Refusal::AlreadyRunning)
    );
}

#[test]
fn queues_a_message_to_send_after_the_turn_unless_the_turn_is_over_already_he_113() {
    let later = || Outgoing {
        queue: true,
        ..Outgoing::user("and then this")
    };
    assert_eq!(
        send(|f| {
            f.live = Some(live());
            f.message = Some(later());
        }),
        SendDecision::Queue
    );
    assert_eq!(
        send(|f| {
            f.live = Some(LiveRun {
                phase: RunPhase::Preparing,
                accepts_input: false,
                ..live()
            });
            f.message = Some(later());
        }),
        SendDecision::Queue
    );
    // Between turns (kept going by its background work), the agent reads it at once.
    assert_eq!(
        send(|f| {
            f.live = Some(LiveRun {
                between_turns: true,
                ..live()
            });
            f.message = Some(later());
        }),
        SendDecision::Steer
    );
    // With no run going it starts one, as any message does.
    assert_eq!(
        send(|f| f.message = Some(later())),
        start(RunKind::Prompt, Take::Ahead)
    );
}

#[test]
fn splits_the_queue_at_a_compact_or_plan_which_goes_alone_he_113() {
    assert_eq!(plain_ahead(&["a", "b"]), 2);
    assert_eq!(plain_ahead(&["a", "/compact", "b"]), 1);
    assert_eq!(plain_ahead(&["/plan it", "b"]), 0);
    // A run for what is queued takes the messages ahead of it, or it alone; one for a message of its own, only the
    // messages.
    assert_eq!(taken_at_start(&["a", "/compact", "b"], Take::Only), 1);
    assert_eq!(taken_at_start(&["/compact", "b"], Take::Only), 1);
    assert_eq!(taken_at_start(&["/compact", "b"], Take::Ahead), 0);
    assert_eq!(taken_at_start(&["a", "b"], Take::Ahead), 2);
    assert_eq!(taken_at_start::<&str>(&[], Take::Only), 0);
    // A blank one (a Start queued behind dependencies) says nothing: the command goes with it.
    assert_eq!(taken_at_start(&["", "/plan it"], Take::Only), 2);
    assert_eq!(taken_at_start(&["", "/compact", "b"], Take::Only), 2);
    assert_eq!(taken_at_start(&["", "/plan it"], Take::Ahead), 1);
}

#[test]
fn waits_for_dependencies_but_not_for_a_compaction_a_merging_task_the_boards_own_message_or_a_host_without_agents()
 {
    let unmet = vec!["WEB-1".to_owned()];
    assert_eq!(
        send(|f| f.unmet = unmet.clone()),
        SendDecision::WaitForDependencies {
            unmet: unmet.clone()
        }
    );
    assert_eq!(
        send(|f| {
            f.unmet = unmet.clone();
            f.message = Some(Outgoing::user("/compact"));
        }),
        start(RunKind::Compact, Take::No)
    );
    assert_eq!(
        send(|f| {
            f.unmet = unmet.clone();
            f.task.merging = true;
        }),
        start(RunKind::Prompt, Take::Ahead)
    );
    assert_eq!(
        send(|f| {
            f.unmet = unmet.clone();
            f.message = Some(Outgoing::board("go"));
        }),
        start(RunKind::Prompt, Take::No)
    );
    assert_eq!(
        send(|f| {
            f.unmet = unmet.clone();
            f.agents = false;
        }),
        SendDecision::Refuse(Refusal::NoAgents)
    );
}

#[test]
fn holds_a_sets_task_its_leads_run_works_in_whatever_its_sent_until_that_run_ends_he_118() {
    let held = SendDecision::HoldForLead {
        lead: "API-1".into(),
    };
    let lead = || Some("API-1".to_owned());
    assert_eq!(send(|f| f.held_by = lead()), held);
    assert_eq!(
        send(|f| {
            f.held_by = lead();
            f.message = None;
            f.task.queued_message = Some("go".into());
        }),
        held
    );
    assert_eq!(
        send(|f| {
            f.held_by = lead();
            f.message = Some(Outgoing::user("/compact"));
        }),
        held
    );
    assert_eq!(
        send(|f| {
            f.held_by = lead();
            f.message = Some(Outgoing::board("go"));
        }),
        held
    );
    // Not in an archived project, which takes no messages at all.
    assert_eq!(
        send(|f| {
            f.held_by = lead();
            f.project = Some(("Old".into(), true));
        }),
        SendDecision::Refuse(Refusal::Archived {
            project: "Old".into()
        })
    );
    assert_eq!(
        send(|f| f.held_by = None),
        start(RunKind::Prompt, Take::Ahead)
    );
}

#[test]
fn refuses_an_archived_projects_thread_a_queued_merges_and_compact_with_no_conversation() {
    assert_eq!(
        send(|f| {
            f.project = Some(("Old".into(), true));
            f.live = Some(live());
        }),
        SendDecision::Refuse(Refusal::Archived {
            project: "Old".into()
        })
    );
    let merging = SendTask {
        merging: true,
        ..task()
    };
    let m = merging.clone();
    assert_eq!(
        send(|f| {
            f.task = m;
            f.active_merge = Some("Other".into());
        }),
        SendDecision::Refuse(Refusal::MergeQueued {
            after: "Other".into()
        })
    );
    // One waiting for the user's approval isn't in the queue yet, so it can be talked to.
    assert_eq!(
        send(|f| {
            f.task = SendTask {
                merge_approval: Some(TaskMergeApproval::Pending),
                ..merging
            };
            f.active_merge = Some("Other".into());
        }),
        start(RunKind::Prompt, Take::Ahead)
    );
    assert_eq!(
        send(|f| {
            f.task.session_id = None;
            f.message = Some(Outgoing::user("/compact"));
        }),
        SendDecision::Refuse(Refusal::NoConversation)
    );
    // What is queued may be a `/compact`, queued for after the run it came in.
    assert_eq!(
        send(|f| {
            f.message = None;
            f.task.queued_message = Some("/compact".into());
        }),
        start(RunKind::Compact, Take::Only)
    );
}

fn queued(text: &str, source: MessageSource, automation_run_id: Option<&str>) -> Queued {
    Queued {
        text: text.into(),
        source,
        automation_run_id: automation_run_id.map(Into::into),
        hops: 0,
    }
}

/// A queued part from `source`, `hops` along.
fn part(source: MessageSource, hops: i64) -> Queued {
    let text = match source {
        MessageSource::User => "user",
        _ => "agent",
    };
    Queued {
        text: text.into(),
        source,
        automation_run_id: None,
        hops,
    }
}

#[test]
fn joins_queued_messages_with_a_blank_line_from_other_agents_only_if_all_of_them_are() {
    let q = combine(&[
        queued("first", MessageSource::User, None),
        queued("second", MessageSource::Agent, None),
        queued("third", MessageSource::User, None),
    ]);
    assert_eq!(
        q,
        Combined {
            text: "first\n\nsecond\n\nthird".into(),
            from_agent: false,
            user_text: Some("first\n\nthird".into()),
            routine: false,
            automation_runs: vec![],
            hops: 0,
        }
    );
    assert_eq!(
        combine(&[
            queued("a", MessageSource::Agent, None),
            queued("", MessageSource::Automation, Some("ar1")),
            queued("b", MessageSource::Routine, Some("ar2")),
        ]),
        Combined {
            text: "a\n\nb".into(),
            from_agent: false,
            user_text: Some(String::new()),
            routine: false,
            automation_runs: vec!["ar1".into(), "ar2".into()],
            hops: 0,
        }
    );
    assert_eq!(
        combine(&[queued("daily", MessageSource::Routine, Some("ar"))]),
        Combined {
            text: "daily".into(),
            from_agent: true,
            user_text: None,
            routine: true,
            automation_runs: vec!["ar".into()],
            hops: 0,
        }
    );
}

#[test]
fn starts_a_run_at_the_fewest_hops_of_its_parts_with_the_users_among_them_none() {
    assert_eq!(
        combine(&[part(MessageSource::Agent, 2), part(MessageSource::Agent, 1)]).hops,
        1
    );
    assert_eq!(
        combine(&[part(MessageSource::Agent, 2), part(MessageSource::User, 0)]).hops,
        0
    );
    assert_eq!(
        combine(&[Queued {
            text: String::new(),
            source: MessageSource::Agent,
            automation_run_id: None,
            hops: 3,
        }])
        .hops,
        3
    );
    assert_eq!(combine(&[]).hops, 0);
}

fn style(name: &str, rest: &str) -> Option<OutputStyleCommand> {
    Some(OutputStyleCommand {
        name: name.into(),
        rest: rest.into(),
    })
}

#[test]
fn knows_the_boards_commands_and_not_what_only_starts_the_same_way() {
    assert_eq!(
        [
            is_compact("/compact"),
            is_compact(" /compact keep notes"),
            is_compact("/compactly")
        ],
        [true, true, false]
    );
    assert_eq!(
        [
            new_command("/new"),
            new_command("/new  fix it "),
            new_command("/newer")
        ],
        [Some(String::new()), Some("fix it".into()), None]
    );
    assert_eq!(
        [
            output_style_command("/output-style"),
            output_style_command(" /output-style  Explanatory "),
            output_style_command("/output-styles"),
            output_style_command("use /output-style"),
        ],
        [style("", ""), style("Explanatory", ""), None, None]
    );
}

// HE-102: the composer puts line comments and attached files after the message.
#[test]
fn takes_an_output_styles_name_from_its_line_and_what_follows_as_a_message_for_the_agent() {
    assert_eq!(
        output_style_command("/output-style Explanatory\n\nAttached files:\n- a.png"),
        style("Explanatory", "Attached files:\n- a.png")
    );
    assert_eq!(
        output_style_command("/output-style\nfix this"),
        style("", "fix this")
    );
    assert_eq!(
        [
            "hi",
            "  ",
            "/output-style Explanatory",
            "/output-style\n",
            "/output-style X\n\nfix this",
            "/new"
        ]
        .map(reaches_agent),
        [true, false, false, false, true, true]
    );
}
