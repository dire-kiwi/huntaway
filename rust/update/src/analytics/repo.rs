//! The analytics' reads (apps/server/src/analytics/AnalyticsRepo.ts): runs, `context_stats`, `token_usage`,
//! `call_usage`, `review_stats`, the user messages on threads, and the tasks and projects they're about, for one profile
//! and a range. Statements only, each the TypeScript's text, so SQLite orders their ties the same way.

use huntaway_protocol::rpc::analytics::{AnalyticsProject, AnalyticsTask, ContextStat};
use rusqlite::{Connection, OptionalExtension, Result, Row, params};

/// A review thread's activity belongs to the task under review.
const OWNER: &str = "COALESCE(CASE WHEN t.kind = 'review' THEN t.parent_id END, t.id)";

pub struct RunSpanRow {
    pub owner: String,
    pub kind: String,
    pub created_at: String,
    pub ended_at: Option<String>,
}

pub struct RunUsageRow {
    pub run_id: String,
    pub task_id: String,
    pub kind: String,
    pub created_at: String,
    pub model: String,
    pub runtime: String,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub cache_read_tokens: i64,
    pub cache_write_tokens: i64,
    pub cache_write_1h_tokens: Option<i64>,
    pub cache_write_5m_tokens: Option<i64>,
    pub reasoning_tokens: i64,
    pub cost_usd: Option<f64>,
    pub estimated: i64,
}

pub struct CallUsageRow {
    pub task_id: Option<String>,
    pub purpose: String,
    pub at: String,
    pub model: String,
    pub runtime: String,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub cache_read_tokens: i64,
    pub cache_write_tokens: i64,
    pub reasoning_tokens: i64,
    pub cost_usd: Option<f64>,
    pub call_id: Option<String>,
    pub cache_write_1h_tokens: Option<i64>,
    pub cache_write_5m_tokens: Option<i64>,
}

pub struct ReviewStatRow {
    pub task_id: String,
    pub thread_id: String,
    pub at: String,
    pub verdict: String,
    pub serious: i64,
    pub minor: Option<i64>,
    pub minor_noted: i64,
    pub label: Option<String>,
    pub run_id: Option<String>,
    pub round: String,
    pub effort: Option<String>,
}

pub struct RoundStatRow {
    pub round: String,
    pub verdict: String,
    pub serious: i64,
}

pub struct FollowUpRow {
    pub id: String,
    pub created_by: String,
    pub created_at: String,
}

pub struct TaskExtraRow {
    pub parent_id: Option<String>,
    pub task_type: Option<String>,
    pub group_name: Option<String>,
    pub model: Option<String>,
}

/// A user message on one of the profile's threads: its thread, when, its item's JSON and its metadata's.
pub struct UserMessageRow {
    pub task_id: String,
    pub created_at: String,
    pub data: String,
    pub meta: Option<String>,
}

/// What the disk report needs of a project.
pub struct DiskProjectRow {
    pub id: String,
    pub name: String,
    pub key: String,
    pub repo_path: String,
    pub scratch_path: String,
    pub worktrees_root: String,
}

pub struct WorktreeRow {
    pub id: String,
    pub kind: String,
    pub number: i64,
    pub title: String,
    pub status: String,
    pub path: String,
}

pub struct RunProjectRow {
    pub id: String,
    pub project_id: Option<String>,
}

