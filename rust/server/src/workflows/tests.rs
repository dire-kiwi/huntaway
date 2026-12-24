//! Workflows on a board with a real repository. Agents don't start here: a run is ended by hand.

use serde_json::{Value, json};
use tokio::sync::mpsc::UnboundedReceiver;

use super::state::{RunState, latest_runs, pick_path};
use super::{advance, check, engine, facts, read::read_graph, start, step, store};
use crate::contract::types::*;
use crate::git::tests::{Repo, commit, repo, sh, wt};
use crate::platform::changes::{Actor, Change, RunExit};
use crate::platform::row::{Cols, Rows};
use crate::platform::text::uuid;
use crate::platform::time;
use crate::prompts::code_task::Github;
use crate::reactor::react;
use crate::runs::run;
use crate::tasks::{self, repo as rows};
use crate::threads::{self, readers, store::Written};

fn col(id: &str, status: &str, more: Value) -> Value {
    with(json!({"id": id, "kind": "column", "status": status}), more)
}
fn agent(id: &str, name: &str, more: Value) -> Value {
    with(json!({"id": id, "kind": "agent", "name": name}), more)
}
fn cond(id: &str, check: &str) -> Value {
    json!({"id": id, "kind": "condition", "check": check})
}
fn manual(id: &str) -> Value {
    json!({"id": id, "kind": "trigger", "on": "manual"})
}
fn with(mut node: Value, more: Value) -> Value {
    if let Value::Object(more) = more {
        node.as_object_mut().unwrap().extend(more);
    }
    node
}
/// `from:port->to` for a way a run goes, and `from:port->to.input` for a wire.
fn graph(nodes: &[Value], edges: &str) -> Value {
    let edge = |e: &str| {
        let (from, to) = e.trim().split_once("->").unwrap();
        let (from, port) = from.split_once(':').unwrap();
        let (to, input) = to.split_once('.').map_or((to, None), |(to, input)| (to, Some(input)));
        json!({"from": from, "port": port, "to": to, "input": input})
    };
    let edges: Vec<Value> = edges.split(',').filter(|e| !e.trim().is_empty()).map(edge).collect();
    json!({"nodes": nodes, "edges": edges})
}
fn read(g: &Value) -> WorkflowGraph {
    read_graph(g).unwrap()
}
fn checked(g: &Value) -> Result<WorkflowGraph, String> {
    check::graph(&read_graph(g).map_err(|e| format!("graph: {e}"))?, &["c1".into()])
}
#[track_caller]
fn refused(g: &Value, why: &str) {
    let e = checked(g).expect_err(why);
    assert!(e.contains(why), "{e} doesn't say {why}");
}

