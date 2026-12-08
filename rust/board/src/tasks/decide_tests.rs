//! The cases of apps/server/src/tasks/decide.test.ts (huntaway's api/tasks.test.ts, api/new_task.test.ts,
//! api/incoming.test.ts, db/tasks.test.ts and the reminder cases of mcp/tools/tasks.test.ts), as tables over the pure
//! rules. What needs git, GitHub or a run comes in as a fact. Patches and new tasks are written as the wire's JSON, so
//! absent and null stay apart as they do in the TypeScript.

use huntaway_platform::changes::Actor;
use huntaway_protocol::contracts::{
    AgentWait, ExternalLink, NewTask, Resolution, StartFrom, Status, Task, TaskKind,
    TaskMergeApproval, TaskPatch, TaskRestack, TaskType, Todo, TodoStatus, WorktreeState,
};
use huntaway_protocol::errors::RpcError;
use serde_json::{Value, json};

use super::*;
use crate::tasks::checks::{
    ProjectFacts, check_start_from, index_tasks, placeholder_title, rfc3339_utc, valid_branch_name,
};
use crate::tasks::columns::TaskColumns;
use crate::tasks::facts::{CreateFacts, NewRow, NumberFamily, Place, PrApproval, UpdateFacts};
use crate::tasks::lanes::held_reason;
use crate::tasks::testing::{EARLIER, NOW, task};

fn project() -> ProjectFacts {
    ProjectFacts {
        id: "pr".into(),
        profile_id: "p".into(),
        name: "Shop".into(),
        key: "X".into(),
        former_keys: vec!["OLD".into()],
        archived: false,
        base_branch: Some("main".into()),
        use_worktrees: true,
        is_git: true,
        pr_preview_url: None,
        claude_config_ids: None,
    }
}

fn facts(over: impl FnOnce(&mut UpdateFacts)) -> UpdateFacts {
    let mut f = UpdateFacts {
        project: Some(project()),
        running: false,
        configs: vec!["c1".into(), "c2".into()],
        tasks: vec![],
        end_of_merge_queue: 7.0,
        ..Default::default()
    };
    over(&mut f);
    f
}

fn patch(v: Value) -> TaskPatch {
    serde_json::from_value(v).expect("a patch")
}

fn new_task(v: Value) -> NewTask {
    serde_json::from_value(v).expect("a new task")
}

const USER: Actor = Actor::User;
const BOARD: Actor = Actor::Board;
fn agent() -> Actor {
    Actor::Agent {
        task_id: Some("other".into()),
    }
}

fn update_as(
    before: &Task,
    p: Value,
    f: impl FnOnce(&mut UpdateFacts),
    actor: &Actor,
) -> Result<Decision, RpcError> {
    decide_update(before, &patch(p), &facts(f), actor, NOW)
}
fn update_with(
    before: &Task,
    p: Value,
    f: impl FnOnce(&mut UpdateFacts),
) -> Result<Decision, RpcError> {
    update_as(before, p, f, &USER)
}
fn update(before: &Task, p: Value) -> Result<Decision, RpcError> {
    update_with(before, p, |_| {})
}

fn ok(r: Result<Decision, RpcError>) -> TaskColumns {
    match r {
        Ok(d) => d.columns,
        Err(e) => panic!("refused: {e:?}"),
    }
}
fn refused<A: std::fmt::Debug>(r: Result<A, RpcError>) -> RpcError {
    match r {
        Ok(a) => panic!("expected a refusal, got {a:?}"),
        Err(e) => e,
    }
}
/// Refused as `Invalid` on `field`, with a reason containing `text`.
#[track_caller]
fn invalid<A: std::fmt::Debug>(r: Result<A, RpcError>, field: &str, text: &str) {
    match refused(r) {
        RpcError::Invalid { field: f, reason } => {
            assert_eq!(f, field, "{reason}");
            assert!(reason.contains(text), "{reason:?} doesn't have {text:?}");
        }
        e => panic!("not Invalid: {e:?}"),
    }
}
/// Refused as `Conflict` for `reason`, with a detail containing `text`.
#[track_caller]
fn conflict<A: std::fmt::Debug>(r: Result<A, RpcError>, reason: &str, text: &str) {
    match refused(r) {
        RpcError::Conflict { reason: r, detail } => {
            assert_eq!(r.as_str(), reason, "{detail}");
            assert!(detail.contains(text), "{detail:?} doesn't have {text:?}");
        }
        e => panic!("not Conflict: {e:?}"),
    }
}
fn like(t: &Task, over: impl FnOnce(&mut Task)) -> Task {
    let mut t = t.clone();
    over(&mut t);
    t
}
fn link(id: &str, title: &str) -> Value {
    json!({ "provider": "asana", "id": id, "url": format!("https://app.asana.com/0/1/{id}"), "title": title })
}
fn link_of(id: &str, title: &str) -> ExternalLink {
    serde_json::from_value(link(id, title)).unwrap()
}
fn required(f: &mut UpdateFacts, url: Option<&str>, approved: bool, error: Option<&str>) {
    f.git_work = true;
    f.pr_approval = PrApproval::Required {
        url: url.map(str::to_owned),
        approved,
        error: error.map(str::to_owned),
    };
}
fn pr(n: i64) -> String {
    format!("https://github.com/o/web/pull/{n}")
}
fn in_project(over: impl FnOnce(&mut ProjectFacts)) -> Place {
    let mut p = project();
    over(&mut p);
    Place::Project(p)
}
fn held(stacked: bool) -> TaskColumns {
    TaskColumns {
        status: Some(Status::NeedsAttention),
        attention_reason: Some(Some(held_reason(Some("X-1"), true, stacked))),
        merging: Some(false),
        remerge: Some(false),
        merge_approval: Some(None),
        ..Default::default()
    }
}
/// `before` as the change leaves it.
fn after(before: &Task, columns: &TaskColumns) -> Task {
    crate::tasks::columns::with_columns(before, columns)
}
fn moved_as(before: &Task, p: Value, f: impl FnOnce(&mut UpdateFacts), actor: &Actor) -> Task {
    after(before, &ok(update_as(before, p, f, actor)))
}
fn moved(before: &Task, p: Value) -> Task {
    moved_as(before, p, |_| {}, &USER)
}
fn sf_task(id: &str) -> StartFrom {
    StartFrom::Task { task_id: id.into() }
}
fn notes(r: &Result<Decision, RpcError>) -> Vec<String> {
    r.as_ref().map(|d| d.notes.clone()).unwrap_or_default()
}

// ---- decideUpdate: fields -----------------------------------------------------------------------------------------

#[test]
fn checks_a_tasks_fields_for_type_before_theyre_stored() {
    // What the contract's schema turns away before a decision sees it. `{title: null}`, `{position: null}` and
    // `{done_at: null}` are left out: the Rust decoder reads an optional key's null as absent (01-crates.md).
    for (i, bad) in [
        json!({ "title": { "a": 1 } }),
        json!({ "title": 7 }),
        json!({ "description": 42 }),
        json!({ "description": ["x"] }),
        json!({ "position": "top" }),
        json!({ "use_worktree": "yes" }),
        json!({ "use_worktree": 1 }),
        json!({ "model": 3 }),
        json!({ "base_branch": ["main"] }),
        json!({ "effort": "" }),
        json!({ "external_links": "x" }),
        json!({ "external_links": [{ "provider": "jira", "id": "1", "url": "https://x", "title": "" }] }),
        json!({ "labels": "plan" }),
        json!({ "labels": ["poem"] }),
    ]
    .into_iter()
    .enumerate()
    {
        assert!(serde_json::from_value::<TaskPatch>(bad).is_err(), "case {i}");
    }
    for lenient in [
        json!({ "title": null }),
        json!({ "position": null }),
        json!({ "done_at": null }),
    ] {
        assert!(serde_json::from_value::<TaskPatch>(lenient).is_ok());
    }
    for title in ["", "  "] {
        invalid(
            update(&task(|_| {}), json!({ "title": title })),
            "title",
            "non-empty",
        );
    }
    let set = ok(update(
        &task(|_| {}),
        json!({ "position": 2.5, "use_worktree": false, "model": "haiku", "base_branch": null }),
    ));
    assert_eq!(
        set,
        TaskColumns {
            position: Some(2.5),
            use_worktree: Some(false),
            model: Some(Some("haiku".into())),
            base_branch: Some(None),
            ..Default::default()
        }
    );
    let fixed = ok(update(
        &task(|_| {}),
        json!({ "title": " Fixed ", "description": null }),
    ));
    assert_eq!(
        (fixed.title.as_deref(), fixed.description.as_deref()),
        (Some("Fixed"), Some(""))
    );
}

