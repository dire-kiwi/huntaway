//! What agents used of tokens and money, and what reviews found (apps/web/src/components/settings/tokenStatsData.ts).

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};

use super::{Names, ProjectRow, Target, TaskRow, grouped, plural};
use crate::logic::board::epoch_ms;
use crate::logic::time::{Day, Zone};

/// What tokens were used for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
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

impl Purpose {
    pub const ALL: [Self; 8] = [Self::Task, Self::Review, Self::Summary, Self::Compaction, Self::Scratch, Self::Group, Self::Title, Self::Window];

    pub fn label(self) -> &'static str {
        match self {
            Self::Task => "Tasks",
            Self::Review => "Reviews",
            Self::Summary => "Summaries",
            Self::Compaction => "Compactions",
            Self::Scratch => "Scratch",
            Self::Group => "Group tasks",
            Self::Title => "Titles",
            Self::Window => "Window restarts",
        }
    }

    pub fn hint(self) -> &'static str {
        match self {
            Self::Task => "Agents working on tasks",
            Self::Review => "Reviewers reviewing tasks' changes",
            Self::Summary => "Summaries of tasks' changes, written once their review passed",
            Self::Compaction => "Compacting threads' conversations (the board's after a thread sat idle, and /compact)",
            Self::Scratch => "Scratch tasks, in no project",
            Self::Group => "Group tasks, planning the work across a group's projects",
            Self::Title => "Writing tasks' titles, as they're created and on each message the user sends them",
            Self::Window => "The short prompts that start a login's next 5-hour window as the last one ends",
        }
    }

    pub fn color(self) -> u32 {
        super::PALETTE[self as usize]
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Metric {
    #[default]
    Tokens,
    Output,
    Cost,
}

impl Metric {
    pub const ALL: [Self; 3] = [Self::Tokens, Self::Output, Self::Cost];

    pub fn label(self) -> &'static str {
        match self {
            Self::Tokens => "All tokens",
            Self::Output => "Output tokens",
            Self::Cost => "Cost",
        }
    }

    pub fn say(self, n: f64) -> String {
        if self == Self::Cost { usd(n) } else { tokens(n) }
    }
}

/// `820`, `12k`, `3.4M`
pub fn tokens(n: f64) -> String {
    let of = |n: f64, unit: &str| {
        let said = if n < 10.0 { format!("{n:.1}") } else { format!("{n:.0}") };
        format!("{}{unit}", said.strip_suffix(".0").unwrap_or(&said))
    };
    match n {
        n if n < 1e3 => format!("{n:.0}"),
        n if n < 1e6 => format!("{:.0}k", n / 1e3),
        n if n < 1e9 => of(n / 1e6, "M"),
        n => of(n / 1e9, "B"),
    }
}

pub fn usd(n: f64) -> String {
    // Nothing added up is -0.
    let n = n + 0.0;
    if n >= 100.0 { format!("${}", grouped(n.round() as i64)) } else { format!("${n:.2}") }
}

