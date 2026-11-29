//! The Tokens tab's data (settings/tokenStatsData.ts): where agents' tokens go, on which models, and what reviews find.
//! The types and `tokens_of` (analytics.ts's `tokensOf`, which the page's reads fill) come first; the functions over
//! them (totals, grouping, the review summaries) follow.
//!
//! A review or summary thread's tokens count towards the task it's for. The board's own model calls that aren't runs
//! (task titles and 5-hour window restarts) count in the totals, but not towards tasks.

use huntaway_protocol::rpc::analytics::{AnalyticsTask, TokenReport};
use indexmap::IndexMap;

use super::model::{Answered, Named, millis_of};

/// What one run used of one model, or one of the board's model calls that isn't a run (`run_id` none).
#[derive(Debug, Clone, PartialEq)]
pub struct URow {
    pub at: i64,
    pub run_id: Option<String>,
    /// A call's that isn't a run: the rows of one call (one for each model it used) share it.
    pub call_id: Option<String>,
    /// The thread it ran in: a task, or a review or summary thread. A title's task; none for a window restart.
    pub thread_id: Option<String>,
    pub run_kind: String,
    pub model: String,
    /// "claude", "codex" or "acp", as the host reports it.
    pub runtime: String,
    /// Input that wasn't read from or written to the cache.
    pub input: i64,
    pub output: i64,
    pub cache_read: i64,
    pub cache_write: i64,
    /// The part of `cache_write` written to the 1-hour cache, and to the 5-minute one; none where it isn't known.
    pub cache_write_1h: Option<i64>,
    pub cache_write_5m: Option<i64>,
    pub reasoning: i64,
    pub cost: Option<f64>,
    pub estimated: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct UReview {
    pub at: i64,
    /// The task reviewed.
    pub task_id: String,
    pub thread_id: String,
    /// "pass" or "issues", as the host reports it.
    pub verdict: String,
    pub serious: i64,
    pub minor: Option<i64>,
    pub minor_noted: bool,
    /// Who reviewed, e.g. "Codex · gpt-6.1-sol".
    pub reviewer: String,
    pub model: Option<String>,
    /// Which of its task's rounds of review it was in, from 1.
    pub round: i64,
    /// The effort the reviewed task's agent was set to work at; none is the agent's own default.
    pub effort: Option<String>,
    /// The model the reviewed task's agent used most in the run before the review, if known.
    pub task_model: Option<String>,
}

/// One round of review of a task: its reviewers' submissions together.
#[derive(Debug, Clone, PartialEq)]
pub struct URound {
    pub task_id: String,
    /// From 1, in the order the task's rounds started.
    pub round: i64,
    pub at: i64,
    /// `issues` if a reviewer found serious issues, else `pass`.
    pub verdict: String,
    pub serious: i64,
    pub reviewers: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct UThread {
    /// A review thread's task.
    pub parent_id: Option<String>,
    pub task_type: Option<String>,
    pub group_name: Option<String>,
    /// The model its own runs used most.
    pub model: Option<String>,
    pub kind: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FollowUpRow {
    pub task_id: String,
    pub created_by: String,
    pub at: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TokenData {
    pub from: i64,
    pub to: i64,
    pub rows: Vec<URow>,
    pub reviews: Vec<UReview>,
    /// Every round of review of the tasks `reviews` are for, those before the range included.
    pub rounds: Vec<URound>,
    pub follow_ups: Vec<FollowUpRow>,
    /// `tasks` and `projects` (with their colours).
    pub named: Named,
    pub threads: IndexMap<String, UThread>,
    /// Runs that have ended but aren't counted yet.
    pub pending: i64,
    pub errors: Vec<String>,
}

/// The tokens runs that started in range used, and the reviews then, in each host's reports on its profiles.
pub fn tokens_of(
    from: i64,
    to: i64,
    reports: &[Answered<TokenReport>],
    errors: Vec<String>,
) -> TokenData {
    let mut out = TokenData {
        from,
        to,
        rows: vec![],
        reviews: vec![],
        rounds: vec![],
        follow_ups: vec![],
        named: Named::default(),
        threads: IndexMap::new(),
        pending: 0,
        errors,
    };
    for r in reports {
        let tasks: Vec<AnalyticsTask> = r
            .report
            .tasks
            .iter()
            .map(|t| AnalyticsTask {
                id: t.id.clone(),
                project_id: t.project_id.clone(),
                kind: t.kind.clone(),
                number: t.number,
                title: t.title.clone(),
                status: t.status.clone(),
            })
            .collect();
        out.named.add(&r.target, &r.report.projects, &tasks);
        for t in &r.report.tasks {
            out.threads.insert(
                t.id.clone(),
                UThread {
                    parent_id: t.parent_id.clone(),
                    task_type: t.task_type.clone(),
                    group_name: t.group_name.clone(),
                    model: t.model.clone(),
                    kind: t.kind.clone(),
                },
            );
        }
        for u in &r.report.usage {
            out.rows.push(URow {
                at: millis_of(&u.at).unwrap_or(0),
                run_id: u.run_id.clone(),
                // Hosts before API 100 don't say which call a row is from: a call's rows have its time.
                call_id: if u.run_id.is_none() {
                    Some(u.call_id.clone().unwrap_or_else(|| {
                        format!(
                            "{}\u{0}{}\u{0}{}",
                            u.kind,
                            u.task_id.as_deref().unwrap_or("null"),
                            u.at
                        )
                    }))
                } else {
                    None
                },
                thread_id: u.task_id.clone(),
                run_kind: u.kind.clone(),
                model: u.model.clone(),
                runtime: u.runtime.clone(),
                input: u.input_tokens,
                output: u.output_tokens,
                cache_read: u.cache_read_tokens,
                cache_write: u.cache_write_tokens,
                cache_write_1h: u.cache_write_1h_tokens,
                cache_write_5m: u.cache_write_5m_tokens,
                reasoning: u.reasoning_tokens,
                cost: u.cost_usd,
                estimated: u.estimated,
            });
        }
        for v in &r.report.reviews {
            // A reviewer's label names its config, and its model only when it isn't the config's default.
            let reviewer = match (&v.label, &v.model) {
                (Some(l), Some(m)) if !l.is_empty() && !l.contains(m.as_str()) => {
                    format!("{l} · {m}")
                }
                (Some(l), _) if !l.is_empty() => l.clone(),
                (_, m) => m.clone().unwrap_or_else(|| "Unknown".into()),
            };
            out.reviews.push(UReview {
                at: millis_of(&v.at).unwrap_or(0),
                task_id: v.task_id.clone(),
                thread_id: v.thread_id.clone(),
                verdict: v.verdict.clone(),
                serious: v.serious,
                minor: v.minor,
                minor_noted: v.minor_noted,
                reviewer,
                model: v.model.clone(),
                round: v.round,
                effort: v.effort.clone(),
                task_model: v.task_model.clone(),
            });
        }
        for x in &r.report.rounds {
            out.rounds.push(URound {
                task_id: x.task_id.clone(),
                round: x.round,
                at: millis_of(&x.at).unwrap_or(0),
                verdict: x.verdict.clone(),
                serious: x.serious,
                reviewers: x.reviewers,
            });
        }
        for f in &r.report.follow_ups {
            out.follow_ups.push(FollowUpRow {
                task_id: f.task_id.clone(),
                created_by: f.created_by.clone(),
                at: millis_of(&f.at).unwrap_or(0),
            });
        }
        out.pending += r.report.pending;
    }
    out.rows.sort_by_key(|r| r.at);
    out.reviews.sort_by_key(|r| r.at);
    out
}

// ---- the functions over them (UI-B) ------------------------------------------------------------------------------

use super::model::js_round;

/// What a run's (or a call's) tokens were spent on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Purpose {
    Task,
    Review,
    Summary,
    Compaction,
    Scratch,
    Group,
    Title,
    Window,
}

pub const PURPOSES: [Purpose; 8] = [
    Purpose::Task,
    Purpose::Review,
    Purpose::Summary,
    Purpose::Compaction,
    Purpose::Scratch,
    Purpose::Group,
    Purpose::Title,
    Purpose::Window,
];

impl Purpose {
    /// Its place in `PURPOSES`, which is also its colour's in the palette.
    pub fn index(self) -> usize {
        PURPOSES.iter().position(|p| *p == self).unwrap_or(0)
    }

    pub fn label(self) -> &'static str {
        match self {
            Purpose::Task => "Tasks",
            Purpose::Review => "Reviews",
            Purpose::Summary => "Summaries",
            Purpose::Compaction => "Compactions",
            Purpose::Scratch => "Scratch",
            Purpose::Group => "Group tasks",
            Purpose::Title => "Titles",
            Purpose::Window => "Window restarts",
        }
    }

    pub fn hint(self) -> &'static str {
        match self {
            Purpose::Task => "Agents working on tasks",
            Purpose::Review => "Reviewers reviewing tasks' changes",
            Purpose::Summary => "Summaries of tasks' changes, written once their review passed",
            Purpose::Compaction => {
                "Compacting threads' conversations (the board's after a thread sat idle, and /compact)"
            }
            Purpose::Scratch => "Scratch tasks, in no project",
            Purpose::Group => "Group tasks, planning the work across a group's projects",
            Purpose::Title => {
                "Writing tasks' titles, as they're created and on each message the user sends them"
            }
            Purpose::Window => {
                "The short prompts that start a login's next 5-hour window as the last one ends"
            }
        }
    }
}

/// What the charts and tables measure.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Metric {
    Tokens,
    Output,
    Cost,
}

