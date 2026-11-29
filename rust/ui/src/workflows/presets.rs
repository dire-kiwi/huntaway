//! Starting points for a new workflow (settings/workflows/presets.ts) and the nodes the editor adds (newNodes.ts).

use huntaway_protocol::contracts::{Reviewer, Status, WorkflowGraph};
use serde_json::{Value, json};

/// What a preset reads from the project: its review settings, with its profile's reviewers and summarizers where it
/// has none.
pub struct PresetSource {
    pub auto_review: bool,
    pub auto_summary: bool,
    pub review_rounds: i64,
    pub reviewers: Vec<Reviewer>,
    pub summarizers: Vec<Reviewer>,
}

const SUMMARY_PROMPT: &str = "Summarise what the work on {{task.key}} changed, for someone deciding whether to merge it: what it does and how, what was tested, and anything to check or decide before it's merged. Keep it short, with headings and lists where they help.";

fn any_reviewer() -> Reviewer {
    Reviewer {
        claude_config_id: None,
        model: None,
        effort: None,
        name: None,
        skills: None,
        prompt: None,
    }
}

fn graph(v: Value) -> WorkflowGraph {
    serde_json::from_value(v).expect("a preset's graph")
}

/// A reviewer's agent, as an agent step's settings (those it leaves unset left out), put on `node`.
fn with_agent(mut node: Value, r: &Reviewer) -> Value {
    if let Value::Object(m) = &mut node {
        if let Some(c) = r.claude_config_id.as_ref().filter(|c| !c.is_empty()) {
            m.insert("claude_config_id".into(), json!(c));
        }
        if let Some(c) = r.model.as_ref().filter(|c| !c.is_empty()) {
            m.insert("model".into(), json!(c));
        }
        if let Some(c) = r.effort.as_ref().filter(|c| !c.is_empty()) {
            m.insert("effort".into(), json!(c));
        }
        m.insert("skills".into(), json!(r.skills.clone().unwrap_or_default()));
    }
    node
}

/// The Review tab's reviews and summaries, as a workflow: its reviewers, fix rounds and summarizers.
fn from_review_settings(p: &PresetSource) -> Value {
    let reviewers = if p.reviewers.is_empty() {
        vec![any_reviewer()]
    } else {
        p.reviewers.clone()
    };
    let several = reviewers.len() > 1;
    let reviewer_id = |i: usize| {
        if several {
            format!("reviewer{}", i + 1)
        } else {
            "reviewer".into()
        }
    };
    let mut nodes = vec![
        json!({"id": "start", "kind": "column", "status": "in_review", "prompt": "", "x": 20, "y": 120}),
        json!({"id": "changed", "kind": "condition", "check": "changed", "x": 220, "y": 120}),
    ];
    let mut edges = vec![json!({"from": "start", "port": "done", "to": "changed"})];
    for (i, r) in reviewers.iter().enumerate() {
        let id = reviewer_id(i);
        nodes.push(with_agent(
            json!({
                "id": id,
                "kind": "agent",
                "name": if several { format!("Reviewer {}", i + 1) } else { "Reviewer".into() },
                "prompt": r.prompt.clone().unwrap_or_default(),
                "output": "verdict",
                "tab": "Review",
                "x": 420,
                "y": 40 + i * 120,
            }),
            r,
        ));
        edges.push(json!({"from": "changed", "port": "yes", "to": id}));
        edges.push(json!({"from": id, "port": "issues", "to": "fix"}));
    }
    nodes.push(json!({"id": "fix", "kind": "send_to_task", "message": "", "max_rounds": p.review_rounds.max(0), "x": 640, "y": 30}));
    if p.auto_summary {
        let summarizers = if p.summarizers.is_empty() {
            vec![any_reviewer()]
        } else {
            p.summarizers.clone()
        };
        let many = summarizers.len() > 1;
        for (i, r) in summarizers.iter().enumerate() {
            let id = if many {
                format!("summary{}", i + 1)
            } else {
                "summary".into()
            };
            let mut n = with_agent(
                json!({
                    "id": id,
                    "kind": "agent",
                    "name": r.name.clone().filter(|n| !n.is_empty()).unwrap_or_else(|| "Summary".into()),
                    "prompt": r.prompt.clone().filter(|n| !n.is_empty()).unwrap_or_else(|| SUMMARY_PROMPT.into()),
                    "output": "text",
                    "tab": "Summary",
                    "x": 640,
                    "y": 190 + i * 110,
                }),
                r,
            );
            if several && let Value::Object(m) = &mut n {
                m.insert("join".into(), json!("all"));
            }
            nodes.push(n);
            for k in 0..reviewers.len() {
                edges.push(json!({"from": reviewer_id(k), "port": "pass", "to": id}));
            }
        }
    }
    json!({"nodes": nodes, "edges": edges})
}