/// A board on which what changes is taken up when a test says so.
struct Flow {
    r: Repo,
    task: Task,
    changes: UnboundedReceiver<Change>,
}
async fn flow(status: &str) -> Flow {
    let r = repo().await;
    r.board.tx(|t| t.run("UPDATE projects SET use_workflows = 1, auto_review = 0", [])).unwrap();
    let task = r.ready(json!({"title": "Fix the thing", "description": "Make it work."})).await;
    commit(wt(&task), "b.txt", "two\n");
    let changes = r.board.changes.take().unwrap();
    let mut f = Flow { r, task, changes };
    f.settle().await;
    f.set(&json!({"status": status, "session_id": "s"}));
    f
}
impl Flow {
    /// Until nothing goes on. Agents can't start here, which their runs' ends would say: they stay at work instead.
    async fn settle(&mut self) {
        loop {
            while let Ok(change) = self.changes.try_recv() {
                if !matches!(&change, Change::RunExited { exit, .. } if exit.error.is_some()) {
                    react(&self.r.board, change).await.unwrap();
                }
            }
            self.r.board.workflows.idle().await;
            if self.changes.is_empty() {
                return;
            }
        }
    }
    fn make(&self, g: &Value) -> Workflow {
        super::create(&self.r.board, &self.r.project.id, "Review", &read(g), true).unwrap()
    }
    async fn change(&self, w: &Workflow, patch: Value) -> Workflow {
        super::update(&self.r.board, &w.id, &serde_json::from_value(patch).unwrap()).await.unwrap()
    }
    fn set(&self, columns: &Value) {
        self.set_of(&self.task.id, columns);
    }
    fn set_of(&self, id: &str, columns: &Value) {
        for (name, value) in columns.as_object().unwrap() {
            let value = match value {
                Value::Array(_) | Value::Object(_) => Some(value.to_string()),
                Value::Bool(on) => Some(i64::from(*on).to_string()),
                Value::Null => None,
                other => Some(other.as_str().map_or_else(|| other.to_string(), str::to_owned)),
            };
            self.r.board.tx(|t| t.run(&format!("UPDATE tasks SET {name} = ? WHERE id = ?"), [value.as_deref(), Some(id)])).unwrap();
        }
    }
    fn now(&self) -> Task {
        self.r.now(&self.task)
    }
    async fn move_to(&mut self, status: &str) {
        tasks::update(&self.r.board, &self.task.id, &serde_json::from_value(json!({"status": status})).unwrap(), &Actor::User).await.unwrap();
        self.settle().await;
    }
    /// A thread's agent says something and ends, having called `finish_work` or not.
    async fn ends(&mut self, thread: &str, said: &str, finished: bool) {
        let run = self.r.board.tx(|t| {
            let run = match run::live(t, thread)? {
                Some(run) => run,
                None => run::insert(t, &uuid(), thread, run::Kind::Prompt, 0, &time::now())?,
            };
            run::update(t, &run.id, &Cols::new().set("saw_result", true).set("finished", finished))?;
            if !said.is_empty() {
                let item = json!({"id": uuid(), "type": "assistant_message", "text": said, "created_at": time::now()});
                threads::append(t, thread, Written { events: vec![json!({"type": "item.added", "item": item})], ..Written::default() })?;
            }
            Ok(run.id)
        });
        let exit = RunExit { code: Some(0), ..RunExit::default() };
        react(&self.r.board, Change::RunExited { run: run.unwrap(), task: thread.into(), exit, error_tail: String::new() }).await.unwrap();
        self.settle().await;
    }
    /// The task's agent worked on it and ends.
    async fn agent_finishes(&mut self, finished: bool) {
        let id = self.task.id.clone();
        if !self.now().running {
            self.set(&json!({"status": "in_progress", "running": true}));
        }
        self.ends(&id, "", finished).await;
    }
    async fn reviews(&mut self, thread: &str, verdict: &str, summary: Option<&str>, issues: &[&str]) {
        let (task, run) = self.r.board.read(|t| Ok((rows::need(t, thread)?, run::live(t, thread)?.expect("a run").id))).unwrap();
        let issues: Vec<String> = issues.iter().map(|i| (*i).to_owned()).collect();
        step::submit(&self.r.board, &task, &run, verdict, summary, &issues).unwrap();
        self.ends(thread, "", false).await;
    }
    async fn run(&mut self, w: &Workflow) -> WorkflowRun {
        let ran = engine::run(&self.r.board, &w.id, &self.task.id).await.unwrap();
        self.settle().await;
        ran
    }
    /// The workflow's runs, the latest first.
    fn runs(&self, w: &Workflow) -> Vec<RunState> {
        let all = self.r.board.read(|t| store::of_task(t, &self.task.id)).unwrap();
        all.into_iter().filter(|r| r.workflow_id == w.id).collect()
    }
    fn latest(&self, w: &Workflow) -> RunState {
        self.runs(w).swap_remove(0)
    }
    fn sent(&self, thread: &str) -> String {
        self.r.board.read(|t| readers::last_user_message(t, thread)).unwrap().map(|m| m.text).unwrap_or_default()
    }
    fn asked(&self) -> String {
        self.sent(&self.task.id)
    }
    fn start_text(&self) -> Option<String> {
        self.r.board.read(|t| facts::start_instructions(t, &self.now_in(t))).unwrap()
    }
    fn now_in(&self, t: &crate::platform::db::Tx<'_>) -> Task {
        rows::need(t, &self.task.id).unwrap()
    }
}
/// What came of a node: its state, and its port if it has one.
fn came(r: &WorkflowRun, id: &str) -> String {
    let n = &r.nodes[id];
    n.port.as_ref().map_or_else(|| n.state.to_string(), |p| format!("{}:{p}", n.state))
}
fn thread_of(r: &WorkflowRun, id: &str) -> String {
    r.nodes[id].thread_id.clone().expect("a thread")
}