fn all<A>(
    c: &Connection,
    sql: &str,
    params: impl rusqlite::Params,
    f: impl FnMut(&Row<'_>) -> Result<A>,
) -> Result<Vec<A>> {
    c.prepare_cached(sql)?.query_map(params, f)?.collect()
}

pub fn profile_exists(c: &Connection, profile: &str) -> Result<bool> {
    c.prepare_cached("SELECT id FROM profiles WHERE id = ?")?
        .exists([profile])
}

/// Each task of the profile and the task its activity counts for (a review thread's parent).
pub fn owners(c: &Connection, profile: &str) -> Result<Vec<(String, String)>> {
    all(
        c,
        &format!("SELECT t.id, {OWNER} AS owner FROM tasks t WHERE t.profile_id = ?"),
        [profile],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )
}

/// The user messages on the profile's threads in `[from, to)` (ThreadStore.userMessagesBetween).
pub fn user_messages_between(
    c: &Connection,
    profile: &str,
    from: &str,
    to: &str,
) -> Result<Vec<UserMessageRow>> {
    all(
        c,
        "SELECT i.task_id, i.pos, i.write_no, i.created_at, i.data, i.meta FROM thread_items i JOIN tasks t ON t.id = i.task_id
              WHERE i.type = 'user_message' AND i.created_at >= ? AND i.created_at < ? AND t.profile_id = ?
              ORDER BY i.created_at, i.task_id, i.pos",
        params![from, to, profile],
        |r| {
            Ok(UserMessageRow {
                task_id: r.get(0)?,
                created_at: r.get(3)?,
                data: r.get(4)?,
                meta: r.get(5)?,
            })
        },
    )
}

/// The runs of the profile's tasks going at some time in `[from, to)`, by their owner.
pub fn run_spans(c: &Connection, profile: &str, from: &str, to: &str) -> Result<Vec<RunSpanRow>> {
    all(
        c,
        &format!(
            "SELECT {OWNER} AS owner, r.kind AS kind, r.created_at AS created_at, r.ended_at AS ended_at FROM runs r JOIN tasks t ON t.id = r.task_id
              WHERE t.profile_id = ? AND r.created_at < ? AND (r.ended_at IS NULL OR r.ended_at > ?) ORDER BY r.created_at"
        ),
        params![profile, to, from],
        |r| {
            Ok(RunSpanRow {
                owner: r.get(0)?,
                kind: r.get(1)?,
                created_at: r.get(2)?,
                ended_at: r.get(3)?,
            })
        },
    )
}

pub fn task(c: &Connection, id: &str) -> Result<Option<AnalyticsTask>> {
    c.prepare_cached("SELECT id, project_id, kind, number, title, status FROM tasks WHERE id = ?")?
        .query_row([id], |r| {
            Ok(AnalyticsTask {
                id: r.get(0)?,
                project_id: r.get(1)?,
                kind: r.get(2)?,
                number: r.get(3)?,
                title: r.get(4)?,
                status: r.get(5)?,
            })
        })
        .optional()
}

pub fn projects(c: &Connection, profile: &str) -> Result<Vec<AnalyticsProject>> {
    all(
        c,
        "SELECT id, name, key FROM projects WHERE profile_id = ? ORDER BY created_at",
        [profile],
        |r| {
            Ok(AnalyticsProject {
                id: r.get(0)?,
                name: r.get(1)?,
                key: r.get(2)?,
            })
        },
    )
}

/// Review threads count as themselves here: their contexts are their own.
pub fn context_stats(
    c: &Connection,
    profile: &str,
    from: &str,
    to: &str,
) -> Result<Vec<ContextStat>> {
    all(
        c,
        "SELECT s.at, s.task_id, s.kind, s.tokens, s.start_tokens, s.post_tokens, s.max_tokens, s.model, s.source, s.cost_usd, s.duration_ms
                FROM context_stats s JOIN tasks t ON t.id = s.task_id
                WHERE t.profile_id = ? AND s.at >= ? AND s.at < ? ORDER BY s.at",
        params![profile, from, to],
        |r| {
            Ok(ContextStat {
                at: r.get(0)?,
                task_id: r.get(1)?,
                kind: r.get(2)?,
                tokens: r.get(3)?,
                start_tokens: r.get(4)?,
                post_tokens: r.get(5)?,
                max_tokens: r.get(6)?,
                model: r.get(7)?,
                source: r.get(8)?,
                cost_usd: r.get(9)?,
                duration_ms: r.get(10)?,
            })
        },
    )
}

pub fn run_usage(c: &Connection, profile: &str, from: &str, to: &str) -> Result<Vec<RunUsageRow>> {
    all(
        c,
        "SELECT u.run_id, r.task_id, r.kind, r.created_at, u.model, u.runtime, u.input_tokens, u.output_tokens, u.cache_read_tokens,
                u.cache_write_tokens, u.cache_write_1h_tokens, u.cache_write_5m_tokens, u.reasoning_tokens, u.cost_usd, u.estimated
              FROM token_usage u JOIN runs r ON r.id = u.run_id JOIN tasks t ON t.id = r.task_id
              WHERE t.profile_id = ? AND r.created_at >= ? AND r.created_at < ? ORDER BY r.created_at",
        params![profile, from, to],
        |r| {
            Ok(RunUsageRow {
                run_id: r.get(0)?,
                task_id: r.get(1)?,
                kind: r.get(2)?,
                created_at: r.get(3)?,
                model: r.get(4)?,
                runtime: r.get(5)?,
                input_tokens: r.get(6)?,
                output_tokens: r.get(7)?,
                cache_read_tokens: r.get(8)?,
                cache_write_tokens: r.get(9)?,
                cache_write_1h_tokens: r.get(10)?,
                cache_write_5m_tokens: r.get(11)?,
                reasoning_tokens: r.get(12)?,
                cost_usd: r.get(13)?,
                estimated: r.get(14)?,
            })
        },
    )
}

/// The model calls that weren't runs in `[from, to)`: titles of the profile's tasks, and the window restarts of the
/// configs it's the first profile to use (a config none uses, in the first profile's). Profiles made in the same
/// millisecond come in the order they were made.
pub fn call_usage(
    c: &Connection,
    profile: &str,
    from: &str,
    to: &str,
) -> Result<Vec<CallUsageRow>> {
    all(
        c,
        "SELECT u.task_id, u.purpose, u.at, u.model, u.runtime, u.input_tokens, u.output_tokens, u.cache_read_tokens, u.cache_write_tokens,
                u.reasoning_tokens, u.cost_usd, u.call_id, u.cache_write_1h_tokens, u.cache_write_5m_tokens
              FROM call_usage u LEFT JOIN tasks t ON t.id = u.task_id
              WHERE u.at >= ?1 AND u.at < ?2 AND (t.profile_id = ?3 OR (u.task_id IS NULL AND ?3 = COALESCE(
                (SELECT p.id FROM profiles p WHERE EXISTS (SELECT 1 FROM json_each(p.claude_config_ids) j WHERE j.value = u.config_id)
                 ORDER BY p.created_at, p.rowid LIMIT 1),
                (SELECT id FROM profiles ORDER BY created_at, rowid LIMIT 1))))
              ORDER BY u.at",
        params![from, to, profile],
        |r| {
            Ok(CallUsageRow {
                task_id: r.get(0)?,
                purpose: r.get(1)?,
                at: r.get(2)?,
                model: r.get(3)?,
                runtime: r.get(4)?,
                input_tokens: r.get(5)?,
                output_tokens: r.get(6)?,
                cache_read_tokens: r.get(7)?,
                cache_write_tokens: r.get(8)?,
                reasoning_tokens: r.get(9)?,
                cost_usd: r.get(10)?,
                call_id: r.get(11)?,
                cache_write_1h_tokens: r.get(12)?,
                cache_write_5m_tokens: r.get(13)?,
            })
        },
    )
}

pub fn review_stats(
    c: &Connection,
    profile: &str,
    from: &str,
    to: &str,
) -> Result<Vec<ReviewStatRow>> {
    all(
        c,
        "SELECT s.task_id, s.thread_id, s.at, s.verdict, s.serious, s.minor, s.minor_noted, s.label, s.run_id, s.round, s.effort
                FROM review_stats s JOIN tasks t ON t.id = s.task_id
                WHERE t.profile_id = ? AND s.at >= ? AND s.at < ? ORDER BY s.at",
        params![profile, from, to],
        |r| {
            Ok(ReviewStatRow {
                task_id: r.get(0)?,
                thread_id: r.get(1)?,
                at: r.get(2)?,
                verdict: r.get(3)?,
                serious: r.get(4)?,
                minor: r.get(5)?,
                minor_noted: r.get(6)?,
                label: r.get(7)?,
                run_id: r.get(8)?,
                round: r.get(9)?,
                effort: r.get(10)?,
            })
        },
    )
}

fn first_model(c: &Connection, sql: &str, params: impl rusqlite::Params) -> Result<Option<String>> {
    Ok(c.prepare_cached(sql)?
        .query_row(params, |r| r.get::<_, Option<String>>(0))
        .optional()?
        .flatten())
}

/// The model a run used most, by output.
pub fn run_model(c: &Connection, run: &str) -> Result<Option<String>> {
    first_model(
        c,
        "SELECT u.model FROM token_usage u WHERE u.run_id = ? ORDER BY u.output_tokens DESC, u.cost_usd DESC LIMIT 1",
        [run],
    )
}

/// The model a task's own agent used most in its latest counted prompt run that started before `before`.
pub fn task_model_before(c: &Connection, task: &str, before: &str) -> Result<Option<String>> {
    first_model(
        c,
        "SELECT u.model FROM token_usage u WHERE u.run_id = (
              SELECT r.id FROM runs r WHERE r.task_id = ? AND r.kind = 'prompt' AND r.created_at < ?
                AND EXISTS (SELECT 1 FROM token_usage x WHERE x.run_id = r.id) ORDER BY r.created_at DESC LIMIT 1)
            ORDER BY u.output_tokens DESC, u.cost_usd DESC LIMIT 1",
        params![task, before],
    )
}