pub fn runtime_name(runtime: &str) -> &'static str {
    match runtime {
        "codex" => "Codex",
        "acp" => "ACP",
        _ => "Claude",
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct UsageRow {
    run_id: Option<String>,
    call_id: Option<String>,
    task_id: Option<String>,
    kind: String,
    at: String,
    model: String,
    runtime: String,
    input_tokens: f64,
    output_tokens: f64,
    cache_read_tokens: f64,
    cache_write_tokens: f64,
    cache_write_1h_tokens: Option<f64>,
    cache_write_5m_tokens: Option<f64>,
    reasoning_tokens: f64,
    cost_usd: Option<f64>,
    estimated: bool,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct ReviewRow {
    task_id: String,
    at: String,
    verdict: String,
    serious: usize,
    minor: Option<usize>,
    minor_noted: bool,
    label: Option<String>,
    model: Option<String>,
    round: i64,
    effort: Option<String>,
    task_model: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct RoundRow {
    task_id: String,
    round: i64,
    verdict: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct FollowUpRow {
    created_by: String,
    at: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct ThreadRow {
    #[serde(flatten)]
    task: TaskRow,
    parent_id: Option<String>,
    task_type: Option<String>,
    group_name: Option<String>,
    model: Option<String>,
}

/// What `analytics.tokenStats` answers with.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Report {
    usage: Vec<UsageRow>,
    reviews: Vec<ReviewRow>,
    rounds: Vec<RoundRow>,
    follow_ups: Vec<FollowUpRow>,
    tasks: Vec<ThreadRow>,
    projects: Vec<ProjectRow>,
    pending: usize,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Thread {
    parent: Option<String>,
    task_type: Option<String>,
    group: bool,
    model: Option<String>,
    review: bool,
}

/// What one run, or one call beside the runs, used of one model.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub at: i64,
    /// Of the run, or else of the call.
    id: Result<String, String>,
    /// The thread it counts towards: that of a review is the reviewed task.
    owner: Option<String>,
    pub purpose: Purpose,
    pub model: String,
    pub runtime: String,
    totals: Totals,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Review {
    at: i64,
    pub task: String,
    issues: bool,
    serious: usize,
    minor: Option<usize>,
    minor_noted: bool,
    reviewer: String,
    round: i64,
    effort: String,
    /// The model of the agent whose work it is.
    model: String,
}

#[derive(Clone, Debug, Default)]
pub struct Tokens {
    pub names: Names,
    pub rows: Vec<Row>,
    pub reviews: Vec<Review>,
    /// By task: whether each of its rounds found something, in their order.
    rounds: HashMap<String, Vec<(i64, bool)>>,
    follow_ups: Vec<(String, i64)>,
    threads: HashMap<String, Thread>,
    /// The runs that ended and aren't counted yet.
    pub pending: usize,
}

/// What rows add up to.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Totals {
    pub input: f64,
    pub output: f64,
    pub cache_read: f64,
    pub cache_write: f64,
    pub write_1h: f64,
    pub write_5m: f64,
    /// Those of Claude's of which it isn't known for how long they were.
    pub write_unsplit: f64,
    pub reasoning: f64,
    pub cost: f64,
    pub runs: usize,
    pub calls: usize,
    pub estimated: bool,
}

/// Less than so much of what is fed to a model, where that is a lot, being read from the cache is poor.
pub const POOR_HIT: f64 = 0.85;
pub const POOR_HIT_MIN: f64 = 1_000_000.0;

impl Totals {
    /// Of the tokens, not of the runs, which more than one row can be of.
    pub fn add(&mut self, t: &Self) {
        self.input += t.input;
        self.output += t.output;
        self.cache_read += t.cache_read;
        self.cache_write += t.cache_write;
        self.write_1h += t.write_1h;
        self.write_5m += t.write_5m;
        self.write_unsplit += t.write_unsplit;
        self.reasoning += t.reasoning;
        self.cost += t.cost;
        self.estimated |= t.estimated;
    }

    pub fn of<'a>(rows: impl IntoIterator<Item = &'a Row>) -> Self {
        let (mut t, mut runs, mut calls) = (Self::default(), HashSet::new(), HashSet::new());
        for r in rows {
            t.add(&r.totals);
            match &r.id {
                Ok(run) => runs.insert(run),
                Err(call) => calls.insert(call),
            };
        }
        (t.runs, t.calls) = (runs.len(), calls.len());
        t
    }

    pub fn all(&self) -> f64 {
        self.fed() + self.output
    }

    /// What went into the models.
    pub fn fed(&self) -> f64 {
        self.input + self.cache_read + self.cache_write
    }

    /// How much of that was read from the cache.
    pub fn hit(&self) -> Option<f64> {
        (self.fed() > 0.0).then(|| self.cache_read / self.fed())
    }

    pub fn poor(&self) -> bool {
        self.fed() >= POOR_HIT_MIN && self.hit().is_some_and(|hit| hit < POOR_HIT)
    }

    pub fn value(&self, m: Metric) -> f64 {
        match m {
            Metric::Tokens => self.all(),
            Metric::Output => self.output,
            Metric::Cost => self.cost,
        }
    }

    pub fn hit_said(&self) -> String {
        self.hit().map_or_else(|| "–".into(), |hit| format!("{:.0}%", hit * 100.0))
    }

    /// `12 runs and 3 calls`
    pub fn uses(&self) -> String {
        let runs = (self.runs > 0 || self.calls == 0).then(|| plural(self.runs, "run"));
        let calls = (self.calls > 0).then(|| plural(self.calls, "call"));
        runs.into_iter().chain(calls).collect::<Vec<_>>().join(" and ")
    }

    /// How long what was written to the cache is kept there.
    pub fn writes_said(&self) -> String {
        let mut said = Vec::new();
        if self.write_1h > 0.0 || self.write_5m > 0.0 {
            said.extend([format!("1h {}", tokens(self.write_1h)), format!("5m {}", tokens(self.write_5m))]);
        }
        if self.write_unsplit > 0.0 {
            said.push(format!("{} unknown", tokens(self.write_unsplit)));
        }
        let others = self.cache_write - self.write_1h - self.write_5m - self.write_unsplit;
        if others > 0.0 {
            said.push(format!("{} not Claude's, n/a", tokens(others)));
        }
        said.join(", ")
    }

    pub fn cache_said(&self) -> String {
        let split = self.writes_said();
        let split = if split.is_empty() { split } else { format!(" ({split})") };
        let (read, wrote, input) = (tokens(self.cache_read), tokens(self.cache_write), tokens(self.input));
        format!("{read} cache reads · {wrote} cache writes{split} · {input} uncached input")
    }
}

/// What of the reports is of `project`.
pub fn read(reports: &[(&Target, &Report)], project: Option<&str>) -> Tokens {
    let mut out = Tokens::default();
    for (target, r) in reports {
        out.names.add(target, &r.projects, r.tasks.iter().map(|t| &t.task));
        out.threads.extend(r.tasks.iter().map(|t| {
            let (parent, task_type, model) = (t.parent_id.clone(), t.task_type.clone(), t.model.clone());
            let group = t.group_name.as_ref().is_some_and(|g| !g.is_empty());
            (t.task.id.clone(), Thread { parent, task_type, group, model, review: t.task.kind == "review" })
        }));
    }
    let keeps = |out: &Tokens, id: &str| out.names.keeps(id, None, project);
    for (_, r) in reports {
        out.pending += r.pending;
        for u in &r.usage {
            let owner = u.task_id.as_ref().map(|id| match out.threads.get(id) {
                Some(Thread { review: true, parent: Some(parent), .. }) => parent.clone(),
                _ => id.clone(),
            });
            if project.is_some() && !owner.as_ref().is_some_and(|id| keeps(&out, id)) {
                continue;
            }
            let Some(at) = epoch_ms(&u.at) else { continue };
            let task = u.task_id.clone().unwrap_or_default();
            let id = u.run_id.clone().ok_or_else(|| u.call_id.clone().unwrap_or_else(|| format!("{}\0{task}\0{}", u.kind, u.at)));
            let split = u.cache_write_1h_tokens.zip(u.cache_write_5m_tokens);
            let totals = Totals {
                input: u.input_tokens,
                output: u.output_tokens,
                cache_read: u.cache_read_tokens,
                cache_write: u.cache_write_tokens,
                write_1h: split.map_or(0.0, |s| s.0),
                write_5m: split.map_or(0.0, |s| s.1),
                write_unsplit: if split.is_none() && u.runtime == "claude" { u.cache_write_tokens } else { 0.0 },
                reasoning: u.reasoning_tokens,
                cost: u.cost_usd.unwrap_or(0.0),
                estimated: u.estimated,
                ..Totals::default()
            };
            let purpose = purpose(u, out.threads.get(&task));
            out.rows.push(Row { at, id, owner, purpose, model: u.model.clone(), runtime: u.runtime.clone(), totals });
        }
        for v in r.reviews.iter().filter(|v| keeps(&out, &v.task_id)).collect::<Vec<_>>() {
            let Some(at) = epoch_ms(&v.at) else { continue };
            let known = |said: &Option<String>| said.clone().filter(|s| !s.is_empty());
            let reviewer = match (known(&v.label), known(&v.model)) {
                (Some(label), Some(model)) if !label.contains(&model) => format!("{label} · {model}"),
                (Some(said), _) | (None, Some(said)) => said,
                (None, None) => "Unknown".into(),
            };
            let model = known(&v.task_model).or_else(|| out.threads.get(&v.task_id)?.model.clone()).unwrap_or_else(|| "Unknown".into());
            let effort = v.effort.as_deref().map(str::trim).filter(|e| !e.is_empty()).unwrap_or(DEFAULT).to_owned();
            let (task, issues) = (v.task_id.clone(), v.verdict == "issues");
            let (serious, minor, minor_noted, round) = (v.serious, v.minor, v.minor_noted, v.round);
            out.reviews.push(Review { at, task, issues, serious, minor, minor_noted, reviewer, round, effort, model });
        }
        for x in &r.rounds {
            out.rounds.entry(x.task_id.clone()).or_default().push((x.round, x.verdict == "issues"));
        }
        out.follow_ups.extend(r.follow_ups.iter().filter_map(|f| Some((f.created_by.clone(), epoch_ms(&f.at)?))));
    }
    for rounds in out.rounds.values_mut() {
        rounds.sort_by_key(|(n, _)| *n);
    }
    out.rows.sort_by_key(|r| r.at);
    out.reviews.sort_by_key(|r| r.at);
    out
}

fn purpose(u: &UsageRow, thread: Option<&Thread>) -> Purpose {
    let is = |t: &Thread, of: &str| t.task_type.as_deref() == Some(of);
    match thread {
        _ if u.run_id.is_none() => {
            if u.kind == "window" {
                Purpose::Window
            } else {
                Purpose::Title
            }
        }
        Some(t) if t.review && is(t, "summary") => Purpose::Summary,
        Some(t) if t.review => Purpose::Review,
        _ if u.kind == "compact" => Purpose::Compaction,
        Some(t) if t.group => Purpose::Group,
        Some(t) if is(t, "scratch") => Purpose::Scratch,
        _ => Purpose::Task,
    }
}

/// `items` by `key`, in the order the keys come.
fn collect<K: PartialEq + Eq + std::hash::Hash + Clone, V>(items: impl IntoIterator<Item = V>, key: impl Fn(&V) -> K) -> Vec<(K, Vec<V>)> {
    let mut out: Vec<(K, Vec<V>)> = Vec::new();
    let mut place = HashMap::new();
    for v in items {
        let k = key(&v);
        let at = *place.entry(k.clone()).or_insert(out.len());
        if at == out.len() {
            out.push((k, Vec::new()));
        }
        out[at].1.push(v);
    }
    out
}

/// What each `key` used, the most first.
fn most<'a, K: PartialEq + Eq + std::hash::Hash + Clone>(rows: impl IntoIterator<Item = &'a Row>, key: impl Fn(&Row) -> K, metric: Metric) -> Vec<(K, Totals)> {
    let mut out: Vec<_> = collect(rows, |r| key(r)).into_iter().map(|(k, rows)| (k, Totals::of(rows))).collect();
    out.sort_by(|a, b| b.1.value(metric).total_cmp(&a.1.value(metric)));
    out
}

/// What one task used, with its reviews and the like.
#[derive(Clone, Debug)]
pub struct TaskUsage {
    pub task: String,
    pub totals: Totals,
    pub parts: Vec<(Purpose, Totals)>,
    pub models: Vec<(String, Totals)>,
}

impl TaskUsage {
    /// What it used for `purposes`, where there is any.
    pub fn part(&self, purposes: &[Purpose], metric: Metric) -> Option<f64> {
        let sum: f64 = self.parts.iter().filter(|(p, _)| purposes.contains(p)).map(|(_, t)| t.value(metric)).sum();
        (sum > 0.0).then_some(sum)
    }
}

/// What reviews found.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Found {
    pub reviews: usize,
    pub with_issues: usize,
    pub serious: usize,
    pub minor: usize,
    /// The reviews that list minor issues, and those that note some.
    pub minor_listed: usize,
    pub minor_noted: usize,
    pub tasks: usize,
    pub first_passed: usize,
    pub rounds_with_issues: usize,
    /// The tasks of which a review noted some, and of these the ones that got tasks to follow them up.
    pub minor_tasks: usize,
    pub followed_up: usize,
    pub follow_ups: usize,
}

/// The serious issues found in the work of one model at one effort.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Cell {
    pub tasks: usize,
    pub reviews: usize,
    pub with_issues: usize,
    pub serious: usize,
}

