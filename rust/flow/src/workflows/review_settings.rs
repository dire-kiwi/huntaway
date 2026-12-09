//! A project's Review tab as a workflow (apps/server/src/workflows/reviewSettings.ts): what turning `use_workflows` on
//! moves its automatic reviews, rounds of fixes and summaries into, as the web app's "From the Review tab" preset
//! draws them.

use huntaway_prompts::js::trim as js_trim;
use huntaway_protocol::contracts::{
    Status, WorkflowEdge, WorkflowGraph, WorkflowJoin, WorkflowNode, WorkflowOutput,
};
use huntaway_store::rows::json::Reviewer;
use huntaway_store::rows::profile::ProfileRow;
use huntaway_store::rows::project::ProjectRow;
use serde_json::{Value, json};

use super::check::{MAX_SKILLS, cut_bytes, model_ok, skill_name};
use super::graph::{MAX_AGENTS, MAX_ROUNDS, MAX_TEXT, agent_works, column_node};
use crate::review::model::{reviewers_for, summarizers_for};

/// What a summary step is asked to write, as the web app's presets have it.
pub const SUMMARY_PROMPT: &str = "Summarise what the work on {{task.key}} changed, for someone deciding whether to merge it: what it does and how, what was tested, and anything to check or decide before it's merged. Keep it short, with headings and lists where they help.";

const EFFORTS: &[&str] = &["minimal", "low", "medium", "high", "xhigh", "max", "ultra"];

fn node(v: Value) -> WorkflowNode {
    serde_json::from_value(v).expect("a node the board makes reads")
}

fn edge(from: &str, port: &str, to: &str) -> WorkflowEdge {
    WorkflowEdge {
        from: from.into(),
        port: port.into(),
        to: to.into(),
        input: None,
    }
}

/// Project `p`'s automatic reviews as a workflow's graph, or None with its automatic reviews off.
pub fn review_settings_graph(
    p: &ProjectRow,
    profile: Option<&ProfileRow>,
    configs: &[String],
) -> Option<WorkflowGraph> {
    if !p.auto_review {
        return None;
    }
    let reviewers: Vec<Reviewer> = reviewers_for(p, profile)
        .into_iter()
        .take(MAX_AGENTS)
        .collect();
    let summarizers: Vec<Reviewer> = if p.auto_summary {
        summarizers_for(p, profile)
            .into_iter()
            .take(MAX_AGENTS - reviewers.len())
            .collect()
    } else {
        vec![]
    };
    let agent = |r: &Reviewer, v: &mut serde_json::Map<String, Value>| {
        if let Some(c) = &r.claude_config_id
            && configs.contains(c)
        {
            v.insert("claude_config_id".into(), json!(c));
        }
        let model = r.model.as_deref().map(js_trim).unwrap_or("");
        if !model.is_empty() && model_ok(model) {
            v.insert("model".into(), json!(model));
        }
        let effort = r.effort.as_deref().map(js_trim).unwrap_or("");
        if !effort.is_empty() && EFFORTS.contains(&effort) {
            v.insert("effort".into(), json!(effort));
        }
        let skills: Vec<String> = r
            .skills
            .clone()
            .unwrap_or_default()
            .iter()
            .map(|s| skill_name(s))
            .filter(|s| !s.is_empty())
            .take(MAX_SKILLS)
            .collect();
        if !skills.is_empty() {
            v.insert("skills".into(), json!(skills));
        }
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
        node(
            json!({"id": "start", "kind": "column", "status": "in_review", "prompt": "", "x": 20, "y": 120}),
        ),
        node(json!({"id": "changed", "kind": "condition", "check": "changed", "x": 220, "y": 120})),
    ];
    let mut edges = vec![edge("start", "done", "changed")];
    for (i, r) in reviewers.iter().enumerate() {
        let id = reviewer_id(i);
        let mut v = serde_json::Map::new();
        v.insert("id".into(), json!(id));
        v.insert("kind".into(), json!("agent"));
        v.insert(
            "name".into(),
            json!(if several {
                format!("Reviewer {}", i + 1)
            } else {
                "Reviewer".into()
            }),
        );
        v.insert(
            "prompt".into(),
            json!(cut_bytes(r.prompt.as_deref().unwrap_or(""), MAX_TEXT)),
        );
        v.insert("output".into(), json!(WorkflowOutput::Verdict));
        v.insert("tab".into(), json!("Review"));
        agent(r, &mut v);
        v.insert("x".into(), json!(420));
        v.insert("y".into(), json!(40 + i * 120));
        nodes.push(node(Value::Object(v)));
        edges.push(edge("changed", "yes", &id));
        edges.push(edge(&id, "issues", "fix"));
    }
    nodes.push(node(json!({
        "id": "fix", "kind": "send_to_task", "message": "",
        "max_rounds": p.review_rounds.clamp(0, MAX_ROUNDS), "x": 640, "y": 30
    })));
    for (i, r) in summarizers.iter().enumerate() {
        let id = if summarizers.len() > 1 {
            format!("summary{}", i + 1)
        } else {
            "summary".into()
        };
        let name: String = js_trim(r.name.as_deref().unwrap_or(""))
            .chars()
            .take(60)
            .collect();
        let mut v = serde_json::Map::new();
        v.insert("id".into(), json!(id));
        v.insert("kind".into(), json!("agent"));
        v.insert(
            "name".into(),
            json!(if name.is_empty() {
                "Summary".into()
            } else {
                name
            }),
        );
        let prompt = match r.prompt.as_deref() {
            Some(p) if !p.is_empty() => p,
            _ => SUMMARY_PROMPT,
        };
        v.insert("prompt".into(), json!(cut_bytes(prompt, MAX_TEXT)));
        v.insert("output".into(), json!("text"));
        v.insert("tab".into(), json!("Summary"));
        agent(r, &mut v);
        if several {
            v.insert("join".into(), json!(WorkflowJoin::All));
        }
        v.insert("x".into(), json!(640));
        v.insert("y".into(), json!(190 + i * 110));
        nodes.push(node(Value::Object(v)));
        for k in 0..reviewers.len() {
            edges.push(edge(&reviewer_id(k), "pass", &id));
        }
    }
    Some(WorkflowGraph { nodes, edges })
}

/// Whether one of the workflows that's on has an In review step that does something.
pub fn has_review_step<'a>(workflows: impl IntoIterator<Item = (bool, &'a WorkflowGraph)>) -> bool {
    workflows.into_iter().any(|(enabled, g)| {
        let n = if enabled {
            column_node(g, Status::InReview)
        } else {
            None
        };
        n.is_some_and(|n| {
            agent_works(&WorkflowNode::Column(n.clone()), g)
                || g.edges.iter().any(|e| e.from == n.id && e.input.is_none())
        })
    })
}
