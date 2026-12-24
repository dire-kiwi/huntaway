//! What can be written between `{{` and `}}` of a step's text (apps/web/src/templateCompletion.ts).

use super::Graph;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Named {
    pub name: String,
    pub label: String,
}

const VALUES: [(&str, &str); 7] = [
    ("task.key", "The task's key"),
    ("task.title", "The task's title"),
    ("task.description", "The task's description"),
    ("branch", "The task's branch"),
    ("commit", "The commit the run is on"),
    ("workflow", "The workflow's name"),
    ("issues", "The issues the run's verdict steps found"),
];

/// Those there are in a step of `graph`.
pub fn values(graph: &Graph, me: &str) -> Vec<Named> {
    let mut all: Vec<Named> = VALUES.iter().map(|(n, l)| Named { name: (*n).into(), label: (*l).into() }).collect();
    let mut add = |id: &str, what: &str, label: String| all.push(Named { name: format!("{id}.{what}"), label });
    for n in graph.nodes.iter().filter(|n| n.id != me) {
        let name = n.more.get("name").and_then(|v| v.as_str()).unwrap_or(&n.id);
        match n.kind.as_str() {
            "agent" if n.said("output") == "verdict" => {
                add(&n.id, "text", format!("{name}'s summary"));
                add(&n.id, "issues", format!("The issues {name} found"));
                add(&n.id, "verdict", format!("{name}'s verdict: pass or issues"));
            }
            "agent" => add(&n.id, "text", format!("{name}'s last message")),
            "open_pr" => add(&n.id, "text", "The pull request's address".into()),
            "split" => add(&n.id, "path", "The path the A/B test took: A, B…".into()),
            _ => {}
        }
    }
    all
}

fn is_name(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-')
}

/// What is being written, and where its `{{` is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Typed {
    pub start: usize,
    pub query: String,
}

pub fn typed(text: &str, caret: usize) -> Option<Typed> {
    let before = text.get(..caret)?;
    let start = before.rfind("{{")?;
    let query = before[start + 2..].trim_start();
    query.chars().all(is_name).then(|| Typed { start, query: query.to_owned() })
}

/// Those that begin with it, then those that have it elsewhere.
pub fn matches(values: Vec<Named>, query: &str) -> Vec<Named> {
    let q = query.to_lowercase();
    let (mut first, rest): (Vec<Named>, Vec<Named>) = values.into_iter().partition(|v| v.name.to_lowercase().starts_with(&q));
    first.extend(rest.into_iter().filter(|v| v.name.to_lowercase().contains(&q)));
    first
}

/// The text with `name` in place of what is written of it, and where the caret goes.
pub fn put(text: &str, caret: usize, start: usize, name: &str) -> (String, usize) {
    let after = &text[caret..];
    let rest = after.trim_start_matches(is_name).trim_start();
    // The end of one that was there already.
    let after = rest.strip_prefix("}}").unwrap_or(after);
    let made = format!("{{{{{name}}}}}");
    (format!("{}{made}{after}", &text[..start]), start + made.len())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn the_steps_before_give_values() {
        let nodes = json!([
            { "id": "me", "kind": "agent", "name": "Me", "output": "text" },
            { "id": "rev", "kind": "agent", "name": "Reviewer", "output": "verdict" },
            { "id": "pr", "kind": "open_pr" },
            { "id": "ab", "kind": "split", "weights": [1, 1] },
            { "id": "t", "kind": "text" },
        ]);
        let g: Graph = serde_json::from_value(json!({ "nodes": nodes, "edges": [] })).unwrap();
        let names: Vec<String> = values(&g, "me").into_iter().skip(VALUES.len()).map(|v| v.name).collect();
        assert_eq!(names, ["rev.text", "rev.issues", "rev.verdict", "pr.text", "ab.path"]);
        assert_eq!(values(&g, "rev").last().unwrap().label, "The path the A/B test took: A, B…");
    }

    #[test]
    fn what_is_written_after_two_braces_is_looked_for() {
        assert_eq!(typed("é {{ task.k", 12), Some(Typed { start: 3, query: "task.k".into() }));
        assert_eq!(typed("{{a}} b", 7), None, "it was ended");
        assert_eq!(typed("{{a b", 5), None);
        assert_eq!(typed("a", 1), None);
        let found: Vec<String> = matches(values(&Graph::default(), ""), "T").into_iter().map(|v| v.name).collect();
        assert_eq!(found, ["task.key", "task.title", "task.description", "commit"]);
    }

    #[test]
    fn a_name_takes_the_place_of_what_was_written() {
        assert_eq!(put("a {{ta b", 6, 2, "task.key"), ("a {{task.key}} b".into(), 14));
        assert_eq!(put("{{ta.x }} b", 4, 0, "branch"), ("{{branch}} b".into(), 10), "its end isn't written twice");
        assert_eq!(put("{{ta", 4, 0, "branch"), ("{{branch}}".into(), 10));
    }
}