impl Metric {
    pub fn label(self) -> &'static str {
        match self {
            Metric::Tokens => "All tokens",
            Metric::Output => "Output tokens",
            Metric::Cost => "Cost",
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Totals {
    pub input: i64,
    pub output: i64,
    pub cache_read: i64,
    pub cache_write: i64,
    /// Cache writes to the 1-hour cache and to the 5-minute one, where that's known.
    pub cache_write_1h: i64,
    pub cache_write_5m: i64,
    /// Claude's cache writes from runs that didn't say which cache (older ones). Codex never says.
    pub cache_write_unsplit: i64,
    pub reasoning: i64,
    /// What Claude Code said it cost; Codex doesn't say.
    pub cost: f64,
    pub runs: usize,
    /// Model calls that aren't runs (titles and window restarts).
    pub calls: usize,
    /// Some of it is estimated.
    pub estimated: bool,
}

pub fn zero() -> Totals {
    Totals::default()
}

/// Every token: uncached input, cache reads and writes, and output.
pub fn all_tokens(t: &Totals) -> i64 {
    t.input + t.output + t.cache_read + t.cache_write
}

/// A row's tokens (`allTokens(r)`).
pub fn row_tokens(r: &URow) -> i64 {
    r.input + r.output + r.cache_read + r.cache_write
}

/// The input fed to the model: uncached, read from the cache and written to it.
pub fn fed_tokens(t: &Totals) -> i64 {
    t.input + t.cache_read + t.cache_write
}

/// The share of the input fed in that was read from the cache; none with none fed in.
pub fn hit_rate(t: &Totals) -> Option<f64> {
    let fed = fed_tokens(t);
    (fed != 0).then_some(t.cache_read as f64 / fed as f64)
}

/// A hit rate below this, on at least `POOR_HIT_MIN` tokens of input, is flagged: the cache is being written and not
/// read (busted).
pub const POOR_HIT: f64 = 0.85;
pub const POOR_HIT_MIN: i64 = 1_000_000;

pub fn poor_hit(t: &Totals) -> bool {
    fed_tokens(t) >= POOR_HIT_MIN && hit_rate(t).unwrap_or(1.) < POOR_HIT
}

/// Codex's and ACP agents' cache writes, which don't say which cache they went to.
pub fn codex_writes(t: &Totals) -> i64 {
    t.cache_write - t.cache_write_1h - t.cache_write_5m - t.cache_write_unsplit
}

/// A runtime's name, as a model is labelled with it.
pub fn runtime_name(runtime: &str) -> &'static str {
    match runtime {
        "codex" => "Codex",
        "acp" => "ACP",
        _ => "Claude",
    }
}

pub fn value(t: &Totals, m: Metric) -> f64 {
    match m {
        Metric::Tokens => all_tokens(t) as f64,
        Metric::Output => t.output as f64,
        Metric::Cost => t.cost,
    }
}

/// Adds a row to `t` (`add` of a row).
pub fn add_row(t: &mut Totals, r: &URow) {
    t.input += r.input;
    t.output += r.output;
    t.cache_read += r.cache_read;
    t.cache_write += r.cache_write;
    match (r.cache_write_1h, r.cache_write_5m) {
        (Some(h), Some(m)) => {
            t.cache_write_1h += h;
            t.cache_write_5m += m;
        }
        _ if r.runtime == "claude" => t.cache_write_unsplit += r.cache_write,
        _ => {}
    }
    t.reasoning += r.reasoning;
    t.cost += r.cost.unwrap_or(0.);
    t.estimated |= r.estimated;
}

/// Adds totals to `t` (`add` of totals).
pub fn add_totals(t: &mut Totals, r: &Totals) {
    t.input += r.input;
    t.output += r.output;
    t.cache_read += r.cache_read;
    t.cache_write += r.cache_write;
    t.cache_write_1h += r.cache_write_1h;
    t.cache_write_5m += r.cache_write_5m;
    t.cache_write_unsplit += r.cache_write_unsplit;
    t.reasoning += r.reasoning;
    t.cost += r.cost;
    t.runs += r.runs;
    t.calls += r.calls;
    t.estimated |= r.estimated;
}

/// Sums rows, counting each run once, and each call's rows (one for each model it used) as a call.
pub fn total<'a>(rows: impl IntoIterator<Item = &'a URow>) -> Totals {
    let mut t = zero();
    let mut runs = std::collections::HashSet::new();
    let mut calls = std::collections::HashSet::new();
    for r in rows {
        add_row(&mut t, r);
        if let Some(id) = &r.run_id {
            runs.insert(id.clone());
        } else if let Some(id) = &r.call_id {
            calls.insert(id.clone());
        }
    }
    t.runs = runs.len();
    t.calls = calls.len();
    t
}

