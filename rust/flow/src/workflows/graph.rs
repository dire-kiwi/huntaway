//! What a workflow's graph says and how a run goes through it (apps/server/src/workflows/graph.ts): pure functions over
//! a graph and a run's state, with no clock, no database and no git. The engine reads what they need, calls them, and
//! writes what they return. A run's state here is a value: [`plan`] and [`settle`] return the next one.

use std::collections::HashSet;

use huntaway_prompts::js::trim as js_trim;
use huntaway_prompts::texts::workflow::{numbered, workflow_done};
use huntaway_protocol::contracts::{
    AgentNode, ColumnNode, SplitNode, Status, Task, TaskType, WorkflowEdge, WorkflowGraph,
    WorkflowJoin, WorkflowNode, WorkflowNodeRun, WorkflowNodeState, WorkflowOutput, WorkflowRun,
    WorkflowRunSource, WorkflowRunState,
};
use huntaway_protocol::domain::thread_kind::{ThreadKind, ThreadKindFields, thread_kind_of};
use huntaway_protocol::domain::workflow::{
    is_data_node, workflow_ports, workflow_waits, workflow_wire,
};
use indexmap::IndexMap;

/// Most nodes a workflow can have, and agent steps among them.
pub const MAX_NODES: usize = 80;
pub const MAX_AGENTS: usize = 8;
/// Most rounds a send (or an edge into In progress) can be given.
pub const MAX_ROUNDS: i64 = 20;
pub const MAX_TEXT: usize = 20_000;
/// How many finished runs a workflow keeps on each task.
pub const KEPT_RUNS: i64 = 20;
/// The task type of a workflow's agent thread.
pub const WORKFLOW: &str = "workflow";

/// A workflow's run as the engine keeps it: the wire's `WorkflowRun` with `task_run`, and without the workflow's name.
#[derive(Debug, Clone, PartialEq)]
pub struct RunState {
    pub id: String,
    pub workflow_id: String,
    pub task_id: String,
    pub source: WorkflowRunSource,
    pub state: WorkflowRunState,
    pub head: Option<String>,
    /// The task's latest agent run when it started (or when its waiting column's work was done).
    pub task_run: Option<String>,
    pub graph: WorkflowGraph,
    pub nodes: IndexMap<String, WorkflowNodeRun>,
    pub rounds: IndexMap<String, i64>,
    pub detail: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    pub finished_at: Option<String>,
}

impl RunState {
    /// The run as the wire has it, with its workflow's name (None once deleted).
    pub fn to_wire(&self, name: Option<String>) -> WorkflowRun {
        WorkflowRun {
            id: self.id.clone(),
            workflow_id: self.workflow_id.clone(),
            workflow_name: name,
            task_id: self.task_id.clone(),
            source: self.source,
            state: self.state,
            head: self.head.clone(),
            graph: self.graph.clone(),
            nodes: self.nodes.clone(),
            rounds: self.rounds.clone(),
            detail: self.detail.clone(),
            created_at: self.created_at.clone(),
            updated_at: self.updated_at.clone(),
            finished_at: self.finished_at.clone(),
        }
    }
}

pub fn is_data(n: &WorkflowNode) -> bool {
    is_data_node(n)
}

pub fn ports(n: &WorkflowNode) -> &'static [&'static str] {
    workflow_ports(n)
}

pub fn wire<'a>(g: &'a WorkflowGraph, id: &str, input: &str) -> Option<&'a WorkflowEdge> {
    workflow_wire(&g.edges, id, input)
}

/// Whether the task's agent works in column node `n`'s column, so that its `done` waits for that work.
pub fn agent_works(n: &WorkflowNode, g: &WorkflowGraph) -> bool {
    workflow_waits(n, &g.edges)
}

/// [`agent_works`] of a column node.
pub fn column_works(n: &ColumnNode, g: &WorkflowGraph) -> bool {
    agent_works(&WorkflowNode::Column(n.clone()), g)
}

/// The graph's edges that a run goes along, without its data wires.
pub fn flow_edges(g: &WorkflowGraph) -> Vec<&WorkflowEdge> {
    g.edges.iter().filter(|e| e.input.is_none()).collect()
}

pub fn graph_node<'a>(g: &'a WorkflowGraph, id: &str) -> Option<&'a WorkflowNode> {
    g.nodes.iter().find(|n| n.id() == id)
}

pub fn trigger_node(g: &WorkflowGraph) -> Option<&WorkflowNode> {
    g.nodes
        .iter()
        .find(|n| matches!(n, WorkflowNode::Trigger(_)))
}

/// The graph's node for column `status`: a graph has one for each column at most.
pub fn column_node(g: &WorkflowGraph, status: Status) -> Option<&ColumnNode> {
    g.nodes.iter().find_map(|n| match n {
        WorkflowNode::Column(c) if c.status == status => Some(c),
        _ => None,
    })
}

