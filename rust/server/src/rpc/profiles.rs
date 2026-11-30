//! `profiles.*` and `configs.*` (apps/server/src/rpc/profiles.ts). `configs.models` lists a Codex config's models from
//! a short-lived `codex app-server` (R6.1: `CodexQueries`), an ACP config's from its agent (R6.2: `AcpQueries`), and
//! none for a Claude config.

use huntaway_protocol::rpc::profiles as p;

use super::{Registry, answer};
use crate::profiles::Profiles;

pub fn register(r: &mut Registry) {
    r.method::<p::ProfilesList, _, _>(|call, ()| async move {
        answer(call.server.board.profiles_list())
    });
    r.method::<p::ProfilesCreate, _, _>(|call, payload| async move {
        answer(Profiles::of(&call.server).create(&payload.profile))
    });
    r.method::<p::ProfilesUpdate, _, _>(|call, payload| async move {
        answer(
            Profiles::of(&call.server)
                .update_checked(&call.server.asana, &payload.id, &payload.patch)
                .await,
        )
    });
    // Its projects' worktrees go first (`Worktrees.deleteProfile`).
    r.method::<p::ProfilesDelete, _, _>(|call, payload| async move {
        let id = &payload.id;
        // A profile that isn't there is `Profiles::delete`'s to say.
        if let Err(e) = call.server.git().worktrees.clear_profile(id).await {
            return answer::<()>(Err(crate::board::Fail::Error(crate::git_area::refused(
                e, "profile", id,
            ))));
        }
        answer(Profiles::of(&call.server).delete(id))
    });
    r.method::<p::ConfigsList, _, _>(
        |call, ()| async move { answer(call.server.board.configs_list()) },
    );
    r.method::<p::ConfigsCreate, _, _>(|call, payload| async move {
        answer(Profiles::of(&call.server).create_config(&payload.config))
    });
    r.method::<p::ConfigsUpdate, _, _>(|call, payload| async move {
        answer(Profiles::of(&call.server).update_config(&payload.id, &payload.patch))
    });
    r.method::<p::ConfigsDelete, _, _>(|call, payload| async move {
        answer(Profiles::of(&call.server).delete_config(&payload.id))
    });
    // An ACP config's are its agent's (HE-69); a Codex config's Codex's; a Claude config lists none.
    r.method::<p::ConfigsModels, _, _>(|call, payload| async move {
        answer(config_models(&call.server, &payload.id).await)
    });
}

/// `configs.models`: the models config `id` offers, with their efforts.
async fn config_models(
    server: &super::Server,
    id: &str,
) -> Result<Vec<huntaway_protocol::contracts::AgentModel>, crate::board::Fail> {
    use crate::board::Fail;
    use huntaway_protocol::errors::RpcError;
    use huntaway_store::rows::json::Agent;
    let row = server
        .db
        .read(|c| huntaway_store::rows::agent_config::get(c, id))
        .map_err(|e| Fail::Defect(e.to_string()))?;
    let Some(row) = row else {
        return Err(Fail::Error(RpcError::NotFound {
            what: "agent config".into(),
            id: id.into(),
        }));
    };
    let unavailable = |what: &str, reason: String| {
        Fail::Error(RpcError::Unavailable {
            what: what.into(),
            reason,
        })
    };
    match row.agent {
        Agent::Acp => {
            let Some(queries) = server.runs().map(|r| r.acp_queries.clone()) else {
                return Err(unavailable(
                    "ACP agent",
                    "couldn't list the agent's models: no agents on this server".into(),
                ));
            };
            queries.models(&row).await.map_err(|e| {
                unavailable(
                    "ACP agent",
                    format!("couldn't list the agent's models: {e}"),
                )
            })
        }
        Agent::Codex => {
            let Some(queries) = server.runs().map(|r| r.codex_queries.clone()) else {
                return Err(unavailable(
                    "Codex",
                    "couldn't list Codex models: no agents on this server".into(),
                ));
            };
            queries
                .models(&row)
                .await
                .map_err(|e| unavailable("Codex", format!("couldn't list Codex models: {e}")))
        }
        _ => Ok(vec![]),
    }
}