/// `n.toFixed(1)` without a trailing ".0".
fn one_place(n: f64) -> String {
    let s = format!("{n:.1}");
    s.strip_suffix(".0").map(str::to_owned).unwrap_or(s)
}

/// Token counts: 950, 12k, 1.2M, 3.4B.
pub fn tokens(n: f64) -> String {
    if n < 1000. {
        return format!("{}", js_round(n));
    }
    if n < 1_000_000. {
        return format!("{}k", js_round(n / 1000.));
    }
    if n < 1_000_000_000. {
        let v = n / 1_000_000.;
        let s = if n < 10_000_000. {
            one_place(v)
        } else {
            format!("{v:.0}")
        };
        return format!("{s}M");
    }
    let v = n / 1_000_000_000.;
    let s = if n < 10_000_000_000. {
        one_place(v)
    } else {
        format!("{v:.0}")
    };
    format!("{s}B")
}

/// Ticks for a 0..max axis: at most four steps of 1, 2, 2.5 or 5 times a power of ten, and the axis's top.
pub fn ticks(max: f64) -> (f64, Vec<f64>) {
    if max <= 0. {
        return (1., vec![0.]);
    }
    let pow = 10f64.powf((max / 4.).log10().floor());
    let step = [1., 2., 2.5, 5., 10.]
        .iter()
        .map(|m| m * pow)
        .find(|st| max / st <= 4.)
        .unwrap_or(10. * pow);
    let top = (max / step).ceil() * step;
    let mut out = vec![];
    let mut i = 0.;
    while i * step <= top + step / 1e6 {
        out.push(i * step);
        i += 1.;
    }
    (top, out)
}

