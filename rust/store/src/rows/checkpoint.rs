//! `checkpoints`: git checkpoints of a task's worktree, one before a run and one after each of its agent's turns
//! (`CheckpointRepo`, apps/server/src/git/CheckpointRepo.ts and checkpoints/model.ts; docs/plan/04-database.md), and what
//! the checkpoints read beside them: the plan rule's `mcp_calls` and `tasks` (a plan published, tasks created since a
//! run started) and a thread's user messages (`ThreadReaders.userMessage`, `firstUserMessage`), until the threads area
//! has its own rows. Statements only.

use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::{Deserialize, Serialize};

use super::text_enum;
use crate::Result;
use crate::columns::{json_or, to_json_or};

text_enum! {
    /// `start` (before a run), `turn` (after one of the agent's turns) or `rewind` (the files a rewind replaced).
    CheckpointKind { Start = "start", Turn = "turn", Rewind = "rewind" }
}

text_enum! {
    /// How a turn ended.
    TurnStatus { Done = "done", Stopped = "stopped", Failed = "failed" }
}

/// What a turn changed, without the files git brought in (the `stats` JSON, the contract's `TurnStats`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct TurnStats {
    pub files: i64,
    pub additions: i64,
    pub deletions: i64,
    /// The files git brought in that are left out (the first 200), and how many there are.
    pub excluded: Vec<String>,
    pub excluded_count: i64,
}

/// A checkpoint, as `checkpoints` keeps it.
#[derive(Debug, Clone, PartialEq)]
pub struct CheckpointRow {
    pub n: i64,
    pub kind: CheckpointKind,
    pub sha: String,
    pub tree: String,
    /// The worktree's HEAD then (None before its first commit).
    pub head: Option<String>,
    /// A turn's: the checkpoint it started from.
    pub before_n: Option<i64>,
    pub run_id: Option<String>,
    /// A turn's number among the task's.
    pub turn: Option<i64>,
    /// A turn's: the thread write of the message it started with.
    pub write_no: Option<i64>,
    pub status: Option<TurnStatus>,
    /// The agent's session (Claude) or thread (Codex) then.
    pub session: Option<String>,
    /// A turn's place in the agent's conversation: Claude's last message in it, Codex's id for the turn.
    pub agent_at: Option<String>,
    pub stats: Option<TurnStats>,
    /// 0, 1 once a rewind has gone back to before it, 2 when that took the conversation back too.
    pub stale: i64,
    pub created_at: String,
}

impl CheckpointRow {
    /// A row of nothing but its number, kind, snapshot and time (`row` in Checkpoints.ts).
    pub fn new(
        n: i64,
        kind: CheckpointKind,
        sha: impl Into<String>,
        tree: impl Into<String>,
        head: Option<String>,
        created_at: impl Into<String>,
    ) -> CheckpointRow {
        CheckpointRow {
            n,
            kind,
            sha: sha.into(),
            tree: tree.into(),
            head,
            before_n: None,
            run_id: None,
            turn: None,
            write_no: None,
            status: None,
            session: None,
            agent_at: None,
            stats: None,
            stale: 0,
            created_at: created_at.into(),
        }
    }

    pub fn from_row(row: &Row) -> rusqlite::Result<Self> {
        Ok(CheckpointRow {
            n: row.get("n")?,
            kind: row.get("kind")?,
            sha: row.get("sha")?,
            tree: row.get("tree")?,
            head: row.get("head")?,
            before_n: row.get("before_n")?,
            run_id: row.get("run_id")?,
            turn: row.get("turn")?,
            write_no: row.get("write_no")?,
            status: row.get("status")?,
            session: row.get("session")?,
            agent_at: row.get("agent_at")?,
            stats: json_or(row, "stats")?,
            stale: row.get("stale")?,
            created_at: row.get("created_at")?,
        })
    }
}

const SELECT: &str = "SELECT n, kind, sha, tree, head, before_n, run_id, turn, write_no, status, session, agent_at, \
  stats, stale, created_at FROM checkpoints";

fn rows(conn: &Connection, sql: &str, task: &str) -> Result<Vec<CheckpointRow>> {
    let mut st = conn.prepare_cached(sql)?;
    let found = st
        .query_map([task], CheckpointRow::from_row)?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(found)
}

/// A task's checkpoints, oldest first.
pub fn list(conn: &Connection, task: &str) -> Result<Vec<CheckpointRow>> {
    rows(
        conn,
        &format!("{SELECT} WHERE task_id = ?1 ORDER BY n"),
        task,
    )
}

/// The latest checkpoint a rewind hasn't gone back past: where the next turn starts from.
pub fn latest(conn: &Connection, task: &str) -> Result<Option<CheckpointRow>> {
    Ok(rows(
        conn,
        &format!("{SELECT} WHERE task_id = ?1 AND stale = 0 ORDER BY n DESC LIMIT 1"),
        task,
    )?
    .into_iter()
    .next())
}

/// The number the task's next checkpoint takes.
pub fn next_n(conn: &Connection, task: &str) -> Result<i64> {
    Ok(conn.query_row(
        "SELECT COALESCE(MAX(n), -1) + 1 AS n FROM checkpoints WHERE task_id = ?1",
        [task],
        |r| r.get(0),
    )?)
}

/// The number the task's next turn takes.
pub fn next_turn(conn: &Connection, task: &str) -> Result<i64> {
    Ok(conn.query_row(
        "SELECT COALESCE(MAX(turn), 0) + 1 AS n FROM checkpoints WHERE task_id = ?1",
        [task],
        |r| r.get(0),
    )?)
}

