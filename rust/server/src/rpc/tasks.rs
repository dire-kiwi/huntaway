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
use huntaway_runs::service::RunsError;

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

/// What `Runs.created` does after `Tasks.create`: a task to start (`start`) starts. With no runs area (a server
/// built without one, or `--no-agents`), one to start is refused as the TypeScript refuses it with no agents.
async fn created(call: &Call, task: huntaway_protocol::contracts::Task, input: &NewTask) -> Reply {
    match call.server.runs() {
        Some(runs) => runs_answer(runs.runs.created(task, input).await),
        None => {
            let starting = matches!(
                &input.start,
                Some(NewTaskStart::Bool(true)) | Some(NewTaskStart::String(_))
            );
            if starting {
                return fail(RpcError::Unavailable {
                    what: "agents".into(),
                    reason: "This host doesn't run agents (it was started with --no-agents)".into(),
                });
            }
            success(task)
        }
    }
}

/// A runs command's result as the RPC answers it (`sendRefused` for its refusals).
fn runs_answer<A: serde::Serialize>(r: Result<A, RunsError>) -> Reply {
    match r {
        Ok(a) => success(a),
        Err(e) => match e.to_rpc() {
            Ok(error) => fail(error),
            Err(defect) => super::die(defect),
        },
    }
}

/// A flow call's result as the RPC answers it (`reviewRefused`, `sendRefused`, `notFound`).
fn flow_answer<A: serde::Serialize>(r: Result<A, huntaway_flow::writes::FlowError>) -> Reply {
    match r {
        Ok(a) => success(a),
        Err(e) => match e.to_rpc() {
            Ok(error) => fail(error),
            Err(defect) => super::die(defect),
        },
    }
}

/// The task after a review or summary started, or as it is when there was nothing to start (`orTask`).
fn or_task(
    call: &Call,
    id: &str,
    r: Result<Option<huntaway_protocol::contracts::Task>, huntaway_flow::writes::FlowError>,
) -> Reply {
    match r {
        Ok(Some(t)) => success(t),
        Ok(None) => board(call.server.areas.tasks_get_by_id(id)),
        Err(e) => flow_answer::<()>(Err(e)),
    }
}

/// The flow area, or `Unavailable` for a server built without one.
macro_rules! flow_of {
    ($call:expr, $tag:expr) => {
        match $call.server.flow() {
            Some(f) => f.clone(),
            None => return unavailable($tag, "this server was built without its flow area"),
        }
    };
}

