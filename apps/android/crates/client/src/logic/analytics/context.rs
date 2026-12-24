//! How much context agents' turns held, and the compactions (apps/web/src/components/task/contextStatsData.ts).

use std::collections::{HashMap, HashSet};

use serde::Deserialize;

use super::{Names, ProjectRow, Target, TaskRow};
use crate::logic::board::epoch_ms;

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct Row {
    at: String,
    task_id: String,
    kind: String,
    tokens: Option<f64>,
    start_tokens: Option<f64>,
    post_tokens: Option<f64>,
    source: Option<String>,
    cost_usd: Option<f64>,
    duration_ms: Option<f64>,
}

/// What `analytics.contextStats` answers with.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Report {
    stats: Vec<Row>,
    tasks: Vec<TaskRow>,
    projects: Vec<ProjectRow>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Turn {
    pub at: i64,
    pub task: String,
    pub tokens: f64,
    pub start: Option<f64>,
    pub cost: Option<f64>,
}

/// Who had a session compacted.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Source {
    Idle,
    User,
    Auto,
}

impl Source {
    pub const ALL: [Self; 3] = [Self::Idle, Self::User, Self::Auto];

    pub fn label(self) -> &'static str {
        match self {
            Self::Idle => "Idle",
            Self::User => "/compact",
            Self::Auto => "Agent's own",
        }
    }

    pub fn hint(self) -> &'static str {
        match self {
            Self::Idle => "The board compacted the session after it sat idle",
            Self::User => "Someone sent /compact",
            Self::Auto => "The agent compacted by itself as its context filled up",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Compaction {
    pub at: i64,
    pub task: String,
    pub source: Source,
    pub tokens: Option<f64>,
    pub post: Option<f64>,
    pub took: Option<f64>,
}

#[derive(Clone, Debug, Default)]
pub struct Context {
    pub names: Names,
    pub turns: Vec<Turn>,
    pub compactions: Vec<Compaction>,
}

/// What of the reports is of `project`.
pub fn context(reports: &[(&Target, &Report)], project: Option<&str>) -> Context {
    let mut out = Context::default();
    for (target, r) in reports {
        out.names.add(target, &r.projects, &r.tasks);
        for x in &r.stats {
            let Some(at) = epoch_ms(&x.at) else { continue };
            let task = x.task_id.clone();
            match (x.kind.as_str(), x.tokens) {
                ("turn", Some(tokens)) => out.turns.push(Turn { at, task, tokens, start: x.start_tokens, cost: x.cost_usd }),
                ("compact", tokens) => {
                    let source = match x.source.as_deref() {
                        Some("idle") => Source::Idle,
                        Some("auto") => Source::Auto,
                        _ => Source::User,
                    };
                    out.compactions.push(Compaction { at, task, source, tokens, post: x.post_tokens, took: x.duration_ms });
                }
                _ => {}
            }
        }
    }
    let names = &out.names;
    out.turns.retain(|t| names.keeps(&t.task, None, project));
    out.compactions.retain(|c| names.keeps(&c.task, None, project));
    out.turns.sort_by_key(|t| t.at);
    out.compactions.sort_by_key(|c| c.at);
    out
}

/// The value that so much of `values` is at or under.
pub fn percentile(mut values: Vec<f64>, p: f64) -> Option<f64> {
    values.sort_by(f64::total_cmp);
    let at = ((p * values.len() as f64).ceil() as usize).saturating_sub(1);
    values.get(at.min(values.len().saturating_sub(1))).copied()
}

const EDGES: [f64; 9] = [0.0, 25_000.0, 50_000.0, 100_000.0, 150_000.0, 200_000.0, 300_000.0, 500_000.0, 750_000.0];
const LIMITS: [f64; 6] = [50_000.0, 100_000.0, 150_000.0, 200_000.0, 300_000.0, 500_000.0];

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Bucket {
    pub from: f64,
    pub to: Option<f64>,
    pub turns: usize,
    pub cost: f64,
}

pub fn histogram(turns: &[Turn]) -> Vec<Bucket> {
    let mut out: Vec<Bucket> = EDGES.iter().enumerate().map(|(i, from)| Bucket { from: *from, to: EDGES.get(i + 1).copied(), ..Bucket::default() }).collect();
    for t in turns {
        let at = EDGES.iter().rposition(|edge| t.tokens >= *edge).unwrap_or(0);
        out[at].turns += 1;
        out[at].cost += t.cost.unwrap_or(0.0);
    }
    out
}

/// What compacting past a size would have come to.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Limit {
    pub limit: f64,
    pub turns: usize,
    pub tasks: usize,
    /// Of the turns that began past it.
    pub cost: f64,
    pub compactions: usize,
}

