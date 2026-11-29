//! `profiles.asanaTasks` (apps/server/src/rpc/asana.ts; 6.11, R7.14): a profile's Asana search.

use huntaway_protocol::rpc::asana as a;

use super::{Registry, answer};
use crate::profiles::Profiles;

pub fn register(r: &mut Registry) {
    r.method::<a::AsanaTasks, _, _>(|call, p| async move {
        answer(
            Profiles::of(&call.server)
                .asana_tasks(&call.server.asana, &p.profile_id, &p.q)
                .await,
        )
    });
}
