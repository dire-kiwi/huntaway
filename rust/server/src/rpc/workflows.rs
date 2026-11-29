//! `workflows.*` (apps/server/src/rpc/workflows.ts), on the flow area's `Workflows` and `WorkflowEngine` (R7.4). A
//! server built without its flow area answers `Unavailable`.

use huntaway_flow::writes::FlowError;
use huntaway_protocol::contracts::ConflictReason;
use huntaway_protocol::errors::RpcError;
use huntaway_protocol::rpc::Method;
use huntaway_protocol::rpc::workflows as w;

use super::{Registry, Reply, die, fail, success};

fn reply<A: serde::Serialize>(r: Result<A, FlowError>) -> Reply {
    match r {
        Ok(a) => success(a),
        Err(e) => error(e),
    }
}

fn error(e: FlowError) -> Reply {
    match e.to_rpc() {
        Ok(error) => fail(error),
        Err(defect) => die(defect),
    }
}

/// A run the engine refused: a request that's wrong (`Invalid`), or one the board's state refuses (`Conflict`).
fn refused(e: FlowError) -> Reply {
    match e {
        FlowError::Refused { reason, invalid } => fail(if invalid {
            RpcError::invalid("task_id", reason)
        } else {
            RpcError::Conflict {
                reason: ConflictReason::ChangedMeanwhile,
                detail: reason,
            }
        }),
        other => error(other),
    }
}

macro_rules! flow_of {
    ($call:expr, $tag:expr) => {
        match $call.server.flow() {
            Some(f) => f.clone(),
            None => {
                return fail(RpcError::Unavailable {
                    what: $tag.into(),
                    reason: "this server was built without its flow area".into(),
                })
            }
        }
    };
}

pub fn register(r: &mut Registry) {
    r.method::<w::List, _, _>(|call, p| async move {
        let flow = flow_of!(call, w::List::TAG);
        reply(flow.workflows.list(&p.project_id))
    });
    r.method::<w::Get, _, _>(|call, p| async move {
        let flow = flow_of!(call, w::Get::TAG);
        reply(flow.workflows.get(&p.id))
    });
    r.method::<w::Create, _, _>(|call, p| async move {
        let flow = flow_of!(call, w::Create::TAG);
        reply(flow.workflows.create(&p.workflow))
    });
    r.method::<w::Update, _, _>(|call, p| async move {
        let flow = flow_of!(call, w::Update::TAG);
        reply(flow.workflows.update(&p.id, &p.patch).await)
    });
    r.method::<w::Delete, _, _>(|call, p| async move {
        let flow = flow_of!(call, w::Delete::TAG);
        // Effect encodes a `void` success as null.
        reply(flow.workflows.delete(&p.id).await.map(|_| ()))
    });
    r.method::<w::Run, _, _>(|call, p| async move {
        let flow = flow_of!(call, w::Run::TAG);
        match flow.engine.run(&p.id, &p.task_id).await {
            Ok(run) => success(run),
            Err(e) => refused(e),
        }
    });
    r.method::<w::RunsOfTask, _, _>(|call, p| async move {
        let flow = flow_of!(call, w::RunsOfTask::TAG);
        reply(flow.engine.runs_of_task(&p.task_id))
    });
    r.method::<w::StopRun, _, _>(|call, p| async move {
        let flow = flow_of!(call, w::StopRun::TAG);
        reply(
            flow.engine
                .stop_run_by_user(&p.id)
                .await
                .map(|stopped| w::StopRunSuccess { stopped }),
        )
    });
}
