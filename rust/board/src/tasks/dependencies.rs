//! What a task waits on (apps/server/src/tasks/Dependencies.ts; docs/plan/inventory/07-server-root-api.md, 7.7):
//! the tasks queued for their dependencies whose dependencies are all merged. Starting them (`Runs.startUnblocked`)
//! comes with runs (R3): until then `reconcile` finds them and leaves them waiting, as the TypeScript does on a host
//! where agents can't run.

use huntaway_protocol::contracts::{Resolution, Status};
use rusqlite::{Connection, params};

use crate::{Areas, Fail};

/// A task is merged when it is done and its resolution (if any) is `done`: what a dependency waits for.
pub fn is_merged(status: Status, resolution: Option<Resolution>) -> bool {
    status == Status::Done && matches!(resolution, None | Some(Resolution::Done))
}

/// How late a reset noted as a task's `limit_reset_at` is taken as come (profiles/usage/limits.ts `RESET_GRACE_MS`).
pub const RESET_GRACE_MS: i64 = 60_000;

/// An RFC 3339 time in milliseconds since the epoch (`parseTime`), if it is one.
fn parse_time(t: &str) -> Option<i64> {
    let re = regex::Regex::new(
        r"^[0-9]{4}-[0-9]{2}-[0-9]{2}[Tt ][0-9]{2}:[0-9]{2}:[0-9]{2}(\.[0-9]+)?([Zz]|[+-][0-9]{2}:[0-9]{2})$",
    )
    .expect("a valid pattern");
    if !re.is_match(t) {
        return None;
    }
    chrono::DateTime::parse_from_rfc3339(&t.replacen(' ', "T", 1))
        .ok()
        .map(|d| d.timestamp_millis())
}

/// Whether a reset noted as `limit_reset_at` has come at `now` (ms): a minute late. One that isn't a time has.
pub fn is_reset_due(limit_reset_at: &str, now_ms: i64) -> bool {
    parse_time(limit_reset_at).is_none_or(|t| t + RESET_GRACE_MS <= now_ms)
}

/// Tasks queued for their dependencies in a project (every project for None), not in an archived one, whose
/// dependencies are all merged (deleted ones don't count); with `now_ms`, those waiting for a usage limit that has reset
/// by then too.
pub fn ready(
    c: &Connection,
    project_id: Option<&str>,
    now_ms: Option<i64>,
) -> Result<Vec<String>, Fail> {
    let mut statement = c.prepare_cached(
        "SELECT id, depends_on, limit_reset_at FROM tasks
          WHERE waiting = 1 AND kind = 'task' AND (?1 IS NULL OR project_id = ?1)
            AND (project_id IS NULL OR project_id NOT IN (SELECT id FROM projects WHERE archived_at IS NOT NULL))
          ORDER BY position, created_at",
    )?;
    let rows: Vec<(String, Option<String>, Option<String>)> = statement
        .query_map(params![project_id], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })?
        .collect::<rusqlite::Result<_>>()?;
    let mut out = vec![];
    for (id, depends_on, reset) in rows {
        if let Some(reset) = reset
            && now_ms.is_none_or(|now| !is_reset_due(&reset, now))
        {
            continue;
        }
        let ids: Vec<String> = depends_on
            .and_then(|d| serde_json::from_str(&d).ok())
            .unwrap_or_default();
        let mut merged = true;
        for dep in &ids {
            let found = c
                .prepare_cached("SELECT status, resolution FROM tasks WHERE id = ?1")?
                .query_row([dep], |r| {
                    Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?))
                });
            match found {
                Ok((status, resolution)) => {
                    // As the TypeScript's `isMerged` reads the text: done, and no resolution or `done`.
                    if !(status == "done" && matches!(resolution.as_deref(), None | Some("done"))) {
                        merged = false;
                    }
                }
                Err(rusqlite::Error::QueryReturnedNoRows) => {}
                Err(e) => return Err(e.into()),
            }
        }
        if merged {
            out.push(id);
        }
    }
    Ok(out)
}