/// What the board does with the project's tasks without workflows, as one.
fn board_default(p: &PresetSource) -> Value {
    let review = from_review_settings(p);
    let mut nodes = vec![
        json!({"id": "work", "kind": "column", "status": "in_progress", "prompt": "", "x": 20, "y": 120}),
        json!({"id": "review", "kind": "column", "status": "in_review", "prompt": "", "x": 240, "y": 120}),
        json!({"id": "merge", "kind": "column", "status": "ready_for_merge", "prompt": "", "x": 20, "y": 300}),
        json!({"id": "done", "kind": "column", "status": "done", "prompt": "", "x": 240, "y": 300}),
    ];
    let mut edges = vec![
        json!({"from": "work", "port": "done", "to": "review"}),
        json!({"from": "merge", "port": "done", "to": "done"}),
    ];
    if p.auto_review {
        nodes.push(json!({"id": "commits", "kind": "condition", "check": "has_commits", "x": 440, "y": 120}));
        edges.push(json!({"from": "review", "port": "done", "to": "commits"}));
        for n in review["nodes"].as_array().into_iter().flatten() {
            if n["id"] != "start" {
                let mut n = n.clone();
                n["x"] = json!(n["x"].as_f64().unwrap_or(0.) + 440.);
                nodes.push(n);
            }
        }
        for e in review["edges"].as_array().into_iter().flatten() {
            if e["from"] != "start" {
                edges.push(e.clone());
            }
        }
        edges.push(json!({"from": "commits", "port": "yes", "to": "changed"}));
    }
    json!({"nodes": nodes, "edges": edges})
}

/// A starting point for a new workflow.
pub struct Preset {
    pub name: &'static str,
    pub title: Option<&'static str>,
    pub hint: Option<&'static str>,
    /// Creating it (on) switches the project to use workflows.
    pub replaces_board: bool,
    graph: fn(&PresetSource) -> Value,
}

impl Preset {
    pub fn graph(&self, p: &PresetSource) -> WorkflowGraph {
        graph((self.graph)(p))
    }
    /// The new workflow's name.
    pub fn new_name(&self) -> String {
        if self.name == "Blank" {
            String::new()
        } else {
            self.title.unwrap_or(self.name).to_string()
        }
    }
}

fn work_pr_review(_: &PresetSource) -> Value {
    json!({"nodes": [
        {"id": "work", "kind": "column", "status": "in_progress", "prompt": "", "x": 20, "y": 120},
        {"id": "commits", "kind": "condition", "check": "has_commits", "x": 220, "y": 120},
        {"id": "pr", "kind": "open_pr", "title": "", "body": "", "x": 420, "y": 40},
        {"id": "review", "kind": "column", "status": "in_review", "prompt": "", "x": 650, "y": 120},
        {"id": "reviewer", "kind": "agent", "name": "Reviewer", "prompt": "", "output": "verdict", "tab": "Review", "skills": [], "x": 870, "y": 120},
        {"id": "fix", "kind": "send_to_task", "message": "", "max_rounds": 2, "x": 1090, "y": 40},
        {"id": "summary", "kind": "agent", "name": "Summary", "prompt": SUMMARY_PROMPT, "output": "text", "tab": "Summary", "skills": [], "x": 1090, "y": 190},
        {"id": "attention", "kind": "column", "status": "needs_attention", "prompt": "", "x": 650, "y": 280}
    ], "edges": [
        {"from": "work", "port": "done", "to": "commits"},
        {"from": "commits", "port": "yes", "to": "pr"},
        {"from": "commits", "port": "no", "to": "review"},
        {"from": "pr", "port": "opened", "to": "review"},
        {"from": "pr", "port": "exists", "to": "review"},
        {"from": "pr", "port": "failed", "to": "attention"},
        {"from": "review", "port": "done", "to": "reviewer"},
        {"from": "reviewer", "port": "issues", "to": "fix"},
        {"from": "reviewer", "port": "pass", "to": "summary"}
    ]})
}

