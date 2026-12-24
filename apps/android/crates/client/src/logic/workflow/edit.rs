//! What can be changed of a workflow (apps/web/src/components/settings/workflows/{WorkflowEditor.tsx,graph.ts}).

use std::collections::BTreeSet;

use serde_json::{Value, json};

use super::presets::node;
use super::shape::{PATHS, WIDTH};
use super::{Edge, Graph, Node};

/// How many steps one can have.
pub const MOST_NODES: usize = 80;

/// One that can be added: what it is called, the kind it is and what its id begins with.
pub struct New {
    pub label: &'static str,
    pub kind: &'static str,
    base: &'static str,
}

const fn new(label: &'static str, kind: &'static str, base: &'static str) -> New {
    New { label, kind, base }
}

pub const STEPS: [New; 7] = [
    new("Column", "column", "column"),
    new("Check", "condition", "check"),
    new("Agent", "agent", "agent"),
    new("Review", "agent", "review"),
    new("Open a PR", "open_pr", "pr"),
    new("A/B test", "split", "ab"),
    new("Send to task", "send_to_task", "send"),
];

pub const VALUES: [New; 6] = [
    new("Text", "text", "text"),
    new("Task", "task", "task"),
    new("Project prompt", "project_prompt", "prompt"),
    new("Compose", "compose", "compose"),
    new("Join", "join", "join"),
    new("Switch", "switch", "switch"),
];

/// The columns, in the order they are offered in.
const COLUMNS: [&str; 7] = ["in_progress", "in_review", "ready_for_merge", "needs_attention", "todo", "backlog", "done"];

impl New {
    fn make(&self, g: &Graph) -> Value {
        match self.base {
            "column" => {
                let free = COLUMNS.iter().find(|st| !g.nodes.iter().any(|n| n.is_column(st))).unwrap_or(&"in_progress");
                json!({ "kind": "column", "status": free, "prompt": "" })
            }
            "check" => json!({ "kind": "condition", "check": "changed" }),
            "agent" => json!({ "kind": "agent", "name": "Agent", "prompt": "", "output": "text", "skills": [] }),
            "review" => json!({ "kind": "agent", "name": "Reviewer", "prompt": "", "output": "verdict", "tab": "Review", "skills": [] }),
            "pr" => json!({ "kind": "open_pr", "title": "", "body": "" }),
            "ab" => json!({ "kind": "split", "weights": [50, 50] }),
            "send" => json!({ "kind": "send_to_task", "message": "", "max_rounds": 2 }),
            "text" => json!({ "kind": "text", "text": "" }),
            "task" => json!({ "kind": "task" }),
            "prompt" => json!({ "kind": "project_prompt", "which": "start" }),
            "compose" => json!({ "kind": "compose", "template": "{{a}}\n\n{{b}}" }),
            "join" => json!({ "kind": "join", "separator": "\n\n", "count": 2 }),
            _ => json!({ "kind": "switch", "check": "has_pr" }),
        }
    }
}

/// The part of the canvas that is seen.
#[derive(Clone, Copy, Debug)]
pub struct Area {
    pub left: f64,
    pub top: f64,
    pub width: f64,
    pub height: f64,
}

/// Whether `to` is come to from `start`.
fn can_reach<'a>(start: &'a str, to: &str, next: impl Fn(&str) -> Vec<&'a str>) -> bool {
    let (mut seen, mut stack) = (BTreeSet::new(), vec![start]);
    while let Some(id) = stack.pop() {
        if id == to {
            return true;
        }
        if seen.insert(id) {
            stack.extend(next(id));
        }
    }
    false
}

impl Graph {
    fn is_column(&self, id: &str) -> bool {
        self.node(id).is_some_and(|n| n.kind == "column")
    }

    fn is_value(&self, id: &str) -> bool {
        self.node(id).is_some_and(Node::is_value)
    }

