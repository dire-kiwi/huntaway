//! `tasks.*` (apps/server/src/rpc/tasks.ts): the reads (`board.rs`), and the writes on `huntaway-board`'s tasks
//! service (`huntaway_board::tasks::service`). What needs agents, runs, git worktrees or GitHub answers `Unavailable`
//! with what "<method> on the Rust host", as wire-diff.mjs recognises it, until the milestone that brings it.

use huntaway_platform::changes::Actor;
use huntaway_protocol::contracts::{NewTask, NewTaskStart};
use huntaway_protocol::domain::{Context, TasksGet, TasksList};
use huntaway_protocol::errors::RpcError;
use huntaway_protocol::rpc::Method;
use huntaway_protocol::rpc::tasks;
use huntaway_protocol::session::Scope;
use huntaway_store::rows::task;
use serde_json::Value;

use super::pens::board_fail;
use super::{Call, Registry, Reply, answer, fail, success};
use crate::board::Fail;

/// Who a session acts as (`actor`): the board's user (paired devices come with them).
fn actor(_call: &Call) -> Actor {
    Actor::User
}

fn board<A: serde::Serialize>(r: Result<A, huntaway_board::Fail>) -> Reply {
    answer(r.map_err(board_fail))
}

/// A method this host doesn't serve yet.
fn unavailable(method: &str, reason: &str) -> Reply {
    fail(RpcError::Unavailable {
        what: format!("{method} on the Rust host"),
        reason: reason.into(),
    })
}

/// What `Runs.created` does after `Tasks.create`: a task with only a description keeps its placeholder title (titles
/// are written by a model, R3); one to start would start its agent, which this host doesn't run (`SendRefused`
/// `no_agents`, as `Unavailable("agents")`).
fn created(task: huntaway_protocol::contracts::Task, input: &NewTask) -> Reply {
    let starting = matches!(
        &input.start,
        Some(NewTaskStart::Bool(true)) | Some(NewTaskStart::String(_))
    );
    let generate = input.title.as_deref().unwrap_or("").trim().is_empty()
        && !input.description.as_deref().unwrap_or("").trim().is_empty();
    if starting && !generate {
        return fail(RpcError::Unavailable {
            what: "agents".into(),
            reason: "This host doesn't run agents (it was started with --no-agents)".into(),
        });
    }
    success(task)
}

pub fn register(r: &mut Registry) {
    // R5.3: whether Done would leave work unmerged (`PullRequests.unmerged`), and Fix broken checks.
    r.method::<tasks::Unmerged, _, _>(|call, p| async move {
        let git = call.server.git();
        match git.base.reads.task(&p.id) {
            None => fail(RpcError::not_found("task", &p.id)),
            Some(t) => success(tasks::UnmergedSuccess {
                unmerged: git.github.pull_requests.unmerged(&t).await,
            }),
        }
    });
    r.method::<tasks::FixChecks, _, _>(|call, p| async move { fix_checks(&call, &p.id).await });
    r.method::<tasks::Context, _, _>(|call, p| async move {
        answer(call.server.db.read(|c| context(c, &p.id)))
    });
    r.unary(
        "tasks.list",
        Some(Scope::Read),
        |call, p: TasksList| async move { answer(call.server.board.tasks_list(&p.filter)) },
    );
    r.unary(
        "tasks.get",
        Some(Scope::Read),
        |call, p: TasksGet| async move { answer(call.server.board.tasks_get(&p.id)) },
    );
    r.unary(
        tasks::Create::TAG,
        tasks::Create::SCOPE,
        |call, p: tasks::CreatePayload| async move {
            match call.server.areas.tasks_create(&p.task, &actor(&call)).await {
                Ok(task) => created(task, &p.task),
                Err(e) => answer::<()>(Err(board_fail(e))),
            }
        },
    );
    // A move the user makes doesn't push them a notification of it (6.8): push comes with R8.
    r.unary(
        tasks::Update::TAG,
        tasks::Update::SCOPE,
        |call, p: tasks::UpdatePayload| async move {
            board(
                call.server
                    .areas
                    .tasks_update(&p.id, &p.patch, &actor(&call))
                    .await,
            )
        },
    );
    // `TaskDeletion`: its run is stopped and its queue dropped first, then its worktree goes. This host runs neither,
    // and removes no worktree yet: a task with one is refused rather than left with its folder.
    r.unary(
        tasks::Delete::TAG,
        tasks::Delete::SCOPE,
        |call, p: tasks::DeletePayload| async move {
            let areas = &call.server.areas;
            let found = areas.tasks_get_by_id(&p.id);
            if let Ok(t) = &found
                && t.worktree_path.is_some()
            {
                return unavailable(
                    tasks::Delete::TAG,
                    "removing a task's worktree comes with git worktrees (R5)",
                );
            }
            let done = areas
                .tasks_delete(&p.id, p.delete_branch == Some(true), &actor(&call))
                .await;
            match done {
                Ok(()) => success(()),
                Err(e) => answer::<()>(Err(board_fail(e))),
            }
        },
    );
    let agents = "this host runs no agents yet (R3)";
    let later = [
        (tasks::Send::TAG, tasks::Send::SCOPE, agents),
        (tasks::Stop::TAG, tasks::Stop::SCOPE, agents),
        (tasks::DropQueued::TAG, tasks::DropQueued::SCOPE, agents),
        (tasks::StopServer::TAG, tasks::StopServer::SCOPE, agents),
        (
            tasks::ForwardServer::TAG,
            tasks::ForwardServer::SCOPE,
            agents,
        ),
        (
            tasks::StopBackground::TAG,
            tasks::StopBackground::SCOPE,
            agents,
        ),
        (tasks::WaitForLimit::TAG, tasks::WaitForLimit::SCOPE, agents),
        (
            tasks::Review::TAG,
            tasks::Review::SCOPE,
            "reviews come with R4",
        ),
        (
            tasks::ExtendReview::TAG,
            tasks::ExtendReview::SCOPE,
            "reviews come with R4",
        ),
        (
            tasks::Summarize::TAG,
            tasks::Summarize::SCOPE,
            "summaries come with R4",
        ),
        (
            tasks::MergeTarget::TAG,
            tasks::MergeTarget::SCOPE,
            "merges come with R5",
        ),
        (
            tasks::MergeStack::TAG,
            tasks::MergeStack::SCOPE,
            "merges come with R5",
        ),
        (
            tasks::UpdateStack::TAG,
            tasks::UpdateStack::SCOPE,
            "stacks come with R5",
        ),
        (
            tasks::StackThread::TAG,
            tasks::StackThread::SCOPE,
            "stacks come with R5",
        ),
        (tasks::Skills::TAG, tasks::Skills::SCOPE, agents),
    ];
    for (tag, scope, reason) in later {
        r.unary(tag, scope, move |_call, _p: serde_json::Value| async move {
            unavailable(tag, reason)
        });
    }
}

