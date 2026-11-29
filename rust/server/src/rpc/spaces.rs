//! `spaces.*` and `signIns.*` (apps/server/src/rpc/spaces.ts), on `huntaway_machine::spaces` (the server's `spaces`
//! and `sign_ins`): this host's Spaces as its page sees them, the viewer's tickets (for `/api/spaces/v/<ticket>/`,
//! `http.rs`), the agents' switch, and the profiles' site sign-ins. No events: the page polls.

use huntaway_machine::spaces::sign_ins::SignInTab;
use huntaway_protocol::errors::RpcError;
use huntaway_protocol::rpc::spaces as s;

use super::{Registry, Reply, fail, success};

fn answer<A: serde::Serialize>(r: Result<A, RpcError>) -> Reply {
    match r {
        Ok(a) => success(a),
        Err(e) => fail(e),
    }
}

pub fn register(r: &mut Registry) {
    r.method::<s::SpacesStatus, _, _>(|call, ()| async move {
        success(call.server.spaces.status().await)
    });
    r.method::<s::SpacesCreate, _, _>(|call, p| async move {
        answer(call.server.spaces.create(p).await)
    });
    r.method::<s::SpacesStart, _, _>(|call, p| async move {
        answer(call.server.spaces.start(&p.id).await)
    });
    r.method::<s::SpacesStop, _, _>(|call, p| async move {
        answer(call.server.spaces.stop(&p.id).await)
    });
    r.method::<s::SpacesDelete, _, _>(|call, p| async move {
        answer(call.server.spaces.remove(&p.id).await)
    });
    r.method::<s::SpacesSyncAgents, _, _>(|call, p| async move {
        answer(call.server.spaces.sync_agents(&p.id).await)
    });
    r.method::<s::SpacesSetAgentTools, _, _>(|call, p| async move {
        success(call.server.spaces.set_agent_tools(p.enabled).await)
    });
    r.method::<s::SpacesView, _, _>(|call, p| async move {
        answer(
            call.server
                .spaces
                .view(&p.id, p.interactive.unwrap_or(true))
                .await,
        )
    });
    r.method::<s::SignInsList, _, _>(|call, p| async move {
        answer(call.server.sign_ins.list(p.profile_id.as_deref()))
    });
    r.method::<s::SignInsCreate, _, _>(
        |call, p| async move { answer(call.server.sign_ins.create(p)) },
    );
    r.method::<s::SignInsUpdate, _, _>(
        |call, p| async move { answer(call.server.sign_ins.update(p)) },
    );
    r.method::<s::SignInsDelete, _, _>(|call, p| async move {
        answer(call.server.sign_ins.remove(&p.id))
    });
    // The board's own sign-ins use a driver session of their own, not an agent's.
    r.method::<s::SpacesSignIn, _, _>(|call, p| async move {
        answer(
            call.server
                .sign_ins
                .sign_in(&p.id, "board", &p.sign_in_id, None, SignInTab::default())
                .await,
        )
    });
}