fn is_column(g: &WorkflowGraph, id: &str) -> bool {
    matches!(graph_node(g, id), Some(WorkflowNode::Column(_)))
}

/// An A/B test's path's name, as the board shows it: `A` for port `a`.
pub fn path_name(port: &str) -> String {
    port.to_uppercase()
}

/// A column's name on the board.
pub fn status_label(status: Status) -> &'static str {
    match status {
        Status::Backlog => "Backlog",
        Status::Todo => "To do",
        Status::InProgress => "In progress",
        Status::NeedsAttention => "Needs attention",
        Status::InReview => "In review",
        Status::ReadyForMerge => "Ready for merge",
        Status::Done => "Done",
    }
}

/// How a node reads in events: an agent step's name, or its kind.
pub fn node_name(n: &WorkflowNode) -> String {
    match n {
        WorkflowNode::Agent(a) => a.name.clone(),
        WorkflowNode::Trigger(_) => "Trigger".into(),
        WorkflowNode::Condition(_) => "Condition".into(),
        WorkflowNode::SendToTask(_) => "Send to the task's agent".into(),
        WorkflowNode::OpenPr(_) => "Open a pull request".into(),
        WorkflowNode::Split(_) => "A/B test".into(),
        WorkflowNode::Column(c) => status_label(c.status).into(),
        other => other.kind().into(),
    }
}

/// What the board does once column node `id`'s work is done, as its prompt tells the agent: the steps after its `done`
/// up to the columns they move the task to, when they go well.
pub fn after_done(g: &WorkflowGraph, id: &str) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    let mut seen: HashSet<String> = HashSet::from([id.to_owned()]);
    let edges = flow_edges(g);
    let mut next: Vec<String> = edges
        .iter()
        .filter(|e| e.from == id && e.port == "done")
        .map(|e| e.to.clone())
        .collect();
    while !next.is_empty() {
        let mut later = vec![];
        for to in &next {
            if !seen.insert(to.clone()) {
                continue;
            }
            let Some(n) = graph_node(g, to) else { continue };
            match n {
                WorkflowNode::Column(c) => {
                    out.push(format!("moves the task to {}", status_label(c.status)));
                    continue;
                }
                WorkflowNode::OpenPr(_) => out.push(
                    "pushes your branch and opens its pull request (so don't open one yourself)"
                        .into(),
                ),
                WorkflowNode::Agent(a) => out.push(if a.output == WorkflowOutput::Verdict {
                    format!("has \"{}\" review your work", a.name)
                } else {
                    format!("has \"{}\" read your work", a.name)
                }),
                WorkflowNode::SendToTask(_) => out.push("sends you what it found to fix".into()),
                _ => {}
            }
            later.extend(
                edges
                    .iter()
                    .filter(|e| e.from == *to && e.port != "failed" && e.port != "exhausted")
                    .map(|e| e.to.clone()),
            );
        }
        next = later;
    }
    let mut unique = vec![];
    for x in out {
        if !unique.contains(&x) {
            unique.push(x);
        }
    }
    unique
}

/// The Ready for merge node and the steps after its done, up to the columns they move the task to, but none that a run
/// from another column or the start also reaches: what can move a task to Done.
pub fn after_merge(g: &WorkflowGraph) -> HashSet<String> {
    let Some(merge) = column_node(g, Status::ReadyForMerge) else {
        return HashSet::new();
    };
    let edges = flow_edges(g);
    let reach = |from: &str, first: &dyn Fn(&WorkflowEdge) -> bool| -> HashSet<String> {
        let mut out = HashSet::new();
        let mut next = vec![from.to_owned()];
        while !next.is_empty() {
            let mut later = vec![];
            for id in &next {
                if !out.insert(id.clone()) {
                    continue;
                }
                for e in &edges {
                    if e.from == *id && (id != from || first(e)) && !is_column(g, &e.to) {
                        later.push(e.to.clone());
                    }
                }
            }
            next = later;
        }
        out
    };
    let mut merged = reach(&merge.id, &|e| e.port == "done");
    for n in &g.nodes {
        if n.id() == merge.id || !matches!(n, WorkflowNode::Column(_) | WorkflowNode::Trigger(_)) {
            continue;
        }
        for id in reach(n.id(), &|_| true) {
            if id != merge.id {
                merged.remove(&id);
            }
        }
    }
    merged
}

/// Whether the board opens the pull request once column node `id`'s work is done (before it moves the task on).
pub fn opens_pr(g: &WorkflowGraph, id: &str) -> bool {
    let mut seen: HashSet<String> = HashSet::from([id.to_owned()]);
    let edges = flow_edges(g);
    let mut stack: Vec<String> = edges
        .iter()
        .filter(|e| e.from == id && e.port == "done")
        .map(|e| e.to.clone())
        .collect();
    while let Some(to) = stack.pop() {
        if !seen.insert(to.clone()) {
            continue;
        }
        match graph_node(g, &to) {
            None | Some(WorkflowNode::Column(_)) => continue,
            Some(WorkflowNode::OpenPr(_)) => return true,
            _ => {}
        }
        stack.extend(edges.iter().filter(|e| e.from == to).map(|e| e.to.clone()));
    }
    false
}