#[test]
fn pins_a_title_renamed_by_hand_unless_the_change_says_otherwise() {
    assert_eq!(
        ok(update(&task(|_| {}), json!({ "title": "New" }))).title_pinned,
        Some(true)
    );
    assert_eq!(
        ok(update(
            &task(|_| {}),
            json!({ "title": "New", "title_pinned": false })
        ))
        .title_pinned,
        Some(false)
    );
    assert_eq!(
        ok(update(&task(|_| {}), json!({ "title": "Fix it" }))).title_pinned,
        None
    );
}

#[test]
fn links_tasks_to_asana_tasks() {
    let set = |links: Value| update(&task(|_| {}), json!({ "external_links": links }));
    assert_eq!(
        ok(set(json!([link("1002", " Fix signup ")]))).external_links,
        Some(vec![link_of("1002", "Fix signup")])
    );
    let ids: Vec<String> = ok(set(json!([
        link("1002", "Fix signup"),
        link("2001", "Write docs"),
        link("1002", "again")
    ])))
    .external_links
    .unwrap()
    .into_iter()
    .map(|l| l.id)
    .collect();
    assert_eq!(ids, ["1002", "2001"]);
    invalid(
        set(json!([{ "provider": "asana", "id": "", "url": "https://x", "title": "" }])),
        "external_links",
        "need an id",
    );
    invalid(
        set(json!([{ "provider": "asana", "id": "1", "url": "javascript:x", "title": "" }])),
        "external_links",
        "http(s) url",
    );
    let many: Vec<Value> = (0..21).map(|i| link(&i.to_string(), "t")).collect();
    invalid(set(json!(many)), "external_links", "at most 20");
    assert_eq!(ok(set(Value::Null)).external_links, Some(vec![]));
}

#[test]
fn takes_preview_and_pull_request_urls_as_http() {
    invalid(
        update(&task(|_| {}), json!({ "preview_url": "ftp://x" })),
        "preview_url",
        "http(s) URL",
    );
    invalid(
        update(&task(|_| {}), json!({ "pr_url": "github.com/o/r/pull/1" })),
        "pr_url",
        "http(s) URL",
    );
    assert_eq!(
        ok(update(
            &task(|_| {}),
            json!({ "preview_url": " https://x.example.com/ " })
        ))
        .preview_url,
        Some(Some("https://x.example.com/".into()))
    );
    assert_eq!(
        ok(update(
            &task(|t| t.preview_url = Some("https://x".into())),
            json!({ "preview_url": "" })
        ))
        .preview_url,
        Some(None)
    );
}

#[test]
fn keeps_reminders_in_utc_a_note_needing_a_time() {
    let r = ok(update(
        &task(|_| {}),
        json!({ "remind_at": "2030-01-02T09:00:00+13:00", "reminder": " Check CI ", "starred": true }),
    ));
    assert_eq!(
        (r.remind_at, r.reminder, r.starred),
        (
            Some(Some("2030-01-01T20:00:00.000Z".into())),
            Some(Some("Check CI".into())),
            Some(true)
        )
    );
    let reminded = task(|t| {
        t.remind_at = Some("2030-01-01T20:00:00.000Z".into());
        t.reminder = Some("Check CI".into());
    });
    assert_eq!(
        ok(update(&reminded, json!({ "remind_at": "" }))),
        TaskColumns {
            remind_at: Some(None),
            reminder: Some(None),
            ..Default::default()
        }
    );
    assert_eq!(
        ok(update(&reminded, json!({ "reminder": "Look again" }))),
        TaskColumns {
            reminder: Some(Some("Look again".into())),
            ..Default::default()
        }
    );
    for remind_at in ["soon", "2030-02-30T00:00:00Z", "whenever"] {
        invalid(
            update(&task(|_| {}), json!({ "remind_at": remind_at })),
            "remind_at",
            "remind_at must be",
        );
    }
    invalid(
        update(&task(|_| {}), json!({ "reminder": "No time" })),
        "reminder",
        "needs remind_at",
    );
    invalid(
        update(
            &task(|_| {}),
            json!({ "remind_at": "2030-01-01T00:00:00Z", "reminder": "x".repeat(501) }),
        ),
        "reminder",
        "at most 500",
    );
}

#[test]
fn gives_labels_in_the_boards_order_only_to_tasks() {
    use huntaway_protocol::contracts::DocumentLabel::*;
    assert_eq!(
        ok(update(
            &task(|_| {}),
            json!({ "labels": ["diagram", "plan"] })
        ))
        .labels,
        Some(vec![Plan, Diagram])
    );
    assert_eq!(
        ok(update(
            &task(|_| {}),
            json!({ "labels": ["artifact", "plan", "plan"] })
        ))
        .labels,
        Some(vec![Plan, Artifact])
    );
    assert_eq!(
        ok(update(&task(|_| {}), json!({ "labels": [] }))).labels,
        Some(vec![])
    );
    invalid(
        update(
            &task(|t| t.kind = TaskKind::Review),
            json!({ "labels": ["plan"] }),
        ),
        "labels",
        "only a task",
    );
}

#[test]
fn moves_a_thread_to_another_config_only_before_its_agent_has_a_session() {
    assert_eq!(
        ok(update(&task(|_| {}), json!({ "claude_config_id": "c2" }))).claude_config_id,
        Some(Some("c2".into()))
    );
    conflict(
        update(
            &task(|t| t.session_id = Some("s".into())),
            json!({ "claude_config_id": "c2" }),
        ),
        "has_session",
        "",
    );
    conflict(
        update_with(&task(|_| {}), json!({ "claude_config_id": "c2" }), |f| {
            f.running = true
        }),
        "has_session",
        "",
    );
    invalid(
        update(&task(|_| {}), json!({ "claude_config_id": "elsewhere" })),
        "claude_config_id",
        "one of the project's",
    );
}

#[test]
fn keeps_dependencies_in_the_project_without_loops() {
    let one = task(|t| {
        t.id = "one".into();
        t.number = 1;
    });
    let two = task(|t| {
        t.id = "two".into();
        t.number = 2;
        t.depends_on = vec!["one".into()];
    });
    let three = task(|t| {
        t.id = "three".into();
        t.number = 3;
        t.depends_on = vec!["two".into()];
    });
    let other = task(|t| {
        t.id = "other".into();
        t.project_id = Some("elsewhere".into());
    });
    let tasks = vec![one.clone(), two.clone(), three, other];
    let deps = |t: &Task, ids: &[&str]| {
        let tasks = tasks.clone();
        update_with(t, json!({ "depends_on": ids }), move |f| f.tasks = tasks)
    };
    assert_eq!(
        ok(deps(&two, &["one", "one"])).depends_on,
        Some(vec!["one".into()])
    );
    invalid(deps(&two, &["two"]), "depends_on", "itself");
    invalid(
        deps(&two, &["other"]),
        "depends_on",
        "isn't a task in the same project",
    );
    invalid(deps(&two, &["nope"]), "depends_on", "no task nope");
    // one → two → three, so one can't depend on three.
    invalid(
        deps(&one, &["three"]),
        "depends_on",
        "already depends on this task",
    );
    invalid(
        update(
            &task(|t| t.kind = TaskKind::Review),
            json!({ "depends_on": [] }),
        ),
        "depends_on",
        "only tasks",
    );
    let all = tasks.clone();
    invalid(
        update_with(
            &task(|t| t.project_id = None),
            json!({ "depends_on": ["one"] }),
            move |f| {
                f.project = None;
                f.tasks = all;
            },
        ),
        "depends_on",
        "only tasks in a project",
    );
}

// ---- decideUpdate: done and resolution -----------------------------------------------------------------------------

#[test]
fn gives_a_done_task_and_only_a_done_task_a_resolution_and_its_time() {
    let done = task(|t| {
        t.status = Status::Done;
        t.resolution = Some(Resolution::Done);
        t.done_at = Some(EARLIER.into());
    });
    let with = |r: Resolution| like(&done, |t| t.resolution = Some(r));
    type Case<'a> = (&'a str, Task, Value, Option<Resolution>, Option<&'a str>);
    let cases: Vec<Case> = vec![
        (
            "done without saying how is done",
            task(|_| {}),
            json!({ "status": "done" }),
            Some(Resolution::Done),
            Some(NOW),
        ),
        (
            "a done task's resolution can change, and keeps its time",
            done.clone(),
            json!({ "resolution": "wont_fix" }),
            Some(Resolution::WontFix),
            Some(EARLIER),
        ),
        (
            "staying done through other changes keeps it",
            with(Resolution::WontFix),
            json!({ "status": "done", "title": "x" }),
            Some(Resolution::WontFix),
            Some(EARLIER),
        ),
        (
            "clearing it falls back to done",
            with(Resolution::WontFix),
            json!({ "resolution": null }),
            Some(Resolution::Done),
            Some(EARLIER),
        ),
        (
            "out of done clears both",
            with(Resolution::NotDone),
            json!({ "status": "todo" }),
            None,
            None,
        ),
        (
            "moved to done as not done",
            task(|_| {}),
            json!({ "status": "done", "resolution": "not_done" }),
            Some(Resolution::NotDone),
            Some(NOW),
        ),
        (
            "done again starts over",
            task(|t| t.status = Status::InReview),
            json!({ "status": "done" }),
            Some(Resolution::Done),
            Some(NOW),
        ),
    ];
    for (what, before, p, resolution, done_at) in cases {
        let t = moved_as(&before, p, |_| {}, &BOARD);
        assert_eq!(
            (t.resolution, t.done_at.as_deref()),
            (resolution, done_at),
            "{what}"
        );
    }
    invalid(
        update(
            &task(|_| {}),
            json!({ "status": "in_review", "resolution": "done" }),
        ),
        "resolution",
        "only be set on a done task",
    );
    invalid(
        update(&task(|_| {}), json!({ "resolution": "wont_fix" })),
        "resolution",
        "only be set on a done task",
    );
}

