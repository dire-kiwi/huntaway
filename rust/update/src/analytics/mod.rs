//! A profile's analytics (apps/server/src/analytics/Analytics.ts; inventory 07, sections 2 and 3): when the user
//! prompted which task and when agents ran, for time tracking (`report`); how big contexts got (`contextStats`); and
//! the tokens agents used and what reviews found (`tokenStats`). Built from what threads and runs already record, so it
//! covers history from before it existed. The UI turns the events into active time and calendar views; this only picks
//! them out. Review threads count towards the task they review.
//!
//! The reads run on a read connection of the board's database, as the TypeScript's run on its one connection: they are
//! indexed, and a year of a busy board's runs reads in tens of milliseconds.

pub mod disk;
pub mod repo;
mod time;

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use huntaway_platform::db::Db;
use huntaway_protocol::errors::RpcError;
use huntaway_protocol::rpc::analytics::{
    AnalyticsEvent, AnalyticsProject, AnalyticsReport, AnalyticsRun, AnalyticsTask, ContextReport,
    FollowUp, ReviewRow, RoundRow, TokenReport, UsageRow, UsageTask,
};
use rusqlite::Connection;
use serde_json::Value;

pub use time::parse_ts;

/// The board's own prompt when a task is started, before those messages were marked `start`.
pub const START_TEXT: &str = huntaway_prompts::texts::common::DEFAULT_START;
/// The board's prompt when the user moves a task to "Ready for merge".
pub const MERGE_PREFIX: &str = "The user moved this task to \"Ready for merge\"";
/// Prompts are cut to this many characters; the dashboard only shows a preview.
pub const TEXT_LIMIT: usize = 280;

/// Why an analytics read failed: one of the contract's errors, or the database's (a defect).
#[derive(Debug)]
pub enum Fail {
    Error(RpcError),
    Defect(String),
}

impl From<rusqlite::Error> for Fail {
    fn from(e: rusqlite::Error) -> Self {
        Fail::Defect(format!("database: {e}"))
    }
}

impl From<RpcError> for Fail {
    fn from(e: RpcError) -> Self {
        Fail::Error(e)
    }
}

/// What a user message on a thread says of itself (the readers' `UserMessageData`, what `classify` needs).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct UserMessage {
    pub text: String,
    pub auto: bool,
    pub from_agent: bool,
    pub start: bool,
}

impl UserMessage {
    /// From its item's JSON and its metadata's (a missing or unreadable field is absent).
    pub fn of(data: &str, meta: Option<&str>) -> UserMessage {
        let item: Value = huntaway_protocol::json_text::from_str(data).unwrap_or(Value::Null);
        let meta: Value = meta
            .and_then(|m| huntaway_protocol::json_text::from_str(m).ok())
            .unwrap_or(Value::Null);
        let flag = |k: &str| meta.get(k).and_then(Value::as_bool) == Some(true);
        let text = if item.get("type").and_then(Value::as_str) == Some("user_message") {
            item.get("text")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned()
        } else {
            String::new()
        };
        UserMessage {
            text,
            auto: flag("auto"),
            from_agent: flag("from_agent"),
            start: flag("start"),
        }
    }
}

/// What a user message on a thread counts as, if anything: `prompt`, `start` or `merge`.
pub fn classify(m: &UserMessage) -> Option<&'static str> {
    if m.from_agent {
        return None;
    }
    if !m.auto {
        return Some("prompt");
    }
    if m.start || m.text == START_TEXT {
        return Some("start");
    }
    if m.text.starts_with(MERGE_PREFIX) {
        return Some("merge");
    }
    None
}

/// JavaScript's `trimEnd`: its white space is Unicode's and the byte order mark.
fn trim_end_js(s: &str) -> &str {
    s.trim_end_matches(|c: char| c.is_whitespace() || c == '\u{feff}')
}

/// A prompt cut to [`TEXT_LIMIT`] characters (code points, as `Array.from` counts them).
pub fn clip(text: &str) -> String {
    if text.chars().count() <= TEXT_LIMIT {
        return text.to_owned();
    }
    let head: String = text.chars().take(TEXT_LIMIT).collect();
    format!("{}…", trim_end_js(&head))
}

/// A task's submissions, by round, as `reviewRounds` takes them.
pub struct TaskSubmissions {
    pub task: String,
    pub rows: Vec<repo::RoundStatRow>,
}

/// Every round of review of the tasks in `subs` (each task's submissions by round), and the number of each task's
/// rounds by when they started (keyed `(task, round)`). A round is its submissions' `round`.
pub fn review_rounds(subs: &[TaskSubmissions]) -> (Vec<RoundRow>, HashMap<(String, String), i64>) {
    let mut rounds: Vec<RoundRow> = Vec::new();
    let mut numbers = HashMap::new();
    for s in subs {
        let mut n = 0;
        for row in &s.rows {
            let new = rounds
                .last()
                .is_none_or(|last| last.task_id != s.task || last.at != row.round);
            if new {
                n += 1;
                rounds.push(RoundRow {
                    task_id: s.task.clone(),
                    round: n,
                    at: row.round.clone(),
                    verdict: "pass".into(),
                    serious: 0,
                    reviewers: 0,
                });
            }
            let Some(r) = rounds.last_mut() else { continue };
            r.reviewers += 1;
            r.serious += row.serious;
            if row.verdict == "issues" {
                r.verdict = "issues".into();
            }
            numbers.insert((s.task.clone(), row.round.clone()), r.round);
        }
    }
    (rounds, numbers)
}