/// The agent steps with a path to node `id`, in the graph's order: whose output it's given.
pub fn upstream<'a>(g: &'a WorkflowGraph, id: &str) -> Vec<&'a AgentNode> {
    let mut seen: HashSet<String> = HashSet::new();
    let mut stack = vec![id.to_owned()];
    let edges = flow_edges(g);
    while let Some(to) = stack.pop() {
        for e in &edges {
            if e.to != to || seen.contains(&e.from) {
                continue;
            }
            seen.insert(e.from.clone());
            stack.push(e.from.clone());
        }
    }
    g.nodes
        .iter()
        .filter_map(|n| match n {
            WorkflowNode::Agent(a) if a.id != id && seen.contains(&a.id) => Some(a),
            _ => None,
        })
        .collect()
}

/// What the agent is told once column node `n`'s work is done, after its prompt.
pub fn done_note(g: &WorkflowGraph, n: &ColumnNode) -> String {
    workflow_done(
        &after_done(g, &n.id),
        n.done_when == Some(huntaway_protocol::contracts::WorkflowDoneWhen::Finish),
    )
}

/// How the merging agent says it's merged, when a path from Ready for merge's done reaches Done; None otherwise.
pub fn merge_finish_then(g: &WorkflowGraph, n: &ColumnNode) -> Option<Vec<String>> {
    let then = after_done(g, &n.id);
    let done = format!("moves the task to {}", status_label(Status::Done));
    then.contains(&done).then_some(then)
}

/// Whether a task gets In progress's prompt: only its code tasks do.
pub fn takes_start_prompt(task: &Task) -> bool {
    matches!(
        thread_kind_of(&ThreadKindFields::from(task)),
        ThreadKind::Code { .. }
    )
}

/// Whether the agent was asked to say its work in column `node` is done with `finish_work`.
pub fn asks_finish(node: &ColumnNode, takes_start: bool) -> bool {
    node.done_when == Some(huntaway_protocol::contracts::WorkflowDoneWhen::Finish)
        && (node.status != Status::InProgress || takes_start)
}

/// Why a task whose agent ended its turn without saying its work was done needs attention.
pub fn unfinished_reason(status: Status) -> String {
    format!(
        "The agent ended its turn without saying its work in {} is done (with finish_work)",
        status_label(status)
    )
}

// ---------- a run's state ----------

fn pending() -> WorkflowNodeRun {
    node_run(WorkflowNodeState::Pending)
}

/// A node's part with only its state.
pub fn node_run(state: WorkflowNodeState) -> WorkflowNodeRun {
    WorkflowNodeRun {
        state,
        port: None,
        thread_id: None,
        label: None,
        text: None,
        verdict: None,
        issues: None,
        after_run: None,
        start: None,
        started_at: None,
        finished_at: None,
    }
}

/// Node `id`'s part of the run (pending if it has none yet).
pub fn run_node(nodes: &IndexMap<String, WorkflowNodeRun>, id: &str) -> WorkflowNodeRun {
    nodes.get(id).cloned().unwrap_or_else(pending)
}

pub fn settled(r: &WorkflowNodeRun) -> bool {
    !matches!(
        r.state,
        WorkflowNodeState::Pending | WorkflowNodeState::Running
    )
}

/// The nodes with node `id`'s part replaced by what `f` makes of it (a new key goes last, as a spread's does).
pub fn with_node(
    nodes: &mut IndexMap<String, WorkflowNodeRun>,
    id: &str,
    f: impl FnOnce(WorkflowNodeRun) -> WorkflowNodeRun,
) {
    let next = f(run_node(nodes, id));
    nodes.insert(id.to_owned(), next);
}

/// The node a run started at.
pub fn start_node<'a>(
    nodes: &IndexMap<String, WorkflowNodeRun>,
    g: &'a WorkflowGraph,
) -> Option<&'a WorkflowNode> {
    let id = nodes.iter().find(|(_, r)| r.start == Some(true))?.0;
    graph_node(g, id)
}

/// The column node a run waits at for the task's agent's work there.
pub fn waiting_column(run: &RunState) -> Option<&ColumnNode> {
    run.graph.nodes.iter().find_map(|n| match n {
        WorkflowNode::Column(c) => run
            .nodes
            .get(&c.id)
            .filter(|r| r.start == Some(true) && r.state == WorkflowNodeState::Running)
            .map(|_| c),
        _ => None,
    })
}