/// The effort of an agent that wasn't told any.
pub const DEFAULT: &str = "default";
const EFFORTS: [&str; 7] = ["minimal", "low", "medium", "high", "xhigh", "max", DEFAULT];

pub fn effort_label(effort: &str) -> &str {
    if effort == DEFAULT { "Default" } else { effort }
}

/// By model: at all efforts, and at each of those there are.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Issues {
    pub efforts: Vec<String>,
    /// The last is of all models.
    pub rows: Vec<(String, Cell, Vec<Option<Cell>>)>,
}

impl Tokens {
    pub fn totals(&self) -> Totals {
        Totals::of(&self.rows)
    }

    pub fn by_purpose(&self, metric: Metric) -> Vec<(Purpose, Totals)> {
        most(&self.rows, |r| r.purpose, metric)
    }

    /// By model and what ran it.
    pub fn by_model(&self, metric: Metric) -> Vec<((String, String), Totals)> {
        most(&self.rows, |r| (r.model.clone(), r.runtime.clone()), metric)
    }

    /// What each of `days` used, by [`Purpose::ALL`].
    pub fn by_day(&self, days: &[Day], zone: &Zone) -> Vec<[Totals; 8]> {
        let mut out = vec![[Totals::default(); 8]; days.len()];
        for r in &self.rows {
            if let Ok(at) = days.binary_search(&zone.day_at(r.at)) {
                out[at][r.purpose as usize].add(&r.totals);
            }
        }
        out
    }