fn open_pr(_: &PresetSource) -> Value {
    json!({"nodes": [
        {"id": "start", "kind": "column", "status": "in_progress", "prompt": "", "x": 20, "y": 120},
        {"id": "commits", "kind": "condition", "check": "has_commits", "x": 220, "y": 120},
        {"id": "pr", "kind": "open_pr", "title": "", "body": "", "x": 420, "y": 40},
        {"id": "review", "kind": "column", "status": "in_review", "prompt": "", "x": 650, "y": 20},
        {"id": "attention", "kind": "column", "status": "needs_attention", "prompt": "", "x": 650, "y": 150}
    ], "edges": [
        {"from": "start", "port": "done", "to": "commits"},
        {"from": "commits", "port": "yes", "to": "pr"},
        {"from": "commits", "port": "no", "to": "review"},
        {"from": "pr", "port": "opened", "to": "review"},
        {"from": "pr", "port": "exists", "to": "review"},
        {"from": "pr", "port": "failed", "to": "attention"}
    ]})
}

fn summarise_skill(_: &PresetSource) -> Value {
    json!({"nodes": [
        {"id": "start", "kind": "column", "status": "in_review", "prompt": "", "x": 20, "y": 120},
        {"id": "summary", "kind": "agent", "name": "Summary", "prompt": SUMMARY_PROMPT, "output": "text", "tab": "Summary", "skills": [], "x": 220, "y": 120},
        {"id": "skill", "kind": "agent", "name": "Skill", "prompt": "Process the summary above with your skill.", "output": "text", "tab": "Skill", "skills": [], "input_only": true, "x": 440, "y": 120}
    ], "edges": [
        {"from": "start", "port": "done", "to": "summary"},
        {"from": "summary", "port": "done", "to": "skill"}
    ]})
}

fn review_and_summarise(_: &PresetSource) -> Value {
    json!({"nodes": [
        {"id": "start", "kind": "column", "status": "in_review", "prompt": "", "x": 20, "y": 120},
        {"id": "changed", "kind": "condition", "check": "changed", "x": 220, "y": 120},
        {"id": "reviewer", "kind": "agent", "name": "Reviewer", "prompt": "", "output": "verdict", "tab": "Review", "skills": [], "x": 420, "y": 100},
        {"id": "fix", "kind": "send_to_task", "message": "", "max_rounds": 2, "x": 640, "y": 30},
        {"id": "summary", "kind": "agent", "name": "Summary", "prompt": SUMMARY_PROMPT, "output": "text", "tab": "Summary", "skills": [], "x": 640, "y": 190}
    ], "edges": [
        {"from": "start", "port": "done", "to": "changed"},
        {"from": "changed", "port": "yes", "to": "reviewer"},
        {"from": "reviewer", "port": "issues", "to": "fix"},
        {"from": "reviewer", "port": "pass", "to": "summary"}
    ]})
}

fn blank(_: &PresetSource) -> Value {
    json!({"nodes": [{"id": "start", "kind": "trigger", "on": "manual", "x": 20, "y": 120}], "edges": []})
}

pub const PRESETS: [Preset; 7] = [
    Preset {
        name: "Board's default",
        title: Some("The board's default"),
        hint: Some(
            "What the board does with this project's tasks without workflows, as one to change: In progress with the start prompt, then In review, where the Review tab's reviewers review the work, send its issues back for its rounds of fixes, and its summarizers summarise it once it passes, and Ready for merge with the merge prompt. Creating it switches the project to use workflows instead of the board's default.",
        ),
        replaces_board: true,
        graph: board_default,
    },
    Preset {
        name: "Work, PR and review",
        title: Some("Work, pull request and review"),
        hint: Some(
            "A task's way across the board: the agent works in In progress, then the board opens its pull request and moves it to In review, where a reviewer sends the issues it finds back to the agent (which goes round again) or, once it passes, a summary is written.",
        ),
        replaces_board: false,
        graph: work_pr_review,
    },
    Preset {
        name: "Open a PR when done",
        title: Some("Open a pull request, then review"),
        hint: Some(
            "When the task's agent is done in In progress, open a pull request for its branch (if it has commits of its own) and move the task to In review.",
        ),
        replaces_board: false,
        graph: open_pr,
    },
    Preset {
        name: "Summarise, then a skill",
        title: None,
        hint: Some(
            "When a task moves to In review, summarise its changes, then have another agent process that summary with a skill, in a fresh context.",
        ),
        replaces_board: false,
        graph: summarise_skill,
    },
    Preset {
        name: "From the Review tab",
        title: Some("Review and summarise"),
        hint: Some(
            "The reviewers, fix rounds and summarizers of this project's Review tab (or its profile's), as a workflow. Creating it (on) switches the project to use workflows, so the board's reviews don't run as well.",
        ),
        replaces_board: true,
        graph: from_review_settings,
    },
    Preset {
        name: "Review and summarise",
        title: None,
        hint: None,
        replaces_board: false,
        graph: review_and_summarise,
    },
    Preset {
        name: "Blank",
        title: None,
        hint: None,
        replaces_board: false,
        graph: blank,
    },
];