/// [`waiting_column`] of a run that's going (as `workflowWaitingAt`).
pub fn waiting_at(run: &RunState) -> Option<&ColumnNode> {
    if run.state != WorkflowRunState::Running {
        return None;
    }
    waiting_column(run)
}

/// Marks the nodes whose inputs have all settled as running (to run now) or skipped, until none are left to decide.
/// Returns the nodes to run.
pub fn plan(
    nodes: &mut IndexMap<String, WorkflowNodeRun>,
    g: &WorkflowGraph,
    at: &str,
) -> Vec<String> {
    let edges = flow_edges(g);
    loop {
        let mut ready = vec![];
        let mut changed = false;
        for n in &g.nodes {
            if is_data(n) || run_node(nodes, n.id()).state != WorkflowNodeState::Pending {
                continue;
            }
            let incoming: Vec<&&WorkflowEdge> = edges.iter().filter(|e| e.to == n.id()).collect();
            // A column's `done` comes only where the run starts (waiting there until it does): others end their paths.
            let from_settled = |from: &str| {
                if is_column(g, from) {
                    run_node(nodes, from).state != WorkflowNodeState::Running
                } else {
                    settled(&run_node(nodes, from))
                }
            };
            if !incoming.iter().all(|e| from_settled(&e.from)) {
                continue;
            }
            let taken = incoming
                .iter()
                .filter(|e| {
                    let from = run_node(nodes, &e.from);
                    from.state != WorkflowNodeState::Skipped
                        && from.port.as_deref() == Some(e.port.as_str())
                })
                .count();
            let join = match n {
                WorkflowNode::Trigger(x) => x.join,
                WorkflowNode::Column(x) => x.join,
                WorkflowNode::Condition(x) => x.join,
                WorkflowNode::Agent(x) => x.join,
                WorkflowNode::Split(x) => x.join,
                WorkflowNode::SendToTask(x) => x.join,
                WorkflowNode::OpenPr(x) => x.join,
                _ => None,
            };
            let go = taken > 0
                && (join.unwrap_or(WorkflowJoin::Any) == WorkflowJoin::Any
                    || taken == incoming.len());
            let id = n.id().to_owned();
            with_node(nodes, &id, |mut r| {
                if go {
                    r.state = WorkflowNodeState::Running;
                    r.started_at = Some(at.to_owned());
                } else {
                    r.state = WorkflowNodeState::Skipped;
                }
                r
            });
            if go {
                ready.push(id);
            }
            changed = true;
        }
        if !ready.is_empty() || !changed {
            return ready;
        }
    }
}

/// The nodes a run can reach from where it starts: along its flow edges, up to the columns it moves the task to.
pub fn reachable(nodes: &IndexMap<String, WorkflowNodeRun>, g: &WorkflowGraph) -> HashSet<String> {
    let mut seen = HashSet::new();
    let Some(from) = start_node(nodes, g) else {
        return seen;
    };
    let from = from.id().to_owned();
    let edges = flow_edges(g);
    let mut stack = vec![from.clone()];
    while let Some(id) = stack.pop() {
        if !seen.insert(id.clone()) {
            continue;
        }
        if id != from && is_column(g, &id) {
            continue;
        }
        for e in &edges {
            if e.from == id {
                stack.push(e.to.clone());
            }
        }
    }
    seen
}

/// Ends the run once no node is left to run, or None while one is: its sends (and In progress) that it could have
/// reached but skipped give their rounds back.
pub fn settle(run: &RunState, at: &str) -> Option<RunState> {
    if run.state != WorkflowRunState::Running
        || run
            .graph
            .nodes
            .iter()
            .any(|n| !is_data(n) && !settled(&run_node(&run.nodes, n.id())))
    {
        return None;
    }
    let reach = reachable(&run.nodes, &run.graph);
    let mut rounds = run.rounds.clone();
    for n in &run.graph.nodes {
        let counts = match n {
            WorkflowNode::SendToTask(_) => true,
            WorkflowNode::Column(c) => c.status == Status::InProgress,
            _ => false,
        };
        if counts
            && run_node(&run.nodes, n.id()).state == WorkflowNodeState::Skipped
            && reach.contains(n.id())
        {
            rounds.shift_remove(n.id());
        }
    }
    Some(RunState {
        rounds,
        state: WorkflowRunState::Done,
        finished_at: Some(at.to_owned()),
        updated_at: at.to_owned(),
        ..run.clone()
    })
}

