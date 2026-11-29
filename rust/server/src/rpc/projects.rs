//! `projects.*` (apps/server/src/rpc/projects.ts): `projects.list` from the board's reads; `projects.get` looks at the
//! folder again first (`Projects.refreshGit`), as the setup page asks while it isn't ready; the writes are
//! `huntaway-board`'s (`projects` module). What needs agents, prompts or worktrees answers `Unavailable` with what
//! "<method> on the Rust host", which wire-diff.mjs reports as not served yet.

use huntaway_protocol::domain::ProjectsList;
use huntaway_protocol::errors::RpcError;
use huntaway_protocol::rpc::Method;
use huntaway_protocol::rpc::projects::{
    self, BranchesPayload, CreatePayload, DeletePayload, GetPayload, RemoveMergedWorktreesPayload,
    SetupThreadPayload, SystemPromptPayload, UpdatePayload,
};

use super::{Registry, Reply, answer, fail};
use crate::board::Fail;

/// The board crate's failure as the server's.
fn board<A>(r: Result<A, huntaway_board::Fail>) -> Result<A, Fail> {
    r.map_err(|e| match e {
        huntaway_board::Fail::Error(e) => Fail::Error(e),
        huntaway_board::Fail::Defect(d) => Fail::Defect(d),
    })
}

/// A method this host doesn't serve yet: `Unavailable`, as wire-diff.mjs recognises it.
fn unavailable(method: &str, reason: &str) -> Reply {
    fail(RpcError::Unavailable {
        what: format!("{method} on the Rust host"),
        reason: reason.into(),
    })
}

pub fn register(r: &mut Registry) {
    r.unary(
        projects::List::TAG,
        projects::List::SCOPE,
        |call, p: ProjectsList| async move { answer(call.server.board.projects_list(&p)) },
    );
    r.unary(
        projects::Get::TAG,
        projects::Get::SCOPE,
        |call, p: GetPayload| async move {
            answer(board(call.server.areas.projects_refresh_git(&p.id).await))
        },
    );
    r.unary(
        projects::Create::TAG,
        projects::Create::SCOPE,
        |call, p: CreatePayload| async move {
            answer(board(call.server.areas.projects_create(&p.project).await))
        },
    );
    r.unary(
        projects::Update::TAG,
        projects::Update::SCOPE,
        |call, p: UpdatePayload| async move {
            answer(board(
                call.server.areas.projects_update(&p.id, &p.patch).await,
            ))
        },
    );
    r.unary(
        projects::Delete::TAG,
        projects::Delete::SCOPE,
        |call, p: DeletePayload| async move {
            answer(board(call.server.areas.projects_delete(&p.id).await))
        },
    );
    r.unary(
        projects::SystemPrompt::TAG,
        projects::SystemPrompt::SCOPE,
        |_call, _p: SystemPromptPayload| async move {
            unavailable(
                "projects.systemPrompt",
                "the prompts come with huntaway-prompts (R3)",
            )
        },
    );
    r.unary(
        projects::Branches::TAG,
        projects::Branches::SCOPE,
        |call, p: BranchesPayload| async move {
            answer(board(call.server.areas.projects_branches(&p.id).await))
        },
    );
    r.unary(
        projects::RemoveMergedWorktrees::TAG,
        projects::RemoveMergedWorktrees::SCOPE,
        |_call, _p: RemoveMergedWorktreesPayload| async move {
            unavailable(
                "projects.removeMergedWorktrees",
                "worktrees come with huntaway-git (R5)",
            )
        },
    );
    r.unary(
        projects::SetupThread::TAG,
        projects::SetupThread::SCOPE,
        |_call, _p: SetupThreadPayload| async move {
            unavailable(
                "projects.setupThread",
                "a setup thread runs an agent, which comes with runs (R3)",
            )
        },
    );
}
