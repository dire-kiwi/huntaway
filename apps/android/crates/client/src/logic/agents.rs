//! The subagents of a thread (apps/web/src/components/task/thread/{subagentView,itemModel}.ts).

use std::collections::HashSet;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use serde_json::Value;

use super::badges::plural;
use super::board::epoch_ms;
use super::thread::is_open;
use crate::ThreadView;
use crate::model::Item;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Fate {
    #[default]
    Running,
    Completed,
    Failed,
    Stopped,
}

/// A subagent, by the call that started it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Subagent {
    pub id: String,
    pub description: String,
    pub prompt: String,
    pub agent_type: Option<String>,
    pub model: Option<String>,
    pub background: bool,
    pub fate: Fate,
    pub activity: Option<String>,
    pub summary: Option<String>,
    pub tool_uses: Option<u64>,
    /// Something it asked waits for an answer.
    pub asks: bool,
    pub started_at: Option<String>,
    pub ended_at: Option<String>,
    /// The subagent that started it.
    pub parent: Option<String>,
    /// The call itself, with what it brought back.
    pub call: Arc<Item>,
}

fn said<'a>(of: &'a Value, key: &str) -> Option<&'a str> {
    of.get(key)?.as_str().filter(|s| !s.is_empty())
}

impl Subagent {
    fn of(it: &Arc<Item>, running: bool, waiting: &HashSet<&str>) -> Self {
        let own = it.subagent.clone().unwrap_or_default();
        let fate = match (own.status.as_str(), it.status.as_str()) {
            ("running", _) | ("", "running" | "pending") => Fate::Running,
            ("completed", _) | ("", "completed") => Fate::Completed,
            ("stopped", _) => Fate::Stopped,
            _ => Fate::Failed,
        };
        let text = |s: &str| s.to_owned();
        let description = said(&it.metadata, "description").or(it.title.as_deref()).or_else(|| said(&it.input, "description"));
        Self {
            id: it.id.clone(),
            description: description.unwrap_or_default().to_owned(),
            prompt: said(&it.metadata, "prompt").or_else(|| said(&it.input, "prompt")).unwrap_or_default().to_owned(),
            agent_type: own.agent_type.filter(|t| !t.is_empty()).or_else(|| said(&it.input, "subagent_type").map(text)),
            model: own.model.filter(|t| !t.is_empty()).or_else(|| said(&it.input, "model").map(text)),
            background: own.background.unwrap_or_else(|| it.input.get("run_in_background") == Some(&Value::Bool(true))),
            fate: if !running && fate == Fate::Running { Fate::Stopped } else { fate },
            activity: own.activity.filter(|t| !t.is_empty()),
            summary: own.summary.filter(|t| !t.is_empty()),
            tool_uses: own.tool_uses.map(|n| n as u64),
            asks: waiting.contains(it.id.as_str()),
            started_at: it.created_at.clone(),
            ended_at: own.ended_at,
            parent: it.parent_id.clone(),
            call: it.clone(),
        }
    }

    pub fn running(&self) -> bool {
        self.fate == Fate::Running
    }

    pub fn title(&self) -> String {
        let first = || self.prompt.lines().next().unwrap_or_default().chars().take(80).collect::<String>();
        [self.description.clone(), first(), self.agent_type.clone().unwrap_or_default()]
            .into_iter()
            .find(|s| !s.is_empty())
            .unwrap_or_else(|| "Subagent".into())
    }

    pub fn kind(&self) -> &str {
        self.agent_type.as_deref().filter(|t| *t != "general-purpose").unwrap_or("Subagent")
    }

    pub fn uses_said(&self) -> Option<String> {
        self.tool_uses.map(|n| plural(n as usize, "tool use"))
    }

    /// How long it took, once it is over.
    pub fn took(&self) -> Option<String> {
        let ms = epoch_ms(self.ended_at.as_deref()?)? - epoch_ms(self.started_at.as_deref()?)?;
        let sec = (ms + 500) / 1000;
        (ms >= 0).then(|| if sec < 60 { format!("{sec}s") } else { format!("{}m {}s", sec / 60, sec % 60) })
    }

    /// What it reported to the agent that started it.
    pub fn report(&self) -> Option<String> {
        const MARKER: &str = "The report follows:\n";
        let Some(result) = self.call.result.as_ref().filter(|_| !self.background) else { return self.summary.clone() };
        Some(match result.content.split_once(MARKER) {
            None => result.content.clone(),
            Some((_, report)) => report.split('\n').map(|l| l.strip_prefix("  ").unwrap_or(l)).collect::<Vec<_>>().join("\n"),
        })
    }
}