/// Marks a run's nodes still to run as skipped and those running as stopped, saying `why`. Returns the threads to stop.
pub fn end_nodes(
    nodes: &mut IndexMap<String, WorkflowNodeRun>,
    g: &WorkflowGraph,
    why: &str,
    at: &str,
) -> Vec<String> {
    let mut threads = vec![];
    for n in &g.nodes {
        if is_data(n) {
            continue;
        }
        let r = run_node(nodes, n.id());
        match r.state {
            WorkflowNodeState::Pending => with_node(nodes, n.id(), |mut x| {
                x.state = WorkflowNodeState::Skipped;
                x
            }),
            WorkflowNodeState::Running => {
                with_node(nodes, n.id(), |mut x| {
                    x.port = None;
                    x.state = WorkflowNodeState::Stopped;
                    x.text = Some(why.to_owned());
                    x.finished_at = Some(at.to_owned());
                    x
                });
                if let Some(t) = r.thread_id {
                    threads.push(t);
                }
            }
            _ => {}
        }
    }
    threads
}

/// The nodes of a run that failed, as events list them: "<name>: <why>".
pub fn failed_steps(run: &RunState) -> Vec<String> {
    run.graph
        .nodes
        .iter()
        .filter(|n| run_node(&run.nodes, n.id()).state == WorkflowNodeState::Failed)
        .map(|n| {
            format!(
                "{}: {}",
                node_name(n),
                run_node(&run.nodes, n.id()).text.unwrap_or_default()
            )
        })
        .collect()
}

fn first_line(s: &str) -> &str {
    s.split('\n').next().unwrap_or("")
}

fn first_failed(run: &RunState) -> Option<&WorkflowNode> {
    run.graph
        .nodes
        .iter()
        .find(|n| run_node(&run.nodes, n.id()).state == WorkflowNodeState::Failed)
}

/// Why a run its task's agent finishing started leaves the task in Needs attention once it ended without moving it.
/// None: it goes to In review.
pub fn release_reason(run: &RunState, name: &str, why: Option<&str>) -> Option<String> {
    if let Some(why) = why {
        return Some(format!("The workflow \"{name}\" {why}"));
    }
    if run.state == WorkflowRunState::Stopped {
        return Some(format!(
            "The workflow \"{name}\" was stopped before it moved the task{}",
            run.detail
                .as_ref()
                .map(|d| format!(": {d}"))
                .unwrap_or_default()
        ));
    }
    first_failed(run).map(|f| {
        format!(
            "The workflow \"{name}\" failed at {}: {}",
            node_name(f),
            first_line(&run_node(&run.nodes, f.id()).text.unwrap_or_default())
        )
    })
}

/// Why a run that was to move a merged task to Done left it in Ready for merge.
pub fn merge_left_reason(run: &RunState, name: &str, why: Option<&str>) -> String {
    if let Some(why) = why {
        return format!("The workflow \"{name}\" {why}");
    }
    if run.state == WorkflowRunState::Stopped {
        return format!(
            "The workflow \"{name}\" was stopped before it moved the merged task to Done"
        );
    }
    match first_failed(run) {
        Some(f) => format!(
            "The workflow \"{name}\" failed at {} after the merge: {}",
            node_name(f),
            first_line(&run_node(&run.nodes, f.id()).text.unwrap_or_default())
        ),
        None => format!("The workflow \"{name}\" ended without moving the merged task to Done"),
    }
}

/// Why a task the workflow moved to Needs attention is there.
pub fn moved_reason(run: &RunState, name: &str) -> String {
    match failed_steps(run).first() {
        Some(f) => format!("The workflow \"{name}\" failed at {}", first_line(f)),
        None => format!("The workflow \"{name}\" moved it here"),
    }
}

/// The issues the run's verdict steps found, each with its step's name when there are several.
pub fn run_issues(nodes: &IndexMap<String, WorkflowNodeRun>, g: &WorkflowGraph) -> Vec<String> {
    let mut steps: Vec<(&str, &WorkflowNodeRun)> = vec![];
    for n in &g.nodes {
        let WorkflowNode::Agent(a) = n else { continue };
        if a.output != WorkflowOutput::Verdict {
            continue;
        }
        if let Some(r) = nodes.get(&a.id)
            && r.port.as_deref() == Some("issues")
        {
            steps.push((&a.name, r));
        }
    }
    let several = steps.len() > 1;
    steps
        .iter()
        .flat_map(|(name, r)| {
            r.issues
                .clone()
                .unwrap_or_default()
                .into_iter()
                .map(move |i| if several { format!("({name}) {i}") } else { i })
        })
        .collect()
}

/// Why a send with no rounds left gave up.
pub fn exhausted_reason(workflow: &str, issues: usize, used: i64) -> String {
    let sn = if issues == 1 { "" } else { "s" };
    if issues == 0 {
        return format!("The workflow \"{workflow}\" is out of rounds");
    }
    match used {
        0 => format!("The workflow \"{workflow}\" found {issues} serious issue{sn}"),
        1 => format!(
            "The workflow \"{workflow}\" found {issues} serious issue{sn} after a round of fixes"
        ),
        _ => format!(
            "The workflow \"{workflow}\" found {issues} serious issue{sn} after {used} rounds of fixes"
        ),
    }
}