/// A whole number with thousands separators (`toLocaleString()` in en-US).
pub fn grouped(n: i64) -> String {
    let s = n.unsigned_abs().to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    if n < 0 { format!("-{out}") } else { out }
}

pub fn usd(n: f64) -> String {
    if n >= 100. {
        format!("${}", grouped(js_round(n) as i64))
    } else {
        format!("${n:.2}")
    }
}

pub fn format(n: f64, m: Metric) -> String {
    if m == Metric::Cost { usd(n) } else { tokens(n) }
}

/// A number as JavaScript writes it (`String(n)`), for an axis's labels.
pub fn js_number(n: f64) -> String {
    if n == n.trunc() && n.abs() < 1e21 {
        format!("{}", n as i64)
    } else {
        format!("{n}")
    }
}

pub fn purpose_of(d: &TokenData, r: &URow) -> Purpose {
    if r.run_id.is_none() {
        return if r.run_kind == "window" {
            Purpose::Window
        } else {
            Purpose::Title
        };
    }
    let t = r.thread_id.as_ref().and_then(|id| d.threads.get(id));
    if t.is_some_and(|t| t.kind == "review") {
        return if t.and_then(|t| t.task_type.as_deref()) == Some("summary") {
            Purpose::Summary
        } else {
            Purpose::Review
        };
    }
    if r.run_kind == "compact" {
        return Purpose::Compaction;
    }
    if t.is_some_and(|t| t.group_name.as_deref().is_some_and(|g| !g.is_empty())) {
        return Purpose::Group;
    }
    if t.and_then(|t| t.task_type.as_deref()) == Some("scratch") {
        return Purpose::Scratch;
    }
    Purpose::Task
}

