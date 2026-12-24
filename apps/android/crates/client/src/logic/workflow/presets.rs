//! Workflows to begin from (apps/web/src/components/settings/workflows/presets.ts).

use serde_json::{Map, Value, json};

use super::{Edge, Graph, Node};
use crate::model::Reviewer;

/// What a project, or its profile, has set of reviews.
#[derive(Clone, Debug, Default)]
pub struct Source {
    pub reviewers: Vec<Reviewer>,
    pub summarizers: Vec<Reviewer>,
    pub auto_review: bool,
    pub auto_summary: bool,
    pub review_rounds: u32,
}

pub struct Preset {
    pub name: &'static str,
    /// What the workflow is called, when that isn't the preset's name.
    pub title: &'static str,
    pub hint: &'static str,
    /// It does what the board would, which is then turned off.
    pub replaces_board: bool,
    pub graph: fn(&Source) -> Graph,
}

const SUMMARY: &str = "Summarise what the work on {{task.key}} changed, for someone deciding whether to merge it: what it does and how, what was tested, and anything to check or decide before it's merged. Keep it short, with headings and lists where they help.";

pub(super) fn node(id: &str, x: f64, y: f64, all: Value) -> Node {
    let mut more = if let Value::Object(all) = all { all } else { Map::new() };
    let kind = more.remove("kind").and_then(|k| k.as_str().map(str::to_owned)).unwrap_or_default();
    Node { id: id.to_owned(), kind, x, y, more }
}

fn column(id: &str, status: &str, x: f64, y: f64) -> Node {
    node(id, x, y, json!({ "kind": "column", "status": status, "prompt": "" }))
}

fn check(id: &str, check: &str, x: f64, y: f64) -> Node {
    node(id, x, y, json!({ "kind": "condition", "check": check }))
}

fn pull_request(x: f64, y: f64) -> Node {
    node("pr", x, y, json!({ "kind": "open_pr", "title": "", "body": "" }))
}

fn fix(rounds: u32, x: f64, y: f64) -> Node {
    node("fix", x, y, json!({ "kind": "send_to_task", "message": "", "max_rounds": rounds }))
}

fn reviewer(x: f64, y: f64) -> Node {
    node("reviewer", x, y, json!({ "kind": "agent", "name": "Reviewer", "prompt": "", "output": "verdict", "tab": "Review", "skills": [] }))
}

fn summary(x: f64, y: f64) -> Node {
    node("summary", x, y, json!({ "kind": "agent", "name": "Summary", "prompt": SUMMARY, "output": "text", "tab": "Summary", "skills": [] }))
}

fn edge(from: &str, port: &str, to: &str) -> Edge {
    Edge { from: from.into(), port: port.into(), to: to.into(), input: None }
}

fn edges(all: &[(&str, &str, &str)]) -> Vec<Edge> {
    all.iter().map(|(from, port, to)| edge(from, port, to)).collect()
}

const OPENS_PR: [(&str, &str, &str); 5] =
    [("commits", "yes", "pr"), ("commits", "no", "review"), ("pr", "opened", "review"), ("pr", "exists", "review"), ("pr", "failed", "attention")];

/// A step with what is set of one that reviews or sums up.
fn agent(id: &str, x: f64, y: f64, r: &Reviewer, mut all: Value) -> Node {
    for (key, own) in [("claude_config_id", &r.claude_config_id), ("model", &r.model), ("effort", &r.effort)] {
        if let Some(own) = own.as_ref().filter(|o| !o.is_empty()) {
            all[key] = json!(own);
        }
    }
    all["kind"] = "agent".into();
    all["skills"] = json!(r.skills.clone().unwrap_or_default());
    node(id, x, y, all)
}

/// Those set, or one that is the task's own.
fn some(all: &[Reviewer]) -> Vec<Reviewer> {
    if all.is_empty() { vec![Reviewer::default()] } else { all.to_vec() }
}

