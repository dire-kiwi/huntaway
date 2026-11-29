//! How big threads' contexts get and when they're compacted (task/contextStatsData.ts, analytics.ts's `contextOf`):
//! each turn's end says how big a context the next prompt starts from, and each compaction how big it had got.

use huntaway_protocol::rpc::analytics::ContextReport;
use indexmap::IndexMap;

use super::model::{Answered, Named, millis_of};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompactSource {
    Idle,
    User,
    Auto,
}

pub const SOURCES: [CompactSource; 3] = [
    CompactSource::Idle,
    CompactSource::User,
    CompactSource::Auto,
];

impl CompactSource {
    /// Who compacted; none (or one this board doesn't know) is someone's /compact.
    pub fn of(source: Option<&str>) -> Self {
        match source {
            Some("idle") => CompactSource::Idle,
            Some("auto") => CompactSource::Auto,
            _ => CompactSource::User,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            CompactSource::Idle => "Idle",
            CompactSource::User => "/compact",
            CompactSource::Auto => "Agent's own",
        }
    }
    pub fn hint(self) -> &'static str {
        match self {
            CompactSource::Idle => "The board compacted the session after it sat idle",
            CompactSource::User => "Someone sent /compact",
            CompactSource::Auto => "The agent compacted by itself as its context filled up",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct CTurn {
    pub at: i64,
    pub task_id: String,
    /// The context the turn left.
    pub tokens: i64,
    /// What its first request to the model held: the context it started from.
    pub start_tokens: Option<i64>,
    pub max_tokens: Option<i64>,
    /// What the turn cost, when the agent reports it.
    pub cost: Option<f64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CCompaction {
    pub at: i64,
    pub task_id: String,
    pub source: CompactSource,
    /// The context before it, if known.
    pub tokens: Option<i64>,
    /// After it, if the agent says.
    pub post_tokens: Option<i64>,
    pub duration_ms: Option<i64>,
}

/// Context sizes at the end of each turn and compactions, in range.
#[derive(Debug, Clone, PartialEq)]
pub struct ContextData {
    pub from: i64,
    pub to: i64,
    pub turns: Vec<CTurn>,
    pub compactions: Vec<CCompaction>,
    pub named: Named,
    pub errors: Vec<String>,
}

/// The context sizes and compactions in each host's reports on its profiles.
pub fn context_of(
    from: i64,
    to: i64,
    reports: &[Answered<ContextReport>],
    errors: Vec<String>,
) -> ContextData {
    let mut out = ContextData {
        from,
        to,
        turns: vec![],
        compactions: vec![],
        named: Named::default(),
        errors,
    };
    for r in reports {
        out.named
            .add(&r.target, &r.report.projects, &r.report.tasks);
        for x in &r.report.stats {
            let at = millis_of(&x.at).unwrap_or(0);
            match (x.kind.as_str(), x.tokens) {
                ("turn", Some(tokens)) => out.turns.push(CTurn {
                    at,
                    task_id: x.task_id.clone(),
                    tokens,
                    start_tokens: x.start_tokens,
                    max_tokens: x.max_tokens,
                    cost: x.cost_usd,
                }),
                ("compact", _) => out.compactions.push(CCompaction {
                    at,
                    task_id: x.task_id.clone(),
                    source: CompactSource::of(x.source.as_deref()),
                    tokens: x.tokens,
                    post_tokens: x.post_tokens,
                    duration_ms: x.duration_ms,
                }),
                _ => {}
            }
        }
    }
    out.turns.sort_by_key(|t| t.at);
    out.compactions.sort_by_key(|c| c.at);
    out
}

/// Upper edges of the histogram's buckets; the last one is open.
pub const BUCKET_EDGES: [i64; 8] = [
    25_000, 50_000, 100_000, 150_000, 200_000, 300_000, 500_000, 750_000,
];

/// Sizes to ask "what if threads were compacted past this?" about.
pub const LIMITS: [i64; 6] = [50_000, 100_000, 150_000, 200_000, 300_000, 500_000];

/// e.g. "950", "12k", "1.2M".
pub fn tokens(n: f64) -> String {
    let round = super::model::js_round;
    if n < 1000. {
        return format!("{}", round(n));
    }
    if n < 1_000_000. {
        return format!("{}k", round(n / 1000.));
    }
    let digits = if n < 10_000_000. { 1 } else { 0 };
    let s = format!("{:.*}", digits, n / 1_000_000.);
    format!("{}M", s.strip_suffix(".0").unwrap_or(&s))
}

/// The value at fraction `p` (0–1) of the sorted values, by nearest rank; none without any.
pub fn percentile(values: &[i64], p: f64) -> Option<i64> {
    if values.is_empty() {
        return None;
    }
    let mut sorted = values.to_vec();
    sorted.sort_unstable();
    let i = ((p * sorted.len() as f64).ceil() as i64 - 1).clamp(0, sorted.len() as i64 - 1);
    sorted.get(i as usize).copied()
}

#[derive(Debug, Clone, PartialEq)]
pub struct Bucket {
    /// Inclusive lower edge.
    pub from: i64,
    /// Exclusive upper edge; none for the last.
    pub to: Option<i64>,
    pub turns: usize,
    pub cost: f64,
}

pub fn histogram(turns: &[CTurn]) -> Vec<Bucket> {
    let edges: Vec<i64> = std::iter::once(0).chain(BUCKET_EDGES).collect();
    let mut out: Vec<Bucket> = edges
        .iter()
        .enumerate()
        .map(|(i, &from)| Bucket {
            from,
            to: edges.get(i + 1).copied(),
            turns: 0,
            cost: 0.,
        })
        .collect();
    for t in turns {
        let mut i = edges.len() - 1;
        while i > 0 && t.tokens < edges[i] {
            i -= 1;
        }
        out[i].turns += 1;
        out[i].cost += t.cost.unwrap_or(0.);
    }
    out
}

#[derive(Debug, Clone, PartialEq)]
pub struct LimitRow {
    pub limit: i64,
    /// Turns that ended past the limit: those a compaction at it would have followed.
    pub turns: usize,
    pub share: f64,
    /// What the turns that started past the limit cost.
    pub cost: f64,
    pub cost_share: f64,
    /// Tasks with a turn that ended past it.
    pub tasks: usize,
    /// Compactions past it anyway (not the agent's own, which come at its threshold).
    pub compactions: usize,
}

pub fn limit_rows(turns: &[CTurn], compactions: &[CCompaction], limits: &[i64]) -> Vec<LimitRow> {
    let total = turns.len();
    let total_cost: f64 = turns
        .iter()
        .map(|t| t.cost.unwrap_or(0.))
        .fold(0., |a, b| a + b);
    limits
        .iter()
        .map(|&limit| {
            let past: Vec<&CTurn> = turns.iter().filter(|t| t.tokens > limit).collect();
            let cost: f64 = turns
                .iter()
                .filter(|t| t.start_tokens.unwrap_or(0) > limit)
                .map(|t| t.cost.unwrap_or(0.))
                .fold(0., |a, b| a + b);
            let tasks: std::collections::HashSet<&str> =
                past.iter().map(|t| t.task_id.as_str()).collect();
            LimitRow {
                limit,
                turns: past.len(),
                share: if total > 0 {
                    past.len() as f64 / total as f64
                } else {
                    0.
                },
                cost,
                cost_share: if total_cost != 0. {
                    cost / total_cost
                } else {
                    0.
                },
                tasks: tasks.len(),
                compactions: compactions
                    .iter()
                    .filter(|c| c.source != CompactSource::Auto && c.tokens.unwrap_or(0) > limit)
                    .count(),
            }
        })
        .collect()
}

#[derive(Debug, Clone, PartialEq)]
pub struct TaskContext {
    pub task_id: String,
    pub turns: usize,
    /// The biggest context a turn left, or a compaction found.
    pub peak: i64,
    pub last: Option<i64>,
    pub compactions: usize,
    pub cost: f64,
}

/// Per task, biggest first.
pub fn by_task(turns: &[CTurn], compactions: &[CCompaction]) -> Vec<TaskContext> {
    let mut m: IndexMap<String, TaskContext> = IndexMap::new();
    let entry = |m: &mut IndexMap<String, TaskContext>, id: &str| {
        m.entry(id.to_string())
            .or_insert_with(|| TaskContext {
                task_id: id.into(),
                turns: 0,
                peak: 0,
                last: None,
                compactions: 0,
                cost: 0.,
            })
            .task_id
            .clone()
    };
    let mut sorted = turns.to_vec();
    sorted.sort_by_key(|t| t.at);
    for t in &sorted {
        let k = entry(&mut m, &t.task_id);
        let r = &mut m[&k];
        r.turns += 1;
        r.peak = r.peak.max(t.tokens);
        r.last = Some(t.tokens);
        r.cost += t.cost.unwrap_or(0.);
    }
    for c in compactions {
        let k = entry(&mut m, &c.task_id);
        let r = &mut m[&k];
        r.compactions += 1;
        r.peak = r.peak.max(c.tokens.unwrap_or(0));
    }
    let mut out: Vec<TaskContext> = m.into_values().collect();
    out.sort_by_key(|a| std::cmp::Reverse(a.peak));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn turn(task: &str, at: i64, n: i64, cost: Option<f64>, start: Option<i64>) -> CTurn {
        CTurn {
            at,
            task_id: task.into(),
            tokens: n,
            start_tokens: start,
            max_tokens: Some(1_000_000),
            cost,
        }
    }
    fn compaction(
        task: &str,
        at: i64,
        source: CompactSource,
        before: i64,
        after: i64,
    ) -> CCompaction {
        CCompaction {
            at,
            task_id: task.into(),
            source,
            tokens: Some(before),
            post_tokens: Some(after),
            duration_ms: None,
        }
    }

    #[test]
    fn formats_token_counts() {
        let got: Vec<String> = [950., 12_400., 999_000., 1_200_000., 1_000_000.]
            .into_iter()
            .map(tokens)
            .collect();
        assert_eq!(got, ["950", "12k", "999k", "1.2M", "1M"]);
    }

    #[test]
    fn takes_percentiles_by_nearest_rank() {
        assert_eq!(percentile(&[], 0.5), None);
        assert_eq!(percentile(&[30, 10, 20], 0.5), Some(20));
        assert_eq!(percentile(&[1, 2, 3, 4, 5, 6, 7, 8, 9, 10], 0.9), Some(9));
        assert_eq!(percentile(&[5], 0.99), Some(5));
    }

    #[test]
    fn buckets_turns_by_the_context_they_left() {
        let b = histogram(&[
            turn("a", 1, 10_000, Some(0.5), None),
            turn("a", 2, 25_000, Some(1.), None),
            turn("b", 3, 2_000_000, Some(2.), None),
        ]);
        assert_eq!(
            b[0],
            Bucket {
                from: 0,
                to: Some(25_000),
                turns: 1,
                cost: 0.5
            }
        );
        assert_eq!(
            b[1],
            Bucket {
                from: 25_000,
                to: Some(50_000),
                turns: 1,
                cost: 1.
            }
        );
        assert_eq!(
            b.last().unwrap(),
            &Bucket {
                from: 750_000,
                to: None,
                turns: 1,
                cost: 2.
            }
        );
        assert_eq!(b.iter().map(|x| x.turns).sum::<usize>(), 3);
    }

    #[test]
    fn says_how_often_a_limit_would_have_been_passed() {
        let turns = vec![
            turn("a", 1, 60_000, Some(1.), Some(10_000)),
            turn("a", 2, 120_000, Some(2.), Some(61_000)),
            turn("a", 4, 130_000, Some(4.), Some(121_000)),
            turn("a", 6, 40_000, Some(8.), Some(21_000)),
            turn("b", 3, 110_000, Some(16.), Some(9_000)),
            turn("c", 8, 150_000, Some(32.), Some(140_000)),
        ];
        let compactions = vec![
            compaction("a", 5, CompactSource::Idle, 130_000, 20_000),
            compaction("b", 7, CompactSource::Auto, 900_000, 10_000),
        ];
        let r = &limit_rows(&turns, &compactions, &[100_000])[0];
        assert_eq!(r.turns, 4);
        assert_eq!(r.share, 4. / 6.);
        assert_eq!(r.tasks, 3);
        assert_eq!(r.cost, 4. + 32.);
        assert_eq!(r.cost_share, 36. / 63.);
        assert_eq!(r.compactions, 1);
        assert_eq!(limit_rows(&turns[5..], &[], &[100_000])[0].cost, 32.);
    }

    #[test]
    fn lists_tasks_by_the_biggest_context() {
        let rows = by_task(
            &[
                turn("a", 1, 50_000, Some(1.), None),
                turn("a", 2, 30_000, Some(1.), None),
                turn("b", 1, 80_000, None, None),
            ],
            &[compaction("c", 3, CompactSource::User, 200_000, 9_000)],
        );
        let got: Vec<_> = rows
            .iter()
            .map(|r| {
                (
                    r.task_id.as_str(),
                    r.peak,
                    r.last,
                    r.turns,
                    r.compactions,
                    r.cost,
                )
            })
            .collect();
        assert_eq!(
            got,
            vec![
                ("c", 200_000, None, 0, 1, 0.),
                ("b", 80_000, Some(80_000), 1, 0, 0.),
                ("a", 50_000, Some(30_000), 2, 0, 2.),
            ]
        );
    }
}
