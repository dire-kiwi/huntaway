//! A run of a workflow over its graph: which nodes are next, when it is over, and what is said of it.

use std::collections::{BTreeMap, HashSet};
use std::ops::{Deref, DerefMut};

use crate::contract::types::*;
use crate::platform::text::plural;

/// A run as it is kept: the one clients see, and the task's own latest run when it started.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RunState {
    pub run: WorkflowRun,
    pub task_run: Option<String>,
}
impl Deref for RunState {
    type Target = WorkflowRun;
    fn deref(&self) -> &WorkflowRun {
        &self.run
    }
}
impl DerefMut for RunState {
    fn deref_mut(&mut self) -> &mut WorkflowRun {
        &mut self.run
    }
}

/// What came of a node.
#[derive(Clone, Debug, PartialEq)]
pub struct Done {
    pub state: WorkflowNodeRunState,
    pub port: Option<String>,
    pub text: Option<String>,
}
impl Done {
    pub fn port(port: &str) -> Self {
        Self { state: WorkflowNodeRunState::Done, port: Some(port.into()), text: None }
    }
    pub fn saying(port: &str, text: impl Into<String>) -> Self {
        Self { text: Some(text.into()), ..Self::port(port) }
    }
    pub fn failed(why: impl Into<String>) -> Self {
        Self { state: WorkflowNodeRunState::Failed, port: Some("failed".into()), text: Some(why.into()) }
    }
    /// Done, with no way on from it.
    pub fn end() -> Self {
        Self { state: WorkflowNodeRunState::Done, port: None, text: None }
    }
}

fn is_settled(state: WorkflowNodeRunState) -> bool {
    !matches!(state, WorkflowNodeRunState::Pending | WorkflowNodeRunState::Running)
}
fn first_line(s: &str) -> &str {
    s.split('\n').next().unwrap_or_default()
}

