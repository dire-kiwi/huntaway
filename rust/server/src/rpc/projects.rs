//! `projects.*` (apps/server/src/rpc/projects.ts): the reads so far.

use huntaway_protocol::domain::{ProjectsGet, ProjectsList};
use huntaway_protocol::session::Scope;

use super::{Registry, answer};

pub fn register(r: &mut Registry) {
    r.unary(
        "projects.list",
        Some(Scope::Read),
        |call, p: ProjectsList| async move { answer(call.server.board.projects_list(&p)) },
    );
    r.unary(
        "projects.get",
        Some(Scope::Read),
        |call, p: ProjectsGet| async move { answer(call.server.board.projects_get(&p)) },
    );
}