/// The runs area, or `Unavailable` for a server built without one.
macro_rules! runs_of {
    ($call:expr, $tag:expr) => {
        match $call.server.runs() {
            Some(r) => r.clone(),
            None => return unavailable($tag, "this server was built without its runs area"),
        }
    };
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
                Ok(task) => created(&call, task, &p.task).await,
                Err(e) => answer::<()>(Err(board_fail(e))),
            }
        },
    );
    // A move the user makes doesn't push them a notification of it (6.8): noted before the change, whose event follows.
    r.unary(
        tasks::Update::TAG,
        tasks::Update::SCOPE,
        |call, p: tasks::UpdatePayload| async move {
            if let Some(status) = p.patch.status {
                call.server.push.note_move(&p.id, status.as_str());
            }
            board(
                call.server
                    .areas
                    .tasks_update(&p.id, &p.patch, &actor(&call))
                    .await,
            )
        },
    );
    // `TaskDeletion`: its run is stopped and its queue dropped first (and its reviewers'), then its worktree goes. This
    // host removes no worktree yet: a task with one is refused rather than left with its folder.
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
            if let (Ok(t), Some(runs)) = (&found, call.server.runs())
                && !(t.kind == huntaway_protocol::contracts::TaskKind::Task
                    && t.task_type == Some(huntaway_protocol::contracts::TaskType::Assistant))
            {
                let _ = runs.runs.abort(&p.id).await;
                let reviews = call
                    .server
                    .db
                    .read(|c| huntaway_board::tasks::repo::review_threads(c, &p.id))
                    .unwrap_or_default();
                for r in reviews {
                    let _ = runs.runs.abort(&r.id).await;
                }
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
    // The user's reply answers the questions the agent asked, and skips its permission prompts (`UserMessages`).
    r.method::<tasks::Send, _, _>(|call, p| async move {
        let runs = runs_of!(call, tasks::Send::TAG);
        let queue = p.queue == Some(true);
        answer(
            runs.user_messages
                .send(&p.id, &p.text, queue)
                .await
                .map_err(board_fail),
        )
    });
    // Its agent, and its review and summaries (`Reviews.stopTask`, 4.6), and its workflow runs (`WorkflowEngine.stopTask`,
    // 6.6).
    r.method::<tasks::Stop, _, _>(|call, p| async move {
        let runs = runs_of!(call, tasks::Stop::TAG);
        if let Err(e) = call.server.areas.tasks_get_by_id(&p.id) {
            return answer::<()>(Err(board_fail(e)));
        }
        match call.server.flow() {
            Some(flow) => flow_answer(
                flow.engine
                    .stop_task(&p.id)
                    .await
                    .map(|stopped| tasks::StopSuccess { stopped }),
            ),
            None => runs_answer(
                runs.runs
                    .stop(&p.id)
                    .await
                    .map(|stopped| tasks::StopSuccess { stopped }),
            ),
        }
    });
    // 4.6: Review now / Review again, more rounds of fixes, and a summary asked for: the task after (as it is when
    // there was nothing to start).
    r.method::<tasks::Review, _, _>(|call, p| async move {
        let flow = flow_of!(call, tasks::Review::TAG);
        or_task(&call, &p.id, flow.reviews.start(&p.id, true).await)
    });
    r.method::<tasks::ExtendReview, _, _>(|call, p| async move {
        let flow = flow_of!(call, tasks::ExtendReview::TAG);
        flow_answer(flow.reviews.extend(&p.id).await)
    });
    r.method::<tasks::Summarize, _, _>(|call, p| async move {
        let flow = flow_of!(call, tasks::Summarize::TAG);
        or_task(&call, &p.id, flow.summaries.start(&p.id, true).await)
    });
    // 4.8: where held tasks go now, and a whole stack's merge.
    r.method::<tasks::MergeTarget, _, _>(|call, p| async move {
        let flow = flow_of!(call, tasks::MergeTarget::TAG);
        board(flow.targets.set_target(&p.id, &p.to).await)
    });
    r.method::<tasks::MergeStack, _, _>(|call, p| async move {
        let flow = flow_of!(call, tasks::MergeStack::TAG);
        board(flow.targets.merge_stack(&p.id).await)
    });
    r.method::<tasks::DropQueued, _, _>(|call, p| async move {
        let runs = runs_of!(call, tasks::DropQueued::TAG);
        runs_answer(runs.runs.drop_queued(&p.id).await)
    });
    // R3.7: the servers a task's processes listen on, stopped or shared with tailcat; the banner's Stop of its
    // agent's background shells.
    r.method::<tasks::StopServer, _, _>(|call, p| async move {
        let runs = runs_of!(call, tasks::StopServer::TAG);
        board(runs.dev_servers.stop(&p.id, p.port).await)
    });
    r.method::<tasks::ForwardServer, _, _>(|call, p| async move {
        let runs = runs_of!(call, tasks::ForwardServer::TAG);
        board(runs.port_forwards.forward(&p.id, p.port).await)
    });
    r.method::<tasks::StopBackground, _, _>(|call, p| async move {
        let runs = runs_of!(call, tasks::StopBackground::TAG);
        runs_answer(
            runs.runs
                .stop_background(&p.id, p.background_id.as_deref())
                .await
                .map(|stopping| tasks::StopBackgroundSuccess { stopping }),
        )
    });
    // R3.6: "Carry on then", and a stack's title and description by hand or written again.
    r.method::<tasks::WaitForLimit, _, _>(|call, p| async move {
        let runs = runs_of!(call, tasks::WaitForLimit::TAG);
        runs_answer(runs.runs.wait_for_reset(&p.id).await)
    });
    r.method::<tasks::UpdateStack, _, _>(|call, p| async move {
        let runs = runs_of!(call, tasks::UpdateStack::TAG);
        let edit = huntaway_agents::titles::stack::StackEdit {
            title: p.title,
            description: p.description,
            regenerate: p.regenerate,
        };
        board(runs.stack_titles.update(&p.id, &edit).await)
    });
    // HE-105: a stack's own thread, made the first time it's asked for (`StackThreads.thread`).
    r.method::<tasks::StackThread, _, _>(|call, p| async move {
        let Some(flow) = call.server.flow() else {
            return unavailable(
                tasks::StackThread::TAG,
                "this server was built without its flow area",
            );
        };
        board(flow.stack_threads.thread(&p.id))
    });
}

/// `tasks.fixChecks` (`InReview.fixChecks`): the pull request read (its checks kept on the task) and the message
/// made, then sent through `Runs.send` from the board; a refused message is answered as `tasks.send`'s, its failures
/// not counted as told.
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
        // At the user's asking (`send_for_user`, not re-titled): it goes to the agent while it works, or starts its
        // turn. Once sent, those failures are told.
        Ok(prepared) => {
            let runs = runs_of!(call, tasks::FixChecks::TAG);
            let message = huntaway_runs::queue::Outgoing::new(
                prepared.text.clone(),
                huntaway_store::rows::task::MessageSource::Board,
            );
            match runs.runs.send(id, message).await {
                Ok(task) => {
                    huntaway_git::github::fix_checks::sent(&git.github.prs, id, &prepared);
                    success(task)
                }
                Err(e) => runs_answer::<()>(Err(e)),
            }
        }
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
