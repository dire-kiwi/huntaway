//! `git.*` (apps/server/src/rpc/git.ts): a task's worktree set up and torn down, its own work (`taskDiff`,
//! `mergeWork`), the Changes tab (`status`, `diff`, `show`, `stage`, `unstage`, `discard`, `apply`, `commit`, `stash`,
//! `reset`) and the Code tab (`files`, `readFile`, `symbol`); and the two `projects.*` methods that are the git area's,
//! `projects.branches` and `projects.removeMergedWorktrees` (rpc/projects.ts), registered here so that `projects.rs`
//! stays the projects area's. The services are [`crate::git_area::GitArea`]'s.

use huntaway_git::WorktreeError;
use huntaway_git::changes::ChangesError;
use huntaway_git::changes_tab::StashRequest;
use huntaway_protocol::errors::{ConflictReason, RpcError};
use huntaway_protocol::rpc::Method;
use huntaway_protocol::rpc::git::{
    self, ApplyPayload, CommitPayload, CommitSuccess, DiffPayload, DiscardPayload, FilesPayload,
    MergeWork2Payload, ReadFilePayload, ResetPayload, SetupWorktreePayload, ShowPayload,
    StagePayload, StashPayload, StashSuccess, StatusPayload, SymbolPayload, TaskDiffPayload,
    TeardownWorktreePayload, UnstagePayload,
};
use huntaway_protocol::rpc::projects::{self, BranchesPayload, RemoveMergedWorktreesPayload};
use serde::Serialize;

use super::{Call, Registry, Reply, answer, die, fail, success};

fn task_not_found(id: &str) -> Reply {
    fail(RpcError::not_found("task", id))
}

/// The Changes and Code tabs' answers: git's refusal the old 409, a wrong request the old 400.
fn changes<A: Serialize>(r: Result<A, ChangesError>) -> Reply {
    match r {
        Ok(a) => success(a),
        Err(e) => fail(e.to_rpc()),
    }
}

/// The task as the wire has it, after a worktree's setup or teardown.
fn task_of(call: &Call, id: &str) -> Reply {
    answer(call.server.board.tasks_get(id))
}

fn busy() -> Reply {
    fail(RpcError::Conflict {
        reason: ConflictReason::AgentRunning,
        detail: WorktreeError::AgentInWorktree.to_string(),
    })
}