impl Hash for Subagent {
    fn hash<H: Hasher>(&self, h: &mut H) {
        (&self.id, self.fate, self.asks, &self.activity, &self.summary, self.tool_uses, &self.ended_at, &self.model, Arc::as_ptr(&self.call)).hash(h);
    }
}

/// The subagents of a thread, in the order they were started. Those whose agent is gone are stopped.
pub fn subagents(view: &ThreadView, running: bool) -> Vec<Subagent> {
    let waiting: HashSet<&str> = view.requests.iter().filter(|r| is_open(r)).filter_map(|r| r.parent_id.as_deref()).collect();
    let calls = view.context.iter().chain(&view.items).filter(|it| it.kind_of == "tool_call" && it.kind == "subagent");
    calls.map(|it| Subagent::of(it, running, &waiting)).collect()
}

/// As the lists have them: those at work, then the last one first.
pub fn listed(all: &[Subagent]) -> Vec<&Subagent> {
    let mut list: Vec<&Subagent> = all.iter().rev().collect();
    list.sort_by_key(|s| !s.running());
    list
}

pub fn counts_said(all: &[Subagent]) -> String {
    let running = all.iter().filter(|s| s.running()).count();
    let done = all.len() - running;
    let said = [(running, "running"), (done, "done")].into_iter().filter(|(n, _)| *n > 0).map(|(n, what)| format!("{n} {what}"));
    said.collect::<Vec<_>>().join(" · ")
}

/// `id` and those it was started by, from the inside out.
pub fn lineage<'a>(all: &'a [Subagent], id: &str) -> Vec<&'a Subagent> {
    let mut out: Vec<&Subagent> = Vec::new();
    let mut next = all.iter().find(|s| s.id == id);
    while let Some(now) = next.filter(|n| !out.iter().any(|o| o.id == n.id)) {
        out.push(now);
        next = now.parent.as_ref().and_then(|p| all.iter().find(|s| s.id == *p));
    }
    out
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn view(items: Value, requests: Value) -> ThreadView {
        let arcs = |v: Value| serde_json::from_value::<Vec<Item>>(v).unwrap().into_iter().map(Arc::new).collect();
        let requests: Vec<crate::model::Request> = serde_json::from_value(requests).unwrap();
        ThreadView { items: arcs(items), requests: requests.into_iter().map(Arc::new).collect(), ..ThreadView::default() }
    }

    fn call(id: &str, more: Value) -> Value {
        let mut v = json!({ "id": id, "type": "tool_call", "kind": "subagent", "status": "running", "created_at": "2026-01-01T00:00:00.000Z" });
        v.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        v
    }

    #[test]
    fn a_subagent_is_read_from_its_call() {
        let v = view(
            json!([
                call(
                    "a",
                    json!({ "input": { "description": "Look around", "subagent_type": "Explore" }, "subagent": { "status": "running", "tool_uses": 2 } })
                ),
                call("b", json!({ "parent_id": "a", "input": { "prompt": "Count\nthem" } })),
                call(
                    "c",
                    json!({ "status": "completed", "subagent": { "status": "completed", "ended_at": "2026-01-01T00:01:05.000Z" },
                                  "result": { "content": "It ended. The report follows:\n  All\n  good" } })
                ),
            ]),
            json!([{ "id": "r", "type": "permission", "parent_id": "b" }]),
        );
        let all = subagents(&v, true);
        assert_eq!((all[0].title().as_str(), all[0].kind(), all[0].uses_said().as_deref()), ("Look around", "Explore", Some("2 tool uses")));
        assert_eq!((all[1].title().as_str(), all[1].kind(), all[1].asks), ("Count", "Subagent", true));
        assert_eq!((all[2].took().as_deref(), all[2].report().as_deref()), (Some("1m 5s"), Some("All\ngood")));
        assert_eq!(counts_said(&all), "2 running · 1 done");
        assert_eq!(listed(&all).iter().map(|s| s.id.as_str()).collect::<Vec<_>>(), ["b", "a", "c"]);
        assert_eq!(lineage(&all, "b").iter().map(|s| s.id.as_str()).collect::<Vec<_>>(), ["b", "a"]);
        assert_eq!(subagents(&v, false)[0].fate, Fate::Stopped, "its agent is gone");
    }
}