/// A node the editor adds: its kind, its button's label, the base of its id, and its settings in a graph.
pub struct NewNode {
    pub kind: &'static str,
    pub label: &'static str,
    pub base: &'static str,
}

/// The steps the editor adds.
pub const NEW_NODES: [NewNode; 7] = [
    NewNode {
        kind: "column",
        label: "Column",
        base: "column",
    },
    NewNode {
        kind: "condition",
        label: "Check",
        base: "check",
    },
    NewNode {
        kind: "agent",
        label: "Agent",
        base: "agent",
    },
    NewNode {
        kind: "agent",
        label: "Review",
        base: "review",
    },
    NewNode {
        kind: "open_pr",
        label: "Open a PR",
        base: "pr",
    },
    NewNode {
        kind: "split",
        label: "A/B test",
        base: "ab",
    },
    NewNode {
        kind: "send_to_task",
        label: "Send to task",
        base: "send",
    },
];

/// The data nodes the editor adds.
pub const NEW_VALUES: [NewNode; 6] = [
    NewNode {
        kind: "text",
        label: "Text",
        base: "text",
    },
    NewNode {
        kind: "task",
        label: "Task",
        base: "task",
    },
    NewNode {
        kind: "project_prompt",
        label: "Project prompt",
        base: "prompt",
    },
    NewNode {
        kind: "compose",
        label: "Compose",
        base: "compose",
    },
    NewNode {
        kind: "join",
        label: "Join",
        base: "join",
    },
    NewNode {
        kind: "switch",
        label: "Switch",
        base: "switch",
    },
];

const ORDER: [Status; 7] = [
    Status::InProgress,
    Status::InReview,
    Status::ReadyForMerge,
    Status::NeedsAttention,
    Status::Todo,
    Status::Backlog,
    Status::Done,
];

/// The new node's settings (`make`): a column the graph has none for yet, an agent, a reviewer…
pub fn new_body(spec: &NewNode, g: &WorkflowGraph) -> Value {
    match spec.label {
        "Column" => {
            let status = ORDER
                .iter()
                .find(|st| {
                    !g.nodes.iter().any(|n| {
                        matches!(n, huntaway_protocol::contracts::WorkflowNode::Column(c) if c.status == **st)
                    })
                })
                .copied()
                .unwrap_or(Status::InProgress);
            json!({"kind": "column", "status": status, "prompt": ""})
        }
        "Check" => json!({"kind": "condition", "check": "changed"}),
        "Agent" => {
            json!({"kind": "agent", "name": "Agent", "prompt": "", "output": "text", "skills": []})
        }
        "Review" => {
            json!({"kind": "agent", "name": "Reviewer", "prompt": "", "output": "verdict", "tab": "Review", "skills": []})
        }
        "Open a PR" => json!({"kind": "open_pr", "title": "", "body": ""}),
        "A/B test" => json!({"kind": "split", "weights": [50, 50]}),
        "Send to task" => json!({"kind": "send_to_task", "message": "", "max_rounds": 2}),
        "Text" => json!({"kind": "text", "text": ""}),
        "Task" => json!({"kind": "task"}),
        "Project prompt" => json!({"kind": "project_prompt", "which": "start"}),
        "Compose" => json!({"kind": "compose", "template": "{{a}}\n\n{{b}}"}),
        "Join" => json!({"kind": "join", "separator": "\n\n", "count": 2}),
        _ => json!({"kind": "switch", "check": "has_pr"}),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_preset_is_a_graph() {
        let p = PresetSource {
            auto_review: true,
            auto_summary: true,
            review_rounds: 2,
            reviewers: vec![any_reviewer(), any_reviewer()],
            summarizers: vec![],
        };
        for preset in &PRESETS {
            let g = preset.graph(&p);
            assert!(!g.nodes.is_empty(), "{}", preset.name);
        }
        let g = PRESETS[0].graph(&p);
        assert!(g.nodes.iter().any(|n| n.id() == "reviewer2"));
    }
}