    /// The steps that only run once the task is merged.
    fn after_merge(&self) -> BTreeSet<&str> {
        let Some(merge) = self.nodes.iter().find(|n| n.is_column("ready_for_merge")) else { return BTreeSet::new() };
        // Up to the next column, which begins a run of its own.
        let walk = |from: &str, first: Option<&str>| -> BTreeSet<&str> {
            let mut out = BTreeSet::new();
            let Some(start) = self.node(from) else { return out };
            let mut stack = vec![start.id.as_str()];
            while let Some(id) = stack.pop() {
                if !out.insert(id) {
                    continue;
                }
                let on = |e: &&Edge| e.input.is_none() && e.from == id && (id != from || first.is_none_or(|p| e.port == p)) && !self.is_column(&e.to);
                stack.extend(self.edges.iter().filter(on).map(|e| e.to.as_str()));
            }
            out
        };
        let mut merged = walk(&merge.id, Some("done"));
        for n in self.nodes.iter().filter(|n| n.id != merge.id && matches!(n.kind.as_str(), "column" | "trigger")) {
            for id in walk(&n.id, None) {
                if id != merge.id {
                    merged.remove(id);
                }
            }
        }
        merged
    }

    /// Whether going from `to` on comes back to `from` without a column between.
    fn reaches(&self, to: &str, from: &str) -> bool {
        let Some(start) = self.node(to).filter(|n| n.kind != "column") else { return false };
        can_reach(&start.id, from, |id| {
            self.edges.iter().filter(|e| e.input.is_none() && e.from == id && !self.is_column(&e.to)).map(|e| e.to.as_str()).collect()
        })
    }

    fn value_loop(&self, from: &str, to: &str) -> bool {
        let Some(start) = self.node(to).filter(|n| n.is_value() && self.is_value(from)) else { return false };
        can_reach(&start.id, from, |id| {
            self.edges.iter().filter(|e| e.input.is_some() && e.from == id && self.is_value(&e.to)).map(|e| e.to.as_str()).collect()
        })
    }

    /// Has a run go from a way out of a step to another step, or says why it can't.
    pub fn connect(&mut self, from: &str, port: &str, to: &str) -> Result<(), String> {
        let Some(target) = self.node(to).filter(|_| to != from) else { return Ok(()) };
        if target.kind == "trigger" {
            return Err("Nothing goes into the start: it's where a run begins.".into());
        }
        if target.is_value() {
            return Err(format!("{} gives values: wire a value into one of its inputs instead.", target.title()));
        }
        if target.is_column("done") && !self.after_merge().contains(from) {
            return Err("Only Ready for merge's done, and the steps after it, go into Done: a task is done once it's merged.".into());
        }
        if self.edges.iter().any(|e| e.from == from && e.port == port && e.to == to && e.input.is_none()) {
            return Ok(());
        }
        if self.reaches(to, from) {
            return Err(
                "That would make a loop. To go round again, go through a column, or send to the task's agent: its next turn starts the workflow again.".into(),
            );
        }
        self.edges.push(Edge { from: from.into(), port: port.into(), to: to.into(), input: None });
        Ok(())
    }

    /// Puts a value into an input, in place of what was there.
    pub fn put(&mut self, from: &str, port: &str, to: &str, input: &str) -> Result<(), String> {
        if from == to && self.is_value(from) {
            return Ok(());
        }
        if self.value_loop(from, to) {
            return Err("That would make the value depend on itself.".into());
        }
        self.unwire(to, input);
        self.edges.push(Edge { from: from.into(), port: port.into(), to: to.into(), input: Some(input.into()) });
        Ok(())
    }

    pub fn unwire(&mut self, to: &str, input: &str) {
        self.edges.retain(|e| !(e.to == to && e.input.as_deref() == Some(input)));
    }

    fn free_spot(&self, height: f64, area: Area) -> (f64, f64) {
        let (right, bottom) = (area.left + area.width - WIDTH - 20.0, area.top + area.height - height - 20.0);
        let clear = |x: f64, y: f64| {
            self.nodes.iter().all(|n| x + WIDTH + 20.0 <= n.x || n.x + WIDTH + 20.0 <= x || y + height + 20.0 <= n.y || n.y + n.height() + 20.0 <= y)
        };
        let begin = |at: f64| ((at + 20.0) / 10.0).ceil() * 10.0;
        let mut y = begin(area.top);
        while y <= bottom {
            let mut x = begin(area.left);
            while x <= right {
                if clear(x, y) {
                    return (x, y);
                }
                x += 40.0;
            }
            y += 30.0;
        }
        (20.0, self.nodes.iter().map(|n| n.y + n.height()).fold(0.0, f64::max) + 30.0)
    }