#[test]
fn a_graph_needs_a_start_real_ports_and_no_loops() {
    let todo = |id: &str| json!({"id": id, "kind": "set_status", "status": "todo"});
    let none = Value::Null;
    let bad = [
        (graph(&[], ""), "needs a column node"),
        (graph(&[json!({"id": "a", "kind": "trigger", "on": "status"})], ""), "needs its column"),
        (graph(&[manual("a"), manual("b")], ""), "one start"),
        (graph(&[manual("a"), todo("b")], "a:yes->b"), "has no port yes"),
        (graph(&[manual("a"), todo("b")], "b:out->a"), "into the start"),
        (graph(&[manual("a"), agent("b", "B", json!({})), agent("c", "C", json!({}))], "a:out->b, b:done->c, c:done->b"), "loop through b"),
        (graph(&[manual("a"), col("b", "nowhere", json!({}))], ""), "unknown column"),
        (graph(&[manual("a"), col("b", "done", json!({"prompt": "Hi"}))], ""), "no work in Done"),
        (graph(&[manual("a"), col("b", "needs_attention", json!({"prompt": "Hi"}))], ""), "waits for the user"),
        (graph(&[manual("a"), col("b", "done", none.clone())], "a:out->b"), "into Done"),
        (
            graph(&[col("b", "in_review", none.clone()), json!({"id": "c", "kind": "set_status", "status": "in_review"})], ""),
            "two nodes are the column In review",
        ),
        (graph(&[col("b", "ready_for_merge", json!({"done_when": "finish"}))], ""), "when the task is merged"),
        (graph(&[manual("a"), agent("b", " ", none.clone())], ""), "needs a name"),
        (graph(&[manual("a"), agent("b", "B", json!({"claude_config_id": "nope"}))], ""), "agent configs"),
        (graph(&[manual("a"), agent("b", "B", json!({"effort": "extreme"}))], ""), "effort must be one of"),
        (graph(&[manual("a"), agent("b", "B", json!({"model": "--dangerously-skip-permissions"}))], ""), "model must be"),
        (graph(&[manual("a"), todo("a")], ""), "two nodes have the id a"),
        (graph(&[manual("a"), json!({"id": "b", "kind": "teleport"})], ""), "graph: "),
        (graph(&[manual("a"), json!({"id": "b", "kind": "set_status"})], ""), "graph: "),
        (graph(&[manual("a"), json!({"id": "c", "kind": "text", "label": "x".repeat(61)})], ""), "name is longer than 60"),
        (graph(&[col("w", "in_progress", json!({"max_rounds": 21}))], ""), "1 to 20 times"),
    ];
    for (g, why) in &bad {
        refused(g, why);
    }
    // A run may go round through a column.
    let round = [col("w", "in_progress", none.clone()), agent("r", "R", json!({"output": "verdict"})), col("v", "in_review", none)];
    checked(&graph(&round, "w:done->v, v:done->r, r:issues->w")).unwrap();
}

#[test]
fn a_graph_is_kept_without_what_says_nothing() {
    let g = graph(
        &[
            json!({"id": "t", "kind": "trigger", "on": "finished", "status": "in_review"}),
            json!({"id": "pr", "kind": "open_pr", "title": " {{task.key}} ", "draft": true}),
            agent(
                "b",
                " R ",
                json!({"model": " ", "effort": " high ", "claude_config_id": "c1", "skills": ["/tldr", ""], "disabled_mcp_servers": [" docs ", "docs"], "label": "No"}),
            ),
            json!({"id": "c", "kind": "text", "text": "Hi", "label": " Rules "}),
            json!({"id": "ab", "kind": "split", "each_run": false}),
        ],
        "t:out->pr, pr:opened->b",
    );
    assert_eq!(
        json!(checked(&g).unwrap()),
        json!({
            "nodes": [
                {"kind": "column", "status": "in_progress", "prompt": "", "id": "t", "x": 0.0, "y": 0.0},
                {"kind": "open_pr", "title": "{{task.key}}", "body": "", "draft": true, "id": "pr", "x": 0.0, "y": 0.0},
                {"kind": "agent", "name": "R", "prompt": "", "output": "text", "claude_config_id": "c1", "effort": "high", "skills": ["tldr"],
                    "disabled_mcp_servers": ["docs"], "id": "b", "x": 0.0, "y": 0.0},
                {"kind": "text", "text": "Hi", "id": "c", "x": 0.0, "y": 0.0, "label": "Rules"},
                {"kind": "split", "weights": [50.0, 50.0], "id": "ab", "x": 0.0, "y": 0.0},
            ],
            "edges": [{"from": "t", "port": "done", "to": "pr"}, {"from": "pr", "port": "opened", "to": "b"}],
        })
    );
}

#[test]
fn wires_go_from_a_value_to_an_input_and_paths_have_weights() {
    let nodes = [
        col("work", "in_progress", Value::Null),
        json!({"id": "t", "kind": "text", "text": "Use TDD."}),
        json!({"id": "u", "kind": "text", "text": "Be brief."}),
        json!({"id": "c", "kind": "compose", "template": "{{a}} {{b}}"}),
        json!({"id": "d", "kind": "compose", "template": "{{x}}"}),
    ];
    checked(&graph(&nodes, "t:text->c.a, u:text->c.b, c:text->work.prompt")).unwrap();
    for (edges, why) in [
        ("t:nope->c.a", "gives no value nope"),
        ("t:text->c.zz", "has no input zz (it has a, b)"),
        ("t:text->c.a, u:text->c.a", "two wires"),
        ("work:done->t", "gives values, so no run goes into it"),
        ("t:done->work", "has no port done (it has none: it gives values)"),
        ("c:text->d.x, d:text->c.a", "values go round in a loop"),
    ] {
        refused(&graph(&nodes, edges), why);
    }
    let split = |weights: Value| graph(&[manual("t"), json!({"id": "ab", "kind": "split", "weights": weights})], "t:out->ab");
    checked(&split(json!([1, 0, 3]))).unwrap();
    for (weights, why) in [
        (json!([1]), "2 to 8 paths"),
        (json!([1, -1]), "weights must be 0 to 1000"),
        (json!([1, 1001]), "weights must be 0 to 1000"),
        (json!([0, 0]), "a weight above 0"),
        (json!([1, "2"]), "graph: "),
    ] {
        refused(&split(weights), why);
    }

    let ports = &["a", "b", "c"];
    let pick = |each, kept, x| pick_path(&[1.0, 0.0, 3.0], ports, each, kept, x);
    assert_eq!((pick(false, None, 0.24), pick(false, None, 0.25)), (Some(("a", 25, false)), Some(("c", 75, false))));
    assert_eq!((pick(false, Some("a"), 0.9), pick(true, Some("a"), 0.9)), (Some(("a", 0, true)), Some(("c", 75, false))));
    assert_eq!((pick(false, Some("b"), 0.9), pick_path(&[0.0, 0.0], ports, false, None, 0.5)), (Some(("c", 75, false)), None));
}

