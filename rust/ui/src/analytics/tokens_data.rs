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