/// Why an edge into In progress with no rounds left leaves the task in Needs attention.
pub fn out_of_rounds_reason(workflow: &str, issues: usize, used: i64) -> String {
    let times = if used == 1 {
        "once".to_owned()
    } else {
        format!("{used} times")
    };
    if issues == 0 {
        format!(
            "The workflow \"{workflow}\" gave the agent its work {times} in a row, as many as it can"
        )
    } else {
        format!(
            "The workflow \"{workflow}\" found {issues} serious issue{} after {} of fixes",
            if issues == 1 { "" } else { "s" },
            if used == 1 {
                "a round".to_owned()
            } else {
                format!("{used} rounds")
            }
        )
    }
}

/// An A/B test's pick.
#[derive(Debug, Clone, PartialEq)]
pub struct Picked {
    pub port: String,
    pub share: i64,
    pub kept: bool,
}

/// JavaScript's `Math.round`: halves up.
fn js_round(x: f64) -> i64 {
    (x + 0.5).floor() as i64
}

/// An A/B test's path: the one the task kept (unless it picks again each run, or that path weighs nothing now), or else
/// one at random (`x` in [0, 1)), each as likely as its weight says. None when no path weighs anything.
pub fn pick_path(node: &SplitNode, kept: Option<&str>, x: f64) -> Option<Picked> {
    let paths = workflow_ports(&WorkflowNode::Split(node.clone()));
    let weight = |p: &str| {
        paths
            .iter()
            .position(|q| *q == p)
            .and_then(|i| node.weights.get(i).copied())
            .unwrap_or(0.0)
    };
    if node.each_run != Some(true)
        && let Some(k) = kept
        && weight(k) > 0.0
    {
        return Some(Picked {
            port: k.to_owned(),
            share: 0,
            kept: true,
        });
    }
    let total: f64 = paths.iter().map(|p| weight(p)).sum();
    if total.partial_cmp(&0.0) != Some(std::cmp::Ordering::Greater) {
        return None;
    }
    let mut left = x * total;
    let mut port = paths
        .iter()
        .rev()
        .find(|p| weight(p) > 0.0)
        .copied()
        .unwrap_or("a");
    for p in paths {
        if weight(p) <= 0.0 {
            continue;
        }
        if left < weight(p) {
            port = p;
            break;
        }
        left -= weight(p);
    }
    Some(Picked {
        port: port.to_owned(),
        share: js_round(weight(port) / total * 100.0),
        kept: false,
    })
}

// ---------- values ----------

/// What a condition or switch checks without git: has the task a pull request, or a type or label.
pub fn plain_check(task: &Task, check: &str, value: Option<&str>) -> bool {
    match check {
        "has_pr" => !js_trim(task.pr_url.as_deref().unwrap_or("")).is_empty(),
        "task_type" => task.task_type.map(type_text).unwrap_or("code") == value.unwrap_or("code"),
        "label" => value.is_some_and(|v| task.labels.iter().any(|l| l.as_str() == v)),
        _ => false,
    }
}

fn type_text(t: TaskType) -> &'static str {
    t.as_str()
}

/// The project's start, review and merge prompts (or the board's).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ProjectPrompts {
    pub start: String,
    pub review: String,
    pub merge: String,
}

/// Where values are read from: the graph, its workflow's name, the task, the run, and what's read beside them.
#[derive(Debug, Clone)]
pub struct ValueSource {
    pub graph: WorkflowGraph,
    pub workflow: String,
    pub task: Task,
    pub key: String,
    /// None before a run (a start prompt, say).
    pub run: Option<RunState>,
    /// The workflow's latest earlier runs on the task, newest first.
    pub earlier: Vec<RunState>,
    pub project_prompts: ProjectPrompts,
}

