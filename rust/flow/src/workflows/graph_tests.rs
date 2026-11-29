//! graph.ts's pure cases: values.test.ts's templates, advance.test.ts's node planning, and an A/B test's pick
//! (splits.test.ts's weights, without the engine). The cases that need a board are `tests/workflows.rs`'s.

use huntaway_protocol::contracts::{
    Task, WorkflowGraph, WorkflowNode, WorkflowNodeRun, WorkflowNodeState, WorkflowRunSource,
    WorkflowRunState,
};
use indexmap::IndexMap;
use serde_json::{Value, json};

use super::super::read::read_graph;
use super::*;

const AT: &str = "2026-11-12T00:00:00.000Z";

fn graph_of(g: Value) -> WorkflowGraph {
    read_graph(&g).unwrap()
}

fn nodes_of(v: Value) -> IndexMap<String, WorkflowNodeRun> {
    serde_json::from_value(v).unwrap()
}

fn run_of(graph: WorkflowGraph, nodes: Value, head: Option<&str>) -> RunState {
    RunState {
        id: "r".into(),
        workflow_id: "w".into(),
        task_id: "t1".into(),
        source: WorkflowRunSource::Manual,
        state: WorkflowRunState::Running,
        head: head.map(str::to_owned),
        task_run: None,
        graph,
        nodes: nodes_of(nodes),
        rounds: IndexMap::new(),
        detail: None,
        created_at: AT.into(),
        updated_at: AT.into(),
        finished_at: None,
    }
}

const TASK_JSON: &str = r#"{"review": null, "stack_description": null, "id": "t1", "profile_id": "p", "project_id": "pr", "kind": "task", "parent_id": null, "task_type": null,
        "labels": [], "group_name": null, "number": 1, "key": "X-1", "pen_id": null, "fanout_id": null,
        "created_by": null, "position": 0, "work_dir": null, "title": "", "title_pinned": false,
        "description": "", "status": "in_review", "resolution": null, "done_at": null,
        "attention_reason": null, "starred": false, "remind_at": null, "reminder": null, "preview_url": null,
        "pr_url": null, "pr_checks": null, "external_links": [], "todos": [], "tracked": [], "context": null,
        "branch": null, "lead_id": null, "learning_subject_id": null, "document_at": null, "cost_usd": 0,
        "created_at": "2026-11-12T00:00:00.000Z", "use_worktree": false, "worktree_path": null, "worktree_state": "none",
        "worktree_error": null, "base_branch": null, "set_branch": null, "start_from": null, "merges_into": null,
        "carries": null, "restack": null, "github_stack": null, "stack_title": null, "stack_pinned": false,
        "stack_run": null, "merging": false, "remerge": false, "merge_approval": null, "depends_on": [],
        "waiting": false, "session_id": null, "running": false, "run_started_at": null, "steerable": false,
        "limit_reset_at": null, "model_fallback": null, "agent_wait": null, "background_work": null,
        "servers": [], "queued_message": null, "steering": [], "model": null, "effort": null,
        "permission_mode": null, "output_style": null, "claude_config_id": null, "auto_allow": [],
        "review_unread": false, "summaries": [], "rewind": null, "updated_at": "2026-11-12T00:00:00.000Z", "last_activity_at": "2026-11-12T00:00:00.000Z"}"#;

/// A task with the values.test.ts fields; the rest as a new task's.
fn task(title: &str, description: &str, branch: Option<&str>) -> Task {
    let mut v: Value = serde_json::from_str(TASK_JSON).unwrap();
    v["title"] = json!(title);
    v["description"] = json!(description);
    v["branch"] = json!(branch);
    serde_json::from_value(v).unwrap_or_else(|e| panic!("a task: {e}"))
}

fn source(t: Task, run: RunState) -> ValueSource {
    ValueSource {
        graph: run.graph.clone(),
        workflow: "W".into(),
        task: t,
        key: "X-1".into(),
        run: Some(run),
        earlier: vec![],
        project_prompts: ProjectPrompts::default(),
    }
}