    /// Adds one where there is room for it, and says its id.
    pub fn add(&mut self, new: &New, area: Area) -> String {
        let id = (1..).map(|i| format!("{}{i}", new.base)).find(|id| self.node(id).is_none()).unwrap_or_default();
        let mut made = node(&id, 0.0, 0.0, new.make(self));
        (made.x, made.y) = self.free_spot(made.height(), area);
        self.nodes.push(made);
        id
    }

    /// A run has to begin somewhere.
    pub fn can_remove(&self, n: &Node) -> bool {
        n.kind != "trigger" || self.nodes.iter().any(|x| x.kind == "column")
    }

    pub fn remove(&mut self, id: &str) {
        self.nodes.retain(|n| n.id != id);
        self.edges.retain(|e| e.from != id && e.to != id);
    }

    /// Sets something of a step, or takes it away. What went into an input it no longer has goes too.
    pub fn set(&mut self, id: &str, key: &str, to: Option<Value>) {
        let Some(n) = self.nodes.iter_mut().find(|n| n.id == id) else { return };
        match to {
            Some(to) => _ = n.more.insert(key.to_owned(), to),
            None => _ = n.more.remove(key),
        }
        let ins = n.ins();
        self.edges.retain(|e| e.to != id || e.input.as_ref().is_none_or(|k| ins.contains(k)));
    }

    /// Takes a path of an A/B test away: those after it take its place.
    pub fn remove_path(&mut self, id: &str, i: usize) {
        let Some(n) = self.nodes.iter_mut().find(|n| n.id == id && n.kind == "split") else { return };
        if let Some(Value::Array(weights)) = n.more.get_mut("weights").filter(|w| w.as_array().is_some_and(|w| i < w.len())) {
            weights.remove(i);
        }
        let at = |e: &Edge| PATHS.iter().position(|p| e.from == id && e.input.is_none() && *p == e.port);
        self.edges.retain(|e| at(e) != Some(i));
        for e in &mut self.edges {
            if let Some(k) = at(e).filter(|k| *k > i) {
                e.port = PATHS[k - 1].to_owned();
            }
        }
    }

    /// Gives a step another id. False for one that can't be, or is another's.
    pub fn rename(&mut self, id: &str, to: &str) -> bool {
        let to = id_of(to);
        if to.is_empty() || to == id || self.node(&to).is_some() {
            return false;
        }
        for n in self.nodes.iter_mut().filter(|n| n.id == id) {
            n.id.clone_from(&to);
        }
        for e in &mut self.edges {
            for end in [&mut e.from, &mut e.to] {
                if end == id {
                    end.clone_from(&to);
                }
            }
        }
        true
    }
}

/// What of `said` can be an id.
pub fn id_of(said: &str) -> String {
    said.chars().filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-')).take(40).collect()
}

#[cfg(test)]
mod tests {
    use super::super::presets::{PRESETS, Source};
    use super::*;

    const SEEN: Area = Area { left: 0.0, top: 0.0, width: 1000.0, height: 460.0 };

    fn preset(name: &str) -> Graph {
        (PRESETS.iter().find(|p| p.name == name).unwrap().graph)(&Source::default())
    }

    fn with(g: &mut Graph, label: &str) -> String {
        g.add(STEPS.iter().chain(&VALUES).find(|n| n.label == label).unwrap(), SEEN)
    }

    #[test]
    fn a_run_goes_round_only_through_a_column() {
        let mut g = preset("Review and summarise");
        assert!(g.connect("summary", "done", "changed").unwrap_err().starts_with("That would make a loop."));
        g.connect("summary", "done", "start").unwrap();
        let count = g.edges.len();
        g.connect("summary", "done", "start").unwrap();
        g.connect("summary", "done", "summary").unwrap();
        assert_eq!(g.edges.len(), count, "it is there already, and nothing goes into itself");
    }

    #[test]
    fn what_a_line_cant_go_into_says_why() {
        let mut g = preset("New workflow");
        let (agent, text) = (with(&mut g, "Agent"), with(&mut g, "Text"));
        assert!(g.connect(&agent, "done", "start").unwrap_err().starts_with("Nothing goes into the start"));
        assert_eq!(g.connect(&agent, "done", &text).unwrap_err(), "Text gives values: wire a value into one of its inputs instead.");
        g.connect("start", "out", &agent).unwrap();
        assert_eq!(g.edges.len(), 1);
    }