impl Areas {
    /// `Dependencies.reconcile`: what could start now. This host runs no agents yet, so they are left waiting and
    /// logged, as the TypeScript does on a host where agents can't run.
    pub fn dependencies_reconcile(&self, project_id: Option<&str>) -> Result<Vec<String>, Fail> {
        let found = self.db.read(|c| ready(c, project_id, None))?;
        if !found.is_empty() {
            tracing::info!(
                module = "tasks",
                "{} waiting task(s) could start, once agents can run on this server",
                found.len()
            );
        }
        Ok(found)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: &str = "2026-11-12T00:00:00.000Z";

    fn seed(a: &Areas) {
        a.db.tx(|tx| {
            tx.execute(
                "INSERT INTO profiles (id, name, created_at) VALUES ('pr', 'p', ?1)",
                [NOW],
            )?;
            for (id, archived) in [("p1", None), ("p2", Some(NOW))] {
                tx.execute(
                    "INSERT INTO projects (id, profile_id, name, key, repo_path, scratch_path, worktrees_root, created_at, archived_at)
                      VALUES (?1, 'pr', ?1, ?2, '/nonexistent', '/nonexistent', '/nonexistent', ?3, ?4)",
                    params![id, id.to_uppercase(), NOW, archived],
                )?;
            }
            let task = |id: &str, project: &str, status: &str, resolution: Option<&str>, deps: &[&str], waiting: bool| {
                let deps = serde_json::to_string(deps).unwrap();
                tx.execute(
                    "INSERT INTO tasks (id, profile_id, project_id, title, status, resolution, depends_on, waiting, last_activity_at, created_at, updated_at)
                      VALUES (?1, 'pr', ?2, ?1, ?3, ?4, ?5, ?6, ?7, ?7, ?7)",
                    params![id, project, status, resolution, deps, waiting, NOW],
                )
            };
            task("merged", "p1", "done", Some("done"), &[], false)?;
            task("wontfix", "p1", "done", Some("wont_fix"), &[], false)?;
            task("open", "p1", "todo", None, &[], false)?;
            task("ready", "p1", "in_progress", None, &["merged", "deleted"], true)?;
            task("blocked", "p1", "in_progress", None, &["merged", "open"], true)?;
            task("notMerged", "p1", "in_progress", None, &["wontfix"], true)?;
            task("archived", "p2", "in_progress", None, &[], true)?;
            Ok::<_, rusqlite::Error>(())
        })
        .unwrap();
    }

    #[test]
    fn finds_waiting_tasks_whose_dependencies_are_all_merged_not_in_archived_projects() {
        let a = Areas::test(std::env::temp_dir().join("huntaway-board-deps-tests"));
        seed(&a);
        assert_eq!(
            a.db.read(|c| ready(c, Some("p1"), None)).unwrap(),
            ["ready"]
        );
        assert_eq!(a.db.read(|c| ready(c, None, None)).unwrap(), ["ready"]);
        assert_eq!(a.dependencies_reconcile(None).unwrap(), ["ready"]);
    }

    #[test]
    fn is_done_with_no_resolution_or_a_done_one() {
        assert!(is_merged(Status::Done, None));
        assert!(is_merged(Status::Done, Some(Resolution::Done)));
        assert!(!is_merged(Status::Done, Some(Resolution::WontFix)));
        assert!(!is_merged(Status::InReview, None));
    }

    #[test]
    fn a_reset_is_due_a_minute_late_and_one_that_isnt_a_time_is_due() {
        let at = parse_time("2026-11-12T00:00:00Z").unwrap();
        assert!(!is_reset_due("2026-11-12T00:00:00Z", at + 59_999));
        assert!(is_reset_due("2026-11-12T00:00:00Z", at + 60_000));
        assert!(is_reset_due("soon", 0));
    }
}