#[tokio::test]
async fn a_task_goes_from_column_to_column_until_a_run_has_nowhere_to_go() {
    let mut f = flow("backlog").await;
    let nodes = [col("todo", "todo", Value::Null), col("review", "in_review", Value::Null), cond("c", "has_pr")];
    let w = f.make(&graph(&nodes, "todo:done->review, review:done->c"));
    let taken = super::create(&f.r.board, &f.r.project.id, "Other", &read(&graph(&[col("x", "todo", json!({"prompt": "Hi"}))], "")), true);
    assert!(taken.unwrap_err().text().contains("has the column To do already"));
    f.move_to("todo").await;
    assert_eq!(f.now().status, Status::InReview);
    let [second, first] = &f.runs(&w)[..] else { panic!("two runs") };
    assert_eq!((came(first, "todo"), came(first, "review"), came(first, "c")), ("done:done".into(), "done".into(), "skipped".into()));
    assert_eq!((came(second, "todo"), came(second, "review"), came(second, "c")), ("skipped".into(), "done:done".into(), "done:no".into()));
    assert!(second.started_at("review") && !first.is_running() && !second.is_running());

    // Two that move it to and fro stop at some point.
    let nodes = [col("todo", "todo", Value::Null), col("out", "backlog", Value::Null)];
    f.change(&w, json!({"graph": read(&graph(&nodes, "todo:done->out, out:done->todo"))})).await;
    f.move_to("todo").await;
    assert!(f.r.notices(&f.task).iter().any(|n| n.contains("Didn't run the workflow \"Review\": workflows have moved the task 10 times in a row")));
}

#[tokio::test]
async fn a_columns_prompt_is_what_the_agent_starts_with() {
    let f = flow("in_review").await;
    let at = |columns: Value| {
        let nodes = [
            col("work", "in_progress", with(json!({"prompt": "Build {{task.title}}."}), columns)),
            json!({"id": "pr", "kind": "open_pr"}),
            col("review", "in_review", Value::Null),
            col("merge", "ready_for_merge", json!({"prompt": "Squash it into {{task.key}}."})),
            col("done", "done", Value::Null),
        ];
        graph(&nodes, "work:done->pr, pr:opened->review, pr:exists->review, merge:done->done")
    };
    let of = |f: &Flow| {
        let read = |t: &crate::platform::db::Tx<'_>| {
            let task = f.now_in(t);
            Ok((facts::board_opens_pr(t, &task)?, facts::merge_instructions(t, &task)?, facts::merge_finish(t, &task)?))
        };
        f.r.board.read(read).unwrap()
    };
    assert_eq!((f.start_text(), of(&f)), (None, (false, None, None)));
    let w = f.make(&at(Value::Null));
    let text = f.start_text().unwrap();
    assert!(text.starts_with("Build Fix the thing.\n\nWhen you're done, end your turn with a summary of what you did. The board then pushes your branch and opens its pull request"), "{text}");
    assert!(text.ends_with("and moves the task to In review."), "{text}");
    let (opens, merge, finish) = of(&f);
    assert_eq!((opens, merge.as_deref()), (true, Some("Squash it into REP-1.")));
    assert!(finish.unwrap().starts_with("Once it is merged, call `finish_work`"));
    f.set(&json!({"merging": true}));
    assert!(!of(&f).0, "a merge pushes its own work");
    f.set(&json!({"merging": false}));
    f.change(&w, json!({"graph": read(&at(json!({"prompt": "", "done_when": "finish"})))})).await;
    assert!(f.start_text().unwrap().starts_with("Start working on this task.\n\nWhen the work you were asked for here is complete, call `finish_work`"));
    f.change(&w, json!({"enabled": false})).await;
    assert_eq!((f.start_text(), of(&f)), (None, (false, None, None)));
}