pub fn cost(turns: &[Turn]) -> f64 {
    turns.iter().filter_map(|t| t.cost).sum()
}

pub fn limits(turns: &[Turn], compactions: &[Compaction]) -> Vec<Limit> {
    let of = |limit: f64| {
        let past = || turns.iter().filter(|t| t.tokens > limit);
        Limit {
            limit,
            turns: past().count(),
            tasks: past().map(|t| &t.task).collect::<HashSet<_>>().len(),
            cost: turns.iter().filter(|t| t.start.unwrap_or(0.0) > limit).filter_map(|t| t.cost).sum(),
            compactions: compactions.iter().filter(|c| c.source != Source::Auto && c.tokens.unwrap_or(0.0) > limit).count(),
        }
    };
    LIMITS.into_iter().map(of).collect()
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct TaskContext {
    pub task: String,
    pub turns: usize,
    pub peak: f64,
    pub last: Option<f64>,
    pub compactions: usize,
    pub cost: f64,
}

/// By thread, the biggest context first.
pub fn by_task(turns: &[Turn], compactions: &[Compaction]) -> Vec<TaskContext> {
    let mut all: HashMap<&str, TaskContext> = HashMap::new();
    let fresh = |id: &str| TaskContext { task: id.to_owned(), ..TaskContext::default() };
    for t in turns {
        let r = all.entry(&t.task).or_insert_with(|| fresh(&t.task));
        r.turns += 1;
        (r.peak, r.last) = (r.peak.max(t.tokens), Some(t.tokens));
        r.cost += t.cost.unwrap_or(0.0);
    }
    for c in compactions {
        let r = all.entry(&c.task).or_insert_with(|| fresh(&c.task));
        r.compactions += 1;
        r.peak = r.peak.max(c.tokens.unwrap_or(0.0));
    }
    let mut all: Vec<_> = all.into_values().collect();
    all.sort_by(|a, b| b.peak.total_cmp(&a.peak).then_with(|| a.task.cmp(&b.task)));
    all
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::logic::analytics::tests::target;

    fn read() -> Context {
        let turn = |at: &str, task: &str, tokens: u32, start: u32| json!({ "at": at, "task_id": task, "kind": "turn", "tokens": tokens, "start_tokens": start, "cost_usd": 0.5 });
        let report: Report = serde_json::from_value(json!({
            "stats": [
                turn("2026-12-22T11:00:00Z", "a", 160_000, 120_000), turn("2026-12-22T10:00:00Z", "a", 120_000, 20_000),
                turn("2026-12-22T10:00:00Z", "b", 9_000, 0),
                { "at": "2026-12-22T12:00:00Z", "task_id": "a", "kind": "compact", "source": "idle", "tokens": 170_000, "post_tokens": 12_000, "duration_ms": 9000 },
                { "at": "2026-12-22T12:00:00Z", "task_id": "b", "kind": "compact", "source": "auto", "tokens": 210_000 },
                { "at": "2026-12-22T12:00:00Z", "task_id": "b", "kind": "turn", "tokens": null },
            ],
            "tasks": [{ "id": "a", "project_id": "p", "kind": "task", "number": 7, "title": "A", "status": "done" }],
            "projects": [{ "id": "p", "name": "Demo", "key": "DE" }],
        }))
        .unwrap();
        context(&[(&target("Work"), &report)], None)
    }

    #[test]
    fn contexts_are_told_by_their_size() {
        let c = read();
        assert_eq!((c.turns.len(), c.compactions.len(), c.turns[2].tokens), (3, 2, 160_000.0));
        assert_eq!(histogram(&c.turns).iter().map(|b| b.turns).collect::<Vec<_>>(), [1, 0, 0, 1, 1, 0, 0, 0, 0]);
        let at = limits(&c.turns, &c.compactions)[1];
        assert_eq!((at.limit, at.turns, at.tasks, at.cost, at.compactions), (100_000.0, 2, 1, 0.5, 1));
        let tasks = by_task(&c.turns, &c.compactions);
        assert_eq!((tasks[0].task.as_str(), tasks[0].peak, tasks[0].last), ("b", 210_000.0, Some(9_000.0)));
        assert_eq!((tasks[1].turns, tasks[1].compactions, tasks[1].last), (2, 1, Some(160_000.0)));
    }

    #[test]
    fn percentiles_are_values_there_are() {
        let of = |p| percentile(vec![3.0, 1.0, 2.0, 4.0], p);
        assert_eq!((of(0.5), of(0.9), of(0.0), percentile(Vec::new(), 0.5)), (Some(2.0), Some(4.0), Some(1.0), None));
    }
}
