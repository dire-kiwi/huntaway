//! How the editor, a task's workflow tabs and a workflow's approval word a workflow's nodes (settings/workflows/text.tsx).

use gpui::Hsla;
use huntaway_protocol::contracts::{
    ColumnNode, Status, WORKFLOW_PATHS, WorkflowCheck, WorkflowDoneWhen, WorkflowGraph,
    WorkflowNode, WorkflowOutput,
};
use huntaway_protocol::domain::workflow::{is_data_node, workflow_waits};
use huntaway_widgets::Icon;
use huntaway_widgets::theme::{self, tw};

use super::graph::label_of;

/// A column's name on the board ("?" for none).
pub fn status_label(s: Status) -> &'static str {
    crate::model::status_label(s)
}

pub fn check_label(c: WorkflowCheck) -> &'static str {
    match c {
        WorkflowCheck::Changed => "The work changed since its last run",
        WorkflowCheck::HasCommits => "The task has commits of its own",
        WorkflowCheck::HasPr => "The task has a pull request",
        WorkflowCheck::TaskType => "The task is of a type",
        WorkflowCheck::Label => "The task has a label",
    }
}

/// JavaScript's `trim()` for the editor's texts (its whitespace and the BOM).
pub fn trim(s: &str) -> &str {
    s.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}')
}

/// What a workflow does, in a line: its columns (or its start) and steps.
pub fn graph_text(g: &WorkflowGraph) -> String {
    let cols: Vec<&str> = g
        .nodes
        .iter()
        .filter_map(|n| match n {
            WorkflowNode::Column(c) => Some(status_label(c.status)),
            _ => None,
        })
        .collect();
    let when = if !cols.is_empty() {
        cols.join(" → ")
    } else if g
        .nodes
        .iter()
        .any(|n| matches!(n, WorkflowNode::Trigger(_)))
    {
        "When run by hand".into()
    } else {
        "Run by hand".into()
    };
    let steps: Vec<&str> = g
        .nodes
        .iter()
        .filter_map(|n| match n {
            WorkflowNode::Agent(a) => Some(a.name.as_str()),
            WorkflowNode::OpenPr(_) => Some("pull request"),
            _ => None,
        })
        .collect();
    format!(
        "{when} · {}",
        if steps.is_empty() {
            "no agent steps".to_string()
        } else {
            steps.join(", ")
        }
    )
}

/// The first line of `s`, trimmed first.
pub fn first_line(s: &str) -> &str {
    trim(s).split('\n').next().unwrap_or("")
}

/// What a column node's `done` waits for.
fn column_text(n: &ColumnNode, g: Option<&WorkflowGraph>) -> String {
    if n.status == Status::ReadyForMerge {
        return if trim(&n.prompt).is_empty() {
            "Done once merged".into()
        } else {
            "Its merge instructions · done once merged".into()
        };
    }
    let edges = g.map(|g| g.edges.as_slice()).unwrap_or(&[]);
    if !workflow_waits(&WorkflowNode::Column(n.clone()), edges) {
        return "When a task moves here".into();
    }
    let until = if n.done_when == Some(WorkflowDoneWhen::Finish) {
        "until the agent says so"
    } else {
        "until the agent's done"
    };
    if trim(&n.prompt).is_empty() {
        format!("The start prompt · {until}")
    } else {
        format!("{} · {until}", first_line(&n.prompt))
    }
}

/// A node's title on the canvas: a value's name, if it has one, or its kind's.
pub fn node_title(n: &WorkflowNode) -> String {
    if is_data_node(n)
        && let Some(l) = label_of(n).map(trim).filter(|l| !l.is_empty())
    {
        return l.to_string();
    }
    kind_title(n)
}

pub fn kind_title(n: &WorkflowNode) -> String {
    match n {
        WorkflowNode::Trigger(_) => "Start".into(),
        WorkflowNode::Condition(_) => "Check".into(),
        WorkflowNode::Agent(a) => {
            if a.name.is_empty() {
                "Agent".into()
            } else {
                a.name.clone()
            }
        }
        WorkflowNode::SendToTask(_) => "Send to the task's agent".into(),
        WorkflowNode::OpenPr(_) => "Open a pull request".into(),
        WorkflowNode::Split(_) => "A/B test".into(),
        WorkflowNode::Column(c) => status_label(c.status).into(),
        WorkflowNode::Text(_) => "Text".into(),
        WorkflowNode::Task(_) => "Task".into(),
        WorkflowNode::ProjectPrompt(_) => "Project prompt".into(),
        WorkflowNode::Compose(_) => "Compose".into(),
        WorkflowNode::Join(_) => "Join".into(),
        WorkflowNode::Switch(_) => "Switch".into(),
    }
}

