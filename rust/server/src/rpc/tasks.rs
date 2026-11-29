//! `tasks.*` (apps/server/src/rpc/tasks.ts): the reads so far.

use huntaway_protocol::domain::{TasksGet, TasksList};
use huntaway_protocol::session::Scope;

use super::{Registry, answer};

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
}