fn of_reviews(p: &Source) -> Graph {
    let reviewers = some(&p.reviewers);
    let many = reviewers.len() > 1;
    let mut nodes = vec![column("start", "in_review", 20.0, 120.0), check("changed", "changed", 220.0, 120.0)];
    let mut edges = vec![edge("start", "done", "changed")];
    let id_of = |i: usize| if many { format!("reviewer{}", i + 1) } else { "reviewer".to_owned() };
    for (i, r) in reviewers.iter().enumerate() {
        let id = id_of(i);
        let name = if many { format!("Reviewer {}", i + 1) } else { "Reviewer".to_owned() };
        let all = json!({ "name": name, "prompt": r.prompt.clone().unwrap_or_default(), "output": "verdict", "tab": "Review" });
        nodes.push(agent(&id, 420.0, 40.0 + i as f64 * 120.0, r, all));
        edges.extend([edge("changed", "yes", &id), edge(&id, "issues", "fix")]);
    }
    nodes.push(fix(p.review_rounds, 640.0, 30.0));
    if p.auto_summary {
        let summarizers = some(&p.summarizers);
        for (i, r) in summarizers.iter().enumerate() {
            let id = if summarizers.len() > 1 { format!("summary{}", i + 1) } else { "summary".to_owned() };
            let own = |said: &Option<String>, or: &str| said.clone().filter(|s| !s.is_empty()).unwrap_or_else(|| or.to_owned());
            let mut all = json!({ "name": own(&r.name, "Summary"), "prompt": own(&r.prompt, SUMMARY), "output": "text", "tab": "Summary" });
            if many {
                all["join"] = "all".into();
            }
            nodes.push(agent(&id, 640.0, 190.0 + i as f64 * 110.0, r, all));
            edges.extend((0..reviewers.len()).map(|k| edge(&id_of(k), "pass", &id)));
        }
    }
    Graph { nodes, edges }
}

fn of_board(p: &Source) -> Graph {
    let mut nodes = vec![
        column("work", "in_progress", 20.0, 120.0),
        column("review", "in_review", 240.0, 120.0),
        column("merge", "ready_for_merge", 20.0, 300.0),
        column("done", "done", 240.0, 300.0),
    ];
    let mut all = edges(&[("work", "done", "review"), ("merge", "done", "done")]);
    if p.auto_review {
        let review = of_reviews(p);
        nodes.push(check("commits", "has_commits", 440.0, 120.0));
        nodes.extend(review.nodes.into_iter().filter(|n| n.id != "start").map(|n| Node { x: n.x + 440.0, ..n }));
        all.push(edge("review", "done", "commits"));
        all.extend(review.edges.into_iter().filter(|e| e.from != "start"));
        all.push(edge("commits", "yes", "changed"));
    }
    Graph { nodes, edges: all }
}

fn work_and_review(_: &Source) -> Graph {
    let nodes = vec![
        column("work", "in_progress", 20.0, 120.0),
        check("commits", "has_commits", 220.0, 120.0),
        pull_request(420.0, 40.0),
        column("review", "in_review", 650.0, 120.0),
        reviewer(870.0, 120.0),
        fix(2, 1090.0, 40.0),
        summary(1090.0, 190.0),
        column("attention", "needs_attention", 650.0, 280.0),
    ];
    let mut all = edges(&[("work", "done", "commits")]);
    all.extend(edges(&OPENS_PR));
    all.extend(edges(&[("review", "done", "reviewer"), ("reviewer", "issues", "fix"), ("reviewer", "pass", "summary")]));
    Graph { nodes, edges: all }
}

fn pull_request_when_done(_: &Source) -> Graph {
    let nodes = vec![
        column("start", "in_progress", 20.0, 120.0),
        check("commits", "has_commits", 220.0, 120.0),
        pull_request(420.0, 40.0),
        column("review", "in_review", 650.0, 20.0),
        column("attention", "needs_attention", 650.0, 150.0),
    ];
    let mut all = edges(&[("start", "done", "commits")]);
    all.extend(edges(&OPENS_PR));
    Graph { nodes, edges: all }
}

fn summary_and_skill(_: &Source) -> Graph {
    let skill = json!({
        "kind": "agent", "name": "Skill", "prompt": "Process the summary above with your skill.", "output": "text", "tab": "Skill", "skills": [], "input_only": true,
    });
    let nodes = vec![column("start", "in_review", 20.0, 120.0), summary(220.0, 120.0), node("skill", 440.0, 120.0, skill)];
    Graph { nodes, edges: edges(&[("start", "done", "summary"), ("summary", "done", "skill")]) }
}

fn review_and_summary(_: &Source) -> Graph {
    let nodes = vec![
        column("start", "in_review", 20.0, 120.0),
        check("changed", "changed", 220.0, 120.0),
        reviewer(420.0, 100.0),
        fix(2, 640.0, 30.0),
        summary(640.0, 190.0),
    ];
    let all = [("start", "done", "changed"), ("changed", "yes", "reviewer"), ("reviewer", "issues", "fix"), ("reviewer", "pass", "summary")];
    Graph { nodes, edges: edges(&all) }
}