/// `tasks.fixChecks` (`InReview.fixChecks`): the pull request read and the message made, then sent as `tasks.send`
/// sends one, which this host can't yet (R3.4): refused as a host without agents refuses it, the failures not counted
/// as told.
async fn fix_checks(call: &Call, id: &str) -> Reply {
    use huntaway_git::github::fix_checks::{FixRefused, prepare};
    use huntaway_protocol::errors::ConflictReason;
    let git = call.server.git();
    match prepare(&git.github.prs, id).await {
        Err(FixRefused::NotFound) => fail(RpcError::not_found("task", id)),
        Err(FixRefused::NoPullRequest(why) | FixRefused::Unreadable(why)) => {
            fail(RpcError::invalid("pr_url", why))
        }
        Err(FixRefused::NotOpen(detail)) => fail(RpcError::Conflict {
            reason: ConflictReason::PrNotOpen,
            detail,
        }),
        Err(FixRefused::NothingFailed(detail)) => fail(RpcError::Conflict {
            reason: ConflictReason::NothingFailed,
            detail,
        }),
        // TODO R3.4: `Runs.send(id, {text, source: "board"})`, then `fix_checks::sent`.
        Ok(_) => fail(RpcError::Unavailable {
            what: "agents".into(),
            reason: "This host doesn't run agents (it was started with --no-agents)".into(),
        }),
    }
}

/// `tasks.context` (`ContextMeter.get`): the task's context window as last measured, and the breakdown of what is in
/// it (its `context_detail`, JSON kept as text; null when there is none or it doesn't read). By id.
fn context(c: &rusqlite::Connection, id: &str) -> Result<tasks::ContextSuccess, Fail> {
    let row = task::get(c, id)?.ok_or_else(|| Fail::Error(RpcError::not_found("task", id)))?;
    let context: Option<Context> = match row.context {
        Some(ctx) => serde_json::to_value(ctx)
            .and_then(serde_json::from_value)
            .map_err(|e| Fail::Defect(format!("a task's context doesn't fit the contract: {e}")))?,
        None => None,
    };
    let detail = row
        .context_detail
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .map(js_numbers)
        .unwrap_or(Value::Null);
    Ok(tasks::ContextSuccess { context, detail })
}

/// Numbers as JavaScript writes them back: a whole number read as `1.0` is written `1`.
fn js_numbers(v: Value) -> Value {
    match v {
        Value::Number(n) if !n.is_i64() && !n.is_u64() => match n.as_f64() {
            Some(f) if f.fract() == 0.0 && f.abs() < 9_007_199_254_740_992.0 => {
                Value::from(f as i64)
            }
            _ => Value::Number(n),
        },
        Value::Array(a) => Value::Array(a.into_iter().map(js_numbers).collect()),
        Value::Object(o) => Value::Object(o.into_iter().map(|(k, v)| (k, js_numbers(v))).collect()),
        other => other,
    }
}