/// `text` with its `{{…}}` filled in: `vars` first, then the task's, the run's and its steps'. Unknown names stay.
pub fn render(text: &str, src: &ValueSource, vars: &IndexMap<String, String>) -> String {
    let task = &src.task;
    let run = src.run.as_ref();
    let mut out = String::new();
    let mut rest = text;
    while let Some(i) = rest.find("{{") {
        out.push_str(&rest[..i]);
        let after = &rest[i + 2..];
        let Some(j) = after.find("}}") else {
            out.push_str(&rest[i..]);
            return out;
        };
        let name = js_trim(&after[..j]);
        let mut value: Option<String> = vars.get(name).cloned();
        if value.is_none() {
            value = match name {
                "task.key" => Some(src.key.clone()),
                "task.title" => Some(task.title.clone()),
                "task.description" => Some(task.description.clone()),
                "branch" => Some(task.branch.clone().unwrap_or_default()),
                "commit" => Some(run.and_then(|r| r.head.clone()).unwrap_or_default()),
                "workflow" => Some(src.workflow.clone()),
                "issues" => Some(match run {
                    Some(r) => numbered(&run_issues(&r.nodes, &r.graph)),
                    None => String::new(),
                }),
                _ => {
                    let dot = name.find('.');
                    let id = match dot {
                        Some(d) => &name[..d],
                        // `slice(0, -1)`: all but the last character.
                        None => {
                            let n = name.chars().count();
                            let cut: usize = name
                                .char_indices()
                                .nth(n.saturating_sub(1))
                                .map(|(b, _)| b)
                                .unwrap_or(0);
                            &name[..cut]
                        }
                    };
                    let r = dot.and_then(|_| run.and_then(|r| r.nodes.get(id)));
                    match (r, dot) {
                        (Some(r), Some(d)) => match &name[d + 1..] {
                            "text" => Some(r.text.clone().unwrap_or_default()),
                            "issues" => Some(numbered(&r.issues.clone().unwrap_or_default())),
                            "verdict" => {
                                Some(r.verdict.map(|v| v.as_str().to_owned()).unwrap_or_default())
                            }
                            "path"
                                if run.is_some_and(|run| {
                                    matches!(
                                        graph_node(&run.graph, id),
                                        Some(WorkflowNode::Split(_))
                                    )
                                }) =>
                            {
                                Some(
                                    r.port
                                        .as_ref()
                                        .map(|p| p.to_uppercase())
                                        .unwrap_or_default(),
                                )
                            }
                            _ => None,
                        },
                        _ => None,
                    }
                }
            };
        }
        match value {
            Some(v) => out.push_str(&v),
            None => out.push_str(&rest[i..i + 2 + j + 2]),
        }
        rest = &after[j + 2..];
    }
    out.push_str(rest);
    out
}

/// What step `id` did: in the run, or else in the workflow's latest earlier run on the task that it finished in.
pub fn step_output(src: &ValueSource, id: &str) -> Option<WorkflowNodeRun> {
    if let Some(now) = src.run.as_ref().and_then(|r| r.nodes.get(id))
        && now.state == WorkflowNodeState::Done
    {
        return Some(now.clone());
    }
    src.earlier.iter().find_map(|r| {
        r.nodes
            .get(id)
            .filter(|n| n.state == WorkflowNodeState::Done)
            .cloned()
    })
}

/// What node `node`'s input `input` reads: the value wired into it, or else its own text `own`, its templates filled in.
pub fn input_value(src: &ValueSource, node: &str, input: &str, own: &str) -> String {
    match wire(&src.graph, node, input) {
        None => render(own, src, &IndexMap::new()),
        Some(e) => output_value(src, &e.from, &e.port, 0),
    }
}

fn template_names(t: &str) -> Vec<String> {
    huntaway_protocol::domain::workflow::template_inputs(t)
        .into_iter()
        .map(str::to_owned)
        .collect()
}

fn join_inputs(count: i64) -> Vec<String> {
    (0..count.clamp(1, 8))
        .map(|i| format!("in{}", i + 1))
        .collect()
}

/// Node `id`'s value `port`, read now.
pub fn output_value(src: &ValueSource, id: &str, port: &str, depth: usize) -> String {
    let Some(n) = graph_node(&src.graph, id) else {
        return String::new();
    };
    if depth > 40 {
        return String::new();
    }
    let input = |name: &str| -> String {
        match wire(&src.graph, id, name) {
            Some(e) => output_value(src, &e.from, &e.port, depth + 1),
            None => String::new(),
        }
    };
    let task = &src.task;
    match n {
        WorkflowNode::Agent(_) => {
            let Some(r) = step_output(src, id) else {
                return String::new();
            };
            match port {
                "issues" => numbered(&r.issues.unwrap_or_default()),
                "verdict" => r.verdict.map(|v| v.as_str().to_owned()).unwrap_or_default(),
                _ => r.text.unwrap_or_default(),
            }
        }
        WorkflowNode::OpenPr(_) => step_output(src, id)
            .and_then(|r| r.text)
            .or_else(|| task.pr_url.clone())
            .unwrap_or_default(),
        WorkflowNode::Split(_) => step_output(src, id)
            .and_then(|r| r.text)
            .unwrap_or_default(),
        WorkflowNode::Column(c) => done_note(&src.graph, c),
        WorkflowNode::Text(t) => render(&t.text, src, &IndexMap::new()),
        WorkflowNode::Task(_) => match port {
            "title" => task.title.clone(),
            "description" => task.description.clone(),
            "key" => src.key.clone(),
            "branch" => task.branch.clone().unwrap_or_default(),
            "commit" => src
                .run
                .as_ref()
                .and_then(|r| r.head.clone())
                .unwrap_or_default(),
            "pr" => task.pr_url.clone().unwrap_or_default(),
            "labels" => task
                .labels
                .iter()
                .map(|l| l.as_str())
                .collect::<Vec<_>>()
                .join(", "),
            _ => String::new(),
        },
        WorkflowNode::ProjectPrompt(p) => match p.which.as_str() {
            "start" => src.project_prompts.start.clone(),
            "review" => src.project_prompts.review.clone(),
            _ => src.project_prompts.merge.clone(),
        },
        WorkflowNode::Compose(c) => {
            let mut vars = IndexMap::new();
            for name in template_names(&c.template) {
                if wire(&src.graph, id, &name).is_some() {
                    let v = input(&name);
                    vars.insert(name, v);
                }
            }
            render(&c.template, src, &vars)
        }
        WorkflowNode::Join(j) => join_inputs(j.count)
            .iter()
            .map(|i| js_trim(&input(i)).to_owned())
            .filter(|t| !t.is_empty())
            .collect::<Vec<_>>()
            .join(&j.separator.replace("\\n", "\n")),
        WorkflowNode::Switch(s) => {
            input(if plain_check(task, s.check.as_str(), s.value.as_deref()) {
                "yes"
            } else {
                "no"
            })
        }
        WorkflowNode::Trigger(_) | WorkflowNode::Condition(_) | WorkflowNode::SendToTask(_) => {
            String::new()
        }
    }
}