#[tokio::test]
async fn a_column_with_a_prompt_waits_for_the_agent() {
    let mut f = flow("todo").await;
    let nodes = [col("ci", "in_review", json!({"prompt": "Check the CI of {{branch}}."})), col("out", "backlog", Value::Null)];
    let w = f.make(&graph(&nodes, "ci:done->out"));
    f.move_to("in_review").await;
    let waiting = f.latest(&w);
    assert_eq!((waiting.state, came(&waiting, "ci"), f.now().running), (WorkflowRunState::Running, "running".into(), true));
    let branch = f.task.branch.clone().unwrap();
    let note = "When you're done, end your turn with a summary of what you did. The board then moves the task to Backlog.";
    assert_eq!(f.asked(), format!("Check the CI of {branch}.\n\n{note}"));
    f.agent_finishes(false).await;
    let done = f.latest(&w);
    assert_eq!((&done.id, done.source, came(&done, "ci"), came(&done, "out")), (&waiting.id, WorkflowRunSource::Finished, "done:done".into(), "done".into()));
    assert_eq!(f.now().status, Status::Backlog);

    f.set(&json!({"status": "todo"}));
    f.move_to("in_review").await;
    f.r.board.end_run(&f.task.id);
    f.move_to("todo").await;
    let stopped = f.latest(&w);
    assert_ne!(stopped.id, done.id);
    assert_eq!((stopped.state, stopped.detail.as_deref()), (WorkflowRunState::Stopped, Some("Stopped because the task left In review.")));
}

#[tokio::test]
async fn an_agent_that_must_say_it_is_done_needs_the_user_until_it_does() {
    let mut f = flow("in_progress").await;
    let nodes = [col("work", "in_progress", json!({"done_when": "finish"})), col("out", "backlog", Value::Null)];
    let w = f.make(&graph(&nodes, "work:done->out"));
    f.agent_finishes(false).await;
    let now = f.now();
    assert_eq!(now.attention_reason.as_deref(), Some("The agent ended its turn without saying its work in In progress is done (with finish_work)"));
    assert!(f.runs(&w).is_empty());
    f.agent_finishes(true).await;
    assert_eq!((f.now().status, f.runs(&w).len()), (Status::Backlog, 1));
}

#[tokio::test]
async fn a_way_back_to_the_agent_ends_once_its_rounds_are_used_up() {
    let mut f = flow("todo").await;
    let nodes = [col("work", "in_progress", json!({"prompt": "Work on {{task.key}}."})), col("review", "in_review", Value::Null), cond("c", "has_pr")];
    let w = f.make(&graph(&nodes, "work:done->review, review:done->c, c:no->work"));
    f.move_to("in_review").await;
    for round in 1..=3 {
        let run = f.latest(&w);
        assert_eq!((run.source, came(&run, "work"), run.rounds.get("work")), (WorkflowRunSource::Status, "done".into(), Some(&round)));
        assert!(f.asked().starts_with("Work on REP-1.") && f.now().status == Status::InProgress);
        f.agent_finishes(false).await;
    }
    let run = f.latest(&w);
    assert_eq!((came(&run, "work"), f.now().status, f.runs(&w).len()), ("failed:failed".into(), Status::NeedsAttention, 7));
    assert!(f.now().attention_reason.unwrap().contains("gave the agent its work 3 times in a row"));
    f.set(&json!({"pr_url": "https://github.com/o/r/pull/1"}));
    f.move_to("in_review").await;
    let run = f.latest(&w);
    assert_eq!((came(&run, "c"), run.rounds.is_empty()), ("done:yes".into(), true));
}

fn review() -> Value {
    let nodes = [
        json!({"id": "start", "kind": "trigger", "on": "status", "status": "in_review"}),
        cond("changed", "changed"),
        agent("review", "Reviewer", json!({"output": "verdict", "tab": "Review", "disabled_mcp_servers": ["docs"]})),
        json!({"id": "fix", "kind": "send_to_task", "max_rounds": 1}),
        agent("summary", "Summary", json!({"tab": "Summary", "prompt": "Summarise {{task.key}}."})),
    ];
    graph(&nodes, "start:out->changed, changed:yes->review, review:issues->fix, review:pass->summary")
}