/// Which way an A/B test goes: the port, how likely it was in percent, and whether the task took it before. `x` is
/// from 0 up to 1.
pub fn pick_path(weights: &[f64], ports: &[&'static str], each_run: bool, kept: Option<&str>, x: f64) -> Option<(&'static str, i64, bool)> {
    let paths = || ports.iter().zip(weights).filter(|(_, w)| **w > 0.0);
    if !each_run && let Some((port, _)) = paths().find(|(p, _)| Some(**p) == kept) {
        return Some((port, 0, true));
    }
    let total: f64 = paths().map(|(_, w)| w).sum();
    let mut left = x * total;
    let mut picked = paths().next_back()?;
    for path in paths() {
        if left < *path.1 {
            picked = path;
            break;
        }
        left -= path.1;
    }
    #[allow(clippy::cast_possible_truncation)] // From 0 to 100.
    let share = (picked.1 / total * 100.0).round() as i64;
    Some((picked.0, share, false))
}

impl RunState {
    pub fn is_running(&self) -> bool {
        self.state == WorkflowRunState::Running
    }
    pub fn node_state(&self, id: &str) -> WorkflowNodeRunState {
        self.nodes.get(id).map(|n| n.state).unwrap_or_default()
    }
    pub fn runs(&self, id: &str) -> bool {
        self.is_running() && self.node_state(id) == WorkflowNodeRunState::Running
    }
    /// Whether it got to a node.
    pub fn reached(&self, id: &str) -> bool {
        self.nodes.get(id).is_some_and(|n| !matches!(n.state, WorkflowNodeRunState::Pending | WorkflowNodeRunState::Skipped))
    }
    pub fn node_mut(&mut self, id: &str) -> &mut WorkflowNodeRun {
        self.run.nodes.entry(id.to_owned()).or_default()
    }
    /// The nodes runs go into.
    pub fn steps(&self) -> impl Iterator<Item = &WorkflowNode> {
        self.graph.nodes.iter().filter(|n| !n.is_data())
    }

    pub fn start_node(&self) -> Option<&WorkflowNode> {
        let (id, _) = self.nodes.iter().find(|(_, n)| n.start == Some(true))?;
        self.graph.node(id)
    }
    pub fn started_at(&self, id: &str) -> bool {
        self.nodes.get(id).is_some_and(|n| n.start == Some(true))
    }
    /// The column whose work it waits for.
    pub fn waiting_column(&self) -> Option<&WorkflowNode> {
        self.graph.nodes.iter().find(|n| n.is_column() && self.started_at(n.id()) && self.node_state(n.id()) == WorkflowNodeRunState::Running)
    }

    /// Records what came of a node.
    pub fn record(&mut self, id: &str, done: Done, at: &str) {
        self.run.updated_at = at.to_owned();
        let node = self.node_mut(id);
        node.state = done.state;
        node.port = done.port;
        node.text = done.text.or(node.text.take());
        node.finished_at = Some(at.to_owned());
    }

    /// Starts the nodes whose turn it is, and skips those no path leads to any more: the ones started.
    pub fn plan(&mut self, at: &str) -> Vec<String> {
        use WorkflowNodeRunState as S;
        loop {
            let (mut ready, mut changed) = (vec![], false);
            for n in &self.run.graph.nodes {
                let nodes = &self.run.nodes;
                let state = |id: &str| nodes.get(id).map(|n| n.state).unwrap_or_default();
                if n.is_data() || state(n.id()) != S::Pending {
                    continue;
                }
                let incoming: Vec<&WorkflowEdge> = self.run.graph.flow().filter(|e| e.to == n.id()).collect();
                let over = |e: &&WorkflowEdge| match self.run.graph.node(&e.from) {
                    // A column that a run doesn't start at has no outcome in it.
                    Some(from) if from.is_column() => state(&e.from) != S::Running,
                    _ => is_settled(state(&e.from)),
                };
                if !incoming.iter().all(over) {
                    continue;
                }
                let took = |e: &&&WorkflowEdge| nodes.get(&e.from).is_some_and(|f| f.state != S::Skipped && f.port.as_ref() == Some(&e.port));
                let taken = incoming.iter().filter(took).count();
                let go = taken > 0 && (!n.joins_all() || taken == incoming.len());
                let own = self.run.nodes.entry(n.id().to_owned()).or_default();
                if go {
                    own.state = S::Running;
                    own.started_at = Some(at.to_owned());
                    ready.push(n.id().to_owned());
                } else {
                    own.state = S::Skipped;
                }
                changed = true;
            }
            if !ready.is_empty() || !changed {
                return ready;
            }
        }
    }

    /// The nodes a run from its start may reach.
    fn reachable(&self) -> HashSet<&str> {
        let mut seen = HashSet::new();
        let Some(from) = self.start_node() else { return seen };
        let mut stack = vec![from.id()];
        while let Some(id) = stack.pop() {
            if !seen.insert(id) || (id != from.id() && self.graph.node(id).is_some_and(WorkflowNode::is_column)) {
                continue;
            }
            stack.extend(self.graph.flow_from(id).map(|e| e.to.as_str()));
        }
        seen
    }
    /// Ends it when no node is left to run: whether it did. What it had the agent do is counted from the start again
    /// where it could have asked and didn't.
    pub fn settle(&mut self, at: &str) -> bool {
        if !self.is_running() || self.steps().any(|n| !is_settled(self.node_state(n.id()))) {
            return false;
        }
        let reach = self.reachable();
        let asks = |n: &&WorkflowNode| matches!(n, WorkflowNode::SendToTask { .. }) || n.column() == Some(Status::InProgress);
        let unasked = self.steps().filter(asks).map(WorkflowNode::id);
        let unasked: Vec<String> = unasked.filter(|id| self.node_state(id) == WorkflowNodeRunState::Skipped && reach.contains(id)).map(str::to_owned).collect();
        self.rounds.retain(|id, _| !unasked.contains(id));
        self.finish(WorkflowRunState::Done, at);
        true
    }
    pub fn finish(&mut self, state: WorkflowRunState, at: &str) {
        self.run.state = state;
        self.run.updated_at = at.to_owned();
        self.run.finished_at = Some(at.to_owned());
    }
    /// Stops what runs in it, and skips the rest: the threads whose agents are to be stopped.
    pub fn end_nodes(&mut self, why: &str, at: &str) -> Vec<String> {
        use WorkflowNodeRunState as S;
        let ids: Vec<String> = self.steps().map(|n| n.id().to_owned()).collect();
        let mut threads = vec![];
        for id in ids {
            let node = self.node_mut(&id);
            match node.state {
                S::Pending => node.state = S::Skipped,
                S::Running => {
                    node.state = S::Stopped;
                    node.port = None;
                    node.text = Some(why.to_owned());
                    node.finished_at = Some(at.to_owned());
                    threads.extend(node.thread_id.clone());
                }
                _ => {}
            }
        }
        threads
    }

    fn failures(&self) -> impl Iterator<Item = (&WorkflowNode, &str)> {
        let text = |n: &WorkflowNode| self.nodes.get(n.id()).and_then(|r| r.text.as_deref()).unwrap_or_default();
        self.graph.nodes.iter().filter(|n| self.node_state(n.id()) == WorkflowNodeRunState::Failed).map(move |n| (n, text(n)))
    }
    pub fn failed_steps(&self) -> Vec<String> {
        self.failures().map(|(n, text)| format!("{}: {text}", n.name())).collect()
    }
    /// Why its task needs the user, when it ended without moving it.
    pub fn release_reason(&self, name: &str, why: Option<&str>) -> Option<String> {
        if let Some(why) = why {
            return Some(format!("The workflow \"{name}\" {why}"));
        }
        if self.state == WorkflowRunState::Stopped {
            let detail = self.detail.as_ref().map(|d| format!(": {d}")).unwrap_or_default();
            return Some(format!("The workflow \"{name}\" was stopped before it moved the task{detail}"));
        }
        let (failed, text) = self.failures().next()?;
        Some(format!("The workflow \"{name}\" failed at {}: {}", failed.name(), first_line(text)))
    }
    /// The same after a merge.
    pub fn merge_left_reason(&self, name: &str, why: Option<&str>) -> String {
        if let Some(why) = why {
            return format!("The workflow \"{name}\" {why}");
        }
        if self.state == WorkflowRunState::Stopped {
            return format!("The workflow \"{name}\" was stopped before it moved the merged task to Done");
        }
        match self.failures().next() {
            Some((failed, text)) => format!("The workflow \"{name}\" failed at {} after the merge: {}", failed.name(), first_line(text)),
            None => format!("The workflow \"{name}\" ended without moving the merged task to Done"),
        }
    }
    pub fn moved_reason(&self, name: &str) -> String {
        match self.failed_steps().first() {
            Some(failed) => format!("The workflow \"{name}\" failed at {}", first_line(failed)),
            None => format!("The workflow \"{name}\" moved it here"),
        }
    }

    /// What its verdict steps found.
    pub fn issues(&self) -> Vec<String> {
        let found = |n: &'_ WorkflowNode| {
            let run = self.nodes.get(n.id()).filter(|r| n.gives_verdict() && r.port.as_deref() == Some("issues"))?;
            Some((n.name(), run.issues.clone().unwrap_or_default()))
        };
        let steps: Vec<(String, Vec<String>)> = self.graph.nodes.iter().filter_map(found).collect();
        let several = steps.len() > 1;
        steps.into_iter().flat_map(|(name, issues)| issues.into_iter().map(move |i| if several { format!("({name}) {i}") } else { i })).collect()
    }

    /// Whether the task's work changed since the run before that got here.
    pub fn changed_since(&self, last: Option<&Self>) -> bool {
        self.source == WorkflowRunSource::Manual || last.is_none_or(|l| l.head != self.head || l.task_run != self.task_run)
    }
}