    #[test]
    fn only_what_comes_after_a_merge_goes_into_done() {
        let mut g = preset("Board's default");
        assert!(g.connect("work", "done", "done").unwrap_err().starts_with("Only Ready for merge's done"));
        let agent = with(&mut g, "Agent");
        assert!(g.connect(&agent, "done", "done").is_err(), "nothing comes to it yet");
        g.connect("merge", "done", &agent).unwrap();
        g.connect(&agent, "done", "done").unwrap();
        g.connect("work", "done", &agent).unwrap();
        g.edges.retain(|e| e.to != "done");
        assert!(g.connect(&agent, "done", "done").is_err(), "it comes from In progress too");
    }

    #[test]
    fn an_input_has_one_value_that_isnt_its_own() {
        let mut g = preset("New workflow");
        let (a, b, agent) = (with(&mut g, "Compose"), with(&mut g, "Join"), with(&mut g, "Agent"));
        g.put(&a, "text", &b, "in1").unwrap();
        assert_eq!(g.put(&b, "text", &a, "a").unwrap_err(), "That would make the value depend on itself.");
        g.put(&a, "text", &a, "a").unwrap();
        g.put(&a, "text", &agent, "prompt").unwrap();
        g.put(&b, "text", &agent, "prompt").unwrap();
        assert_eq!(g.wire(&agent, "prompt").unwrap().from, b, "the last one put there");
        assert_eq!(g.edges.len(), 2);
        g.set(&b, "count", Some(1.into()));
        assert!(g.wire(&b, "in1").is_some());
        g.set(&a, "template", Some("{{b}}".into()));
        g.put(&agent, "text", &a, "b").unwrap();
        g.set(&a, "template", Some("{{c}}".into()));
        assert!(g.wire(&a, "b").is_none(), "that input is gone");
    }

    #[test]
    fn a_path_that_goes_leaves_no_gap() {
        let mut g = preset("New workflow");
        let ab = with(&mut g, "A/B test");
        g.set(&ab, "weights", Some(json!([10, 20, 30])));
        let to = [with(&mut g, "Agent"), with(&mut g, "Agent"), with(&mut g, "Agent")];
        for (port, to) in ["a", "b", "c"].iter().zip(&to) {
            g.connect(&ab, port, to).unwrap();
        }
        g.remove_path(&ab, 1);
        assert_eq!(g.node(&ab).unwrap().weights(), [10.0, 30.0]);
        let left: Vec<(&str, &str)> = g.edges.iter().map(|e| (e.port.as_str(), e.to.as_str())).collect();
        assert_eq!(left, [("a", "agent1"), ("b", "agent3")]);
        g.remove_path(&ab, 9);
        assert_eq!(g.node(&ab).unwrap().weights().len(), 2);
    }

    #[test]
    fn a_step_takes_its_lines_with_it_and_its_id_along() {
        let mut g = preset("Review and summarise");
        assert!(g.rename("reviewer", "rev iew!") && g.node("review").is_some());
        assert_eq!(g.edges.iter().filter(|e| e.from == "review" || e.to == "review").count(), 3);
        assert!(!g.rename("review", "summary") && !g.rename("review", "é"));
        g.remove("review");
        assert_eq!(g.edges.len(), 1);
        let start = preset("New workflow");
        assert!(!start.can_remove(&start.nodes[0]));
        let mut start = start;
        with(&mut start, "Column");
        assert!(start.can_remove(&start.nodes[0]));
    }

    #[test]
    fn a_new_one_goes_where_there_is_room() {
        let mut g = Graph::default();
        let (a, b) = (with(&mut g, "Column"), with(&mut g, "Column"));
        assert_eq!((g.node(&a).unwrap().x, g.node(&b).unwrap().x), (20.0, 220.0));
        assert!(g.node(&a).unwrap().is_column("in_progress") && g.node(&b).unwrap().is_column("in_review"));
        let c = g.add(&STEPS[1], Area { left: 0.0, top: 0.0, width: 100.0, height: 100.0 });
        assert_eq!(g.node(&c).unwrap().y, 46.0 + 3.0 * 18.0 + 6.0 + 20.0 + 30.0, "below all when there is none");
    }
}