#[test]
fn takes_when_a_done_task_was_done_in_utc() {
    invalid(
        update(&task(|_| {}), json!({ "done_at": "2026-01-01T00:00:00Z" })),
        "done_at",
        "only be set on a done task",
    );
    invalid(
        update(
            &task(|_| {}),
            json!({ "status": "done", "done_at": "yesterday" }),
        ),
        "done_at",
        "RFC 3339",
    );
    assert_eq!(
        moved(&task(|_| {}), json!({ "status": "todo" })).done_at,
        None
    );
    let done = moved(
        &task(|_| {}),
        json!({ "status": "done", "done_at": "2026-01-01T13:00:00+13:00" }),
    );
    assert_eq!(done.done_at.as_deref(), Some("2026-01-01T00:00:00.000Z"));
    assert_eq!(
        moved(&done, json!({ "done_at": "2026-02-01T00:00:00Z" }))
            .done_at
            .as_deref(),
        Some("2026-02-01T00:00:00.000Z")
    );
    invalid(
        update(
            &done,
            json!({ "status": "in_review", "done_at": "2026-02-01T00:00:00Z" }),
        ),
        "done_at",
        "only be set on a done task",
    );
    assert_eq!(moved(&done, json!({ "status": "in_review" })).done_at, None);
}

// ---- decideUpdate: moving between columns ------------------------------------------------------------------------

fn work(f: &mut UpdateFacts) {
    f.git_work = true;
}

#[test]
fn clears_what_only_the_column_it_leaves_holds() {
    let asking = task(|t| {
        t.status = Status::NeedsAttention;
        t.attention_reason = Some("Approve Bash?".into());
    });
    assert_eq!(
        ok(update(&asking, json!({ "status": "in_progress" }))).attention_reason,
        Some(None)
    );
    assert_eq!(
        ok(update(&asking, json!({ "title": "x" }))).attention_reason,
        None
    );
    let queued = task(|t| {
        t.status = Status::InProgress;
        t.waiting = true;
    });
    assert_eq!(
        ok(update(&queued, json!({ "status": "todo" }))).waiting,
        Some(false)
    );
    assert_eq!(
        ok(update(&queued, json!({ "status": "in_progress" }))).waiting,
        None
    );
}

#[test]
fn queues_a_merge_on_ready_for_merge_at_the_back() {
    let t = moved_as(
        &task(|t| {
            t.status = Status::InReview;
            t.merge_approval = Some(TaskMergeApproval::Pending);
            t.stack_run = Some("run".into());
        }),
        json!({ "status": "ready_for_merge" }),
        work,
        &USER,
    );
    assert_eq!(
        (
            t.status,
            t.merging,
            t.merge_approval,
            t.stack_run,
            t.position
        ),
        (Status::ReadyForMerge, true, None, None, 7.0)
    );
    assert_eq!(
        moved_as(
            &task(|_| {}),
            json!({ "status": "ready_for_merge", "position": 0.5 }),
            work,
            &USER
        )
        .position,
        0.5
    );
    // An approved merge stays approved.
    assert_eq!(
        moved_as(
            &task(|t| t.merge_approval = Some(TaskMergeApproval::Approved)),
            json!({ "status": "ready_for_merge" }),
            work,
            &USER
        )
        .merge_approval,
        Some(TaskMergeApproval::Approved)
    );
    // Moved there again, nothing is queued again (HA-37); a review thread is never merged.
    let again = ok(update_with(
        &task(|t| {
            t.status = Status::ReadyForMerge;
            t.merging = true;
        }),
        json!({ "status": "ready_for_merge" }),
        work,
    ));
    assert_eq!(again.merging, None);
    assert_eq!(
        ok(update_with(
            &task(|t| t.kind = TaskKind::Review),
            json!({ "status": "ready_for_merge" }),
            work
        ))
        .merging,
        None
    );
}

#[test]
fn marks_a_task_new_in_in_review_each_time_it_comes_in() {
    let working = task(|t| t.status = Status::InProgress);
    let in_review = TaskColumns {
        status: Some(Status::InReview),
        ..Default::default()
    };
    assert_eq!(
        after(
            &working,
            &derive_columns(&working, in_review.clone(), NOW, None)
        )
        .review_unread,
        Some(true)
    );
    assert_eq!(
        moved_as(&working, json!({ "status": "in_review" }), |_| {}, &agent()).review_unread,
        Some(true)
    );
    assert_eq!(
        moved(&working, json!({ "status": "in_review" })).review_unread,
        Some(false)
    );
    let unread = task(|t| {
        t.status = Status::InReview;
        t.review_unread = Some(true);
    });
    assert_eq!(
        moved(&unread, json!({ "review_unread": false })).review_unread,
        Some(false)
    );
    assert_eq!(
        moved_as(&unread, json!({ "title": "x" }), |_| {}, &agent()).review_unread,
        Some(true)
    );
    assert_eq!(
        moved_as(&unread, json!({ "status": "in_review" }), |_| {}, &agent()).review_unread,
        Some(true)
    );
    let back = moved(&unread, json!({ "status": "in_progress" }));
    assert_eq!(back.review_unread, Some(false));
    assert_eq!(
        after(&back, &derive_columns(&back, in_review, NOW, None)).review_unread,
        Some(true)
    );
}

#[test]
fn refuses_ready_for_merge_while_the_agent_runs() {
    conflict(
        update_with(&task(|_| {}), json!({ "status": "ready_for_merge" }), |f| {
            work(f);
            f.running = true;
        }),
        "agent_running",
        "still running",
    );
    conflict(
        update_with(
            &task(|t| t.running = true),
            json!({ "status": "ready_for_merge" }),
            work,
        ),
        "agent_running",
        "",
    );
}

#[test]
fn marks_a_task_with_nothing_to_merge_done_instead() {
    type Facts = Box<dyn Fn(&mut UpdateFacts)>;
    let cases: Vec<(&str, Task, Facts, &str)> = vec![
        (
            "no changes",
            task(|_| {}),
            Box::new(|_| {}),
            "the task has no changes",
        ),
        (
            "not a git repository",
            task(|_| {}),
            Box::new(|f| {
                f.git_work = true;
                f.project.as_mut().unwrap().is_git = false;
            }),
            "the task has no changes",
        ),
        (
            "a scratch task",
            task(|t| {
                t.task_type = Some(TaskType::Scratch);
                t.use_worktree = false;
            }),
            Box::new(work),
            "a scratch task has no repository",
        ),
        (
            "documents only",
            task(|t| {
                t.work_dir = Some("documents/t1".into());
                t.labels = vec![huntaway_protocol::contracts::DocumentLabel::Plan];
                t.use_worktree = false;
            }),
            Box::new(work),
            "the board keeps the task's documents",
        ),
        (
            "a group task",
            task(|t| {
                t.project_id = None;
                t.group_name = Some("Shop".into());
                t.use_worktree = false;
            }),
            Box::new(|f| {
                work(f);
                f.project = None;
            }),
            "the task has no changes",
        ),
    ];
    for (what, before, f, why) in cases {
        let r = update_with(
            &before,
            json!({ "status": "ready_for_merge", "position": 3 }),
            |x| f(x),
        );
        let t = after(&before, &ok(r.clone()));
        assert_eq!(
            (t.status, t.merging, t.resolution, t.position),
            (Status::Done, false, Some(Resolution::Done), before.position),
            "{what}"
        );
        assert_eq!(
            notes(&r),
            [format!("Nothing to merge ({why}), so it's done")],
            "{what}"
        );
    }
    // A target with no commits of its own gathers its incoming tasks' work.
    let incoming = task(|t| {
        t.id = "a".into();
        t.number = 2;
        t.merges_into = Some("t1".into());
    });
    let i = incoming.clone();
    assert_eq!(
        moved_as(
            &task(|_| {}),
            json!({ "status": "ready_for_merge" }),
            move |f| f.tasks = vec![i],
            &USER
        )
        .status,
        Status::ReadyForMerge
    );
    let scratch_incoming = like(&incoming, |t| t.task_type = Some(TaskType::Scratch));
    assert_eq!(
        moved_as(
            &task(|_| {}),
            json!({ "status": "ready_for_merge" }),
            move |f| f.tasks = vec![scratch_incoming],
            &USER
        )
        .status,
        Status::Done
    );
}