/// The latest of a workflow's runs that got to a node.
pub fn last_ran<'a>(runs: &'a [RunState], id: &str) -> Option<&'a RunState> {
    runs.iter().find(|r| r.reached(id))
}
/// The way a task took the last time a run got to an A/B test.
pub fn kept_path<'a>(runs: &'a [RunState], id: &str) -> Option<&'a str> {
    let (run, port) = runs.iter().find_map(|r| {
        let node = r.nodes.get(id).filter(|n| n.state == WorkflowNodeRunState::Done)?;
        Some((r, node.port.as_deref()?))
    })?;
    matches!(run.graph.node(id), Some(WorkflowNode::Split { .. })).then_some(port)
}

fn after_rounds(used: i64) -> String {
    if used == 1 { "a round".into() } else { format!("{used} rounds") }
}
fn found(workflow: &str, issues: usize) -> String {
    format!("The workflow \"{workflow}\" found {}", plural(issues, "serious issue"))
}
/// Why a message isn't sent again.
pub fn exhausted_reason(workflow: &str, issues: usize, used: i64) -> String {
    match (issues, used) {
        (0, _) => format!("The workflow \"{workflow}\" is out of rounds"),
        (_, 0) => found(workflow, issues),
        _ => format!("{} after {} of fixes", found(workflow, issues), after_rounds(used)),
    }
}
/// Why a column doesn't give the agent its work again.
pub fn out_of_rounds_reason(workflow: &str, issues: usize, used: i64) -> String {
    if issues > 0 {
        return format!("{} after {} of fixes", found(workflow, issues), after_rounds(used));
    }
    let times = if used == 1 { "once".into() } else { format!("{used} times") };
    format!("The workflow \"{workflow}\" gave the agent its work {times} in a row, as many as it can")
}

/// The latest run of each workflow on a task, the newest first; with `steps`, also the earlier ones whose steps the
/// latest didn't get to. `all` are the task's, the newest first.
pub fn latest_runs(all: &[RunState], steps: bool) -> Vec<&RunState> {
    let mut out: Vec<usize> = vec![];
    for (at, latest) in all.iter().enumerate() {
        if out.iter().any(|i| all[*i].workflow_id == latest.workflow_id) {
            continue;
        }
        out.push(at);
        for n in latest.graph.nodes.iter().filter(|n| steps && matches!(n, WorkflowNode::Agent { .. }) && !latest.reached(n.id())) {
            let earlier = all.iter().position(|r| r.workflow_id == latest.workflow_id && r.id != latest.id && r.reached(n.id()));
            out.extend(earlier.filter(|i| !out.contains(i)));
        }
    }
    out.sort_by(|a, b| all[*b].created_at.cmp(&all[*a].created_at).then(a.cmp(b)));
    out.into_iter().map(|i| &all[i]).collect()
}

/// Every step of a graph, before a run got to any.
pub fn pending(graph: &WorkflowGraph) -> BTreeMap<String, WorkflowNodeRun> {
    graph.nodes.iter().filter(|n| !n.is_data()).map(|n| (n.id().to_owned(), WorkflowNodeRun::default())).collect()
}