/// The task a thread's tokens count towards: a review or summary thread's task, or the thread itself.
pub fn owner_of<'a>(d: &'a TokenData, thread_id: &'a str) -> &'a str {
    match d.threads.get(thread_id) {
        Some(t) if t.kind == "review" => t.parent_id.as_deref().unwrap_or(thread_id),
        _ => thread_id,
    }
}

/// Biggest first by `metric`, keeping the order of equals (`toSorted`).
fn by_value_desc<T>(list: &mut [T], metric: Metric, totals: impl Fn(&T) -> &Totals) {
    list.sort_by(|a, b| {
        value(totals(b), metric)
            .partial_cmp(&value(totals(a), metric))
            .unwrap_or(std::cmp::Ordering::Equal)
    });
}

/// Rows grouped by `key`, biggest first by `metric`.
pub fn group_by<K: Clone + Eq + std::hash::Hash>(
    rows: &[URow],
    key: impl Fn(&URow) -> K,
    metric: Metric,
) -> Vec<(K, Totals)> {
    let mut groups: IndexMap<K, Vec<&URow>> = IndexMap::new();
    for r in rows {
        groups.entry(key(r)).or_default().push(r);
    }
    let mut out: Vec<(K, Totals)> = groups.into_iter().map(|(k, g)| (k, total(g))).collect();
    by_value_desc(&mut out, metric, |g| &g.1);
    out
}

/// Each day's totals by purpose (in `PURPOSES`' order); `days` are the days' starts, in order.
pub fn by_day(d: &TokenData, rows: &[URow], days: &[i64]) -> Vec<(i64, Vec<Totals>)> {
    let mut out: Vec<(i64, Vec<Totals>)> = days.iter().map(|&day| (day, vec![zero(); 8])).collect();
    let Some(&first) = days.first() else {
        return out;
    };
    for r in rows {
        let mut i = days.len() - 1;
        while i > 0 && days[i] > r.at {
            i -= 1;
        }
        if r.at < first {
            continue;
        }
        add_row(&mut out[i].1[purpose_of(d, r).index()], r);
    }
    out
}

/// A task's tokens: its own, its review and summary threads' and its compactions' (in `parts` too).
#[derive(Debug, Clone, PartialEq)]
pub struct TaskUsage {
    pub task_id: String,
    pub totals: Totals,
    pub parts: IndexMap<Purpose, Totals>,
    /// The models its tokens went to, biggest first.
    pub models: Vec<(String, Totals)>,
}

pub fn by_task(d: &TokenData, rows: &[URow], metric: Metric) -> Vec<TaskUsage> {
    let mut own: IndexMap<String, Vec<URow>> = IndexMap::new();
    for r in rows {
        // Calls that aren't runs aren't the task's agents' work.
        let (Some(_), Some(thread)) = (&r.run_id, &r.thread_id) else {
            continue;
        };
        own.entry(owner_of(d, thread).to_string())
            .or_default()
            .push(r.clone());
    }
    let mut out: Vec<TaskUsage> = own
        .into_iter()
        .map(|(task_id, all)| {
            let mut parts = IndexMap::new();
            for p in PURPOSES {
                let of: Vec<&URow> = all.iter().filter(|r| purpose_of(d, r) == p).collect();
                if !of.is_empty() {
                    parts.insert(p, total(of));
                }
            }
            TaskUsage {
                task_id,
                totals: total(&all),
                parts,
                models: group_by(&all, |r| r.model.clone(), metric),
            }
        })
        .collect();
    by_value_desc(&mut out, metric, |u| &u.totals);
    out
}

/// A task's reviews: all of its rounds, those outside the range too, so its first round is its first.
#[derive(Debug, Clone, PartialEq)]
pub struct TaskReviews {
    pub task_id: String,
    pub rounds: Vec<URound>,
    /// The model the task's own agent used most.
    pub model: Option<String>,
    pub serious: i64,
    pub minor_noted: bool,
    /// Follow-up tasks its agent created after a review that noted minor issues.
    pub follow_ups: usize,
}

