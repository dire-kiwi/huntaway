//! Task rows for the rules' tests: [`task`] is decide.test.ts's `task(over)` (task `t1`, X-1 in project `pr`, To do,
//! with a worktree to be made), [`row`] merge/tests/rows.ts's `task(id, over)` (task `id`, a letter whose place in the
//! alphabet is its number and position, in In review on branch `ia/x-<id>`).

use huntaway_protocol::contracts::{Status, Task, TaskKind, WorktreeState};

pub const NOW: &str = "2026-11-12T10:00:00.000Z";
pub const EARLIER: &str = "2026-11-01T10:00:00.000Z";

fn base(id: &str, at: &str) -> Task {
    Task {
        id: id.into(),
        profile_id: "p".into(),
        project_id: Some("pr".into()),
        kind: TaskKind::Task,
        parent_id: None,
        task_type: None,
        labels: vec![],
        group_name: None,
        number: 1,
        key: "X-1".into(),
        pen_id: None,
        fanout_id: None,
        created_by: None,
        lead_id: None,
        learning_subject_id: None,
        position: 1.0,
        work_dir: None,
        title: "Fix it".into(),
        title_pinned: false,
        description: "How".into(),
        status: Status::Todo,
        resolution: None,
        done_at: None,
        attention_reason: None,
        starred: false,
        remind_at: None,
        reminder: None,
        preview_url: None,
        pr_url: None,
        pr_checks: None,
        external_links: vec![],
        todos: vec![],
        tracked: vec![],
        context: None,
        document_at: None,
        cost_usd: 0.0,
        last_activity_at: at.into(),
        created_at: at.into(),
        updated_at: at.into(),
        use_worktree: true,
        worktree_path: None,
        worktree_state: WorktreeState::None,
        worktree_error: None,
        branch: None,
        base_branch: None,
        set_branch: None,
        start_from: None,
        merges_into: None,
        carries: None,
        restack: None,
        github_stack: None,
        stack_title: None,
        stack_description: None,
        stack_pinned: false,
        stack_run: None,
        merging: false,
        remerge: false,
        merge_approval: None,
        depends_on: vec![],
        waiting: false,
        session_id: None,
        running: false,
        run_started_at: None,
        steerable: false,
        limit_reset_at: None,
        model_fallback: None,
        agent_wait: None,
        background_work: None,
        servers: vec![],
        queued_message: None,
        steering: vec![],
        model: None,
        effort: None,
        permission_mode: None,
        output_style: None,
        claude_config_id: None,
        auto_allow: vec![],
        review: None,
        review_unread: None,
        summaries: vec![],
        rewind: None,
    }
}

/// decide.test.ts's `task(over)`.
pub fn task(over: impl FnOnce(&mut Task)) -> Task {
    let mut t = base("t1", EARLIER);
    over(&mut t);
    t
}

/// merge/tests/rows.ts's `task(id, over)`.
pub fn row(id: &str, over: impl FnOnce(&mut Task)) -> Task {
    let mut t = base(id, "2026-11-01T10:00:00.000Z");
    let n = i64::from(id.as_bytes()[0]) - 96;
    t.number = n;
    t.key = format!("X-{id}");
    t.position = n as f64;
    t.title = id.to_uppercase();
    t.description = String::new();
    t.status = Status::InReview;
    t.worktree_state = WorktreeState::Ready;
    t.branch = Some(format!("ia/x-{id}"));
    t.base_branch = Some("main".into());
    over(&mut t);
    t
}
