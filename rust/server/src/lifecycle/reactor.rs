//! The reactor (apps/server/src/lifecycle/Reactor.ts): the one consumer of `Changes`. Changes are handled one at a
//! time, in the order they were committed; a failure is logged and doesn't stop the loop; `Changes::idle` is what
//! tests wait on.
//!
//! What it does so far, of the TypeScript's: a task that moved, was deleted or changed what it waits for may unblock
//! the tasks waiting on its project (`Dependencies.reconcile`, which only finds them until agents run); a task that is
//! done or deleted has its terminals ended (R7.1, `Terminals::kill_all`). The rest joins
//! with its area: a change's notes in its thread (threads, R3), runs' ends, reviews, merges, restacks, stack threads
//! and titles, workflows, status scripts, temp folders, permissions, telemetry, previews following a
//! project's template (the `match` below names each).

use std::sync::Arc;

use huntaway_board::Areas;
use huntaway_machine::terminal::Terminals;
use huntaway_platform::changes::Change;
use huntaway_protocol::domain::Status;
use tokio::task::JoinHandle;

/// Starts the reactor's loop on `areas`' changes. It runs until the handle is aborted (the server's end).
pub fn spawn(
    areas: Arc<Areas>,
    terminals: Arc<Terminals>,
    permissions: Arc<huntaway_runs::permissions::Permissions>,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        loop {
            let change = areas.changes.take().await;
            // R4.2: a deleted task's prompts expire; a thread whose mode changed has its prompts settled.
            permissions_changed(&permissions, &change);
            let ends = terminals_end(&change);
            handle(&areas, change);
            // 6.1: its terminals end with it.
            if let Some(task) = ends {
                terminals.kill_all(&task).await;
            }
            areas.changes.done();
        }
    })
}

/// The task whose terminals a change ends: one deleted, or one that moved to Done.
pub fn terminals_end(change: &Change) -> Option<String> {
    let Change::TaskChanged { before, after, .. } = change else {
        return None;
    };
    match (before, after) {
        (Some(b), None) => Some(b.id.clone()),
        (b, Some(a))
            if a.status == Status::Done && b.as_ref().map(|b| b.status) != Some(a.status) =>
        {
            Some(a.id.clone())
        }
        _ => None,
    }
}

/// What a change does to the permission prompts (Reactor.ts's `permissions.expireFor` and `applyMode`).
pub fn permissions_changed(
    permissions: &Arc<huntaway_runs::permissions::Permissions>,
    change: &Change,
) {
    use huntaway_runs::permissions::ExpireScope;
    let Change::TaskChanged { before, after, .. } = change else {
        return;
    };
    match (before.as_deref(), after.as_deref()) {
        (Some(gone), None) => {
            for scope in [
                ExpireScope::Task(gone.id.clone()),
                ExpireScope::DeletionsOf(gone.id.clone()),
            ] {
                if let Err(e) = permissions.expire_for(&scope) {
                    tracing::error!(
                        module = "reactor",
                        "expiring a deleted task's prompts failed: {e:?}"
                    );
                }
            }
        }
        (Some(b), Some(a)) if b.permission_mode != a.permission_mode => {
            let (permissions, id) = (permissions.clone(), a.id.clone());
            tokio::spawn(async move {
                if let Err(e) = permissions.apply_mode(&id).await {
                    tracing::error!(module = "reactor", "applying a thread's mode failed: {e:?}");
                }
            });
        }
        _ => {}
    }
}

/// One change, as `Reactor.handle` does what this host has of it.
pub fn handle(areas: &Areas, change: Change) {
    match change {
        Change::TaskChanged {
            before,
            after,
            cause: _,
            notes: _,
        } => {
            let Some(task) = after.as_deref().or(before.as_deref()) else {
                return;
            };
            // What the change tells its thread comes with threads (R3).
            let moved = before.as_ref().map(|t| t.status) != after.as_ref().map(|t| t.status);
            let deps_changed =
                before.as_ref().map(|t| &t.depends_on) != after.as_ref().map(|t| &t.depends_on);
            if (moved || deps_changed || after.is_none())
                && let Err(e) = areas.dependencies_reconcile(task.project_id.as_deref())
            {
                tracing::error!(module = "reactor", "handling a change failed: {e:?}");
            }
        }
        // Runs' ends (R3.5), restacks (R5), reviews (R4), workflows (R7), previews and workflow settings (R5, R7).
        Change::RunExited { .. }
        | Change::RestackAsk { .. }
        | Change::ReviewFinished { .. }
        | Change::ReviewDue { .. }
        | Change::WorkflowWorkDone { .. }
        | Change::WorkflowRunSettled { .. }
        | Change::PromptStarted { .. }
        | Change::ProjectChanged { .. } => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use huntaway_platform::changes::Actor;

    #[tokio::test]
    async fn handles_every_change_offered_and_idle_waits_for_them() {
        let areas = Arc::new(Areas::test(
            std::env::temp_dir().join("huntaway-reactor-tests"),
        ));
        let dir = tempfile::tempdir().unwrap();
        let config = huntaway_platform::config::ServerConfig::test(dir.path());
        let db = Arc::new(huntaway_platform::db::Db::memory(Arc::new(
            huntaway_platform::events::Events::new(),
        )));
        let terminals = crate::rpc::terminals(&config, &db);
        let threads = crate::rpc::threads::service(
            db.clone(),
            Arc::new(huntaway_platform::events::Events::new()),
        );
        let rules = Arc::new(huntaway_runs::permissions::rules::ApprovalRules::new(
            db.clone(),
        ));
        let permissions = Arc::new(huntaway_runs::permissions::Permissions::new(
            db.clone(),
            threads,
            areas.changes.clone(),
            rules,
            huntaway_store::datadir::DataDir::at(dir.path()),
        ));
        let reactor = spawn(areas.clone(), terminals, permissions);
        areas.changes.idle().await;
        for _ in 0..3 {
            areas.changes.offer(Change::TaskChanged {
                before: None,
                after: None,
                cause: Actor::User,
                notes: vec![],
            });
        }
        areas.changes.idle().await;
        reactor.abort();
    }

    fn wire(status: &str) -> Box<huntaway_protocol::domain::Task> {
        let db =
            huntaway_platform::db::Db::memory(Arc::new(huntaway_platform::events::Events::new()));
        let mut row =
            huntaway_store::rows::task::TaskRow::new("t", "p", "T", "2026-11-30T00:00:00.000Z");
        row.status = huntaway_store::rows::json::Status::parse(status).unwrap();
        Box::new(db.read(|c| huntaway_board::wire::one_task(c, row)).unwrap())
    }

    fn change(before: Option<&str>, after: Option<&str>) -> Change {
        Change::TaskChanged {
            before: before.map(wire),
            after: after.map(wire),
            cause: Actor::User,
            notes: vec![],
        }
    }

    // Reactor.ts (6.1): a task's terminals end when it's deleted and when it moves to Done; not on other moves.
    #[test]
    fn a_tasks_terminals_end_when_it_is_deleted_or_moves_to_done() {
        let t = Some("t".to_owned());
        assert_eq!(terminals_end(&change(Some("todo"), None)), t);
        assert_eq!(terminals_end(&change(Some("in_review"), Some("done"))), t);
        assert_eq!(terminals_end(&change(Some("done"), Some("done"))), None);
        assert_eq!(
            terminals_end(&change(Some("todo"), Some("in_progress"))),
            None
        );
        assert_eq!(terminals_end(&change(None, Some("todo"))), None);
    }
}