    pub fn by_task(&self, metric: Metric) -> Vec<TaskUsage> {
        let own = self.rows.iter().filter(|r| r.id.is_ok()).filter_map(|r| Some((r.owner.as_deref()?, r)));
        let mut out: Vec<_> = collect(own, |(id, _)| *id)
            .into_iter()
            .map(|(id, rows)| {
                let rows: Vec<_> = rows.into_iter().map(|(_, r)| r).collect();
                let of = || rows.iter().copied();
                TaskUsage {
                    task: id.to_owned(),
                    totals: Totals::of(of()),
                    parts: most(of(), |r| r.purpose, metric),
                    models: most(of(), |r| r.model.clone(), metric),
                }
            })
            .collect();
        out.sort_by(|a, b| b.totals.value(metric).total_cmp(&a.totals.value(metric)));
        out
    }

    /// `reviews`, and the tasks among `of` they are of.
    fn found<'a>(&self, reviews: impl IntoIterator<Item = &'a Review>, of: &[&str]) -> Found {
        let mut f = Found { tasks: of.len(), ..Found::default() };
        for r in reviews {
            f.reviews += 1;
            f.with_issues += usize::from(r.issues);
            f.serious += r.serious;
            f.minor += r.minor.unwrap_or(0);
            f.minor_listed += usize::from(r.minor.is_some());
            f.minor_noted += usize::from(r.minor_noted);
        }
        for task in of {
            let rounds = self.rounds.get(*task).map(Vec::as_slice).unwrap_or_default();
            f.first_passed += usize::from(rounds.first().is_some_and(|(_, issues)| !issues));
            f.rounds_with_issues += rounds.iter().filter(|(_, issues)| *issues).count();
            let noted = self.reviews.iter().find(|r| r.task == *task && r.minor_noted).map(|r| r.at);
            let after = noted.map_or(0, |noted| self.follow_ups.iter().filter(|(by, at)| by == task && *at > noted).count());
            f.minor_tasks += usize::from(noted.is_some());
            f.followed_up += usize::from(after > 0);
            f.follow_ups += after;
        }
        f
    }

    fn reviewed(&self) -> Vec<&str> {
        collect(&self.reviews, |r| r.task.as_str()).into_iter().map(|(id, _)| id).collect()
    }

    pub fn reviews_found(&self) -> Found {
        self.found(&self.reviews, &self.reviewed())
    }

    /// The rounds that there were reviews in.
    pub fn review_rounds(&self) -> usize {
        self.reviews.iter().map(|r| (&r.task, r.round)).collect::<HashSet<_>>().len()
    }

    /// By the model of the agents whose work was reviewed.
    pub fn by_implementer(&self) -> Vec<(String, Found)> {
        let model = |task: &&str| self.threads.get(*task).and_then(|t| t.model.clone()).unwrap_or_else(|| "Unknown".into());
        let mut out: Vec<_> = collect(self.reviewed(), model)
            .into_iter()
            .map(|(model, tasks)| {
                let found = self.found(self.reviews.iter().filter(|r| tasks.contains(&r.task.as_str())), &tasks);
                (model, found)
            })
            .collect();
        out.sort_by_key(|(_, f)| std::cmp::Reverse(f.tasks));
        out
    }

    pub fn by_reviewer(&self) -> Vec<(String, Found)> {
        let mut out: Vec<_> = collect(&self.reviews, |r| r.reviewer.clone()).into_iter().map(|(who, rs)| (who, self.found(rs, &[]))).collect();
        out.sort_by_key(|(_, f)| std::cmp::Reverse(f.reviews));
        out
    }

    pub fn issues(&self) -> Issues {
        let rank = |e: &str| EFFORTS.iter().position(|known| *known == e).unwrap_or(EFFORTS.len() - 1) * 2 + usize::from(!EFFORTS.contains(&e));
        let mut efforts: Vec<String> = collect(&self.reviews, |r| r.effort.clone()).into_iter().map(|(e, _)| e).collect();
        // One that isn't known comes before the default, which is last.
        efforts.sort_by_key(|e| (if e == DEFAULT { usize::MAX } else { rank(e) }, e.clone()));
        let cell = |rs: &[&Review]| Cell {
            tasks: rs.iter().map(|r| &r.task).collect::<HashSet<_>>().len(),
            reviews: rs.len(),
            with_issues: rs.iter().filter(|r| r.issues).count(),
            serious: rs.iter().map(|r| r.serious).sum(),
        };
        let row = |model: String, rs: Vec<&Review>| {
            let at = |e: &String| rs.iter().copied().filter(|r| r.effort == *e).collect::<Vec<_>>();
            let each = efforts.iter().map(at).map(|of| (!of.is_empty()).then(|| cell(&of))).collect();
            (model, cell(&rs), each)
        };
        let mut rows: Vec<_> = collect(&self.reviews, |r| r.model.clone()).into_iter().map(|(model, rs)| row(model, rs)).collect();
        rows.sort_by(|a, b| (b.1.serious, b.1.reviews).cmp(&(a.1.serious, a.1.reviews)).then_with(|| a.0.cmp(&b.0)));
        rows.push(row("All models".into(), self.reviews.iter().collect()));
        Issues { efforts, rows }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::logic::analytics::tests::{day, target};

    fn report() -> Report {
        let used = |run: Option<&str>, task: Option<&str>, kind: &str, day: u32, model: &str, n: u32| {
            json!({ "run_id": run, "task_id": task, "kind": kind, "at": format!("2026-12-{day}T10:00:00Z"), "model": model,
                "runtime": if model == "gpt" { "codex" } else { "claude" }, "input_tokens": n, "output_tokens": 10, "cache_read_tokens": n * 3,
                "cache_write_tokens": 100, "cache_write_1h_tokens": if day == 22 { json!(60) } else { json!(null) },
                "cache_write_5m_tokens": if day == 22 { json!(40) } else { json!(null) }, "cost_usd": 0.25 })
        };
        let reviewed = |at: u32, task: &str, verdict: &str, serious: u32, noted: bool| {
            json!({ "task_id": task, "thread_id": "r", "at": format!("2026-12-{at}T11:00:00Z"), "verdict": verdict, "serious": serious,
                "minor": if noted { json!(2) } else { json!(null) }, "minor_noted": noted, "label": "Codex", "model": "gpt", "round": at,
                "effort": if at == 22 { "high" } else { "" }, "task_model": null })
        };
        serde_json::from_value(json!({
            "usage": [
                used(Some("1"), Some("a"), "agent", 22, "opus", 1000), used(Some("1"), Some("a"), "agent", 22, "haiku", 100),
                used(Some("2"), Some("r"), "agent", 23, "gpt", 500), used(Some("3"), Some("a"), "compact", 23, "opus", 10),
                used(None, Some("a"), "title", 23, "haiku", 1), used(None, None, "window", 23, "haiku", 1),
            ],
            "reviews": [reviewed(22, "a", "issues", 3, true), reviewed(23, "a", "pass", 0, false)],
            "rounds": [{ "task_id": "a", "round": 23, "verdict": "pass" }, { "task_id": "a", "round": 22, "verdict": "issues" }],
            "follow_ups": [{ "task_id": "n", "created_by": "a", "at": "2026-12-23T12:00:00Z" }, { "task_id": "o", "created_by": "a", "at": "2026-12-01T12:00:00Z" }],
            "tasks": [
                { "id": "a", "project_id": "p", "kind": "task", "number": 7, "title": "A", "status": "done", "model": "opus" },
                { "id": "r", "project_id": "p", "kind": "review", "number": 0, "title": "Review", "status": "done", "parent_id": "a", "task_type": "review" },
            ],
            "projects": [{ "id": "p", "name": "Demo", "key": "DE" }],
            "pending": 2,
        }))
        .unwrap()
    }

    #[test]
    fn tokens_are_added_up_by_what_they_were_for() {
        let t = read(&[(&target("Work"), &report())], None);
        let all = t.totals();
        assert_eq!((all.runs, all.calls, t.pending, all.uses()), (3, 2, 2, "3 runs and 2 calls".into()));
        assert_eq!(
            t.by_purpose(Metric::Tokens).iter().map(|(p, _)| *p).collect::<Vec<_>>(),
            [Purpose::Task, Purpose::Review, Purpose::Compaction, Purpose::Title, Purpose::Window]
        );
        assert_eq!(t.by_model(Metric::Tokens)[0].0, ("opus".into(), "claude".into()));
        let tasks = t.by_task(Metric::Tokens);
        assert_eq!((tasks.len(), tasks[0].totals.runs, tasks[0].part(&[Purpose::Review], Metric::Cost)), (1, 3, Some(0.25)));
        assert_eq!(tasks[0].part(&[Purpose::Summary], Metric::Cost), None);
        let days = t.by_day(&[day("2026-12-22"), day("2026-12-23")], &Zone::default());
        assert_eq!((days[0][0].input, days[1][1].input, days[1][0].input), (1100.0, 500.0, 0.0));
        // A window's prompt is of no thread, so of no project.
        assert_eq!(read(&[(&target("Work"), &report())], Some("p")).rows.len(), 5);
    }

    #[test]
    fn the_cache_is_told_of() {
        let t = read(&[(&target("Work"), &report())], None).totals();
        assert_eq!(t.writes_said(), "1h 120, 5m 80, 300 unknown, 100 not Claude's, n/a");
        assert!(t.cache_said().starts_with("5k cache reads · 600 cache writes (1h 120"));
        let of = |input: f64, cache_read: f64| Totals { input, cache_read, ..Totals::default() };
        assert!(of(400_000.0, 600_000.0).poor() && !of(1.0, 1.0).poor() && !of(1e5, 9e5).poor());
        assert_eq!((of(1.0, 3.0).hit_said(), of(0.0, 0.0).hit_said()), ("75%".into(), "–".into()));
    }

    #[test]
    fn reviews_are_told_by_who_did_what() {
        let t = read(&[(&target("Work"), &report())], None);
        let f = t.reviews_found();
        assert_eq!((f.reviews, f.with_issues, f.serious, f.tasks, f.first_passed, f.rounds_with_issues), (2, 1, 3, 1, 0, 1));
        assert_eq!((f.minor, f.minor_listed, f.minor_tasks, f.followed_up, f.follow_ups), (2, 1, 1, 1, 1));
        assert_eq!((t.review_rounds(), t.by_implementer()[0].0.as_str(), t.by_reviewer()[0].0.as_str()), (2, "opus", "Codex · gpt"));
        let i = t.issues();
        assert_eq!(i.efforts, ["high", DEFAULT]);
        assert_eq!((i.rows.len(), i.rows[0].0.as_str(), i.rows[1].0.as_str()), (2, "opus", "All models"));
        assert_eq!((i.rows[0].2[0].unwrap().serious, i.rows[0].2[1].unwrap().serious, i.rows[0].1.reviews), (3, 0, 2));
    }

    #[test]
    fn amounts_are_short() {
        assert_eq!([0.0, 999.0, 1_500.0, 3_400_000.0, 4e6, 12e6, 2.5e9].map(tokens), ["0", "999", "2k", "3.4M", "4M", "12M", "2.5B"]);
        assert_eq!([0.0, 99.5, 1234.4].map(usd), ["$0.00", "$99.50", "$1,234"]);
    }
}