fn check_text(check: WorkflowCheck, value: Option<&str>) -> String {
    if matches!(check, WorkflowCheck::TaskType | WorkflowCheck::Label) {
        format!("{}: {}", check_label(check), value.unwrap_or("?"))
    } else {
        check_label(check).into()
    }
}

/// What a node does, under its title (with its graph, whether a column's wired prompt makes it wait).
pub fn node_text(n: &WorkflowNode, g: Option<&WorkflowGraph>) -> String {
    match n {
        WorkflowNode::Trigger(_) => "When run by hand".into(),
        WorkflowNode::Condition(c) => check_text(c.check, c.value.as_deref()),
        WorkflowNode::Agent(a) => {
            let mut s = if a.output == WorkflowOutput::Verdict {
                "Pass or issues".to_string()
            } else {
                "Writes text".to_string()
            };
            if a.input_only == Some(true) {
                s.push_str(" · from the steps before");
            }
            if a.keep_conversation == Some(true) {
                s.push_str(" · keeps its conversation");
            }
            if let Some(first) = a.skills.as_ref().and_then(|s| s.first()) {
                s.push_str(&format!(" · /{first}"));
            }
            if let Some(tab) = a.tab.as_ref().filter(|t| !t.is_empty()) {
                s.push_str(&format!(" · {tab} tab"));
            }
            s
        }
        WorkflowNode::Split(s) => {
            let paths: Vec<String> = WORKFLOW_PATHS
                .iter()
                .take(s.weights.len())
                .enumerate()
                .map(|(i, p)| format!("{} {}%", p.to_uppercase(), path_share(&s.weights, i)))
                .collect();
            format!(
                "{}{}",
                paths.join(" · "),
                if s.each_run == Some(true) {
                    " · each run"
                } else {
                    ""
                }
            )
        }
        WorkflowNode::SendToTask(s) => format!(
            "{} · up to {} round{}",
            if trim(&s.message).is_empty() {
                "The issues found"
            } else {
                "Its own message"
            },
            s.max_rounds,
            if s.max_rounds == 1 { "" } else { "s" }
        ),
        WorkflowNode::OpenPr(p) => format!(
            "{}Pushes the branch",
            if p.draft == Some(true) {
                "A draft · "
            } else {
                ""
            }
        ),
        WorkflowNode::Column(c) => column_text(c, g),
        WorkflowNode::Text(t) => or_else(first_line(&t.text), "Empty"),
        WorkflowNode::Task(_) => "Its title, description, branch…".into(),
        WorkflowNode::ProjectPrompt(p) => format!("The {} prompt", p.which.as_str()),
        WorkflowNode::Compose(c) => or_else(first_line(&c.template), "An empty template"),
        WorkflowNode::Join(j) => format!(
            "{} texts{}",
            j.count,
            if j.separator == "\\n\\n" || j.separator == "\n\n" {
                ", a blank line between"
            } else {
                ""
            }
        ),
        WorkflowNode::Switch(s) => format!("{}?", check_text(s.check, s.value.as_deref())),
    }
}

fn or_else(s: &str, other: &str) -> String {
    if s.is_empty() { other } else { s }.to_string()
}

/// How likely an A/B test's path `i` is, as a whole percentage of its weights.
pub fn path_share(weights: &[f64], i: usize) -> i64 {
    let total: f64 = weights.iter().map(|w| w.max(0.)).sum();
    if total > 0. {
        js_round(weights.get(i).copied().unwrap_or(0.).max(0.) / total * 100.)
    } else {
        0
    }
}

/// JavaScript's `Math.round`: halves up.
pub fn js_round(x: f64) -> i64 {
    (x + 0.5).floor() as i64
}

/// What node `n`'s outcome `port` is called: an A/B test's paths with how likely each is.
pub fn port_label(n: Option<&WorkflowNode>, port: &str) -> String {
    if let Some(WorkflowNode::Split(s)) = n
        && let Some(i) = WORKFLOW_PATHS.iter().position(|p| *p == port)
    {
        return format!("{} · {}%", port.to_uppercase(), path_share(&s.weights, i));
    }
    port_name(port).to_string()
}

