//! The facts `Tasks.update` decides a move to Ready for merge (and a new target) with (apps/server/src/merge/Merges.ts
//! `Merges.registered`, tasks/MergeFacts.ts), read from git and GitHub before the task's lock: work to merge, the pull
//! request's approval, where its branch started, whether a failed worktree's folder is there. Registered with the
//! board (`Areas::register_merge_facts`), which asks only when `needs_git_facts` says a change needs them.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use huntaway_board::tasks::facts::{GitFacts, MergeFactsReader, PrApproval};
use huntaway_git::TaskBase;
use huntaway_git::github::pull_requests::PullRequests;
use huntaway_git::paths::expand_home;
use huntaway_git::worktree::changes::start_ref;
use huntaway_protocol::contracts::{Status, Task, TaskKind, TaskPatch, WorktreeState};
use huntaway_store::rows::{project, task as task_rows};

pub struct MergeFacts {
    pub base: Arc<TaskBase>,
    pub pull_requests: Arc<PullRequests>,
}

impl MergeFacts {
    pub async fn read(&self, task: &Task, patch: &TaskPatch) -> GitFacts {
        let reads = &self.base.reads.db;
        let (row, project) = reads
            .read(|c| -> huntaway_store::Result<_> {
                let row = task_rows::get(c, &task.id)?;
                let project = match &task.project_id {
                    Some(p) => project::get(c, p)?,
                    None => None,
                };
                Ok((row, project))
            })
            .unwrap_or((None, None));
        let Some(row) = row else {
            return GitFacts::default();
        };
        let to_merge = patch.status == Some(Status::ReadyForMerge)
            && task.status != Status::ReadyForMerge
            && task.kind == TaskKind::Task;
        let git_work = to_merge && self.base.has_work_to_merge(&row).await;
        let pr_approval = if to_merge && patch.remerge != Some(true) {
            let url = match &patch.pr_url {
                Some(u) => u.clone(),
                None => task.pr_url.clone(),
            };
            self.pull_requests.approval(&row, url.as_deref()).await
        } else {
            PrApproval::NotRequired
        };
        let start_commit = match (&patch.merges_into, &task.branch, &project) {
            (Some(_), Some(_), Some(p)) => {
                let repo = expand_home(&p.repo_path, &self.base.home);
                self.base.git.commit(&repo, &start_ref(&task.id)).await
            }
            _ => None,
        };
        let worktree_folder_exists = match (&task.worktree_path, task.worktree_state) {
            (Some(p), WorktreeState::Error) => tokio::fs::try_exists(p).await.unwrap_or(false),
            _ => false,
        };
        GitFacts {
            git_work,
            worktree_folder_exists,
            start_commit,
            pr_approval,
        }
    }
}

impl MergeFactsReader for MergeFacts {
    fn read<'a>(
        &'a self,
        task: &'a Task,
        patch: &'a TaskPatch,
    ) -> Pin<Box<dyn Future<Output = GitFacts> + Send + 'a>> {
        Box::pin(MergeFacts::read(self, task, patch))
    }
}