/// Every submission for a task, by round.
pub fn rounds(c: &Connection, task: &str) -> Result<Vec<RoundStatRow>> {
    all(
        c,
        "SELECT round, verdict, serious FROM review_stats WHERE task_id = ? ORDER BY round",
        [task],
        |r| {
            Ok(RoundStatRow {
                round: r.get(0)?,
                verdict: r.get(1)?,
                serious: r.get(2)?,
            })
        },
    )
}

pub fn parent_of(c: &Connection, task: &str) -> Result<Option<String>> {
    c.prepare_cached("SELECT parent_id AS id FROM tasks WHERE id = ? AND parent_id IS NOT NULL")?
        .query_row([task], |r| r.get(0))
        .optional()
}

pub fn follow_ups(c: &Connection, profile: &str) -> Result<Vec<FollowUpRow>> {
    all(
        c,
        "SELECT id, created_by, created_at FROM tasks WHERE created_by IS NOT NULL AND profile_id = ?",
        [profile],
        |r| {
            Ok(FollowUpRow {
                id: r.get(0)?,
                created_by: r.get(1)?,
                created_at: r.get(2)?,
            })
        },
    )
}

pub fn task_extra(c: &Connection, task: &str) -> Result<Option<TaskExtraRow>> {
    c.prepare_cached(
        "SELECT parent_id, task_type, group_name,
                  (SELECT u.model FROM token_usage u JOIN runs r ON r.id = u.run_id WHERE r.task_id = tasks.id
                   GROUP BY u.model ORDER BY SUM(u.output_tokens) DESC, SUM(u.cost_usd) DESC LIMIT 1) AS model
                FROM tasks WHERE id = ?",
    )?
    .query_row([task], |r| {
        Ok(TaskExtraRow {
            parent_id: r.get(0)?,
            task_type: r.get(1)?,
            group_name: r.get(2)?,
            model: r.get(3)?,
        })
    })
    .optional()
}

