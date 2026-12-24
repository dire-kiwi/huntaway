//! What a profile's threads did, used and found in a time (Settings → Analytics), and what they take on disk.

pub mod disk;

use std::collections::{BTreeSet, HashMap, HashSet};

use rusqlite::Connection;
use serde::Deserialize;
use serde_json::Value;

use crate::app::Inner;
use crate::contract::types::*;
use crate::error::{Res, invalid, not_found};
use crate::platform::row::Rows;
use crate::platform::{text::clip, time};
use crate::prompts::project_defaults::DEFAULT_START;

const MERGE_PREFIX: &str = "The user moved this task to \"Ready for merge\"";
const TEXT_LIMIT: usize = 280;
/// A review thread's work is the task's that it reviews.
const OWNER: &str = "COALESCE(CASE WHEN t.kind = 'review' THEN t.parent_id END, t.id)";

/// Whose message it is: the user's own words, the board's start of a task or of its merge, or none of these.
fn classify(item: &Value, meta: &Value) -> Option<&'static str> {
    let is = |name: &str| meta[name] == true;
    let text = item["text"].as_str().unwrap_or_default();
    match () {
        () if is("from_agent") => None,
        () if !is("auto") => Some("prompt"),
        () if is("start") || text == DEFAULT_START => Some("start"),
        () if text.starts_with(MERGE_PREFIX) => Some("merge"),
        () => None,
    }
}

struct Range<'a> {
    profile: &'a str,
    from: String,
    to: String,
}
impl<'a> Range<'a> {
    fn read(c: &Connection, profile: &'a str, from: &str, to: &str) -> Res<Self> {
        let at = |field: &str, text: &str| {
            let is_full = text.len() >= 20 && matches!(text.as_bytes()[10], b'T' | b't' | b' ');
            let ms = is_full.then(|| time::parse(&text.replace(' ', "T").to_uppercase())).flatten();
            ms.map(time::iso).ok_or_else(|| invalid(field, format!("{field} must be an RFC 3339 time")))
        };
        let range = Self { profile, from: at("from", from)?, to: at("to", to)? };
        need_profile(c, profile)?;
        Ok(range)
    }
    /// What fills a query's `?1` (the profile), `?2` (from) and `?3` (to).
    fn params(&self) -> [&str; 3] {
        [self.profile, &self.from, &self.to]
    }
}
fn need_profile(c: &Connection, id: &str) -> Res<()> {
    let known = c.count("SELECT COUNT(*) FROM profiles WHERE id = ?", [id])? != 0;
    known.then_some(()).ok_or_else(|| not_found("profile", id))
}

fn tasks<'a>(c: &Connection, ids: impl Iterator<Item = &'a str>) -> Res<Vec<AnalyticsTask>> {
    let mut out = vec![];
    for id in ids.collect::<BTreeSet<_>>() {
        out.extend(c.row("SELECT id, project_id, kind, number, title, status FROM tasks WHERE id = ?", [id])?);
    }
    Ok(out)
}
fn projects(c: &Connection, profile: &str) -> Res<Vec<AnalyticsProject>> {
    c.rows("SELECT id, name, key FROM projects WHERE profile_id = ? ORDER BY created_at", [profile])
}

pub fn report(app: &Inner, p: &AnalyticsContextStatsPayload) -> Res<AnalyticsReport> {
    #[derive(Deserialize)]
    struct Said {
        at: String,
        task_id: String,
        data: Value,
        meta: Option<Value>,
    }
    app.read(|c| {
        let range = Range::read(c, &p.profile_id, &p.from, &p.to)?;
        let sql = format!(
            "SELECT i.created_at AS at, {OWNER} AS task_id, i.data, i.meta FROM thread_items i JOIN tasks t ON t.id = i.task_id
             WHERE i.type = 'user_message' AND i.created_at >= ?2 AND i.created_at < ?3 AND t.profile_id = ?1 ORDER BY i.created_at, i.task_id, i.pos"
        );
        let mut events = vec![];
        for m in c.rows::<Said>(&sql, range.params())? {
            if let Some(kind) = classify(&m.data, &m.meta.unwrap_or_default()) {
                let text = if kind == "prompt" { clip(m.data["text"].as_str().unwrap_or_default(), TEXT_LIMIT) } else { String::new() };
                events.push(AnalyticsReportEvent { at: m.at, task_id: m.task_id, kind: kind.into(), text });
            }
        }
        let sql = format!(
            "SELECT {OWNER} AS task_id, r.kind, r.created_at AS started_at, r.ended_at FROM runs r JOIN tasks t ON t.id = r.task_id
             WHERE t.profile_id = ?1 AND r.created_at < ?3 AND (r.ended_at IS NULL OR r.ended_at > ?2) ORDER BY r.created_at"
        );
        let runs: Vec<AnalyticsReportRun> = c.rows(&sql, range.params())?;
        let tasks = tasks(c, events.iter().map(|e| e.task_id.as_str()).chain(runs.iter().map(|r| r.task_id.as_str())))?;
        Ok(AnalyticsReport { events, runs, tasks, projects: projects(c, range.profile)? })
    })
}

