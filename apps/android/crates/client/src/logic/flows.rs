//! What a project's workflows did with a task (apps/web/src/components/task/Workflows.tsx).

use std::collections::BTreeMap;

use serde::Deserialize;

use super::kanban::time_ago;

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Node {
    pub id: String,
    pub kind: String,
    pub name: String,
    /// The task's tab its output is shown in.
    pub tab: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Graph {
    pub nodes: Vec<Node>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Step {
    /// `pending`, `running`, `done`, `skipped`, `failed` or `stopped`.
    pub state: String,
    pub port: Option<String>,
    pub thread_id: Option<String>,
    pub label: Option<String>,
    pub text: Option<String>,
    pub verdict: Option<String>,
    pub issues: Vec<String>,
    /// It started the agent, and waits for it.
    pub start: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Run {
    pub id: String,
    pub workflow_id: String,
    pub workflow_name: Option<String>,
    pub source: String,
    /// `running`, `done` or `stopped`.
    pub state: String,
    pub head: Option<String>,
    pub graph: Graph,
    pub nodes: BTreeMap<String, Step>,
    pub detail: Option<String>,
    pub created_at: String,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Flow {
    pub id: String,
    pub name: String,
    pub enabled: bool,
}

/// The answer of `workflows.runsOfTask`, the last run first.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Runs {
    pub runs: Vec<Run>,
    pub workflows: Vec<Flow>,
}

/// How a step stands, for its mark and its colour.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mood {
    Working,
    Good,
    Issues,
    Failed,
    Quiet,
}

impl Runs {
    /// The tabs its steps show their output in, in the order they came.
    pub fn tabs(&self) -> Vec<&str> {
        let mut all = Vec::new();
        for run in self.runs.iter().rev() {
            for n in &run.graph.nodes {
                let shows = run.nodes.get(&n.id).is_some_and(|step| !step.state.is_empty() && step.state != "skipped");
                if let Some(tab) = n.tab.as_deref().filter(|tab| n.kind == "agent" && shows && !tab.is_empty() && !all.contains(tab)) {
                    all.push(tab);
                }
            }
        }
        all
    }

    pub fn running(&self) -> bool {
        self.runs.iter().any(|r| r.state == "running")
    }

    /// The steps of the tab `label`, each in the last run it ran in.
    pub fn of_tab(&self, label: &str) -> Vec<(&Run, Vec<(&Node, &Step)>)> {
        let mut picked: Vec<(&str, &str)> = Vec::new();
        let mut placed = std::collections::HashSet::new();
        for run in &self.runs {
            for n in &run.graph.nodes {
                let shows = n.kind == "agent" && n.tab.as_deref() == Some(label) && run.nodes.contains_key(&n.id);
                if !shows || !placed.insert((run.workflow_id.as_str(), n.id.as_str())) {
                    continue;
                }
                let ran = |r: &&Run| {
                    r.workflow_id == run.workflow_id && r.nodes.get(&n.id).is_some_and(|step| !matches!(step.state.as_str(), "" | "pending" | "skipped"))
                };
                picked.push((self.runs.iter().find(ran).unwrap_or(run).id.as_str(), n.id.as_str()));
            }
        }
        let steps = |run: &Run| picked.iter().filter(|(of, _)| *of == run.id).map(|(_, id)| *id).collect::<Vec<_>>();
        self.runs
            .iter()
            .map(|run| {
                let ids = steps(run);
                let nodes = run.graph.nodes.iter().filter(|n| n.kind == "agent" && n.tab.as_deref() == Some(label) && ids.contains(&n.id.as_str()));
                (run, nodes.filter_map(|n| Some((n, run.nodes.get(&n.id)?))).collect::<Vec<_>>())
            })
            .filter(|(_, steps)| !steps.is_empty())
            .collect()
    }

    pub fn last_of(&self, flow: &str) -> Option<&Run> {
        self.runs.iter().find(|r| r.workflow_id == flow)
    }
}

impl Run {
    pub fn said(&self, now: i64) -> String {
        let state = match self.state.as_str() {
            "running" => "Running",
            "stopped" => "Stopped",
            _ => "Finished",
        };
        let how = if self.source == "manual" { "run by hand" } else { "started" };
        let on = self.head.as_deref().map_or_else(String::new, |h| format!(" on {}", h.get(..7).unwrap_or(h)));
        format!("{state} · {how} {}{on}", time_ago(&self.created_at, now))
    }

    /// It waits at a column for the task's agent to finish before it goes on.
    pub fn waits_for_agent(&self) -> bool {
        let at = |id: &str| self.nodes.get(id).is_some_and(|n| n.start && n.state == "running");
        self.state == "running" && self.graph.nodes.iter().any(|n| n.kind == "column" && at(&n.id))
    }
}

impl Step {
    pub fn said(&self) -> (&'static str, Mood) {
        match (self.state.as_str(), self.port.as_deref()) {
            ("running", _) => (if self.verdict.is_some() { "Finishing…" } else { "Running…" }, Mood::Working),
            ("done", Some("issues")) => ("Found issues", Mood::Issues),
            ("done", Some("pass")) => ("Passed", Mood::Good),
            ("done", _) => ("Done", Mood::Good),
            ("failed", _) => ("Failed", Mood::Failed),
            ("stopped", _) => ("Stopped", Mood::Quiet),
            ("skipped", _) => ("Skipped", Mood::Quiet),
            _ => ("Waiting", Mood::Quiet),
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_tab_shows_each_step_in_the_last_run_it_ran_in() {
        let graph = json!({ "nodes": [
            { "id": "a", "kind": "agent", "name": "Lint", "tab": "Checks" }, { "id": "b", "kind": "agent", "name": "Docs", "tab": "Checks" },
            { "id": "c", "kind": "agent", "name": "Notes", "tab": "Notes" }, { "id": "d", "kind": "join" },
        ] });
        let run = |id: &str, a: &str, b: &str, c: &str| json!({ "id": id, "workflow_id": "w", "state": "done", "graph": graph, "nodes": { "a": { "state": a }, "b": { "state": b }, "c": { "state": c } } });
        let runs: Runs =
            serde_json::from_value(json!({ "runs": [run("2", "done", "pending", "skipped"), run("1", "done", "failed", "skipped")], "workflows": [] }))
                .unwrap();
        assert_eq!(runs.tabs(), ["Checks"]);
        let shown: Vec<(&str, Vec<&str>)> =
            runs.of_tab("Checks").into_iter().map(|(r, steps)| (r.id.as_str(), steps.iter().map(|(n, _)| n.id.as_str()).collect())).collect();
        assert_eq!(shown, [("2", vec!["a"]), ("1", vec!["b"])]);
    }
}
