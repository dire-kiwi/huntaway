//! `assistant.*` and `tasks.removeTracked` (apps/server/src/rpc/assistant.ts), and the connection cards'
//! `threads.checkConnection` and `threads.skipConnection` and the suggestions cards' `threads.actOnSuggestion`
//! (apps/server/src/rpc/threads.ts), on `huntaway-assistant`
//! (`Server::assistant`, R7.5). A profile whose assistant runs on a linked host has `get` and `send` go to that host
//! (`crate::assistant_host`, R8.2) unless asked for this host's own (`here`).

use huntaway_board::Fail;
use huntaway_board::tasks::columns::TaskColumns;
use huntaway_platform::changes::Actor;
use huntaway_protocol::contracts::{Task, TaskKind, TaskType};
use huntaway_protocol::errors::RpcError;
use huntaway_protocol::rpc::assistant as a;
use huntaway_protocol::rpc::threads as t;
use serde_json::Value;

use super::pens::board_fail;
use super::{Registry, Reply, answer, die};

fn reply<A: serde::Serialize>(r: Result<A, Fail>) -> Reply {
    answer(r.map_err(board_fail))
}

/// The assistant with the host it's on (`AssistantTask`): the task's fields, then `host_id`.
fn with_host(task: Task, host: &str) -> Reply {
    match serde_json::to_value(&task) {
        Ok(Value::Object(mut o)) => {
            o.insert("host_id".into(), Value::String(host.to_owned()));
            super::success(Value::Object(o))
        }
        Ok(_) => die("the assistant isn't an object"),
        Err(e) => die(e.to_string()),
    }
}