fn review() -> Value {
    json!({
        "nodes": [
            { "id": "start", "kind": "trigger", "on": "status", "status": "in_review" },
            { "id": "changed", "kind": "condition", "check": "changed" },
            { "id": "review", "kind": "agent", "name": "Reviewer", "output": "verdict", "tab": "Review" },
            { "id": "fix", "kind": "send_to_task", "max_rounds": 1 },
            { "id": "summary", "kind": "agent", "name": "Summary", "output": "text", "tab": "Summary", "prompt": "Summarise {{task.key}}." },
        ],
        "edges": [
            { "from": "start", "port": "out", "to": "changed" },
            { "from": "changed", "port": "yes", "to": "review" },
            { "from": "review", "port": "issues", "to": "fix" },
            { "from": "review", "port": "pass", "to": "summary" },
        ],
    })
}

#[test]
fn templates_take_the_task_and_earlier_steps() {
    let run = run_of(
        graph_of(review()),
        json!({ "review": { "state": "done", "port": "issues", "text": "Nearly.", "issues": ["a bug", "another"] } }),
        Some("abc"),
    );
    let src = source(task("Fix the thing", "Make it work.", Some("ia/x-1")), run);
    let out = render(
        "{{task.key}} {{ task.title }} on {{branch}} at {{commit}}: {{review.text}}\n{{issues}} {{nope}} {{unclosed",
        &src,
        &IndexMap::new(),
    );
    assert_eq!(
        out,
        "X-1 Fix the thing on ia/x-1 at abc: Nearly.\n1. a bug\n\n2. another {{nope}} {{unclosed"
    );
}

#[test]
fn an_ab_tests_path_is_a_value_and_a_template() {
    let g = graph_of(json!({
        "nodes": [
            { "id": "t", "kind": "trigger", "on": "manual" },
            { "id": "ab", "kind": "split", "weights": [1, 1] },
        ],
        "edges": [],
    }));
    let run = run_of(
        g,
        json!({ "ab": { "state": "done", "port": "b", "text": "B" }, "t": { "state": "done", "port": "out" } }),
        None,
    );
    let src = source(task("T", "", None), run);
    assert_eq!(
        render("path {{ab.path}}, {{t.path}}", &src, &IndexMap::new()),
        "path B, {{t.path}}",
        "only an A/B test has a path"
    );
    assert_eq!(output_value(&src, "ab", "path", 0), "B");
}

#[test]
fn a_node_runs_when_its_inputs_are_taken_and_is_skipped_otherwise() {
    let g = graph_of(json!({
        "nodes": [
            { "id": "t", "kind": "trigger", "on": "manual" },
            { "id": "a", "kind": "agent", "name": "A", "output": "verdict" },
            { "id": "b", "kind": "agent", "name": "B", "output": "verdict" },
            { "id": "any", "kind": "send_to_task" },
            { "id": "all", "kind": "agent", "name": "Summary", "join": "all" },
            { "id": "after", "kind": "set_status", "status": "todo" },
        ],
        "edges": [
            { "from": "t", "port": "out", "to": "a" },
            { "from": "t", "port": "out", "to": "b" },
            { "from": "a", "port": "issues", "to": "any" },
            { "from": "b", "port": "issues", "to": "any" },
            { "from": "a", "port": "pass", "to": "all" },
            { "from": "b", "port": "pass", "to": "all" },
            { "from": "all", "port": "done", "to": "after" },
        ],
    }));
    let mut nodes = nodes_of(json!({ "t": { "state": "done", "port": "out" } }));
    let mut ready = plan(&mut nodes, &g, AT);
    ready.sort();
    assert_eq!(ready, ["a", "b"]);
    assert!(
        plan(&mut nodes, &g, AT).is_empty(),
        "nothing more until they finish"
    );
    let end = |nodes: &mut IndexMap<String, WorkflowNodeRun>, id: &str, port: &str| {
        with_node(nodes, id, |mut r| {
            r.state = WorkflowNodeState::Done;
            r.port = Some(port.into());
            r
        })
    };
    end(&mut nodes, "a", "pass");
    assert!(plan(&mut nodes, &g, AT).is_empty(), "both wait for b");
    end(&mut nodes, "b", "issues");
    // One reviewer found issues: they're sent, and the summary and what follows it are skipped.
    assert_eq!(plan(&mut nodes, &g, AT), ["any"]);
    assert_eq!(
        (
            run_node(&nodes, "all").state,
            run_node(&nodes, "after").state
        ),
        (WorkflowNodeState::Skipped, WorkflowNodeState::Skipped)
    );
}