fn blank(_: &Source) -> Graph {
    Graph { nodes: vec![node("start", 20.0, 120.0, json!({ "kind": "trigger", "on": "manual" }))], edges: Vec::new() }
}

pub const PRESETS: [Preset; 7] = [
    Preset {
        name: "Board's default",
        title: "The board's default",
        hint: "What the board does with this project's tasks without workflows, as one to change: In progress with the start prompt, then In review, where the Review tab's reviewers review the work, send its issues back for its rounds of fixes, and its summarizers summarise it once it passes, and Ready for merge with the merge prompt. Creating it switches the project to use workflows instead of the board's default.",
        replaces_board: true,
        graph: of_board,
    },
    Preset {
        name: "Work, PR and review",
        title: "Work, pull request and review",
        hint: "A task's way across the board: the agent works in In progress, then the board opens its pull request and moves it to In review, where a reviewer sends the issues it finds back to the agent (which goes round again) or, once it passes, a summary is written.",
        replaces_board: false,
        graph: work_and_review,
    },
    Preset {
        name: "Open a PR when done",
        title: "Open a pull request, then review",
        hint: "When the task's agent is done in In progress, open a pull request for its branch (if it has commits of its own) and move the task to In review.",
        replaces_board: false,
        graph: pull_request_when_done,
    },
    Preset {
        name: "Summarise, then a skill",
        title: "Summarise, then a skill",
        hint: "When a task moves to In review, summarise its changes, then have another agent process that summary with a skill, in a fresh context.",
        replaces_board: false,
        graph: summary_and_skill,
    },
    Preset {
        name: "From the Review tab",
        title: "Review and summarise",
        hint: "The reviewers, fix rounds and summarizers of this project's Review tab (or its profile's), as a workflow. Creating it (on) switches the project to use workflows, so the board's reviews don't run as well.",
        replaces_board: true,
        graph: of_reviews,
    },
    Preset { name: "Review and summarise", title: "Review and summarise", hint: "", replaces_board: false, graph: review_and_summary },
    Preset { name: "New workflow", title: "", hint: "", replaces_board: false, graph: blank },
];

#[cfg(test)]
mod tests {
    use super::*;

    fn of(name: &str, p: &Source) -> Graph {
        (PRESETS.iter().find(|x| x.name == name).unwrap().graph)(p)
    }

    #[test]
    fn every_line_of_a_preset_joins_two_steps() {
        let two = vec![Reviewer::default(), Reviewer { model: Some("opus".into()), prompt: Some("Look".into()), ..Reviewer::default() }];
        let p = Source { reviewers: two.clone(), summarizers: two, auto_review: true, auto_summary: true, review_rounds: 3 };
        for preset in &PRESETS {
            let g = (preset.graph)(&p);
            for e in &g.edges {
                let from = g.node(&e.from).unwrap_or_else(|| panic!("{} of {}", e.from, preset.name));
                assert!(g.node(&e.to).is_some() && from.ports().contains(&e.port), "{e:?} of {}", preset.name);
            }
            assert!(g.nodes.iter().all(|n| !n.kind.is_empty()), "{}", preset.name);
        }
    }

    #[test]
    fn the_projects_reviewers_become_steps() {
        let reviewers = vec![Reviewer::default(), Reviewer { model: Some("opus".into()), skills: Some(vec!["x".into()]), ..Reviewer::default() }];
        let g = of("From the Review tab", &Source { reviewers, auto_summary: true, review_rounds: 4, ..Source::default() });
        let second = g.node("reviewer2").unwrap();
        assert_eq!((second.said("name"), second.said("model"), second.list("skills")), ("Reviewer 2", "opus", vec!["x".to_owned()]));
        assert_eq!(g.node("fix").unwrap().num("max_rounds"), 4.0);
        assert_eq!(g.node("summary").unwrap().said("join"), "all", "it waits for both");
        assert_eq!(g.edges.iter().filter(|e| e.to == "summary").count(), 2);
    }

    #[test]
    fn the_boards_default_reviews_only_where_the_project_does() {
        assert!(!of("Board's default", &Source::default()).reviews());
        let g = of("Board's default", &Source { auto_review: true, ..Source::default() });
        assert!(g.reviews() && g.node("start").is_none());
        assert_eq!(g.node("changed").unwrap().x, 660.0);
    }
}