#[test]
fn ends_a_merge_anywhere_but_ready_for_merge_or_needs_attention() {
    let merging = task(|t| {
        t.status = Status::ReadyForMerge;
        t.merging = true;
        t.merge_approval = Some(TaskMergeApproval::Approved);
        t.stack_run = Some("run".into());
    });
    let waiting = moved(&merging, json!({ "status": "needs_attention" }));
    assert_eq!(
        (
            waiting.merging,
            waiting.merge_approval,
            waiting.stack_run.as_deref()
        ),
        (true, Some(TaskMergeApproval::Approved), Some("run"))
    );
    let back = moved(&merging, json!({ "status": "in_review" }));
    assert_eq!(
        (back.merging, back.merge_approval, back.stack_run),
        (false, None, None)
    );
}

#[test]
fn ends_its_agents_wait_as_it_moves() {
    let wait = AgentWait {
        reason: None,
        since: EARLIER.into(),
        until: NOW.into(),
        tasks: vec![],
        command: None,
        call_id: "c".into(),
        run_id: "r".into(),
        moved_to: None,
        subagent_finished: None,
        pull_request: None,
    };
    let w = wait.clone();
    assert_eq!(
        ok(update(
            &task(|t| t.agent_wait = Some(w)),
            json!({ "status": "in_review" })
        ))
        .agent_wait,
        Some(Some(AgentWait {
            moved_to: Some(Status::InReview),
            ..wait.clone()
        }))
    );
    assert_eq!(
        ok(update(
            &task(|t| t.agent_wait = Some(wait)),
            json!({ "status": "todo" })
        ))
        .agent_wait,
        None
    );
}

#[test]
fn lets_a_merging_agent_step_out_of_the_queue_and_rejoin_it() {
    let merging = task(|t| {
        t.status = Status::ReadyForMerge;
        t.merging = true;
        t.merge_approval = Some(TaskMergeApproval::Approved);
    });
    let out = moved_as(
        &merging,
        json!({ "status": "in_progress", "remerge": true }),
        |f| f.running = true,
        &agent(),
    );
    assert_eq!(
        (out.status, out.merging, out.remerge, out.merge_approval),
        (
            Status::InProgress,
            false,
            true,
            Some(TaskMergeApproval::Approved)
        )
    );
    // Moved on to review without rejoining, it loses its place, and the approval with it.
    let reviewed = moved(&out, json!({ "status": "in_review" }));
    assert_eq!((reviewed.remerge, reviewed.merge_approval), (false, None));
    invalid(
        update_with(
            &task(|_| {}),
            json!({ "status": "in_progress", "remerge": true }),
            |f| f.running = true,
        ),
        "remerge",
        "while its agent is merging it",
    );
    invalid(
        update(
            &merging,
            json!({ "status": "in_progress", "remerge": true }),
        ),
        "remerge",
        "while its agent is merging it",
    );
    invalid(
        update_with(
            &merging,
            json!({ "status": "needs_attention", "remerge": true }),
            |f| f.running = true,
        ),
        "remerge",
        "with status in_progress",
    );
    invalid(
        update_with(
            &like(&merging, |t| {
                t.merge_approval = Some(TaskMergeApproval::Pending)
            }),
            json!({ "status": "in_progress", "remerge": true }),
            |f| f.running = true,
        ),
        "remerge",
        "approved yet",
    );
}

#[test]
fn needs_an_approving_review_on_github_where_required() {
    let url = "https://github.com/o/r/pull/1";
    let t = task(|t| t.pr_url = Some(url.into()));
    conflict(
        update_with(&t, json!({ "status": "ready_for_merge" }), |f| {
            required(f, Some(url), false, None)
        }),
        "pr_not_approved",
        "no approving review",
    );
    assert_eq!(
        moved_as(
            &t,
            json!({ "status": "ready_for_merge" }),
            |f| required(f, Some(url), true, None),
            &USER
        )
        .status,
        Status::ReadyForMerge
    );
    // The pull request set or cleared by the same change is the one checked.
    conflict(
        update_with(
            &t,
            json!({ "status": "ready_for_merge", "pr_url": null }),
            |f| required(f, None, false, Some("the task has no pull request")),
        ),
        "pr_not_approved",
        "no pull request",
    );
    // Read for another pull request than the task has now: try again.
    conflict(
        update_with(
            &task(|t| t.pr_url = Some("https://github.com/o/r/pull/2".into())),
            json!({ "status": "ready_for_merge" }),
            |f| required(f, Some(url), true, None),
        ),
        "changed_meanwhile",
        "",
    );
    // Nothing to merge is done without asking GitHub.
    assert_eq!(
        moved_as(
            &t,
            json!({ "status": "ready_for_merge" }),
            |f| {
                required(f, Some(url), false, None);
                f.git_work = false;
            },
            &USER
        )
        .status,
        Status::Done
    );
}

#[test]
fn holds_a_task_in_in_progress_while_its_todo_list_is_unfinished() {
    let todo = |text: &str, status: TodoStatus| Todo {
        text: text.into(),
        status,
    };
    let busy = task(|t| {
        t.status = Status::InProgress;
        t.todos = vec![
            todo("Write it", TodoStatus::Completed),
            todo("Test it", TodoStatus::InProgress),
        ];
    });
    conflict(
        update(&busy, json!({ "status": "in_review" })),
        "todos_unfinished",
        "1 unfinished item",
    );
    conflict(
        update(&busy, json!({ "status": "in_review" })),
        "todos_unfinished",
        "- [in progress] Test it",
    );
    assert_eq!(
        moved(
            &busy,
            json!({ "status": "in_review", "todos_override": true })
        )
        .status,
        Status::InReview
    );
    assert_eq!(
        moved(&busy, json!({ "status": "needs_attention" })).status,
        Status::NeedsAttention
    );
    // An agent's move is held whatever it says, and is told to ask; the board's own moves aren't held.
    conflict(
        update_as(
            &busy,
            json!({ "status": "in_review", "todos_override": true }),
            |_| {},
            &agent(),
        ),
        "todos_unfinished",
        "send_to_task",
    );
    assert_eq!(
        moved_as(&busy, json!({ "status": "in_review" }), |_| {}, &BOARD).status,
        Status::InReview
    );
    let finished = like(&busy, |t| {
        t.todos = vec![todo("Write it", TodoStatus::Completed)]
    });
    assert_eq!(
        moved(&finished, json!({ "status": "in_review" })).status,
        Status::InReview
    );
}

#[test]
fn never_reviews_merges_closes_or_parks_the_lasting_threads() {
    let lasting = |kind: TaskType| {
        task(move |t| {
            t.project_id = None;
            t.task_type = Some(kind);
            t.use_worktree = false;
        })
    };
    let cases = [
        (
            lasting(TaskType::Assistant),
            "the assistant can't go to review",
        ),
        (
            lasting(TaskType::Pens),
            "the pens thread can't go to review",
        ),
        (lasting(TaskType::Pen), "a pen's thread can't go to review"),
    ];
    for (thread, text) in cases {
        for status in ["in_review", "ready_for_merge", "done", "backlog"] {
            invalid(
                update_with(&thread, json!({ "status": status }), |f| f.project = None),
                "status",
                text,
            );
        }
        assert_eq!(
            moved_as(
                &thread,
                json!({ "status": "in_progress" }),
                |f| f.project = None,
                &USER
            )
            .status,
            Status::InProgress
        );
    }
    // A routine's run of the assistant ends as any task does.
    let routine = task(|t| {
        t.project_id = None;
        t.task_type = Some(TaskType::Routine);
    });
    assert_eq!(
        moved_as(
            &routine,
            json!({ "status": "done" }),
            |f| f.project = None,
            &USER
        )
        .status,
        Status::Done
    );
}

// ---- decideUpdate: worktrees -------------------------------------------------------------------------------------

#[test]
fn changes_worktree_settings_only_while_the_worktree_is_unmade() {
    let made = task(|t| {
        t.worktree_state = WorktreeState::Ready;
        t.worktree_path = Some("/w".into());
        t.branch = Some("ia/x-1".into());
    });
    for p in [
        json!({ "use_worktree": false }),
        json!({ "base_branch": "dev" }),
        json!({ "start_from": "branch:dev" }),
    ] {
        conflict(update(&made, p), "worktree_made", "");
    }
    // A setup that failed before making the branch left nothing to tear down: it's set up again from scratch.
    let failed = task(|t| {
        t.worktree_state = WorktreeState::Error;
        t.worktree_error = Some("no such branch".into());
        t.worktree_path = Some("/w".into());
    });
    assert_eq!(
        ok(update(&failed, json!({ "base_branch": "dev" }))),
        TaskColumns {
            base_branch: Some(Some("dev".into())),
            worktree_state: Some(WorktreeState::None),
            worktree_error: Some(None),
            ..Default::default()
        }
    );
    conflict(
        update_with(&failed, json!({ "base_branch": "dev" }), |f| {
            f.worktree_folder_exists = true
        }),
        "worktree_made",
        "",
    );
    conflict(
        update(
            &like(&failed, |t| t.branch = Some("ia/x-1".into())),
            json!({ "base_branch": "dev" }),
        ),
        "worktree_made",
        "",
    );
}