pub fn reviews_by_task(d: &TokenData) -> Vec<TaskReviews> {
    let mut grouped: IndexMap<String, Vec<&UReview>> = IndexMap::new();
    for r in &d.reviews {
        grouped.entry(r.task_id.clone()).or_default().push(r);
    }
    grouped
        .into_iter()
        .map(|(task_id, rs)| {
            let mut rounds: Vec<URound> = d
                .rounds
                .iter()
                .filter(|r| r.task_id == task_id)
                .cloned()
                .collect();
            rounds.sort_by_key(|r| r.round);
            let first_minor = rs.iter().find(|r| r.minor_noted).map(|r| r.at);
            let follow_ups = first_minor.map_or(0, |m| {
                d.follow_ups
                    .iter()
                    .filter(|f| f.created_by == task_id && f.at > m)
                    .count()
            });
            TaskReviews {
                model: d.threads.get(&task_id).and_then(|t| t.model.clone()),
                serious: rs.iter().map(|r| r.serious).sum(),
                minor_noted: first_minor.is_some(),
                follow_ups,
                rounds,
                task_id,
            }
        })
        .collect()
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ReviewSummary {
    pub reviews: usize,
    pub with_issues: usize,
    pub serious: i64,
    /// Minor issues listed, by the reviews that list them.
    pub minor: i64,
    pub minor_listed: usize,
    pub minor_noted: usize,
    pub tasks: usize,
    /// Tasks whose first round passed.
    pub first_passed: usize,
    /// Rounds that found serious issues, across the tasks.
    pub rounds_with_issues: usize,
    /// Tasks with a review that noted minor issues, and those of them whose agent then created follow-ups.
    pub minor_tasks: usize,
    pub minor_tasks_followed_up: usize,
    pub follow_ups: usize,
}

pub fn summarise(reviews: &[&UReview], tasks: &[TaskReviews]) -> ReviewSummary {
    ReviewSummary {
        reviews: reviews.len(),
        with_issues: reviews.iter().filter(|r| r.verdict == "issues").count(),
        serious: reviews.iter().map(|r| r.serious).sum(),
        minor: reviews.iter().map(|r| r.minor.unwrap_or(0)).sum(),
        minor_listed: reviews.iter().filter(|r| r.minor.is_some()).count(),
        minor_noted: reviews.iter().filter(|r| r.minor_noted).count(),
        tasks: tasks.len(),
        first_passed: tasks
            .iter()
            .filter(|t| t.rounds.first().is_some_and(|r| r.verdict == "pass"))
            .count(),
        rounds_with_issues: tasks
            .iter()
            .map(|t| t.rounds.iter().filter(|r| r.verdict == "issues").count())
            .sum(),
        minor_tasks: tasks.iter().filter(|t| t.minor_noted).count(),
        minor_tasks_followed_up: tasks.iter().filter(|t| t.follow_ups > 0).count(),
        follow_ups: tasks.iter().map(|t| t.follow_ups).sum(),
    }
}

/// How each model's work fared in review: the tasks whose own agent used it most.
pub fn by_implementer(d: &TokenData, tasks: &[TaskReviews]) -> Vec<(String, ReviewSummary)> {
    let mut groups: IndexMap<String, Vec<TaskReviews>> = IndexMap::new();
    for t in tasks {
        groups
            .entry(t.model.clone().unwrap_or_else(|| "Unknown".into()))
            .or_default()
            .push(t.clone());
    }
    let mut out: Vec<(String, ReviewSummary)> = groups
        .into_iter()
        .map(|(model, ts)| {
            let reviews: Vec<&UReview> = ts
                .iter()
                .flat_map(|t| d.reviews.iter().filter(move |r| r.task_id == t.task_id))
                .collect();
            (model, summarise(&reviews, &ts))
        })
        .collect();
    out.sort_by_key(|b| std::cmp::Reverse(b.1.tasks));
    out
}

/// What each reviewer found.
pub fn by_reviewer(reviews: &[UReview]) -> Vec<(String, ReviewSummary)> {
    let mut groups: IndexMap<String, Vec<&UReview>> = IndexMap::new();
    for r in reviews {
        groups.entry(r.reviewer.clone()).or_default().push(r);
    }
    let mut out: Vec<(String, ReviewSummary)> = groups
        .into_iter()
        .map(|(k, rs)| (k, summarise(&rs, &[])))
        .collect();
    out.sort_by_key(|b| std::cmp::Reverse(b.1.reviews));
    out
}

/// How many serious issues reviews found in the work of one model, at one effort or all of them.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct IssueCell {
    pub tasks: usize,
    pub reviews: usize,
    /// Reviews that found serious issues.
    pub with_issues: usize,
    pub serious: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct IssueRow {
    /// The model that did the work.
    pub model: String,
    /// All of its efforts.
    pub all: IssueCell,
    pub by_effort: IndexMap<String, IssueCell>,
}

/// The key an effort is kept under: the agent's own default has none of its own.
pub const DEFAULT_EFFORT: &str = "default";
const EFFORT_ORDER: [&str; 6] = ["minimal", "low", "medium", "high", "xhigh", "max"];

/// Efforts lowest first, unknown ones after them, the agent's default last.
fn effort_rank(e: &str) -> usize {
    if e == DEFAULT_EFFORT {
        usize::MAX
    } else {
        EFFORT_ORDER
            .iter()
            .position(|x| *x == e)
            .unwrap_or(EFFORT_ORDER.len())
    }
}

pub fn effort_label(e: &str) -> &str {
    if e == DEFAULT_EFFORT { "Default" } else { e }
}

/// The model that did the work a review is of: the one its task's agent used before the review, else the task's most
/// used.
pub fn implementer_of(d: &TokenData, r: &UReview) -> String {
    r.task_model
        .clone()
        .or_else(|| d.threads.get(&r.task_id).and_then(|t| t.model.clone()))
        .unwrap_or_else(|| "Unknown".into())
}

#[derive(Default)]
struct Acc {
    tasks: std::collections::HashSet<String>,
    reviews: usize,
    with_issues: usize,
    serious: i64,
}

impl Acc {
    fn put(&mut self, r: &UReview) {
        self.tasks.insert(r.task_id.clone());
        self.reviews += 1;
        if r.verdict == "issues" {
            self.with_issues += 1;
        }
        self.serious += r.serious;
    }
    fn cell(&self) -> IssueCell {
        IssueCell {
            tasks: self.tasks.len(),
            reviews: self.reviews,
            with_issues: self.with_issues,
            serious: self.serious,
        }
    }
}

#[derive(Default)]
struct AccRow {
    all: Acc,
    by_effort: IndexMap<String, Acc>,
}

impl AccRow {
    fn put(&mut self, effort: &str, r: &UReview) {
        self.all.put(r);
        self.by_effort.entry(effort.to_string()).or_default().put(r);
    }
    fn row(&self, model: String) -> IssueRow {
        IssueRow {
            model,
            all: self.all.cell(),
            by_effort: self
                .by_effort
                .iter()
                .map(|(e, a)| (e.clone(), a.cell()))
                .collect(),
        }
    }
}

/// The serious issues reviews found, by the model that did the work and the effort it worked at, with the totals of each
/// model across its efforts (`all`), of each effort across the models and of everything (`total`). `efforts` are the
/// efforts seen, lowest first, the agent's default last.
#[derive(Debug, Clone, PartialEq)]
pub struct Issues {
    pub efforts: Vec<String>,
    pub models: Vec<IssueRow>,
    pub total: IssueRow,
}

pub fn issues_by_model_and_effort(d: &TokenData, reviews: &[UReview]) -> Issues {
    let mut rows: IndexMap<String, AccRow> = IndexMap::new();
    let mut overall = AccRow::default();
    for r in reviews {
        let effort = r
            .effort
            .as_deref()
            .map(str::trim)
            .filter(|e| !e.is_empty())
            .unwrap_or(DEFAULT_EFFORT);
        rows.entry(implementer_of(d, r)).or_default().put(effort, r);
        overall.put(effort, r);
    }
    let mut efforts: Vec<String> = overall.by_effort.keys().cloned().collect();
    efforts.sort_by(|a, b| effort_rank(a).cmp(&effort_rank(b)).then(a.cmp(b)));
    let mut models: Vec<IssueRow> = rows.iter().map(|(m, g)| g.row(m.clone())).collect();
    models.sort_by(|a, b| {
        b.all
            .serious
            .cmp(&a.all.serious)
            .then(b.all.reviews.cmp(&a.all.reviews))
            .then(a.model.cmp(&b.model))
    });
    Issues {
        efforts,
        models,
        total: overall.row("All models".into()),
    }
}

#[cfg(test)]
#[path = "tokens_data_tests.rs"]
mod tests;
