//! What review and summaries keep beside a task's `review` and `summaries` (apps/server/src/review/ReviewRepo.ts;
//! docs/plan/04-database.md; inventory 04, 3.1 and 3.3): their threads' rows, the skills each thread runs with
//! (`thread_tools`), the rows of `review_stats`, and the order of a thread's runs. Statements only, so any of them may
//! run in a transaction.

use rusqlite::{Connection, OptionalExtension, params};

use crate::Result;

/// A review or summary thread to add under a task.
#[derive(Debug, Clone, PartialEq)]
pub struct NewThread {
    pub profile_id: String,
    pub project_id: String,
    pub parent_id: String,
    /// `summary` for a summary thread, `workflow` for a workflow's agent step (6.6); None for a reviewer's.
    pub task_type: Option<String>,
    pub title: String,
    /// A summary thread's variant (`variantKey`); "" otherwise.
    pub description: String,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub claude_config_id: Option<String>,
}

/// What one `submit_review` reported (the old `Submission`).
#[derive(Debug, Clone, PartialEq)]
pub struct StatRow {
    pub task_id: String,
    pub thread_id: String,
    /// When its round started.
    pub round: String,
    pub run_id: String,
    /// `pass` or `issues`.
    pub verdict: String,
    pub serious: i64,
    /// None for a submission that didn't list minor issues.
    pub minor: Option<i64>,
    pub minor_noted: bool,
    /// Which agent reviewed, e.g. "Codex · gpt-5.1".
    pub label: Option<String>,
}

/// Trimmed, or None when blank.
fn blank(s: Option<String>) -> Option<String> {
    let t = s.as_deref().map(str::trim).unwrap_or("");
    (!t.is_empty()).then(|| t.to_owned())
}

/// Adds a review or summary thread under a task: kind `review`, numbered 0, in To do, with no worktree of its own.
pub fn insert_thread(c: &Connection, id: &str, row: &NewThread, at: &str) -> Result<()> {
    c.execute(
        "INSERT INTO tasks (id, profile_id, project_id, kind, parent_id, task_type, title, description, status,
           use_worktree, model, effort, claude_config_id, number, last_activity_at, created_at, updated_at)
         VALUES (?1, ?2, ?3, 'review', ?4, ?5, ?6, ?7, 'todo', 0, ?8, ?9, ?10, 0, ?11, ?11, ?11)",
        params![
            id,
            row.profile_id,
            row.project_id,
            row.parent_id,
            row.task_type,
            row.title,
            row.description,
            row.model,
            row.effort,
            row.claude_config_id,
            at
        ],
    )?;
    Ok(())
}

/// The skills the board turns on in the thread (6.4 reads them): none empties the row's list.
pub fn set_skills(c: &Connection, thread: &str, skills: &[String]) -> Result<()> {
    if skills.is_empty() {
        c.execute(
            "UPDATE thread_tools SET skills = '[]' WHERE task_id = ?1",
            params![thread],
        )?;
    } else {
        let text = serde_json::to_string(skills).unwrap_or_else(|_| "[]".into());
        c.execute(
            "INSERT INTO thread_tools (task_id, skills) VALUES (?1, ?2)
             ON CONFLICT(task_id) DO UPDATE SET skills = excluded.skills",
            params![thread, text],
        )?;
    }
    Ok(())
}

/// The skills the board turns on in the thread.
pub fn skills(c: &Connection, thread: &str) -> Result<Vec<String>> {
    let text: Option<String> = c
        .query_row(
            "SELECT skills FROM thread_tools WHERE task_id = ?1",
            params![thread],
            |r| r.get(0),
        )
        .optional()?;
    Ok(text
        .and_then(|t| crate::json_text::from_str(&t).ok())
        .unwrap_or_default())
}