pub fn register(r: &mut Registry) {
    // A setup that fails was the old 400.
    r.unary(
        git::SetupWorktree::TAG,
        git::SetupWorktree::SCOPE,
        |call, p: SetupWorktreePayload| async move {
            match call.server.git().worktrees.setup(&p.id, true).await {
                Ok(t) => task_of(&call, &t.id),
                Err(WorktreeError::TaskNotFound(e)) => task_not_found(&e.id),
                Err(WorktreeError::AgentInWorktree) => busy(),
                Err(WorktreeError::Failed(e)) => fail(RpcError::invalid("worktree", e.reason)),
            }
        },
    );
    // A teardown refused or failed was the old 409, with its reason.
    r.unary(
        git::TeardownWorktree::TAG,
        git::TeardownWorktree::SCOPE,
        |call, p: TeardownWorktreePayload| async move {
            let done = call
                .server
                .git()
                .worktrees
                .teardown(
                    &p.id,
                    true,
                    p.force.unwrap_or(false),
                    p.delete_branch.unwrap_or(false),
                )
                .await;
            match done {
                Ok(t) => task_of(&call, &t.id),
                Err(WorktreeError::TaskNotFound(e)) => task_not_found(&e.id),
                Err(WorktreeError::AgentInWorktree) => busy(),
                Err(WorktreeError::Failed(e)) => fail(RpcError::Conflict {
                    reason: ConflictReason::WorktreeKept,
                    detail: e.reason,
                }),
            }
        },
    );
    r.unary(
        git::TaskDiff::TAG,
        git::TaskDiff::SCOPE,
        |call, p: TaskDiffPayload| async move {
            match call.server.git().base.diff(&p.id).await {
                Ok(Ok(d)) => success(d),
                // Git failing to read it is a defect, as in the TypeScript.
                Ok(Err(defect)) => die(defect),
                Err(e) => task_not_found(&e.id),
            }
        },
    );
    r.unary(
        git::MergeWork2::TAG,
        git::MergeWork2::SCOPE,
        |call, p: MergeWork2Payload| async move {
            let area = call.server.git();
            match area.base.reads.task(&p.id) {
                Some(t) => success(area.base.merge_work(&t).await),
                None => task_not_found(&p.id),
            }
        },
    );
    r.unary(
        git::Status::TAG,
        git::Status::SCOPE,
        |call, p: StatusPayload| async move { changes(call.server.git().changes.status(&p.id).await) },
    );
    r.unary(
        git::Diff::TAG,
        git::Diff::SCOPE,
        |call, p: DiffPayload| async move {
            changes(
                call.server
                    .git()
                    .changes
                    .diff(
                        &p.id,
                        &p.path,
                        p.staged.unwrap_or(false),
                        p.untracked.unwrap_or(false),
                    )
                    .await,
            )
        },
    );
    r.unary(
        git::Show::TAG,
        git::Show::SCOPE,
        |call, p: ShowPayload| async move {
            changes(
                call.server
                    .git()
                    .changes
                    .show(&p.id, &p.rev, p.stash.unwrap_or(false))
                    .await,
            )
        },
    );
    r.unary(
        git::Files::TAG,
        git::Files::SCOPE,
        |call, p: FilesPayload| async move {
            changes(
                call.server
                    .git()
                    .files
                    .files(
                        &p.id,
                        p.ignored.unwrap_or(false),
                        p.open.as_deref().unwrap_or(&[]),
                    )
                    .await,
            )
        },
    );
    r.unary(
        git::ReadFile::TAG,
        git::ReadFile::SCOPE,
        |call, p: ReadFilePayload| async move {
            changes(call.server.git().files.read(&p.id, &p.path).await)
        },
    );
    r.unary(
        git::Symbol::TAG,
        git::Symbol::SCOPE,
        |call, p: SymbolPayload| async move {
            changes(
                call.server
                    .git()
                    .files
                    .symbol(&p.id, &p.name, p.path.as_deref())
                    .await,
            )
        },
    );
    r.unary(
        git::Stage::TAG,
        git::Stage::SCOPE,
        |call, p: StagePayload| async move {
            changes(call.server.git().changes.stage(&p.id, &p.paths).await)
        },
    );
    r.unary(
        git::Unstage::TAG,
        git::Unstage::SCOPE,
        |call, p: UnstagePayload| async move {
            changes(call.server.git().changes.unstage(&p.id, &p.paths).await)
        },
    );
    r.unary(
        git::Discard::TAG,
        git::Discard::SCOPE,
        |call, p: DiscardPayload| async move {
            changes(
                call.server
                    .git()
                    .changes
                    .discard(&p.id, &p.paths, p.staged.unwrap_or(false))
                    .await,
            )
        },
    );
    r.unary(
        git::Apply::TAG,
        git::Apply::SCOPE,
        |call, p: ApplyPayload| async move {
            changes(
                call.server
                    .git()
                    .changes
                    .apply(
                        &p.id,
                        &p.patch,
                        p.cached.unwrap_or(false),
                        p.reverse.unwrap_or(false),
                    )
                    .await,
            )
        },
    );
    r.unary(
        git::Commit::TAG,
        git::Commit::SCOPE,
        |call, p: CommitPayload| async move {
            changes(
                call.server
                    .git()
                    .changes
                    .commit(
                        &p.id,
                        &p.message,
                        p.amend.unwrap_or(false),
                        p.reword.unwrap_or(false),
                    )
                    .await
                    .map(|head| CommitSuccess { head }),
            )
        },
    );
    r.unary(
        git::Stash::TAG,
        git::Stash::SCOPE,
        |call, p: StashPayload| async move {
            let request = StashRequest {
                action: p.action,
                mode: p.mode,
                message: p.message,
                index: p.index,
                sha: p.sha,
            };
            changes(
                call.server
                    .git()
                    .changes
                    .stash(&p.id, &request)
                    .await
                    .map(|output| StashSuccess { output }),
            )
        },
    );
    r.unary(
        git::Reset::TAG,
        git::Reset::SCOPE,
        |call, p: ResetPayload| async move {
            changes(call.server.git().changes.reset(&p.id, &p.rev, p.mode).await)
        },
    );
    // projects.* methods that are the git area's (rpc/projects.ts).
    r.unary(
        projects::Branches::TAG,
        projects::Branches::SCOPE,
        |call, p: BranchesPayload| async move {
            let area = call.server.git();
            match area.base.reads.project(&p.id) {
                Some(project) => success(area.base.branches(&project.repo_path).await),
                None => fail(RpcError::not_found("project", p.id)),
            }
        },
    );
    r.unary(
        projects::RemoveMergedWorktrees::TAG,
        projects::RemoveMergedWorktrees::SCOPE,
        |call, p: RemoveMergedWorktreesPayload| async move {
            match call.server.git().worktrees.remove_merged(&p.id).await {
                Some(done) => success(done),
                None => fail(RpcError::not_found("project", p.id)),
            }
        },
    );
}