pub fn context(app: &Inner, p: &AnalyticsContextStatsPayload) -> Res<ContextReport> {
    app.read(|c| {
        let range = Range::read(c, &p.profile_id, &p.from, &p.to)?;
        let stats: Vec<ContextStat> = c.rows(
            "SELECT s.at, s.task_id, s.kind, s.tokens, s.start_tokens, s.post_tokens, s.max_tokens, s.model, s.source, s.cost_usd, s.duration_ms
             FROM context_stats s JOIN tasks t ON t.id = s.task_id WHERE t.profile_id = ?1 AND s.at >= ?2 AND s.at < ?3 ORDER BY s.at",
            range.params(),
        )?;
        let tasks = tasks(c, stats.iter().map(|s| s.task_id.as_str()))?;
        Ok(ContextReport { stats, tasks, projects: projects(c, range.profile)? })
    })
}

const TOKENS: &str = "u.model, u.runtime, u.input_tokens, u.output_tokens, u.cache_read_tokens, u.cache_write_tokens,
    u.cache_write_1h_tokens, u.cache_write_5m_tokens, u.reasoning_tokens, u.cost_usd";

fn usage(c: &Connection, range: &Range) -> Res<Vec<UsageRow>> {
    let runs = format!(
        "SELECT u.run_id, NULL AS call_id, r.task_id, r.kind, r.created_at AS at, {TOKENS}, u.estimated
         FROM token_usage u JOIN runs r ON r.id = u.run_id JOIN tasks t ON t.id = r.task_id
         WHERE t.profile_id = ?1 AND r.created_at >= ?2 AND r.created_at < ?3 ORDER BY r.created_at"
    );
    // A call of no task is its Claude config's first profile's, or the first profile's when no profile has the config.
    let calls = format!(
        "SELECT NULL AS run_id, u.call_id, u.task_id, u.purpose AS kind, u.at, {TOKENS}, 0 AS estimated FROM call_usage u LEFT JOIN tasks t ON t.id = u.task_id
         WHERE u.at >= ?2 AND u.at < ?3 AND (t.profile_id = ?1 OR (u.task_id IS NULL AND ?1 = COALESCE(
           (SELECT p.id FROM profiles p WHERE EXISTS (SELECT 1 FROM json_each(p.claude_config_ids) j WHERE j.value = u.config_id)
            ORDER BY p.created_at, p.rowid LIMIT 1),
           (SELECT id FROM profiles ORDER BY created_at, rowid LIMIT 1)))) ORDER BY u.at"
    );
    let mut all: Vec<UsageRow> = c.rows(&runs, range.params())?;
    all.extend(c.rows::<UsageRow>(&calls, range.params())?);
    all.sort_by(|a, b| a.at.cmp(&b.at));
    Ok(all)
}