#[tokio::test]
async fn a_review_sends_its_issues_and_summarises_once_it_passes() {
    let mut f = flow("todo").await;
    let w = f.make(&review());
    f.move_to("in_review").await;
    let run = f.latest(&w);
    assert_eq!((came(&run, "changed"), came(&run, "review")), ("done:yes".into(), "running".into()));
    let reviewer = thread_of(&run, "review");
    let thread = f.r.board.read(|t| rows::need(t, &reviewer)).unwrap();
    assert_eq!((thread.kind, thread.task_type, thread.title.as_str()), (TaskKind::Review, Some(TaskType::Workflow), "Reviewer (Review) of REP-1"));
    let asked = f.sent(&reviewer);
    assert!(
        asked.contains("You are \"Reviewer\", a step of the workflow \"Review\", for task REP-1") && asked.contains("call `submit_review` once"),
        "{asked}"
    );
    let off: String = f.r.board.read(|t| t.one("SELECT disabled_mcp_servers FROM thread_tools WHERE task_id = ?", [&reviewer])).unwrap().unwrap();
    assert_eq!(off, r#"["docs"]"#);

    f.reviews(&reviewer, "needs_fixes", Some("One bug."), &["the bug"]).await;
    let run = f.latest(&w);
    assert_eq!((run.state, came(&run, "fix"), came(&run, "summary"), run.rounds["fix"]), (WorkflowRunState::Done, "done:sent".into(), "skipped".into(), 1));
    assert!(f.asked().contains("The workflow \"Review\" found a serious issue in your changes:\n\n1. the bug"), "{}", f.asked());

    // The next one is in the same thread, and is told what to look at again. Its agent finds it wasn't fixed.
    commit(wt(&f.task), "b.txt", "three\n");
    f.agent_finishes(false).await;
    let run = f.latest(&w);
    assert_eq!((thread_of(&run, "review"), f.now().status), (reviewer.clone(), Status::InReview));
    assert!(f.sent(&reviewer).contains("Check that they're fixed:\n\n- the bug"));
    f.reviews(&reviewer, "needs_fixes", None, &["the bug"]).await;
    assert_eq!((came(&f.latest(&w), "fix"), f.now().status), ("done:exhausted".into(), Status::NeedsAttention));
    assert!(f.now().attention_reason.unwrap().ends_with("found 1 serious issue after a round of fixes"));

    // By hand it has fresh rounds. This time it passes.
    f.set(&json!({"status": "in_review"}));
    let run = f.run(&w).await;
    assert!(run.rounds.is_empty());
    f.reviews(&reviewer, "pass", Some("Good."), &[]).await;
    let run = f.latest(&w);
    let writer = thread_of(&run, "summary");
    let asked = f.sent(&writer);
    assert!(
        asked.contains("Summarise REP-1.") && asked.contains("The step \"Reviewer\" before you said:\n\n> Good.") && !asked.contains("submit_review"),
        "{asked}"
    );
    let (thread, id) = f.r.board.read(|t| Ok((rows::need(t, &writer)?, run::live(t, &writer)?.unwrap().id))).unwrap();
    let e = step::submit(&f.r.board, &thread, &id, "pass", None, &[]).unwrap_err();
    assert!(e.text().contains("reports with its last message"));
    f.ends(&writer, "It fixes the thing.", false).await;
    let run = f.latest(&w);
    assert_eq!((run.state, run.nodes["summary"].text.as_deref()), (WorkflowRunState::Done, Some("It fixes the thing.")));

    // Nothing changed since, so nothing is looked at again; what the steps said is still shown.
    f.set(&json!({"status": "todo"}));
    f.move_to("in_review").await;
    assert_eq!((came(&f.latest(&w), "changed"), came(&f.latest(&w), "review")), ("done:no".into(), "skipped".into()));
    let shown = engine::runs_of_task(&f.r.board, &f.task.id).unwrap();
    assert_eq!((shown.runs.len(), shown.runs[0].workflow_name.as_deref(), shown.workflows[0].enabled), (2, Some("Review"), true));
    assert_eq!(latest_runs(&f.runs(&w), false).len(), 1);
}

#[tokio::test]
async fn a_step_keeps_its_conversation_when_it_should() {
    let mut f = flow("in_review").await;
    let of = |keep: bool| graph(&[manual("t"), agent("a", "A", json!({"keep_conversation": keep, "input_only": true}))], "t:out->a");
    let w = f.make(&of(true));
    let first = thread_of(&f.run(&w).await, "a");
    assert!(!f.sent(&first).contains("goes on from your conversation") && !f.sent(&first).contains("Make it work."));
    f.set_of(&first, &json!({"session_id": "s1"}));
    f.ends(&first, "Looks fine.", false).await;
    let session = |f: &Flow| f.r.board.read(|t| rows::need(t, &first)).unwrap().session_id;
    assert_eq!((thread_of(&f.run(&w).await, "a"), session(&f).as_deref()), (first.clone(), Some("s1")));
    assert!(f.sent(&first).contains("This goes on from your conversation the last time this step ran"));
    f.ends(&first, "Still fine.", false).await;
    f.change(&w, json!({"graph": read(&of(false))})).await;
    assert_eq!((thread_of(&f.run(&w).await, "a"), session(&f)), (first.clone(), None));

    // Stopping the task stops the step, and deleting the workflow its runs.
    assert!(engine::stop_task(&f.r.board, &f.task.id).await.unwrap());
    assert!(!engine::stop_task(&f.r.board, &f.task.id).await.unwrap());
    f.settle().await;
    assert_eq!(came(&f.latest(&w), "a"), "stopped");
    super::delete(&f.r.board, &w.id).await.unwrap();
    assert!(f.runs(&w).is_empty());
}

#[tokio::test]
async fn values_go_along_the_wires() {
    let mut f = flow("in_review").await;
    let of = |next: bool| {
        let nodes = [
            col("work", "in_progress", Value::Null),
            col("review", "in_review", Value::Null),
            agent("reviewer", "Reviewer", json!({"output": "verdict"})),
            json!({"id": "task", "kind": "task"}),
            json!({"id": "rules", "kind": "text", "text": "Rules for {{task.key}}."}),
            json!({"id": "base", "kind": "project_prompt", "which": "start"}),
            json!({"id": "plan", "kind": "switch", "check": "label", "value": "plan"}),
            json!({"id": "planned", "kind": "text", "text": "Follow the plan."}),
            json!({"id": "join", "kind": "join", "separator": "\\n", "count": 3}),
            json!({"id": "compose", "kind": "compose", "template": "# {{title}}\n\n{{body}}\n\nFix: {{issues}}{{note}}"}),
        ];
        let next = if next { ", work:next->compose.note" } else { "" };
        let edges = "work:done->review, review:done->reviewer, task:title->compose.title, base:text->join.in1, rules:text->join.in2, plan:text->join.in3, planned:text->plan.yes, join:text->compose.body, reviewer:issues->compose.issues, compose:text->work.prompt";
        read(&graph(&nodes, &format!("{edges}{next}")))
    };
    f.set(&json!({"labels": ["plan"]}));
    let w = super::create(&f.r.board, &f.r.project.id, "Wired", &of(false), true).unwrap();
    let reviewer = thread_of(&f.run(&w).await, "reviewer");
    f.reviews(&reviewer, "needs_fixes", None, &["It crashes."]).await;
    let note = "When you're done, end your turn with a summary of what you did. The board then moves the task to In review.";
    let body = "# Fix the thing\n\nStart working on this task.\nRules for REP-1.\nFollow the plan.\n\nFix: 1. It crashes.";
    assert_eq!(f.start_text().unwrap(), format!("{body}{{{{note}}}}\n\n{note}"));
    f.change(&w, json!({"graph": of(true)})).await;
    assert_eq!(f.start_text().unwrap(), format!("{body}{note}"));
    f.set(&json!({"labels": []}));
    assert!(!f.start_text().unwrap().contains("Follow the plan."));

    let nodes = [
        manual("start"),
        json!({"id": "send", "kind": "send_to_task", "message": "unused"}),
        json!({"id": "msg", "kind": "compose", "template": "Hello {{who}}, about {{task.key}} {{nope}}."}),
        json!({"id": "who", "kind": "task"}),
    ];
    let send = f.make(&graph(&nodes, "start:out->send, who:title->msg.who, msg:text->send.message"));
    let run = f.run(&send).await;
    assert_eq!((run.state, run.nodes.len(), f.asked().as_str()), (WorkflowRunState::Done, 2, "Hello Fix the thing, about REP-1 {{nope}}."));
}

#[tokio::test]
async fn a_merge_is_moved_to_done_by_its_workflow() {
    let mut f = flow("in_review").await;
    let of = |edges: &str| {
        let nodes =
            [col("review", "in_review", Value::Null), col("merge", "ready_for_merge", Value::Null), cond("c", "has_pr"), col("done", "done", Value::Null)];
        graph(&nodes, edges)
    };
    for edges in ["review:done->done", "review:done->c, c:yes->done", "review:done->c, merge:done->c, c:no->done"] {
        refused(&of(edges), "only Ready for merge's done");
    }
    let w = f.make(&of("merge:done->c, c:no->done"));
    let merging = json!({"status": "ready_for_merge", "merging": true, "running": true, "attention_reason": null});
    let id = f.task.id.clone();
    f.set(&merging);
    f.ends(&id, "", true).await;
    let now = f.now();
    assert_eq!((now.status, now.merging), (Status::Done, false));
    assert_eq!(f.runs(&w).iter().map(|r| (r.source, r.state)).collect::<Vec<_>>(), [(WorkflowRunSource::Merged, WorkflowRunState::Done)]);
    f.set(&merging);
    f.ends(&id, "", false).await;
    assert_eq!(f.now().attention_reason.as_deref(), Some("The agent finished without saying the task is merged (with finish_work)"));

    // What the server stopped before it moved the task is taken up.
    f.set(&merging);
    f.r.board
        .tx(|t| {
            let run = run::insert(t, &uuid(), &id, run::Kind::Prompt, 0, &time::now())?;
            run::update(t, &run.id, &Cols::new().set("finished", true))?;
            run::end(t, &run.id, &time::now())
        })
        .unwrap();
    f.set(&json!({"merging": false, "running": false}));
    start::resume(&f.r.board).await.unwrap();
    f.settle().await;
    assert_eq!(f.now().status, Status::Done);
}

#[tokio::test]
async fn what_the_server_stopped_during_fails_but_for_agents_at_work() {
    let mut f = flow("in_review").await;
    let w = f.make(&graph(&[manual("t"), agent("a", "A", Value::Null), agent("b", "B", Value::Null)], "t:out->a, t:out->b"));
    let run = f.run(&w).await;
    f.r.board.end_run(&thread_of(&run, "b"));
    start::resume(&f.r.board).await.unwrap();
    f.settle().await;
    let run = f.latest(&w);
    assert_eq!((came(&run, "a"), came(&run, "b")), ("running".into(), "failed:failed".into()));
    assert!(run.nodes["b"].text.as_ref().unwrap().starts_with("Interrupted: the server stopped before"));
}

#[tokio::test]
async fn a_pull_request_step_pushes_and_opens_it() {
    let mut f = flow("in_progress").await;
    let nodes =
        [col("work", "in_progress", Value::Null), json!({"id": "pr", "kind": "open_pr", "title": "{{task.key}}: it"}), col("review", "in_review", Value::Null)];
    let w = f.make(&graph(&nodes, "work:done->pr, pr:opened->review"));
    // Its repository isn't on GitHub, so its task goes to the user.
    f.agent_finishes(false).await;
    let why = "The workflow \"Review\" failed at Open a pull request: the task's repository isn't on GitHub (no remote to push to there)";
    assert_eq!((f.now().status, f.now().attention_reason.as_deref()), (Status::NeedsAttention, Some(why)));

    let home = f.r.board.config.home.clone();
    crate::testing::script(&f.r.board.config.gh_bin, &format!("#!/bin/sh\necho \"$@\" >> {home}/calls\necho https://github.com/o/r/pull/9\n"));
    // Files aren't pushed to: a fake ssh takes it there.
    let ssh = format!("{home}/ssh");
    crate::testing::script(&ssh, &format!("#!/bin/sh\nexec git receive-pack '{}'\n", f.r.origin));
    sh(&f.r.dir, &["remote", "set-url", "origin", "ssh://git@example.invalid/o/r.git"]);
    let (run, task) = (f.latest(&w), f.now());
    let work = step::find(&f.r.board, &task, &f.r.project).await.unwrap();
    let to = Github { remote: "origin".into(), repo: "o/r".into() };
    let node = w.graph.node("pr").unwrap();
    let done = advance::push_and_open(&f.r.board, &run, node, (&task, &work, Some("main")), &to).await.unwrap();
    assert_eq!((done.port.as_deref(), done.text.as_deref()), (Some("opened"), Some("https://github.com/o/r/pull/9")));
    assert_eq!(f.now().pr_url, done.text);
    let branch = task.branch.as_deref().unwrap();
    assert_eq!(sh(&f.r.origin, &["rev-parse", branch]), work.head);
    let calls = std::fs::read_to_string(format!("{home}/calls")).unwrap();
    assert!(calls.contains("pr create") && calls.contains("REP-1: it") && calls.contains(branch) && calls.contains("Make it work."), "{calls}");
    let again = advance::push_and_open(&f.r.board, &run, node, (&f.now(), &work, None), &to).await.unwrap();
    assert_eq!(again.port.as_deref(), Some("exists"));
}

#[tokio::test]
async fn a_projects_reviews_become_a_workflow() {
    let mut f = flow("todo").await;
    let patch = json!({
        "use_workflows": false, "auto_review": true, "auto_summary": true, "review_rounds": 3,
        "reviewers": [{"model": "opus", "prompt": "Look.", "skills": ["/careful"]}, {"model": "a b", "effort": "extreme"}],
        "summarizers": [{"name": " Short "}],
    });
    let update = async |f: &mut Flow, patch: Value| {
        crate::projects::update(&f.r.board, &f.r.project.id, &serde_json::from_value(patch).unwrap()).await.unwrap();
        f.settle().await;
    };
    update(&mut f, patch).await;
    assert!(super::list(&f.r.board, &f.r.project.id).unwrap().is_empty());
    update(&mut f, json!({"use_workflows": true})).await;
    let [w] = &super::list(&f.r.board, &f.r.project.id).unwrap()[..] else { panic!("one workflow") };
    let ids: Vec<&str> = w.graph.nodes.iter().map(WorkflowNode::id).collect();
    assert_eq!((w.name.as_str(), ids), ("Review and summarise", vec!["start", "changed", "reviewer1", "reviewer2", "fix", "summary"]));
    let WorkflowNode::Agent { name, model, effort, .. } = &w.graph.nodes[3] else { panic!("a reviewer") };
    assert_eq!((name.as_str(), model, effort), ("Reviewer 2", &None, &None));
    assert!(w.graph.nodes[5].joins_all() && w.graph.nodes[5].name() == "Short");
    // It isn't made again.
    update(&mut f, json!({"use_workflows": false})).await;
    update(&mut f, json!({"use_workflows": true})).await;
    assert_eq!(super::list(&f.r.board, &f.r.project.id).unwrap().len(), 1);
}