/// The profile's runs that ended and whose tokens aren't counted yet.
pub fn pending(c: &Connection, profile: &str) -> Result<i64> {
    c.prepare_cached(
        "SELECT COUNT(*) AS n FROM runs r JOIN tasks t ON t.id = r.task_id WHERE t.profile_id = ? AND r.status = 'exited' AND r.usage_at IS NULL",
    )?
    .query_row([profile], |r| r.get(0))
}

/// Every worktree and repository on the host, whatever its profile.
pub fn owned_paths(c: &Connection) -> Result<Vec<String>> {
    all(
        c,
        "SELECT worktree_path AS p FROM tasks WHERE worktree_path IS NOT NULL AND worktree_path <> '' UNION SELECT repo_path AS p FROM projects",
        [],
        |r| r.get(0),
    )
}

/// The profile's runs, with their tasks' projects.
pub fn profile_runs(c: &Connection, profile: &str) -> Result<Vec<RunProjectRow>> {
    all(
        c,
        "SELECT r.id, t.project_id FROM runs r JOIN tasks t ON t.id = r.task_id WHERE t.profile_id = ?",
        [profile],
        |r| {
            Ok(RunProjectRow {
                id: r.get(0)?,
                project_id: r.get(1)?,
            })
        },
    )
}

/// The profile's projects, oldest first: in the order analytics lists them, which the UI's colours follow.
pub fn disk_projects(c: &Connection, profile: &str) -> Result<Vec<DiskProjectRow>> {
    all(
        c,
        "SELECT id, name, key, repo_path, scratch_path, worktrees_root FROM projects WHERE profile_id = ? ORDER BY created_at",
        [profile],
        |r| {
            Ok(DiskProjectRow {
                id: r.get(0)?,
                name: r.get(1)?,
                key: r.get(2)?,
                repo_path: r.get(3)?,
                scratch_path: r.get(4)?,
                worktrees_root: r.get(5)?,
            })
        },
    )
}

pub fn worktrees(c: &Connection, project: &str) -> Result<Vec<WorktreeRow>> {
    all(
        c,
        "SELECT id, kind, number, title, status, worktree_path AS path FROM tasks
                WHERE project_id = ? AND worktree_path IS NOT NULL AND worktree_path <> '' ORDER BY number",
        [project],
        |r| {
            Ok(WorktreeRow {
                id: r.get(0)?,
                kind: r.get(1)?,
                number: r.get(2)?,
                title: r.get(3)?,
                status: r.get(4)?,
                path: r.get(5)?,
            })
        },
    )
}
