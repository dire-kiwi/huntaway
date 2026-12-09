//! Sample rows for tests, here and in the servers that use this crate (and rust/store/examples/make-board.rs).

use serde_json::json;

use crate::rows::json::*;
use crate::rows::task::TaskRow;

/// A task with every JSON column set.
pub fn full_task(profile_id: &str, project_id: &str) -> TaskRow {
    let mut t = TaskRow::new("t1", profile_id, "Everything", "2026-11-29T09:28:45.974Z");
    let extra = || Extra::new();
    t.project_id = Some(project_id.into());
    t.number = 7;
    t.labels = vec![DocumentLabel::Plan, DocumentLabel::Diagram];
    t.status = Status::InReview;
    t.position = 1.5;
    t.pr_checks = Some(PrChecks {
        url: "https://github.com/o/r/pull/1".into(),
        head: "abc".into(),
        outcome: ChecksOutcome::Failed,
        failed: vec![FailedCheck {
            name: "CI / test".into(),
            conclusion: "failure".into(),
            url: None,
            extra: extra(),
        }],
        more_failed: 0,
        pending: 1,
        passed: 2,
        since: "2026-11-29T09:28:45.974Z".into(),
        extra: extra(),
    });
    t.external_links = Some(vec![ExternalLink {
        provider: "asana".into(),
        id: "1".into(),
        url: "https://app.asana.com/1".into(),
        title: "A".into(),
        extra: extra(),
    }]);
    t.todos = Some(vec![Todo {
        text: "do".into(),
        status: TodoStatus::InProgress,
        extra: extra(),
    }]);
    t.tracked = Some(vec![TrackedItem {
        id: "w1".into(),
        title: "Watch".into(),
        note: None,
        status: TrackedStatus::WaitingTask,
        task_id: Some("t1".into()),
        task_key: Some("TES-7".into()),
        url: None,
        created_at: "2026-11-29T09:28:45.974Z".into(),
        updated_at: "2026-11-29T09:28:45.974Z".into(),
        extra: extra(),
    }]);
    t.context = Some(Context {
        tokens: 1000,
        max_tokens: Some(200000),
        compact_at: None,
        model: Some("claude-opus-5-5".into()),
        updated_at: "2026-11-29T09:28:45.974Z".into(),
        detail_at: None,
        extra: extra(),
    });
    t.context_detail = Some("{\"x\":1}".into());
    t.start_from = Some(StartFrom::PullRequest {
        number: 12,
        repo: Some("o/r".into()),
    });
    t.carries = Some(Carries {
        key: Some("TES-1".into()),
        commit: None,
        extra: extra(),
    });
    t.restack = Some(Restack::Due);
    t.merge_approval = Some(MergeApproval::Pending);
    t.depends_on = vec!["t0".into()];
    t.agent_wait = Some(AgentWait {
        reason: Some("CI".into()),
        since: "2026-11-29T09:28:45.974Z".into(),
        until: "2026-11-29T10:28:45.974Z".into(),
        tasks: vec![WaitTask {
            id: "t0".into(),
            key: "TES-1".into(),
            status: Status::InProgress,
            review_at: Some(None),
            extra: extra(),
        }],
        command: None,
        call_id: "c1".into(),
        run_id: "r1".into(),
        moved_to: None,
        subagent_finished: None,
        pull_request: Some(WaitPr {
            url: "https://github.com/o/r/pull/1".into(),
            repo: "o/r".into(),
            number: 1,
            events: vec![WaitPrEvent::ChecksFailed],
            news: Some(json!({"merged": false})),
            extra: extra(),
        }),
        extra: extra(),
    });
    t.background_work = Some(BackgroundWork {
        run_id: "r1".into(),
        idle: true,
        tasks: vec![BackgroundItem {
            id: Some("b1".into()),
            kind: BackgroundKind::Shell,
            description: None,
            command: Some("sleep 1".into()),
            since: None,
            waited: false,
            extra: extra(),
        }],
        extra: extra(),
    });
    t.servers = Some(vec![TaskServer {
        port: 5173,
        address: "127.0.0.1".into(),
        pid: 10,
        pgid: 10,
        command: "vite".into(),
        since: "2026-11-29T09:28:45.974Z".into(),
        detached: false,
        forwarded: None,
        extra: extra(),
    }]);
    t.lost_background = Some(json!([{"id": "x"}]));
    t.effort = Some(Effort::Xhigh);
    t.permission_mode = Some(PermissionMode::AcceptEdits);
    t.auto_allow = vec!["Bash(ls:*)".into()];
    t.review = Some(Review {
        thread_id: "t2".into(),
        state: ReviewState::Issues,
        head: Some("abc".into()),
        summary: None,
        issues: vec!["a bug".into()],
        verdict: Some("issues".into()),
        fixes: 1,
        extra_rounds: 0,
        updated_at: "2026-11-29T09:28:45.974Z".into(),
        started_at: None,
        reviewers: vec![ReviewerRun {
            thread_id: "t2".into(),
            label: "Codex · gpt-5.1".into(),
            state: ReviewState::Issues,
            summary: None,
            issues: vec![],
            verdict: None,
            after_run: Some("r0".into()),
            extra: extra(),
        }],
        extra: extra(),
    });
    t.summaries = vec![ChangeSummary {
        thread_id: "t3".into(),
        label: "Claude · haiku".into(),
        name: None,
        skills: Some(vec!["s".into()]),
        custom_prompt: None,
        state: SummaryState::Done,
        head: None,
        text: Some("did it".into()),
        after_run: None,
        updated_at: "2026-11-29T09:28:45.974Z".into(),
        extra: extra(),
    }];
    t.rewind = Some(Rewind {
        turn: 2,
        message_id: 40,
        session: "s".into(),
        resume_at: None,
        before_turn: Some("u".into()),
        extra: extra(),
    });
    t.model_fallback = Some(ModelFallback {
        from: "claude-opus-5-5".into(),
        to: "claude-opus-4-8".into(),
        reason: FallbackReason::Refusal,
        at: "2026-11-29T09:28:45.974Z".into(),
        extra: extra(),
    });
    t.review_unread = true;
    t
}