#[test]
fn starts_from_a_base_branch_or_something_else_not_both() {
    invalid(
        update(&task(|_| {}), json!({ "base_branch": "bad..name" })),
        "base_branch",
        "valid branch name",
    );
    assert_eq!(
        ok(update(&task(|_| {}), json!({ "base_branch": " dev " }))).base_branch,
        Some(Some("dev".into()))
    );
    assert_eq!(
        ok(update(&task(|_| {}), json!({ "base_branch": "" }))).base_branch,
        Some(None)
    );
    invalid(
        update(
            &task(|_| {}),
            json!({ "start_from": "branch:dev", "base_branch": "main" }),
        ),
        "start_from",
        "not both",
    );
    assert_eq!(
        ok(update(&task(|_| {}), json!({ "start_from": "branch:dev" }))),
        TaskColumns {
            start_from: Some(Some(StartFrom::Branch {
                branch: "dev".into()
            })),
            base_branch: Some(None),
            ..Default::default()
        }
    );
    let started = task(|t| {
        t.start_from = Some(StartFrom::Branch {
            branch: "dev".into(),
        })
    });
    assert_eq!(
        ok(update(&started, json!({ "base_branch": "main" }))),
        TaskColumns {
            base_branch: Some(Some("main".into())),
            start_from: Some(None),
            ..Default::default()
        }
    );
    invalid(
        update(
            &task(|t| t.use_worktree = false),
            json!({ "start_from": "branch:dev" }),
        ),
        "start_from",
        "with a worktree",
    );
    invalid(
        update_with(
            &task(|t| t.project_id = None),
            json!({ "start_from": "branch:dev" }),
            |f| f.project = None,
        ),
        "start_from",
        "in a project",
    );
    // Its branch exists: it starts from where it did.
    let branched = like(&started, |t| {
        t.branch = Some("ia/x-1".into());
        t.worktree_state = WorktreeState::Error;
    });
    conflict(
        update(&branched, json!({ "start_from": "branch:main" })),
        "worktree_made",
        "exists already",
    );
}

#[test]
fn gives_no_worktree_to_a_task_without_a_project_or_in_its_own_folder() {
    invalid(
        update_with(
            &task(|t| {
                t.project_id = None;
                t.use_worktree = false;
            }),
            json!({ "use_worktree": true }),
            |f| f.project = None,
        ),
        "use_worktree",
        "without a project",
    );
    invalid(
        update(
            &task(|t| {
                t.task_type = Some(TaskType::Scratch);
                t.use_worktree = false;
            }),
            json!({ "use_worktree": true }),
        ),
        "use_worktree",
        "scratch",
    );
    invalid(
        update(
            &task(|t| {
                t.work_dir = Some("documents/t1".into());
                t.use_worktree = false;
            }),
            json!({ "use_worktree": true }),
        ),
        "use_worktree",
        "documents",
    );
}

// ---- start_from ------------------------------------------------------------------------------------------------

fn start_tasks() -> Vec<Task> {
    vec![
        task(|_| {}),
        task(|t| {
            t.id = "target".into();
            t.number = 2;
            t.key = "X-2".into();
        }),
        task(|t| {
            t.id = "scratch".into();
            t.number = 3;
            t.task_type = Some(TaskType::Scratch);
            t.use_worktree = false;
        }),
        task(|t| {
            t.id = "far".into();
            t.project_id = Some("elsewhere".into());
        }),
        task(|t| {
            t.id = "above".into();
            t.number = 4;
            t.start_from = Some(sf_task("t1"));
        }),
    ]
}

fn start(
    tasks: &[Task],
    given: Value,
    task_id: Option<&str>,
) -> Result<Option<StartFrom>, RpcError> {
    let index = index_tasks(tasks);
    let given: Option<huntaway_protocol::contracts::StartFromInput> =
        serde_json::from_value(given).unwrap();
    check_start_from(&index, &project(), task_id, given.as_ref())
}

#[test]
fn reads_what_a_worktree_starts_from() {
    let tasks = start_tasks();
    let cases: Vec<(&str, Value)> = vec![
        ("task:X-2", json!({ "type": "task", "task_id": "target" })),
        ("X-2", json!({ "type": "task", "task_id": "target" })),
        ("old-2", json!({ "type": "task", "task_id": "target" })),
        ("target", json!({ "type": "task", "task_id": "target" })),
        (
            "branch:feature",
            json!({ "type": "branch", "branch": "feature" }),
        ),
        ("feature", json!({ "type": "branch", "branch": "feature" })),
        (
            "origin/feature",
            json!({ "type": "branch", "branch": "origin/feature" }),
        ),
        ("pr:12", json!({ "type": "pull_request", "number": 12 })),
        ("#12", json!({ "type": "pull_request", "number": 12 })),
        (
            "https://github.com/o/r/pull/12/files",
            json!({ "type": "pull_request", "number": 12, "repo": "o/r" }),
        ),
        (
            "commit:ABCDEF1",
            json!({ "type": "commit", "commit": "abcdef1" }),
        ),
        (
            "abcdef1234",
            json!({ "type": "commit", "commit": "abcdef1234" }),
        ),
        ("  ", Value::Null),
    ];
    for (given, want) in cases {
        let got = match start(&tasks, json!(given), Some("t1")) {
            Ok(sf) => serde_json::to_value(sf).unwrap(),
            Err(e) => panic!("{given}: {e:?}"),
        };
        assert_eq!(got, want, "{given}");
    }
    assert_eq!(start(&tasks, Value::Null, Some("t1")), Ok(None));
}

#[test]
fn refuses_what_it_cant_start_from() {
    let tasks = start_tasks();
    let cases: Vec<(Value, &str)> = vec![
        (json!("bad..branch"), "isn't a valid branch name"),
        (json!("task:X-99"), "no task X-99 in Shop"),
        (json!("pr:x"), "isn't a pull request's number"),
        (json!("commit:xyz"), "isn't a commit's SHA"),
        (
            json!({ "type": "pull_request", "number": 0 }),
            "starts at 1",
        ),
        (json!("t1"), "can't start from itself"),
        (json!("X-3"), "no branch of its own"),
        (
            json!({ "type": "task", "task_id": "far" }),
            "isn't a task in the same project",
        ),
        (json!({ "type": "task", "task_id": "gone" }), "no task gone"),
        // X-4 starts from this task: starting from it would need each worktree before the other.
        (
            json!({ "type": "task", "task_id": "above" }),
            "needs this task's worktree first",
        ),
    ];
    for (given, text) in cases {
        invalid(start(&tasks, given, Some("t1")), "start_from", text);
    }
    // A new task has nothing to loop back to.
    assert!(start(&tasks, json!({ "type": "task", "task_id": "above" }), None).is_ok());
}

// ---- merges_into -----------------------------------------------------------------------------------------------

fn merge_tasks() -> Vec<Task> {
    vec![
        task(|t| {
            t.id = "target".into();
            t.number = 1;
            t.key = "X-1".into();
            t.branch = Some("ia/x-1-target".into());
        }),
        task(|t| {
            t.id = "a".into();
            t.number = 2;
            t.key = "X-2".into();
        }),
        task(|t| {
            t.id = "scratch".into();
            t.number = 3;
            t.task_type = Some(TaskType::Scratch);
            t.use_worktree = false;
        }),
        task(|t| {
            t.id = "done".into();
            t.number = 4;
            t.status = Status::Done;
            t.resolution = Some(Resolution::Done);
        }),
    ]
}

