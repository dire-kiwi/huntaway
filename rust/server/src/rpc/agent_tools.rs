//! `agentTools.*` (apps/server/src/rpc/agentTools.ts) and `tasks.skills` (rpc/tasks.ts' one agent tools method), on
//! `huntaway_agents::agent_tools::AgentTools`: each calls one method and maps its errors to the contract's.

use huntaway_agents::agent_tools::ToolError;
use huntaway_protocol::rpc::agent_tools as a;
use huntaway_protocol::rpc::tasks::Skills;
use serde::Serialize;

use super::{Registry, Reply, die, fail, success};

/// A result as the RPC answers it.
fn tools<A: Serialize>(r: Result<A, ToolError>) -> Reply {
    match r {
        Ok(v) => success(v),
        Err(e) => match e.to_rpc() {
            Ok(rpc) => fail(rpc),
            Err(defect) => die(defect),
        },
    }
}

pub fn register(r: &mut Registry) {
    r.method::<a::Get, _, _>(|call, ()| async move { tools(call.server.agent_tools.global()) });
    r.method::<a::Project, _, _>(|call, p| async move {
        tools(call.server.agent_tools.project(&p.project_id))
    });
    r.method::<a::UpdateProject, _, _>(|call, p| async move {
        tools(
            call.server
                .agent_tools
                .update_project(&p.project_id, &p.patch),
        )
    });
    r.method::<a::SetSwitch, _, _>(|call, p| async move {
        tools(call.server.agent_tools.set_switch(&p))
    });
    r.method::<a::AddSource, _, _>(|call, p| async move {
        tools(
            call.server
                .agent_tools
                .add_source(
                    &p.url,
                    p.r#ref.flatten().as_deref(),
                    p.subdir.flatten().as_deref(),
                )
                .await,
        )
    });
    r.method::<a::UpdateSource, _, _>(|call, p| async move {
        tools(call.server.agent_tools.update_source(&p.id).await)
    });
    r.method::<a::RemoveSource, _, _>(|call, p| async move {
        tools(call.server.agent_tools.remove_source(&p.id).await)
    });
    r.method::<a::AddSkill, _, _>(|call, p| async move {
        tools(
            call.server
                .agent_tools
                .add_skill(p.project_id.as_deref(), &p.skill),
        )
    });
    r.method::<a::UpdateSkill, _, _>(|call, p| async move {
        tools(
            call.server
                .agent_tools
                .update_skill(p.project_id.as_deref(), &p.id, &p.skill),
        )
    });
    r.method::<a::RemoveSkill, _, _>(|call, p| async move {
        tools(
            call.server
                .agent_tools
                .remove_skill(p.project_id.as_deref(), &p.id),
        )
    });
    r.method::<a::AddServer, _, _>(|call, p| async move {
        tools(
            call.server
                .agent_tools
                .add_server(p.project_id.as_deref(), &p.server),
        )
    });
    r.method::<a::UpdateServer, _, _>(|call, p| async move {
        tools(
            call.server
                .agent_tools
                .update_server(p.project_id.as_deref(), &p.id, &p.server),
        )
    });
    r.method::<a::RemoveServer, _, _>(|call, p| async move {
        tools(
            call.server
                .agent_tools
                .remove_server(p.project_id.as_deref(), &p.id),
        )
    });
    r.method::<Skills, _, _>(|call, p| async move {
        tools(call.server.agent_tools.task_skills(&p.id).await)
    });
}