/// Column node `n`'s prompt (wired, or its own; `fallback` if that's empty), with what to do when its work is done,
/// unless its `next` is wired somewhere to say so.
pub fn column_text(src: &ValueSource, n: &ColumnNode, fallback: &str) -> String {
    let given = input_value(src, &n.id, "prompt", &n.prompt);
    let own = match js_trim(&given) {
        "" => fallback.to_owned(),
        t => t.to_owned(),
    };
    let placed = src
        .graph
        .edges
        .iter()
        .any(|e| e.input.is_some() && e.from == n.id && e.port == "next");
    let note = if placed {
        String::new()
    } else {
        done_note(&src.graph, n)
    };
    if !note.is_empty() && !own.is_empty() {
        format!("{own}\n\n{note}")
    } else if !note.is_empty() {
        note
    } else {
        own
    }
}

/// `text`, ending with `note` unless it says so already.
pub fn with_note(text: &str, note: &str) -> String {
    if !note.is_empty() && !text.contains(note) {
        format!("{text}\n\n{note}")
    } else {
        text.to_owned()
    }
}

/// The latest of the runs (newest first) in which node `id` ran (not pending nor skipped).
pub fn last_ran<'a>(runs: &'a [RunState], id: &str) -> Option<&'a RunState> {
    runs.iter().find(|r| {
        r.nodes.get(id).is_some_and(|n| {
            !matches!(
                n.state,
                WorkflowNodeState::Pending | WorkflowNodeState::Skipped
            )
        })
    })
}

/// The path A/B test `id` took in the latest of the earlier runs that reached it, if it was the same node then.
pub fn kept_path(runs: &[RunState], id: &str) -> Option<String> {
    for r in runs {
        let Some(n) = r.nodes.get(id) else { continue };
        if n.state != WorkflowNodeState::Done || n.port.is_none() {
            continue;
        }
        return match graph_node(&r.graph, id) {
            Some(WorkflowNode::Split(_)) => n.port.clone(),
            _ => None,
        };
    }
    None
}

/// Whether `changed` holds: true for a manual run; else unless the last finished run that reached it has the same head
/// and agent run.
pub fn changed_since(run: &RunState, last: Option<&RunState>) -> bool {
    run.source == WorkflowRunSource::Manual
        || match last {
            None => true,
            Some(l) => l.head != run.head || l.task_run != run.task_run,
        }
}

/// A map's keys in the order JavaScript's `Object.fromEntries` of them sorted gives (`sorted` in WorkflowStore.ts):
/// array-index keys first, ascending, then the rest in string order.
pub fn js_sorted<V: Clone>(m: &IndexMap<String, V>) -> IndexMap<String, V> {
    let index = |k: &str| -> Option<u32> {
        if k == "0"
            || (!k.starts_with('0') && !k.is_empty() && k.bytes().all(|b| b.is_ascii_digit()))
        {
            k.parse::<u32>().ok().filter(|n| *n != u32::MAX)
        } else {
            None
        }
    };
    let mut keys: Vec<&String> = m.keys().collect();
    keys.sort_by(|a, b| match (index(a), index(b)) {
        (Some(x), Some(y)) => x.cmp(&y),
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => utf16_cmp(a, b),
    });
    keys.into_iter()
        .map(|k| (k.clone(), m[k].clone()))
        .collect()
}

/// JavaScript's string order (UTF-16 code units).
fn utf16_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    a.encode_utf16().cmp(b.encode_utf16())
}

#[cfg(test)]
#[path = "graph_tests.rs"]
mod tests;