#[test]
fn merges_into_is_checked_and_starts_the_worktree_from_the_target() {
    let tasks = merge_tasks();
    let (target, a) = (tasks[0].clone(), tasks[1].clone());
    let create = |input: Value| {
        let mut input = input;
        input["title"] = json!("A");
        decide_create(
            &new_task(input),
            &CreateFacts {
                place: Place::Project(project()),
                configs: vec![],
                tasks: tasks.clone(),
            },
            NOW,
        )
    };
    let made = |input: Value| create(input).expect("made").columns;
    let into = made(json!({ "merges_into": "X-1" }));
    assert_eq!(
        (into.merges_into, into.start_from),
        (Some(Some("target".into())), Some(Some(sf_task("target"))))
    );
    assert_eq!(
        made(json!({ "merges_into": "target", "start_from": "master" })).start_from,
        Some(Some(StartFrom::Branch {
            branch: "master".into()
        }))
    );
    invalid(
        create(json!({ "merges_into": "scratch" })),
        "merges_into",
        "no branch of its own",
    );
    invalid(
        create(json!({ "task_type": "scratch", "merges_into": "X-1" })),
        "merges_into",
        "with a worktree",
    );
    invalid(
        create(json!({ "merges_into": "X-99" })),
        "merges_into",
        "no task X-99",
    );
    invalid(
        create(json!({ "merges_into": "done" })),
        "merges_into",
        "done already",
    );
    let t = tasks.clone();
    invalid(
        update_with(&a, json!({ "merges_into": "a" }), move |f| f.tasks = t),
        "merges_into",
        "can't merge into itself",
    );
    let into = like(&a, |t| {
        t.merges_into = Some("target".into());
        t.start_from = Some(sf_task("target"));
    });
    let both = vec![target.clone(), into];
    invalid(
        update_with(&target, json!({ "merges_into": "X-2" }), move |f| {
            f.tasks = both
        }),
        "merges_into",
        "merges into this task already",
    );
}

#[test]
fn follows_its_target_until_its_branch_is_made() {
    let tasks = merge_tasks();
    let a = tasks[1].clone();
    let into = like(&a, |t| {
        t.merges_into = Some("target".into());
        t.start_from = Some(sf_task("target"));
    });
    let with = |t: &Task, p: Value| {
        let tasks = tasks.clone();
        ok(update_with(t, p, move |f| f.tasks = tasks))
    };
    // Cleared before its branch is made, it starts from the base branch again; set again, from the target.
    assert_eq!(
        with(&into, json!({ "merges_into": null })),
        TaskColumns {
            merges_into: Some(None),
            start_from: Some(None),
            base_branch: Some(None),
            ..Default::default()
        }
    );
    assert_eq!(
        with(&a, json!({ "merges_into": "X-1" })),
        TaskColumns {
            merges_into: Some(Some("target".into())),
            start_from: Some(Some(sf_task("target"))),
            base_branch: Some(None),
            ..Default::default()
        }
    );
    // Where it merges already: nothing changes.
    assert_eq!(
        with(&into, json!({ "merges_into": "X-1" })),
        TaskColumns::default()
    );
}

#[test]
fn keeps_where_its_own_work_starts_once_its_branch_is_made() {
    let tasks = merge_tasks();
    let (target, a) = (tasks[0].clone(), tasks[1].clone());
    let two = task(|t| {
        t.id = "two".into();
        t.number = 5;
        t.key = "X-5".into();
        t.branch = Some("ia/x-5-two".into());
    });
    let branched = like(&a, |t| {
        t.merges_into = Some(target.id.clone());
        t.start_from = Some(sf_task(&target.id));
        t.branch = Some("ia/x-2-a".into());
        t.base_branch = target.branch.clone();
        t.worktree_state = WorktreeState::Ready;
    });
    let mut more = tasks.clone();
    more.push(two.clone());
    let m = more.clone();
    let moved_ = ok(update_with(
        &branched,
        json!({ "merges_into": "X-5" }),
        move |f| {
            f.tasks = m;
            f.start_commit = Some("abc1234".into());
        },
    ));
    assert_eq!(
        moved_,
        TaskColumns {
            merges_into: Some(Some("two".into())),
            start_from: Some(Some(StartFrom::Commit {
                commit: "abc1234".into()
            })),
            base_branch: Some(two.branch.clone()),
            ..Default::default()
        }
    );
    let t = tasks.clone();
    assert_eq!(
        ok(update_with(
            &branched,
            json!({ "merges_into": "" }),
            move |f| f.tasks = t
        ))
        .base_branch,
        Some(None)
    );
    let m = more.clone();
    conflict(
        update_with(
            &like(&branched, |t| t.merging = true),
            json!({ "merges_into": "X-5" }),
            move |f| f.tasks = m,
        ),
        "merging",
        "is merging",
    );
    let t = tasks.clone();
    invalid(
        update_with(
            &like(&a, |t| t.status = Status::Done),
            json!({ "merges_into": "X-1" }),
            move |f| f.tasks = t,
        ),
        "merges_into",
        "the task is done",
    );
    let t = tasks.clone();
    invalid(
        update_with(&a, json!({ "merges_into": "X-1" }), move |f| {
            f.tasks = t;
            f.project = None;
        }),
        "merges_into",
        "for a task in a project",
    );
    let t = tasks.clone();
    invalid(
        update_with(
            &like(&a, |t| t.use_worktree = false),
            json!({ "merges_into": "X-1" }),
            move |f| f.tasks = t,
        ),
        "merges_into",
        "with a worktree",
    );
}

// ---- deriveColumns ---------------------------------------------------------------------------------------------

#[test]
fn follows_a_change_with_what_goes_with_it() {
    let merging = task(|t| {
        t.status = Status::ReadyForMerge;
        t.merging = true;
        t.stack_run = Some("run".into());
        t.merge_approval = Some(TaskMergeApproval::Approved);
        t.restack = Some(TaskRestack::Due);
    });
    let stepped_out = like(&merging, |t| {
        t.remerge = true;
        t.merging = false;
        t.status = Status::InProgress;
    });
    let c = TaskColumns::default;
    let cases: Vec<(&str, Task, TaskColumns, TaskColumns)> = vec![
        (
            "merged: done, kept in its stack's run, not restacked",
            merging.clone(),
            TaskColumns {
                status: Some(Status::Done),
                merging: Some(false),
                ..c()
            },
            TaskColumns {
                status: Some(Status::Done),
                merging: Some(false),
                resolution: Some(Some(Resolution::Done)),
                done_at: Some(Some(NOW.into())),
                restack: Some(None),
                merge_approval: Some(None),
                ..c()
            },
        ),
        (
            "closed: out of its stack's run",
            merging.clone(),
            TaskColumns {
                status: Some(Status::Done),
                resolution: Some(Some(Resolution::WontFix)),
                merging: Some(false),
                ..c()
            },
            TaskColumns {
                status: Some(Status::Done),
                resolution: Some(Some(Resolution::WontFix)),
                merging: Some(false),
                done_at: Some(Some(NOW.into())),
                restack: Some(None),
                stack_run: Some(None),
                merge_approval: Some(None),
                ..c()
            },
        ),
        (
            "waiting on the user while merging keeps the run",
            merging.clone(),
            TaskColumns {
                status: Some(Status::NeedsAttention),
                ..c()
            },
            TaskColumns {
                status: Some(Status::NeedsAttention),
                resolution: Some(None),
                done_at: Some(None),
                ..c()
            },
        ),
        (
            "stepped out: keeps its place while in progress",
            stepped_out.clone(),
            TaskColumns {
                status: Some(Status::NeedsAttention),
                ..c()
            },
            TaskColumns {
                status: Some(Status::NeedsAttention),
                resolution: Some(None),
                done_at: Some(None),
                stack_run: Some(None),
                ..c()
            },
        ),
        (
            "moved on: loses its place and the approval",
            stepped_out,
            TaskColumns {
                status: Some(Status::InReview),
                ..c()
            },
            TaskColumns {
                status: Some(Status::InReview),
                resolution: Some(None),
                done_at: Some(None),
                stack_run: Some(None),
                remerge: Some(false),
                merge_approval: Some(None),
                review_unread: Some(true),
                ..c()
            },
        ),
        (
            "other columns change nothing else",
            task(|_| {}),
            TaskColumns {
                title: Some("x".into()),
                ..c()
            },
            TaskColumns {
                title: Some("x".into()),
                ..c()
            },
        ),
    ];
    for (what, before, columns, want) in cases {
        assert_eq!(derive_columns(&before, columns, NOW, None), want, "{what}");
    }
}

#[test]
fn has_the_preview_follow_the_pull_request() {
    let template = "https://pr{pr}.example.com/b";
    let follow = |before: &Task, columns: TaskColumns| {
        after(
            before,
            &derive_columns(before, columns, NOW, Some(template)),
        )
        .preview_url
    };
    let pr_col = |u: Option<String>| TaskColumns {
        pr_url: Some(u),
        ..Default::default()
    };
    let with = |pr_url: String, preview: &str| {
        let preview = preview.to_owned();
        task(move |t| {
            t.pr_url = Some(pr_url);
            t.preview_url = Some(preview);
        })
    };
    assert_eq!(
        follow(&task(|_| {}), pr_col(Some(pr(7)))).as_deref(),
        Some("https://pr7.example.com/b")
    );
    assert_eq!(
        follow(
            &with(pr(7), "https://pr7.example.com/b"),
            pr_col(Some(pr(8)))
        )
        .as_deref(),
        Some("https://pr8.example.com/b")
    );
    assert_eq!(
        follow(&with(pr(8), "https://pr8.example.com/b"), pr_col(None)),
        None
    );
    // One set otherwise stays; one given with it wins; without a template nothing follows.
    assert_eq!(
        follow(
            &with(pr(5), "https://staging.example.com/"),
            pr_col(Some(pr(10)))
        )
        .as_deref(),
        Some("https://staging.example.com/")
    );
    assert_eq!(
        follow(
            &task(|_| {}),
            TaskColumns {
                pr_url: Some(Some(pr(11))),
                preview_url: Some(Some("https://mine.example.com/".into())),
                ..Default::default()
            }
        )
        .as_deref(),
        Some("https://mine.example.com/")
    );
    let t = task(|_| {});
    assert_eq!(
        after(&t, &derive_columns(&t, pr_col(Some(pr(7))), NOW, None)).preview_url,
        None
    );
}