/// The analytics of a host's profiles, over its database.
pub struct Analytics {
    db: Arc<Db>,
}

impl Analytics {
    pub fn new(db: Arc<Db>) -> Analytics {
        Analytics { db }
    }

    fn read<A>(&self, f: impl FnOnce(&Connection) -> Result<A, Fail>) -> Result<A, Fail> {
        self.db.read(f)
    }

    /// `analytics.report`.
    pub fn report(&self, profile: &str, from: &str, to: &str) -> Result<AnalyticsReport, Fail> {
        self.read(|c| report(c, profile, from, to))
    }

    /// `analytics.contextStats`.
    pub fn context_stats(
        &self,
        profile: &str,
        from: &str,
        to: &str,
    ) -> Result<ContextReport, Fail> {
        self.read(|c| context_stats(c, profile, from, to))
    }

    /// `analytics.tokenStats`.
    pub fn token_stats(&self, profile: &str, from: &str, to: &str) -> Result<TokenReport, Fail> {
        self.read(|c| token_stats(c, profile, from, to))
    }
}

/// The range as stored times compare, or why not; NotFound for a profile that isn't here.
fn range(c: &Connection, profile: &str, from: &str, to: &str) -> Result<(String, String), Fail> {
    let f =
        parse_ts(from).ok_or_else(|| RpcError::invalid("from", "from must be an RFC 3339 time"))?;
    let t = parse_ts(to).ok_or_else(|| RpcError::invalid("to", "to must be an RFC 3339 time"))?;
    if !repo::profile_exists(c, profile)? {
        return Err(RpcError::not_found("profile", profile).into());
    }
    Ok((f, t))
}

/// The tasks `ids` refer to (by id, byte order), and the profile's projects.
fn tasks_and_projects(
    c: &Connection,
    profile: &str,
    ids: impl IntoIterator<Item = String>,
) -> Result<(Vec<AnalyticsTask>, Vec<AnalyticsProject>), Fail> {
    let mut ids: Vec<String> = ids
        .into_iter()
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    ids.sort();
    let mut tasks = Vec::new();
    for id in ids {
        if let Some(t) = repo::task(c, &id)? {
            tasks.push(t);
        }
    }
    Ok((tasks, repo::projects(c, profile)?))
}

pub fn report(
    c: &Connection,
    profile: &str,
    from: &str,
    to: &str,
) -> Result<AnalyticsReport, Fail> {
    let (from, to) = range(c, profile, from, to)?;
    let owner: HashMap<String, String> = repo::owners(c, profile)?.into_iter().collect();
    let mut events = Vec::new();
    for m in repo::user_messages_between(c, profile, &from, &to)? {
        let data = UserMessage::of(&m.data, m.meta.as_deref());
        let Some(kind) = classify(&data) else {
            continue;
        };
        events.push(AnalyticsEvent {
            at: m.created_at,
            task_id: owner.get(&m.task_id).cloned().unwrap_or(m.task_id),
            kind: kind.into(),
            text: if kind == "prompt" {
                clip(&data.text)
            } else {
                String::new()
            },
        });
    }
    let runs: Vec<AnalyticsRun> = repo::run_spans(c, profile, &from, &to)?
        .into_iter()
        .map(|r| AnalyticsRun {
            task_id: r.owner,
            kind: r.kind,
            started_at: r.created_at,
            ended_at: r.ended_at,
        })
        .collect();
    let ids = events
        .iter()
        .map(|e| e.task_id.clone())
        .chain(runs.iter().map(|r| r.task_id.clone()));
    let (tasks, projects) = tasks_and_projects(c, profile, ids)?;
    Ok(AnalyticsReport {
        events,
        runs,
        tasks,
        projects,
    })
}

pub fn context_stats(
    c: &Connection,
    profile: &str,
    from: &str,
    to: &str,
) -> Result<ContextReport, Fail> {
    let (from, to) = range(c, profile, from, to)?;
    let stats = repo::context_stats(c, profile, &from, &to)?;
    let (tasks, projects) =
        tasks_and_projects(c, profile, stats.iter().map(|s| s.task_id.clone()))?;
    Ok(ContextReport {
        stats,
        tasks,
        projects,
    })
}