#[derive(Deserialize)]
struct Reviewed {
    task_id: String,
    thread_id: String,
    at: String,
    verdict: String,
    serious: i64,
    minor: Option<i64>,
    minor_noted: bool,
    label: Option<String>,
    run_id: Option<String>,
    round: String,
    effort: Option<String>,
}
/// The rounds of the tasks' reviews, each task's numbered from its first.
fn rounds<'a>(c: &Connection, tasks: impl Iterator<Item = &'a str>) -> Res<Vec<RoundRow>> {
    #[derive(Deserialize)]
    struct Row {
        round: String,
        verdict: String,
        serious: i64,
    }
    let mut out: Vec<RoundRow> = vec![];
    for task in tasks.collect::<BTreeSet<_>>() {
        let first = out.len();
        for row in c.rows::<Row>("SELECT round, verdict, serious FROM review_stats WHERE task_id = ? ORDER BY round", [task])? {
            if out[first..].last().is_none_or(|r| r.at != row.round) {
                let round = i64::try_from(out.len() - first + 1).unwrap_or(i64::MAX);
                out.push(RoundRow { task_id: task.into(), round, at: row.round, verdict: "pass".into(), ..RoundRow::default() });
            }
            if let Some(r) = out.last_mut() {
                r.reviewers += 1;
                r.serious += row.serious;
                if row.verdict == "issues" {
                    r.verdict = row.verdict;
                }
            }
        }
    }
    Ok(out)
}
fn reviews(c: &Connection, stats: Vec<Reviewed>, rounds: &[RoundRow]) -> Res<Vec<ReviewRow>> {
    let numbers: HashMap<(&str, &str), i64> = rounds.iter().map(|r| ((r.task_id.as_str(), r.at.as_str()), r.round)).collect();
    let one = |r: Reviewed| {
        let of_run = "SELECT model FROM token_usage WHERE run_id = ? ORDER BY output_tokens DESC, cost_usd DESC LIMIT 1";
        // The model that did what is reviewed: the task's last run with a prompt before it.
        let before =
            "SELECT u.model FROM token_usage u WHERE u.run_id = (SELECT r.id FROM runs r WHERE r.task_id = ? AND r.kind = 'prompt' AND r.created_at < ?
              AND EXISTS (SELECT 1 FROM token_usage x WHERE x.run_id = r.id) ORDER BY r.created_at DESC LIMIT 1)
            ORDER BY u.output_tokens DESC, u.cost_usd DESC LIMIT 1";
        Ok(ReviewRow {
            model: r.run_id.as_ref().map(|run| c.one(of_run, [run])).transpose()?.flatten(),
            round: numbers.get(&(r.task_id.as_str(), r.round.as_str())).copied().unwrap_or(0),
            task_model: c.one(before, [&r.task_id, &r.at])?,
            task_id: r.task_id,
            thread_id: r.thread_id,
            at: r.at,
            verdict: r.verdict,
            serious: r.serious,
            minor: r.minor,
            minor_noted: r.minor_noted,
            label: r.label,
            effort: r.effort,
        })
    };
    stats.into_iter().map(one).collect()
}

pub fn tokens(app: &Inner, p: &AnalyticsContextStatsPayload) -> Res<TokenReport> {
    app.read(|c| {
        let range = Range::read(c, &p.profile_id, &p.from, &p.to)?;
        let usage = usage(c, &range)?;
        let stats: Vec<Reviewed> = c.rows(
            "SELECT s.task_id, s.thread_id, s.at, s.verdict, s.serious, s.minor, s.minor_noted, s.label, s.run_id, s.round, s.effort
             FROM review_stats s JOIN tasks t ON t.id = s.task_id WHERE t.profile_id = ?1 AND s.at >= ?2 AND s.at < ?3 ORDER BY s.at",
            range.params(),
        )?;
        let rounds = rounds(c, stats.iter().map(|r| r.task_id.as_str()))?;
        let reviews = reviews(c, stats, &rounds)?;

        // The tasks of these, those above them, and those they made.
        let mut ids: Vec<String> =
            usage.iter().filter_map(|u| u.task_id.clone()).chain(reviews.iter().flat_map(|r| [r.task_id.clone(), r.thread_id.clone()])).collect();
        let mut seen: HashSet<String> = ids.iter().cloned().collect();
        while let Some(id) = ids.pop() {
            let above: Option<String> = c.one("SELECT parent_id FROM tasks WHERE id = ?", [&id])?;
            ids.extend(above.filter(|a| seen.insert(a.clone())));
        }
        let sql = "SELECT id AS task_id, created_by, created_at AS at FROM tasks WHERE created_by IS NOT NULL AND profile_id = ?";
        let mut follow_ups: Vec<TokenReportFollowUp> = c.rows(sql, [range.profile])?;
        follow_ups.retain(|f| seen.contains(&f.created_by));
        let mut tasks = vec![];
        for id in seen.iter().chain(follow_ups.iter().map(|f| &f.task_id)).collect::<BTreeSet<_>>() {
            tasks.extend(c.row::<UsageTask>(
                "SELECT id, project_id, kind, number, title, status, parent_id, task_type, 0 AS subproject, group_name,
                   (SELECT u.model FROM token_usage u JOIN runs r ON r.id = u.run_id WHERE r.task_id = tasks.id
                    GROUP BY u.model ORDER BY SUM(u.output_tokens) DESC, SUM(u.cost_usd) DESC LIMIT 1) AS model
                 FROM tasks WHERE id = ?",
                [id],
            )?);
        }
        let sql = "SELECT COUNT(*) FROM runs r JOIN tasks t ON t.id = r.task_id WHERE t.profile_id = ? AND r.status = 'exited' AND r.usage_at IS NULL";
        let pending = c.count(sql, [range.profile])?;
        Ok(TokenReport { usage, reviews, rounds, follow_ups, tasks, projects: projects(c, range.profile)?, pending })
    })
}

#[cfg(test)]
mod tests;
