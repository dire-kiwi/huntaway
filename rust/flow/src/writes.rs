//! How reviews, summaries and merges write a task (apps/server/src/review/taskWrites.ts), and the errors they share.
//!
//! A write takes the task's lock and runs one transaction that may read what decides it first (a later run of the task,
//! say), writes the columns with the derived ones (`huntaway_runs::service::write`, which publishes the `task` event),
//! and offers a `TaskChanged` (the board's) for the reactor after the commit.

use huntaway_board::tasks::columns::TaskColumns;
use huntaway_board::tasks::repo;
use huntaway_board::{Areas, Fail, now};
use huntaway_platform::changes::{Actor, Change};
use huntaway_platform::db::Tx;
use huntaway_platform::keyed_lock::LockKey;
use huntaway_protocol::contracts::Task;
use huntaway_protocol::errors::{ConflictReason, RpcError};
use huntaway_runs::service::RunsError;

/// Why a flow call failed: refused (`ReviewRefused`: the old 409 "Can't review: …", or with `invalid` the old 400), a
/// message the runs area refused, or the board's error (a task not found, a conflict) or a defect.
#[derive(Debug, Clone, PartialEq)]
pub enum FlowError {
    Refused { reason: String, invalid: bool },
    Send(RunsError),
    Board(Fail),
}

impl FlowError {
    pub fn conflict(reason: impl Into<String>) -> FlowError {
        FlowError::Refused {
            reason: reason.into(),
            invalid: false,
        }
    }

    pub fn invalid(reason: impl Into<String>) -> FlowError {
        FlowError::Refused {
            reason: reason.into(),
            invalid: true,
        }
    }

    pub fn not_found(id: &str) -> FlowError {
        FlowError::Board(Fail::Error(RpcError::not_found("task", id)))
    }

    /// What a failure says, as the old `err_str` gave it (`failureText`): a refusal's detail or reason, else the first
    /// line of what went wrong.
    pub fn text(&self) -> String {
        let all = match self {
            FlowError::Refused { reason, .. } => reason.clone(),
            FlowError::Send(e) => return e.first_line(),
            FlowError::Board(Fail::Error(e)) => rpc_text(e),
            FlowError::Board(Fail::Defect(d)) => d.clone(),
        };
        let first = all.split('\n').next().unwrap_or("").to_owned();
        if first.is_empty() {
            "it failed".into()
        } else {
            first
        }
    }

    /// The contract's error, as the RPC answers it (`reviewRefused`, `sendRefused`, `notFound`); a defect as `Err`.
    pub fn to_rpc(&self) -> Result<RpcError, String> {
        match self {
            FlowError::Refused { reason, invalid } => Ok(if *invalid {
                RpcError::invalid("id", reason.clone())
            } else {
                RpcError::Conflict {
                    reason: ConflictReason::ChangedMeanwhile,
                    detail: reason.clone(),
                }
            }),
            FlowError::Send(e) => e.to_rpc(),
            FlowError::Board(Fail::Error(e)) => Ok(e.clone()),
            FlowError::Board(Fail::Defect(d)) => Err(d.clone()),
        }
    }
}

/// An RPC error's detail or reason, as a failure's text quotes it.
pub fn rpc_text(e: &RpcError) -> String {
    match serde_json::to_value(e) {
        Ok(v) => ["detail", "reason", "message"]
            .iter()
            .find_map(|k| v.get(k).and_then(|x| x.as_str()).map(str::to_owned))
            .unwrap_or_else(|| format!("{e:?}")),
        Err(_) => format!("{e:?}"),
    }
}

impl From<Fail> for FlowError {
    fn from(e: Fail) -> Self {
        FlowError::Board(e)
    }
}

impl From<RunsError> for FlowError {
    fn from(e: RunsError) -> Self {
        match e {
            RunsError::Board(f) => FlowError::Board(f),
            refused => FlowError::Send(refused),
        }
    }
}

impl From<rusqlite::Error> for FlowError {
    fn from(e: rusqlite::Error) -> Self {
        FlowError::Board(Fail::from(e))
    }
}

impl From<huntaway_store::Error> for FlowError {
    fn from(e: huntaway_store::Error) -> Self {
        FlowError::Board(Fail::from(e))
    }
}

pub type R<T> = Result<T, FlowError>;

/// Change task `id` with the columns `decide` returns for it as it is now (reading what else decides it in the same
/// transaction), with what else it found; None leaves it. The task after, with that, or None when it was left or is gone.
pub async fn change_task_with<A>(
    areas: &Areas,
    id: &str,
    decide: impl FnOnce(&mut Tx<'_>, &Task) -> R<Option<(TaskColumns, A)>>,
) -> R<Option<(Task, A)>> {
    let done = {
        let _held = areas.locks.lock(LockKey::Task(id.to_owned())).await;
        areas.db.tx(|tx| -> R<Option<(Task, Task, A)>> {
            let Some(before) = repo::get(tx, id)? else {
                return Ok(None);
            };
            let Some((columns, value)) = decide(tx, &before)? else {
                return Ok(None);
            };
            let after = huntaway_runs::service::write(tx, &before, columns, &now())?;
            Ok(Some((before, after, value)))
        })?
    };
    let Some((before, after, value)) = done else {
        return Ok(None);
    };
    areas.changes.offer(Change::TaskChanged {
        before: Some(Box::new(before)),
        after: Some(Box::new(after.clone())),
        cause: Actor::Board,
        notes: vec![],
    });
    Ok(Some((after, value)))
}

/// Change task `id` with the columns `decide` returns for it as it is now (None: leave it). The task after, or None.
pub async fn change_task(
    areas: &Areas,
    id: &str,
    decide: impl FnOnce(&mut Tx<'_>, &Task) -> R<Option<TaskColumns>>,
) -> R<Option<Task>> {
    Ok(
        change_task_with(areas, id, |tx, t| Ok(decide(tx, t)?.map(|c| (c, ()))))
            .await?
            .map(|(t, ())| t),
    )
}

/// Write `columns` on task `id` as it is now.
pub async fn write_task(areas: &Areas, id: &str, columns: TaskColumns) -> R<Option<Task>> {
    change_task(areas, id, |_, _| Ok(Some(columns))).await
}

/// The task, or `NotFound("task", id)`.
pub fn load(areas: &Areas, id: &str) -> R<Task> {
    areas
        .db
        .read(|c| repo::get(c, id))?
        .ok_or_else(|| FlowError::not_found(id))
}

/// The task, if it's there.
pub fn get(areas: &Areas, id: &str) -> R<Option<Task>> {
    Ok(areas.db.read(|c| repo::get(c, id))?)
}