fn split(weights: Value, each_run: bool) -> SplitNode {
    let WorkflowNode::Split(s) = graph_of(json!({
        "nodes": [{ "id": "ab", "kind": "split", "weights": weights, "each_run": each_run }],
        "edges": [],
    }))
    .nodes
    .remove(0) else {
        panic!()
    };
    s
}

#[test]
fn an_ab_test_takes_a_path_by_weight_and_keeps_the_task_on_it() {
    // 1 in 4 is A, 3 in 4 B: 0.3 of the way along the weights is B's.
    let s = split(json!([25, 75]), false);
    assert_eq!(
        pick_path(&s, None, 0.3),
        Some(Picked {
            port: "b".into(),
            share: 75,
            kept: false
        })
    );
    // The task keeps its path, whatever the dice say; until that path weighs nothing.
    assert_eq!(pick_path(&s, Some("b"), 0.1).unwrap().port, "b");
    assert!(pick_path(&s, Some("b"), 0.1).unwrap().kept);
    let s = split(json!([25, 0]), false);
    assert_eq!(pick_path(&s, Some("b"), 0.99).unwrap().port, "a");
    // Picking again each run.
    let s = split(json!([50, 50]), true);
    assert_eq!(pick_path(&s, Some("a"), 0.7).unwrap().port, "b");
    assert_eq!(pick_path(&s, Some("b"), 0.2).unwrap().port, "a");
    // A path weighing nothing is never taken, even at the end of the range.
    let s = split(json!([10, 0, 10]), true);
    assert_eq!(pick_path(&s, None, 0.999).unwrap().port, "c");
    assert_eq!(pick_path(&s, None, 0.5).unwrap().port, "c");
    assert_eq!(pick_path(&split(json!([0, 0]), false), None, 0.5), None);
}

#[test]
fn what_the_board_does_after_a_columns_work() {
    let g = graph_of(json!({
        "nodes": [
            { "id": "work", "kind": "column", "status": "in_progress" },
            { "id": "pr", "kind": "open_pr" },
            { "id": "review", "kind": "column", "status": "in_review" },
            { "id": "reviewer", "kind": "agent", "name": "Reviewer", "output": "verdict" },
            { "id": "merge", "kind": "column", "status": "ready_for_merge", "prompt": "Squash it." },
            { "id": "done", "kind": "column", "status": "done" },
        ],
        "edges": [
            { "from": "work", "port": "done", "to": "pr" },
            { "from": "pr", "port": "opened", "to": "review" },
            { "from": "pr", "port": "exists", "to": "review" },
            { "from": "review", "port": "done", "to": "reviewer" },
            { "from": "reviewer", "port": "issues", "to": "work" },
            { "from": "reviewer", "port": "pass", "to": "merge" },
            { "from": "merge", "port": "done", "to": "done" },
        ],
    }));
    assert_eq!(
        after_done(&g, "work"),
        [
            "pushes your branch and opens its pull request (so don't open one yourself)",
            "moves the task to In review"
        ]
    );
    assert!(opens_pr(&g, "work"));
    assert!(!opens_pr(&g, "review"));
    let merged = after_merge(&g);
    assert!(merged.contains("merge") && !merged.contains("reviewer"));
    let merge = column_node(&g, huntaway_protocol::contracts::Status::ReadyForMerge).unwrap();
    assert_eq!(
        merge_finish_then(&g, merge),
        Some(vec!["moves the task to Done".to_owned()])
    );
}

#[test]
fn js_sorted_puts_index_keys_first() {
    let mut m: IndexMap<String, i64> = IndexMap::new();
    for k in ["b", "10", "a", "2", "02"] {
        m.insert(k.into(), 1);
    }
    let keys: Vec<String> = js_sorted(&m).keys().cloned().collect();
    assert_eq!(keys, ["2", "10", "02", "a", "b"]);
}