/// `PORT_LABELS[port] ?? port`.
pub fn port_name(port: &str) -> &str {
    match port {
        "out" => "then",
        "exhausted" => "out of rounds",
        "exists" => "had one",
        other => other,
    }
}

/// What a node's values and inputs are called on the canvas.
pub fn data_label(k: &str) -> &str {
    match k {
        "next" => "what happens next",
        "pr" => "pull request",
        "in1" => "1",
        "in2" => "2",
        "in3" => "3",
        "in4" => "4",
        "in5" => "5",
        "in6" => "6",
        "in7" => "7",
        "in8" => "8",
        other => other,
    }
}

/// A kind's icon and its tone (`KIND_STYLE`).
pub fn kind_style(kind: &str) -> (Icon, Hsla) {
    match kind {
        "trigger" => (Icon::Play, tw::emerald_400().into()),
        "condition" => (Icon::GitFork, tw::amber_400().into()),
        "agent" => (Icon::Bot, theme::accent().into()),
        "send_to_task" => (Icon::Send, tw::sky_400().into()),
        "open_pr" => (Icon::GitPullRequest, tw::teal_400().into()),
        "split" => (Icon::Split, tw::fuchsia_400().into()),
        "column" => (Icon::Columns3, tw::emerald_400().into()),
        "text" => (Icon::Type, tw::amber_300().into()),
        "task" => (Icon::ClipboardList, tw::amber_300().into()),
        "project_prompt" => (Icon::ScrollText, tw::amber_300().into()),
        "compose" => (Icon::Braces, tw::amber_300().into()),
        "join" => (Icon::Rows3, tw::amber_300().into()),
        _ => (Icon::ToggleLeft, tw::amber_300().into()),
    }
}

/// An input's own text, in a line, as its row on the canvas shows it when nothing is wired into it.
pub fn own_text(n: &WorkflowNode, input: &str) -> String {
    let own = match n {
        WorkflowNode::Column(c) => c.prompt.as_str(),
        WorkflowNode::Agent(a) => a.prompt.as_str(),
        WorkflowNode::SendToTask(s) => s.message.as_str(),
        WorkflowNode::OpenPr(p) => {
            if input == "title" {
                p.title.as_str()
            } else {
                p.body.as_str()
            }
        }
        _ => "",
    };
    first_line(own).to_string()
}

pub const TEMPLATES: &str = "{{task.key}}, {{task.title}}, {{task.description}}, {{branch}}, {{commit}}, {{workflow}}, {{issues}}, and {{<step id>.text}} or {{<step id>.issues}}";

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn graph(v: serde_json::Value) -> WorkflowGraph {
        serde_json::from_value(v).unwrap()
    }

    #[test]
    fn a_graph_reads_as_its_columns_and_steps() {
        let g = graph(json!({"nodes": [
            {"id": "work", "kind": "column", "status": "in_progress", "prompt": "", "x": 0, "y": 0},
            {"id": "pr", "kind": "open_pr", "title": "", "body": "", "x": 0, "y": 0},
            {"id": "review", "kind": "column", "status": "in_review", "prompt": "", "x": 0, "y": 0},
            {"id": "r", "kind": "agent", "name": "Reviewer", "prompt": "", "output": "verdict", "x": 0, "y": 0}
        ], "edges": []}));
        assert_eq!(
            graph_text(&g),
            "In progress → In review · pull request, Reviewer"
        );
        let blank = graph(
            json!({"nodes": [{"id": "start", "kind": "trigger", "on": "manual", "x": 0, "y": 0}], "edges": []}),
        );
        assert_eq!(graph_text(&blank), "When run by hand · no agent steps");
        assert_eq!(
            node_text(&g.nodes[0], Some(&g)),
            "The start prompt · until the agent's done"
        );
        assert_eq!(node_text(&g.nodes[2], Some(&g)), "When a task moves here");
    }

    #[test]
    fn a_split_shares_its_weights() {
        assert_eq!(path_share(&[70., 30.], 0), 70);
        assert_eq!(path_share(&[1., 2.], 0), 33);
        assert_eq!(path_share(&[0., 0.], 1), 0);
        let s: WorkflowNode = serde_json::from_value(
            json!({"id": "ab", "kind": "split", "weights": [50, 50], "each_run": true, "x": 0, "y": 0}),
        )
        .unwrap();
        assert_eq!(node_text(&s, None), "A 50% · B 50% · each run");
        assert_eq!(port_label(Some(&s), "b"), "B · 50%");
        assert_eq!(port_label(None, "exhausted"), "out of rounds");
    }
}