/// The effort the work reviewed was done at: that of the task's latest prompt run before `at`, as its agent was given
/// it; with no such run, the task's own effort, else the host's default. None is the agent's own default.
pub fn work_effort(c: &Connection, task: &str, at: &str) -> Result<Option<String>> {
    let run: Option<String> = c
        .query_row(
            "SELECT effort FROM runs WHERE task_id = ?1 AND kind = 'prompt' AND effort IS NOT NULL AND created_at < ?2
             ORDER BY created_at DESC, seq DESC LIMIT 1",
            params![task, at],
            |r| r.get(0),
        )
        .optional()?;
    if let Some(e) = run {
        return Ok(blank(Some(e)));
    }
    let own: Option<Option<String>> = c
        .query_row(
            "SELECT effort FROM tasks WHERE id = ?1",
            params![task],
            |r| r.get(0),
        )
        .optional()?;
    if let Some(e) = blank(own.flatten()) {
        return Ok(Some(e));
    }
    let host: Option<String> = c
        .query_row(
            "SELECT value FROM settings WHERE key = 'default_effort'",
            [],
            |r| r.get(0),
        )
        .optional()?;
    Ok(blank(host))
}

/// Keeps a submission made at `at`, replacing what its run submitted before, with the effort the work reviewed was
/// done at (`work_effort`). Returns that effort.
pub fn add_stat(c: &Connection, row: &StatRow, at: &str) -> Result<Option<String>> {
    c.execute(
        "DELETE FROM review_stats WHERE thread_id = ?1 AND run_id = ?2",
        params![row.thread_id, row.run_id],
    )?;
    let effort = work_effort(c, &row.task_id, at)?;
    c.execute(
        "INSERT INTO review_stats (task_id, thread_id, round, run_id, at, verdict, serious, minor, minor_noted, label, effort)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
        params![
            row.task_id,
            row.thread_id,
            row.round,
            row.run_id,
            at,
            row.verdict,
            row.serious,
            row.minor,
            row.minor_noted as i64,
            row.label.as_deref().filter(|l| !l.is_empty()),
            effort
        ],
    )?;
    Ok(effort)
}

/// Whether `run` is a run of `thread` started after run `after` (any of its runs when `after` is "" or not a run); any
/// run at all with no `after` (a part or summary from before they kept it).
pub fn run_after(c: &Connection, thread: &str, run: &str, after: Option<&str>) -> Result<bool> {
    let Some(after) = after else { return Ok(true) };
    Ok(c.query_row(
        "SELECT EXISTS(SELECT 1 FROM runs WHERE id = ?1 AND task_id = ?2
           AND seq > COALESCE((SELECT seq FROM runs WHERE id = ?3), -1))",
        params![run, thread, after],
        |r| r.get::<_, i64>(0),
    )? > 0)
}

/// The id of the thread's latest run, if it has one.
pub fn latest_run(c: &Connection, thread: &str) -> Result<Option<String>> {
    Ok(c.query_row(
        "SELECT id FROM runs WHERE task_id = ?1 ORDER BY seq DESC LIMIT 1",
        params![thread],
        |r| r.get(0),
    )
    .optional()?)
}

/// Whether a run of the task has started since run `after` (since ever, for none).
pub fn later_run(c: &Connection, task: &str, after: Option<&str>) -> Result<bool> {
    Ok(c.query_row(
        "SELECT EXISTS(SELECT 1 FROM runs WHERE task_id = ?1
           AND seq > COALESCE((SELECT seq FROM runs WHERE id = ?2), -1))",
        params![task, after.unwrap_or("")],
        |r| r.get::<_, i64>(0),
    )? > 0)
}

/// The tasks with a review or a summary running (Recovery), the oldest first.
pub fn unsettled(c: &Connection) -> Result<Vec<String>> {
    let mut st = c.prepare(
        "SELECT id FROM tasks WHERE json_extract(review, '$.state') = 'running'
           OR EXISTS (SELECT 1 FROM json_each(tasks.summaries) WHERE json_extract(value, '$.state') = 'running')
         ORDER BY created_at",
    )?;
    let rows = st.query_map([], |r| r.get(0))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}