// ---- decideCreate ----------------------------------------------------------------------------------------------

fn create_task(
    input: Value,
    place: Place,
    f: impl FnOnce(&mut CreateFacts),
) -> Result<NewRow, RpcError> {
    let mut facts = CreateFacts {
        place,
        configs: vec!["c1".into(), "c2".into()],
        tasks: vec![],
    };
    f(&mut facts);
    decide_create(&new_task(input), &facts, NOW)
}
fn in_project_() -> Place {
    in_project(|_| {})
}
fn created_row(input: Value, place: Place, f: impl FnOnce(&mut CreateFacts)) -> NewRow {
    create_task(input, place, f).expect("made")
}
fn created(input: Value) -> NewRow {
    created_row(input, in_project_(), |_| {})
}
fn scratch_place() -> Place {
    Place::Scratch {
        profile_id: "p".into(),
    }
}
fn group(name: &str, projects: i64) -> Place {
    Place::Group {
        profile_id: "p".into(),
        group: name.into(),
        projects,
    }
}

#[test]
fn starts_worktrees_once_the_folder_is_a_git_repository() {
    assert_eq!(
        created_row(
            json!({ "title": "before" }),
            in_project(|p| p.is_git = false),
            |_| {}
        )
        .columns
        .use_worktree,
        Some(false)
    );
    assert_eq!(
        created(json!({ "title": "after" })).columns.use_worktree,
        Some(true)
    );
    assert_eq!(
        created_row(
            json!({ "title": "off" }),
            in_project(|p| p.use_worktrees = false),
            |_| {}
        )
        .columns
        .use_worktree,
        Some(false)
    );
    assert_eq!(
        created(json!({ "title": "asked", "use_worktree": false }))
            .columns
            .use_worktree,
        Some(false)
    );
}

#[test]
fn needs_a_title_or_a_description() {
    invalid(
        create_task(json!({}), in_project_(), |_| {}),
        "title",
        "title or description is required",
    );
    invalid(
        create_task(
            json!({ "title": "  ", "description": " " }),
            in_project_(),
            |_| {},
        ),
        "title",
        "required",
    );
    let described = created(json!({ "description": "Fix the login page\nIt 500s" }));
    assert_eq!(
        (described.columns.title.as_deref(), described.generate_title),
        (Some("Fix the login page"), true)
    );
    assert_eq!(
        created(json!({ "title": " Titled ", "description": "x" }))
            .columns
            .title
            .as_deref(),
        Some("Titled")
    );
    assert!(!created(json!({ "title": "Titled" })).generate_title);
}

#[test]
fn refuses_a_task_in_an_archived_project() {
    conflict(
        create_task(
            json!({ "title": "x" }),
            in_project(|p| p.archived = true),
            |_| {},
        ),
        "archived",
        "the project \"Shop\" is archived",
    );
}

#[test]
fn is_done_with_a_resolution_only_when_made_done() {
    let done = created(json!({ "title": "x", "status": "done" })).columns;
    assert_eq!(
        (done.resolution, done.done_at),
        (Some(Some(Resolution::Done)), Some(Some(NOW.into())))
    );
    assert_eq!(
        created(json!({ "title": "x", "status": "done", "resolution": "wont_fix" }))
            .columns
            .resolution,
        Some(Some(Resolution::WontFix))
    );
    invalid(
        create_task(
            json!({ "title": "x", "resolution": "done" }),
            in_project_(),
            |_| {},
        ),
        "resolution",
        "only be set on a done task",
    );
    let plain = created(json!({ "title": "x" })).columns;
    assert_eq!(
        (plain.status, plain.resolution),
        (Some(Status::Todo), Some(None))
    );
}

#[test]
fn keeps_the_config_it_starts_with() {
    assert_eq!(
        created(json!({ "title": "x" })).columns.claude_config_id,
        Some(Some("c1".into()))
    );
    assert_eq!(
        created(json!({ "title": "x", "claude_config_id": "c2" }))
            .columns
            .claude_config_id,
        Some(Some("c2".into()))
    );
    assert_eq!(
        created_row(json!({ "title": "x" }), in_project_(), |f| f.configs =
            vec![])
        .columns
        .claude_config_id,
        Some(None)
    );
    invalid(
        create_task(
            json!({ "title": "x", "claude_config_id": "c9" }),
            in_project_(),
            |_| {},
        ),
        "claude_config_id",
        "one of the project's",
    );
}

#[test]
fn keeps_the_output_style_its_given() {
    assert_eq!(
        created(json!({ "title": "x", "output_style": " Explanatory " }))
            .columns
            .output_style,
        Some(Some("Explanatory".into()))
    );
    assert_eq!(
        created(json!({ "title": "x", "output_style": " " }))
            .columns
            .output_style,
        Some(None)
    );
    assert_eq!(
        created(json!({ "title": "x" })).columns.output_style,
        Some(None)
    );
}

#[test]
fn makes_scratch_tasks_in_no_project() {
    let t = created_row(json!({}), scratch_place(), |_| {});
    assert_eq!(
        (
            t.columns.title.as_deref(),
            t.family,
            t.project_id.as_deref(),
            t.columns.task_type,
            t.columns.use_worktree
        ),
        (
            Some("New scratch task"),
            NumberFamily::Scratch,
            None,
            Some(Some(TaskType::Scratch)),
            Some(false)
        )
    );
    assert_eq!(
        created_row(
            json!({ "title": "Notes", "labels": ["plan"] }),
            scratch_place(),
            |_| {}
        )
        .columns
        .labels,
        Some(vec![huntaway_protocol::contracts::DocumentLabel::Plan])
    );
    invalid(
        create_task(json!({ "use_worktree": true }), scratch_place(), |_| {}),
        "use_worktree",
        "can't have a worktree",
    );
    invalid(
        create_task(json!({ "depends_on": ["x"] }), scratch_place(), |_| {}),
        "use_worktree",
        "dependencies",
    );
}

#[test]
fn makes_scratch_tasks_in_a_project() {
    let t = created(json!({ "title": "Look", "task_type": "scratch", "use_worktree": true }));
    assert_eq!(
        (
            t.family,
            t.project_id.as_deref(),
            t.columns.task_type,
            t.columns.use_worktree
        ),
        (
            NumberFamily::Project,
            Some("pr"),
            Some(Some(TaskType::Scratch)),
            Some(false)
        )
    );
}

#[test]
fn makes_group_tasks_for_a_group_of_the_profiles_projects() {
    let g = created_row(
        json!({ "title": "Plan", "labels": ["diagram"], "group": "Shop" }),
        group(" Shop ", 1),
        |_| {},
    );
    assert_eq!(
        (
            g.family,
            g.columns.group_name.clone(),
            g.columns.labels.clone(),
            g.columns.task_type
        ),
        (
            NumberFamily::Group,
            Some(Some("Shop".into())),
            Some(vec![huntaway_protocol::contracts::DocumentLabel::Diagram]),
            None
        )
    );
    invalid(
        create_task(json!({ "title": "Plan" }), group("Shop", 0), |_| {}),
        "group",
        "a group of the profile's projects",
    );
    invalid(
        create_task(json!({ "title": "Plan" }), group(" ", 1), |_| {}),
        "group",
        "a group of the profile's projects",
    );
    invalid(
        create_task(
            json!({ "title": "Plan", "task_type": "scratch" }),
            group("Shop", 1),
            |_| {},
        ),
        "task_type",
        "scratch",
    );
    invalid(
        create_task(
            json!({ "title": "Plan", "depends_on": ["x"] }),
            group("Shop", 1),
            |_| {},
        ),
        "depends_on",
        "dependencies",
    );
    invalid(
        create_task(json!({}), group("Shop", 1), |_| {}),
        "title",
        "required",
    );
}

