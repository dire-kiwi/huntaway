//! `profiles.*` and `configs.*` (apps/server/src/rpc/profiles.ts). `configs.models` (Codex's and ACP agents' model
//! lists, from their CLIs) comes with the agents' area: until then the catalog answers it `Unavailable`.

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
        answer(Profiles::of(&call.server).delete(&payload.id))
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
}
