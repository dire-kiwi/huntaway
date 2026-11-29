//! `projects.*` (apps/server/src/rpc/projects.ts): `projects.list` from the board's reads; `projects.get` looks at the
//! folder again first (`Projects.refreshGit`), as the setup page asks while it isn't ready; the writes are
//! `huntaway-board`'s (`projects` module); `projects.systemPrompt` is huntaway-agents' `Prompts::preview`. What needs
//! agents or worktrees answers `Unavailable` with what
//! "<method> on the Rust host", which wire-diff.mjs reports as not served yet.

use huntaway_protocol::domain::ProjectsList;
use huntaway_protocol::errors::RpcError;
use huntaway_protocol::rpc::Method;
use huntaway_protocol::rpc::projects::{
    self, CreatePayload, DeletePayload, GetPayload, SetupThreadPayload, SystemPromptPayload,
    UpdatePayload,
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
                call.server.git().relocation.update(&p.id, &p.patch).await,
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
        |call, p: SystemPromptPayload| async move {
            // `Prompts.preview`: the project as `projects.get` reads it (its folder looked at again), and the
            // prompts gathered as a run's are, whether or not this host runs agents.
            let project = match board(call.server.areas.projects_refresh_git(&p.id).await) {
                Ok(project) => project,
                Err(e) => return answer::<()>(Err(e)),
            };
            let s = &call.server;
            let git = s.git();
            let prompts = huntaway_agents::prompts::Prompts::new(
                s.db.clone(),
                s.config.data_dir.clone(),
                s.config.home.clone(),
                Some(git.base.clone()),
            );
            prompts.set_agent_tools(s.agent_tools.clone());
            prompts.set_areas(s.areas.clone());
            let current = git.base.git.current_branch(&project.repo_path).await;
            answer(
                prompts
                    .preview(&project, &p.options, current)
                    .await
                    .map_err(|e| Fail::Defect(e.to_string())),
            )
        },
    );
    // projects.branches and projects.removeMergedWorktrees are served by the git area (rpc/git.rs).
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