#[test]
fn links_the_tasks_made_from_one_prompt_with_a_fanout_id() {
    assert_eq!(
        created(json!({ "title": "Look", "fanout_id": "f-1" }))
            .columns
            .fanout_id,
        Some(Some("f-1".into()))
    );
    assert_eq!(
        created_row(
            json!({ "title": "Ask", "fanout_id": "f_2" }),
            scratch_place(),
            |_| {}
        )
        .columns
        .fanout_id,
        Some(Some("f_2".into()))
    );
    assert_eq!(
        created_row(
            json!({ "title": "Plan", "fanout_id": "f-3" }),
            group("Shop", 1),
            |_| {}
        )
        .columns
        .fanout_id,
        Some(Some("f-3".into()))
    );
    assert_eq!(
        created(json!({ "title": "Alone", "fanout_id": " " }))
            .columns
            .fanout_id,
        Some(None)
    );
    for bad in ["a b".to_owned(), "x/y".to_owned(), "z".repeat(65)] {
        for place in [in_project_(), scratch_place(), group("Shop", 1)] {
            invalid(
                create_task(json!({ "title": "Look", "fanout_id": bad }), place, |_| {}),
                "fanout_id",
                "up to 64",
            );
        }
    }
}

#[test]
fn links_to_asana_and_depends_on_tasks_of_its_project() {
    assert_eq!(
        created(json!({ "title": "Fix it", "external_links": [link("1002", " Fix signup ")] }))
            .columns
            .external_links,
        Some(vec![link_of("1002", "Fix signup")])
    );
    assert_eq!(
        created(json!({ "title": "Plain" })).columns.external_links,
        Some(vec![])
    );
    let dep = task(|t| t.id = "dep".into());
    assert_eq!(
        created_row(
            json!({ "title": "x", "depends_on": ["dep", "dep"] }),
            in_project_(),
            |f| f.tasks = vec![dep]
        )
        .columns
        .depends_on,
        Some(vec!["dep".into()])
    );
    invalid(
        create_task(
            json!({ "title": "x", "depends_on": ["nope"] }),
            in_project_(),
            |_| {},
        ),
        "depends_on",
        "no task nope",
    );
}

// ---- decideDeleted ---------------------------------------------------------------------------------------------

fn gone() -> Task {
    task(|t| {
        t.id = "gone".into();
        t.key = "X-1".into();
        t.branch = Some("ia/x-1".into());
    })
}

#[test]
fn takes_the_task_off_its_dependants_lists() {
    let g = gone();
    let dependant = task(|t| {
        t.id = "d".into();
        t.depends_on = vec!["gone".into(), "other".into()];
    });
    assert_eq!(
        decide_deleted(&g, &[g.clone(), dependant]),
        vec![(
            "d".to_owned(),
            TaskColumns {
                depends_on: Some(vec!["other".into()]),
                ..Default::default()
            }
        )]
    );
}

#[test]
fn flags_the_open_tasks_whose_work_went_to_it_and_the_stack_levels_on_it() {
    let g = gone();
    let rows = vec![
        g.clone(),
        task(|t| {
            t.id = "a".into();
            t.merges_into = Some("gone".into());
            t.status = Status::InReview;
            t.merging = true;
            t.merge_approval = Some(TaskMergeApproval::Pending);
        }),
        task(|t| {
            t.id = "m".into();
            t.merges_into = Some("gone".into());
            t.status = Status::Done;
            t.resolution = Some(Resolution::Done);
        }),
        task(|t| {
            t.id = "b".into();
            t.merges_into = Some("m".into());
        }),
        task(|t| {
            t.id = "r".into();
            t.merges_into = Some("gone".into());
            t.running = true;
        }),
        task(|t| {
            t.id = "c".into();
            t.merges_into = Some("gone".into());
            t.status = Status::Done;
            t.resolution = Some(Resolution::WontFix);
        }),
        task(|t| {
            t.id = "l".into();
            t.start_from = Some(sf_task("gone"));
        }),
    ];
    let flagged = decide_deleted(&g, &rows);
    let mut ids: Vec<&str> = flagged.iter().map(|(id, _)| id.as_str()).collect();
    ids.sort();
    assert_eq!(ids, ["a", "b", "l"]);
    let of = |id: &str| flagged.iter().find(|(i, _)| i == id).unwrap().1.clone();
    assert_eq!(of("a"), held(false));
    assert_eq!(of("l"), held(true));
    assert_eq!(
        held_reason(Some("X-1"), true, false),
        "X-1, which this task merges into, was deleted: choose where it merges now"
    );
}

#[test]
fn sends_the_tasks_merging_into_a_merged_task_where_it_went() {
    let outer = task(|t| {
        t.id = "outer".into();
        t.branch = Some("ia/x-9-outer".into());
    });
    let merged = like(&gone(), |t| {
        t.status = Status::Done;
        t.resolution = Some(Resolution::Done);
        t.merges_into = Some("outer".into());
        t.base_branch = outer.branch.clone();
    });
    let a = task(|t| {
        t.id = "a".into();
        t.merges_into = Some("gone".into());
        t.status = Status::InReview;
        t.branch = Some("ia/x-2-a".into());
        t.base_branch = Some("ia/x-1".into());
    });
    let b = task(|t| {
        t.id = "b".into();
        t.merges_into = Some("gone".into());
        t.status = Status::InReview;
        t.branch = Some("ia/x-3-b".into());
        t.base_branch = Some("master".into());
    });
    let changed = decide_deleted(&merged, &[merged.clone(), outer.clone(), a, b]);
    let of = |id: &str| changed.iter().find(|(i, _)| i == id).unwrap().1.clone();
    assert_eq!(
        of("a"),
        TaskColumns {
            merges_into: Some(Some("outer".into())),
            base_branch: Some(outer.branch.clone()),
            ..Default::default()
        }
    );
    assert_eq!(
        of("b"),
        TaskColumns {
            merges_into: Some(Some("outer".into())),
            ..Default::default()
        }
    );
}

// ---- checks ----------------------------------------------------------------------------------------------------

#[test]
fn reads_rfc_3339_times_into_utc() {
    let cases = [
        (
            "2026-01-01T13:00:00+13:00",
            Some("2026-01-01T00:00:00.000Z"),
        ),
        ("2026-02-01T00:00:00Z", Some("2026-02-01T00:00:00.000Z")),
        (
            "2024-02-29T12:30:15.5-02:30",
            Some("2024-02-29T15:00:15.500Z"),
        ),
        ("2026-02-29T00:00:00Z", None),
        ("2026-01-01", None),
        ("yesterday", None),
        ("2026-01-01T24:00:00Z", None),
        // Digits of other scripts.
        ("2026-01-01T13:00:00+\u{660}\u{663}:\u{660}\u{660}", None),
        ("\u{662}\u{660}\u{662}\u{666}-01-01T00:00:00Z", None),
    ];
    for (given, want) in cases {
        assert_eq!(rfc3339_utc(given).as_deref(), want, "{given}");
    }
}

#[test]
fn knows_a_branch_name_git_takes() {
    for name in [
        "main",
        "feature/x",
        "ia/he-3-port",
        "origin/feature",
        "v1.2",
    ] {
        assert!(valid_branch_name(name), "{name}");
    }
    for name in [
        "", "-x", "a..b", "a b", "a~b", "a:b", "x/", "x.", "x.lock", ".x", "a//b", "@", "a@{b",
        "a\\b",
    ] {
        assert!(!valid_branch_name(name), "{name}");
    }
}

#[test]
fn titles_a_described_task_with_its_first_line() {
    let cases = [
        (
            "Fix the login page\nIt 500s".to_owned(),
            "Fix the login page".to_owned(),
        ),
        ("\n\n## Heading\nbody".into(), "Heading".into()),
        (
            "Attached files:\n- /tmp/a/shot.png".into(),
            "Attached shot.png".into(),
        ),
        (
            "Attached files:\n- /tmp/a/shot.png\n- b.txt\n- c.txt".into(),
            "Attached shot.png and 2 more".into(),
        ),
        (
            "word ".repeat(20),
            format!("{}…", "word ".repeat(12).trim_end()),
        ),
    ];
    for (description, want) in cases {
        assert_eq!(placeholder_title(&description), want);
    }
}

#[test]
fn needs_git_facts_only_for_a_merge_a_retarget_of_a_branch_or_a_failed_worktree() {
    let p = |v: Value| patch(v);
    assert!(needs_git_facts(
        &task(|_| {}),
        &p(json!({ "status": "ready_for_merge" }))
    ));
    assert!(!needs_git_facts(
        &task(|t| t.status = Status::ReadyForMerge),
        &p(json!({ "status": "ready_for_merge" }))
    ));
    assert!(!needs_git_facts(
        &task(|_| {}),
        &p(json!({ "merges_into": "X-2" }))
    ));
    assert!(needs_git_facts(
        &task(|t| t.branch = Some("b".into())),
        &p(json!({ "merges_into": "X-2" }))
    ));
    assert!(needs_git_facts(
        &task(|t| t.worktree_state = WorktreeState::Error),
        &p(json!({ "base_branch": "dev" }))
    ));
    assert!(!needs_git_facts(&task(|_| {}), &p(json!({ "title": "x" }))));
}