pub fn insert(conn: &Connection, task: &str, c: &CheckpointRow) -> Result<()> {
    conn.prepare_cached(
        "INSERT INTO checkpoints (task_id, n, kind, sha, tree, head, before_n, run_id, turn, write_no, status, session,
           agent_at, stats, stale, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)",
    )?
    .execute(params![
        task,
        c.n,
        c.kind,
        c.sha,
        c.tree,
        c.head,
        c.before_n,
        c.run_id,
        c.turn,
        c.write_no,
        c.status,
        c.session,
        c.agent_at,
        to_json_or(&c.stats),
        c.stale,
        c.created_at
    ])?;
    Ok(())
}

/// The numbers of the task's checkpoints past the newest `keep`.
pub fn beyond(conn: &Connection, task: &str, keep: i64) -> Result<Vec<i64>> {
    let mut st = conn.prepare_cached(
        "SELECT n FROM checkpoints WHERE task_id = ?1 ORDER BY n DESC LIMIT -1 OFFSET ?2",
    )?;
    let found = st
        .query_map(params![task, keep], |r| r.get(0))?
        .collect::<rusqlite::Result<Vec<i64>>>()?;
    Ok(found)
}

pub fn remove(conn: &Connection, task: &str, ns: &[i64]) -> Result<()> {
    let mut st = conn.prepare_cached("DELETE FROM checkpoints WHERE task_id = ?1 AND n = ?2")?;
    for n in ns {
        st.execute(params![task, n])?;
    }
    Ok(())
}

pub fn remove_all(conn: &Connection, task: &str) -> Result<()> {
    conn.prepare_cached("DELETE FROM checkpoints WHERE task_id = ?1")?
        .execute([task])?;
    Ok(())
}

/// Mark the checkpoints after `after` stale at `level` (or more), but `except`.
pub fn mark_stale(
    conn: &Connection,
    task: &str,
    after: i64,
    level: i64,
    except: i64,
) -> Result<()> {
    conn.prepare_cached(
        "UPDATE checkpoints SET stale = MAX(stale, ?2) WHERE task_id = ?1 AND n > ?3 AND n <> ?4",
    )?
    .execute(params![task, level, after, except])?;
    Ok(())
}

/// Whether the task's agent published a document (its plan, with the docs server: HE-122) at `since` or later.
pub fn published_since(conn: &Connection, task: &str, since: &str) -> Result<bool> {
    let n: i64 = conn.query_row(
        "SELECT COUNT(*) AS n FROM mcp_calls WHERE task_id = ?1 AND tool = 'publish_document' AND status = 'done'
           AND error IS NULL AND created_at >= ?2",
        params![task, since],
        |r| r.get(0),
    )?;
    Ok(n > 0)
}

/// Whether the task created a task at `since` or later.
pub fn created_tasks_since(conn: &Connection, task: &str, since: &str) -> Result<bool> {
    let n: i64 = conn.query_row(
        "SELECT COUNT(*) AS n FROM tasks WHERE created_by = ?1 AND created_at >= ?2",
        params![task, since],
        |r| r.get(0),
    )?;
    Ok(n > 0)
}

// ---- what checkpoints read of a thread ----

/// A user message, as `ThreadReaders.userData` reads it: its item's text, and what its metadata kept.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct UserMessage {
    pub text: String,
    pub auto: Option<bool>,
    pub from_agent: Option<bool>,
    pub user_text: Option<String>,
    pub start: Option<bool>,
    pub routine: Option<bool>,
    /// A number, as the metadata holds it (it may not be a whole one).
    pub review_round: Option<f64>,
}

/// The write number of the thread's first user message (`ThreadStore.firstUserMessage`); None for none.
pub fn first_user_message(conn: &Connection, task: &str) -> Result<Option<i64>> {
    let n: Option<f64> = conn.query_row(
        "SELECT MIN(write_no) AS n FROM thread_items WHERE task_id = ?1 AND +type = 'user_message'",
        [task],
        |r| r.get(0),
    )?;
    Ok(n.map(|n| n as i64))
}

/// User message `legacy:<n>` (`ThreadReaders.userMessage`); None if there is none.
pub fn user_message(conn: &Connection, task: &str, write_no: i64) -> Result<Option<UserMessage>> {
    let found: Option<(String, Option<String>)> = conn
        .prepare_cached("SELECT data, meta FROM thread_items WHERE task_id = ?1 AND id = ?2")?
        .query_row(params![task, format!("legacy:{write_no}")], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .optional()?;
    let Some((data, meta)) = found else {
        return Ok(None);
    };
    let item: serde_json::Value = crate::json_text::from_str(&data)?;
    if item.get("type").and_then(|t| t.as_str()) != Some("user_message") {
        return Ok(None);
    }
    let meta: serde_json::Value = meta
        .and_then(|m| crate::json_text::from_str(&m).ok())
        .filter(serde_json::Value::is_object)
        .unwrap_or_else(|| serde_json::json!({}));
    let flag = |k: &str| meta.get(k).and_then(serde_json::Value::as_bool);
    Ok(Some(UserMessage {
        text: item
            .get("text")
            .and_then(|t| t.as_str())
            .unwrap_or("")
            .to_owned(),
        auto: flag("auto"),
        from_agent: flag("from_agent"),
        user_text: meta
            .get("user_text")
            .and_then(|t| t.as_str())
            .map(str::to_owned),
        start: flag("start"),
        routine: flag("routine"),
        review_round: meta.get("review_round").and_then(serde_json::Value::as_f64),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stats_are_written_as_the_typescript_writes_them() {
        let s = TurnStats {
            files: 1,
            additions: 2,
            deletions: 0,
            excluded: vec!["a".into()],
            excluded_count: 1,
        };
        assert_eq!(
            crate::columns::to_json(&s),
            r#"{"files":1,"additions":2,"deletions":0,"excluded":["a"],"excluded_count":1}"#
        );
    }
}