pub fn token_stats(
    c: &Connection,
    profile: &str,
    from: &str,
    to: &str,
) -> Result<TokenReport, Fail> {
    let (from, to) = range(c, profile, from, to)?;
    let mut usage: Vec<UsageRow> = repo::run_usage(c, profile, &from, &to)?
        .into_iter()
        .map(|r| UsageRow {
            run_id: Some(r.run_id),
            call_id: None,
            task_id: Some(r.task_id),
            kind: r.kind,
            at: r.created_at,
            model: r.model,
            runtime: r.runtime,
            input_tokens: r.input_tokens,
            output_tokens: r.output_tokens,
            cache_read_tokens: r.cache_read_tokens,
            cache_write_tokens: r.cache_write_tokens,
            cache_write_1h_tokens: r.cache_write_1h_tokens,
            cache_write_5m_tokens: r.cache_write_5m_tokens,
            reasoning_tokens: r.reasoning_tokens,
            cost_usd: r.cost_usd,
            estimated: r.estimated != 0,
        })
        .collect();
    for r in repo::call_usage(c, profile, &from, &to)? {
        usage.push(UsageRow {
            run_id: None,
            call_id: r.call_id,
            task_id: r.task_id,
            kind: r.purpose,
            at: r.at,
            model: r.model,
            runtime: r.runtime,
            input_tokens: r.input_tokens,
            output_tokens: r.output_tokens,
            cache_read_tokens: r.cache_read_tokens,
            cache_write_tokens: r.cache_write_tokens,
            cache_write_1h_tokens: r.cache_write_1h_tokens,
            cache_write_5m_tokens: r.cache_write_5m_tokens,
            reasoning_tokens: r.reasoning_tokens,
            cost_usd: r.cost_usd,
            estimated: false,
        });
    }
    // Stable, as JavaScript's sort is.
    usage.sort_by(|a, b| a.at.cmp(&b.at));

    let stats = repo::review_stats(c, profile, &from, &to)?;
    let mut reviews = Vec::with_capacity(stats.len());
    for r in &stats {
        reviews.push(ReviewRow {
            task_id: r.task_id.clone(),
            thread_id: r.thread_id.clone(),
            at: r.at.clone(),
            verdict: r.verdict.clone(),
            serious: r.serious,
            minor: r.minor,
            minor_noted: r.minor_noted != 0,
            label: r.label.clone(),
            model: match &r.run_id {
                Some(run) => repo::run_model(c, run)?,
                None => None,
            },
            round: 0,
            effort: r.effort.clone(),
            task_model: repo::task_model_before(c, &r.task_id, &r.at)?,
        });
    }
    let mut reviewed: Vec<String> = reviews
        .iter()
        .map(|r| r.task_id.clone())
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    reviewed.sort();
    let mut subs = Vec::with_capacity(reviewed.len());
    for task in reviewed {
        let rows = repo::rounds(c, &task)?;
        subs.push(TaskSubmissions { task, rows });
    }
    let (rounds, numbers) = review_rounds(&subs);
    for (r, s) in reviews.iter_mut().zip(&stats) {
        r.round = numbers
            .get(&(r.task_id.clone(), s.round.clone()))
            .copied()
            .unwrap_or(0);
    }

    // The tasks the rows are for, with the tasks their threads review: a set in the order its ids were first seen.
    let mut seen: HashSet<String> = HashSet::new();
    let mut ids: Vec<String> = Vec::new();
    fn see(id: &str, seen: &mut HashSet<String>, ids: &mut Vec<String>) {
        if seen.insert(id.to_owned()) {
            ids.push(id.to_owned());
        }
    }
    for u in &usage {
        if let Some(t) = &u.task_id {
            see(t, &mut seen, &mut ids);
        }
    }
    for r in &reviews {
        see(&r.task_id, &mut seen, &mut ids);
        see(&r.thread_id, &mut seen, &mut ids);
    }
    let mut i = 0;
    while i < ids.len() {
        if let Some(p) = repo::parent_of(c, &ids[i])? {
            see(&p, &mut seen, &mut ids);
        }
        i += 1;
    }
    let follow_ups: Vec<FollowUp> = repo::follow_ups(c, profile)?
        .into_iter()
        .map(|r| FollowUp {
            task_id: r.id,
            created_by: r.created_by,
            at: r.created_at,
        })
        .filter(|f| seen.contains(&f.created_by))
        .collect();
    let (infos, projects) = tasks_and_projects(
        c,
        profile,
        ids.into_iter()
            .chain(follow_ups.iter().map(|f| f.task_id.clone())),
    )?;
    let mut tasks = Vec::with_capacity(infos.len());
    for info in infos {
        let extra = repo::task_extra(c, &info.id)?;
        let (parent_id, task_type, group_name, model) = match extra {
            Some(e) => (e.parent_id, e.task_type, e.group_name, e.model),
            None => (None, None, None, None),
        };
        tasks.push(UsageTask {
            id: info.id,
            project_id: info.project_id,
            kind: info.kind,
            number: info.number,
            title: info.title,
            status: info.status,
            parent_id,
            task_type,
            subproject: false,
            group_name,
            model,
        });
    }
    let pending = repo::pending(c, profile)?;
    Ok(TokenReport {
        usage,
        reviews,
        rounds,
        follow_ups,
        tasks,
        projects,
        pending,
    })
}

#[cfg(test)]
mod tests;
