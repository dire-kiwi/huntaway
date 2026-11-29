//! `tasks.*` (apps/server/src/rpc/tasks.ts): the reads (`board.rs`), and the writes on `huntaway-board`'s tasks
//! service (`huntaway_board::tasks::service`). What needs agents, runs, git worktrees or GitHub answers `Unavailable`
//! with what "<method> on the Rust host", as wire-diff.mjs recognises it, until the milestone that brings it.

use huntaway_platform::changes::Actor;
use huntaway_protocol::contracts::{NewTask, NewTaskStart};
use huntaway_protocol::domain::{TasksGet, TasksList};
use huntaway_protocol::errors::RpcError;
use huntaway_protocol::rpc::Method;
use huntaway_protocol::rpc::tasks;
use huntaway_protocol::session::Scope;

use super::pens::board_fail;
use super::{Call, Registry, Reply, answer, fail, success};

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
        (tasks::Context::TAG, tasks::Context::SCOPE, agents),
        (
            tasks::FixChecks::TAG,
            tasks::FixChecks::SCOPE,
            "GitHub comes with R5",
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
        (
            tasks::Unmerged::TAG,
            tasks::Unmerged::SCOPE,
            "GitHub comes with R5",
        ),
        (tasks::Skills::TAG, tasks::Skills::SCOPE, agents),
    ];
    for (tag, scope, reason) in later {
        r.unary(tag, scope, move |_call, _p: serde_json::Value| async move {
            unavailable(tag, reason)
        });
    }
}