pub fn register(r: &mut Registry) {
    r.method::<a::AssistantGet, _, _>(|call, p| async move {
        let here = p.here.unwrap_or(false);
        if let Some(r) = crate::assistant_host::there(&call.server, &p.profile_id, None, here).await
        {
            return match r {
                Ok(v) => super::success(v),
                Err(e) => super::fail(e),
            };
        }
        let area = call.server.assistant();
        match area.assistant.get(&p.profile_id, true).await {
            Ok(task) => with_host(task, &call.server.identity.host_id),
            Err(e) => reply::<()>(Err(e)),
        }
    });
    r.method::<a::AssistantSend, _, _>(|call, p| async move {
        let here = p.here.unwrap_or(false);
        if let Some(r) =
            crate::assistant_host::there(&call.server, &p.profile_id, Some(&p.text), here).await
        {
            return match r {
                Ok(v) => super::success(v),
                Err(e) => super::fail(e),
            };
        }
        let area = call.server.assistant();
        match area.assistant.send(&p.profile_id, &p.text, true).await {
            Ok(task) => with_host(task, &call.server.identity.host_id),
            Err(e) => reply::<()>(Err(e)),
        }
    });
    r.method::<a::AssistantMemory, _, _>(|call, p| async move {
        reply(
            call.server
                .assistant()
                .assistant
                .memory_overview(&p.profile_id)
                .await,
        )
    });
    r.method::<a::AssistantMemoryFile, _, _>(|call, p| async move {
        let rev = p.rev.flatten();
        reply(
            call.server
                .assistant()
                .assistant
                .memory_file(&p.profile_id, &p.path, rev.as_deref())
                .await,
        )
    });
    r.method::<a::AssistantWriteMemoryFile, _, _>(|call, p| async move {
        reply(
            call.server
                .assistant()
                .assistant
                .write_memory_file(
                    &p.profile_id,
                    &p.path,
                    &p.content,
                    p.expected.flatten(),
                    p.force.unwrap_or(false),
                )
                .await,
        )
    });
    r.method::<a::AssistantMemoryHistory, _, _>(|call, p| async move {
        let path = p.path.flatten();
        reply(
            call.server
                .assistant()
                .assistant
                .memory_history(&p.profile_id, path.as_deref())
                .await
                .map(|commits| huntaway_protocol::contracts::MemoryHistory { commits }),
        )
    });
    r.method::<a::AssistantMemoryDiff, _, _>(|call, p| async move {
        let path = p.path.flatten();
        reply(
            call.server
                .assistant()
                .assistant
                .memory_diff(&p.profile_id, &p.rev, path.as_deref())
                .await,
        )
    });
    r.method::<a::AssistantRestoreMemory, _, _>(|call, p| async move {
        reply(
            call.server
                .assistant()
                .assistant
                .restore_memory(&p.profile_id, &p.path, &p.rev)
                .await,
        )
    });
    r.method::<a::AssistantImportMemory, _, _>(|call, p| async move {
        reply(
            call.server
                .assistant()
                .assistant
                .import_memory(&p.profile_id, &p.text)
                .await,
        )
    });
    r.method::<a::AssistantGoogle, _, _>(|call, p| async move {
        reply(
            call.server
                .assistant()
                .google
                .status(&p.profile_id, p.check.unwrap_or(false))
                .await,
        )
    });
    r.method::<a::AssistantSetupGoogle, _, _>(|call, p| async move {
        reply(call.server.assistant().google.setup(&p.profile_id).await)
    });
    r.method::<a::AssistantAddBrief, _, _>(|call, p| async move {
        let time = p.time.flatten();
        let days = p.weekdays.flatten();
        reply(
            call.server
                .assistant()
                .brief
                .add(&p.profile_id, time.as_deref(), days.as_deref()),
        )
    });
    r.method::<a::AssistantAddCheckIn, _, _>(|call, p| async move {
        let times = p.times.flatten();
        let days = p.weekdays.flatten();
        reply(call.server.assistant().brief.add_check_in(
            &p.profile_id,
            times.as_deref(),
            days.as_deref(),
            p.google.unwrap_or(false),
        ))
    });
    r.method::<a::AssistantBriefFeedback, _, _>(|call, p| async move {
        let (kind, topic, text) = (p.kind.flatten(), p.topic.flatten(), p.text.flatten());
        reply(
            call.server
                .assistant()
                .brief
                .feedback(
                    &p.profile_id,
                    p.rating,
                    kind.as_deref(),
                    topic.as_deref(),
                    text.as_deref(),
                )
                .await,
        )
    });
    // The assistant's details take items off its tracked work list (`Tracked.remove`): one read and write.
    r.method::<a::TasksRemoveTracked, _, _>(|call, p| async move {
        let areas = &call.server.areas;
        let found = call
            .server
            .db
            .read(|c| huntaway_board::tasks::repo::get(c, &p.id));
        let task = match found {
            Ok(Some(t)) => t,
            Ok(None) => return reply::<()>(Err(Fail::Error(RpcError::not_found("task", &p.id)))),
            Err(e) => return reply::<()>(Err(e)),
        };
        if task.kind != TaskKind::Task || task.task_type != Some(TaskType::Assistant) {
            return reply::<()>(Err(Fail::Error(RpcError::invalid(
                "id",
                "only an assistant has tracked work",
            ))));
        }
        reply(
            areas
                .tasks_change(
                    &p.id,
                    |now| {
                        let (list, removed) =
                            huntaway_mcp::board::tracking::untrack(&now.tracked, &p.ids);
                        (removed > 0).then(|| TaskColumns {
                            tracked: Some(list),
                            ..TaskColumns::default()
                        })
                    },
                    &Actor::User,
                )
                .await,
        )
    });
    r.method::<t::CheckConnection, _, _>(|call, p| async move {
        reply(
            call.server
                .assistant()
                .connections
                .check(&p.task_id, &p.request_id)
                .await,
        )
    });
    // HE-61: a row of a suggestions card picked on, as the user (whose move of the task doesn't notify them).
    r.method::<t::ActOnSuggestion, _, _>(|call, p| async move {
        reply(
            call.server
                .assistant()
                .suggestions
                .act(
                    &p.task_id,
                    &p.item_id,
                    p.index,
                    &p.choice,
                    &super::tasks::actor(&call),
                    p.todos_override.unwrap_or(false),
                )
                .await,
        )
    });
    r.method::<t::SkipConnection, _, _>(|call, p| async move {
        reply(
            call.server
                .assistant()
                .connections
                .skip(&p.task_id, &p.request_id)
                .await,
        )
    });
}
