//! What follows from a task merging into (or landing after) another (apps/server/src/merge/MergeTargets.ts; inventory
//! 04, 2.16; huntaway's api/incoming.ts, api/stack_merge.ts and the restack's `conflicted`): the tasks whose target, or
//! the level they land after, was closed without being merged are held for the user to say where they go now
//! (`set_target`, `tasks.mergeTarget`); a whole stack merges as one run (`merge_stack`, `tasks.mergeStack`); a level the
//! board couldn't restack has its agent asked to (`ask_to_restack`, the reactor's `RestackAsk`).

use std::collections::HashMap;
use std::sync::Arc;

use huntaway_board::tasks::checks::merged;
use huntaway_board::tasks::columns::TaskColumns;
use huntaway_board::tasks::facts::PrApproval;
use huntaway_board::tasks::lanes::{held_reason, reaching, stacked_levels};
use huntaway_board::tasks::repo;
use huntaway_board::{Areas, Fail, new_id};
use huntaway_git::TaskBase;
use huntaway_git::github::pull_requests::PullRequests;
use huntaway_git::paths::expand_home;
use huntaway_git::restack::Restack;
use huntaway_git::worktree::changes::start_ref;
use huntaway_platform::changes::Actor;
use huntaway_platform::keyed_lock::LockKey;
use huntaway_protocol::contracts::{ConflictReason, Resolution, Status, Task, TaskKind, TaskPatch};
use huntaway_protocol::errors::RpcError;
use huntaway_protocol::thread::NoticeLevel;
use huntaway_runs::queue::Outgoing;
use huntaway_runs::service::Runs;
use huntaway_store::rows::{project, task as task_rows};
use huntaway_threads::threads::Threads;
use serde_json::json;

use super::targets::{
    Choice, Moved, choice_of, held_by, named, restacks, retargets, stack_to_merge,
};
use crate::writes::FlowError;

fn closed_not_merged(t: Option<&Task>) -> bool {
    t.is_some_and(|t| t.status == Status::Done && !merged(t))
}

fn conflict(reason: ConflictReason, detail: impl Into<String>) -> Fail {
    Fail::Error(RpcError::Conflict {
        reason,
        detail: detail.into(),
    })
}

fn invalid(field: &str, reason: impl Into<String>) -> Fail {
    Fail::Error(RpcError::invalid(field, reason.into()))
}

/// What a refused change said (`why`).
fn why(e: &Fail) -> String {
    FlowError::Board(e.clone()).text()
}

fn patch(v: serde_json::Value) -> Result<TaskPatch, Fail> {
    serde_json::from_value(v).map_err(|e| Fail::Defect(format!("a task patch: {e}")))
}

pub struct MergeTargets {
    pub areas: Arc<Areas>,
    pub runs: Arc<Runs>,
    pub base: Arc<TaskBase>,
    pub restack: Arc<Restack>,
    pub pull_requests: Arc<PullRequests>,
    pub threads: Arc<Threads>,
}

impl MergeTargets {
    fn say(&self, id: &str, level: NoticeLevel, text: &str, detail: Option<&str>) {
        let _ = self.threads.notice(id, level, text, detail);
    }

    fn row(&self, id: &str) -> Option<task_rows::TaskRow> {
        self.areas.db.read(|c| task_rows::get(c, id)).ok().flatten()
    }

    fn load(&self, id: &str) -> Result<Task, Fail> {
        self.areas
            .db
            .read(|c| repo::get(c, id))?
            .ok_or_else(|| Fail::Error(RpcError::not_found("task", id)))
    }

    /// Hold the open tasks in `incoming` (what merges into `key`, closed without being merged or deleted; `stacked`:
    /// the levels on it): told so, and out of the merge queue in Needs attention unless their agent runs (then at its
    /// end).
    async fn flag(&self, incoming: &[Task], key: &str, stacked: bool) {
        let reason = held_reason(Some(key), false, stacked);
        for t in incoming {
            if t.status == Status::Done || t.kind != TaskKind::Task {
                continue;
            }
            if t.running {
                self.say(&t.id, NoticeLevel::Warning, &reason, None);
                continue;
            }
            let _ = self
                .areas
                .tasks_change(
                    &t.id,
                    |now| {
                        (!now.running).then(|| TaskColumns {
                            status: Some(Status::NeedsAttention),
                            attention_reason: Some(Some(reason.clone())),
                            merging: Some(false),
                            remerge: Some(false),
                            merge_approval: Some(None),
                            ..Default::default()
                        })
                    },
                    &Actor::Board,
                )
                .await;
        }
    }

    /// The reactor's step for a task's change: closed without being merged, the tasks merging into it and the levels
    /// on it are held for the user; held, it's said in the thread; a new target or base has its branch's
    /// `gh-merge-base` follow.
    pub async fn task_changed(&self, before: Option<&Task>, after: Option<&Task>) {
        let Some(after) = after else { return };
        // Closed without being merged: those merging into it (and into its merged ones) and the levels on it are held.
        if closed_not_merged(Some(after))
            && !closed_not_merged(before)
            && let Some(p) = &after.project_id
        {
            let rows = self
                .areas
                .db
                .read(|c| repo::project_tasks(c, p))
                .unwrap_or_default();
            let incoming: Vec<Task> = reaching(&rows, &after.id).into_iter().cloned().collect();
            self.flag(&incoming, &after.key, false).await;
            let levels: Vec<Task> = stacked_levels(&rows, &after.id)
                .into_iter()
                .cloned()
                .collect();
            self.flag(&levels, &after.key, true).await;
        }
        // Held (as above, or as the task it merges into was deleted): said in its thread.
        let held = after.status == Status::NeedsAttention
            && after
                .attention_reason
                .as_deref()
                .is_some_and(|r| r.ends_with(": choose where it merges now"));
        if held
            && before.map(|b| b.attention_reason.clone()) != Some(after.attention_reason.clone())
        {
            self.say(
                &after.id,
                NoticeLevel::Warning,
                after.attention_reason.as_deref().unwrap_or(""),
                None,
            );
        }
        // Its pull request goes where it merges now (`gh pr create`'s base).
        if let Some(b) = before
            && after.branch.is_some()
            && (b.merges_into != after.merges_into || b.base_branch != after.base_branch)
            && let Some(row) = self.row(&after.id)
        {
            self.base.follow_base(&row).await;
        }
    }

    /// Writes `m` with what follows: its thread told, its branch's base followed. The task after, if it's still there.
    async fn apply(&self, m: &Moved) -> Option<Task> {
        let columns = m.columns.clone();
        let u = self
            .areas
            .tasks_change(&m.task.id, move |_| Some(columns), &Actor::User)
            .await
            .ok()?;
        if let Some(row) = self.row(&u.id) {
            self.base.follow_base(&row).await;
        }
        self.say(&u.id, NoticeLevel::Info, &m.said, None);
        Some(u)
    }

    /// Where the open tasks merging into (or stacked on) the same closed or deleted task as `id` go now, all at once:
    /// `onward`, `close`, or one of them by id, which takes its place. The tasks changed.
    pub async fn set_target(&self, id: &str, to: &str) -> Result<Vec<Task>, Fail> {
        let t = self.load(id)?;
        let Some(choice) = choice_of(to) else {
            return Err(invalid(
                "to",
                "to must be \"onward\", \"close\" or a task id",
            ));
        };
        let project = match &t.project_id {
            Some(p) => self.areas.db.read(|c| project::get(c, p))?,
            None => None,
        };
        let Some(project) = project else {
            return Err(conflict(
                ConflictReason::NothingToChoose,
                "the task isn't in a project",
            ));
        };
        let rows = self
            .areas
            .db
            .read(|c| repo::project_tasks(c, &project.id))?;
        let Some(held) = held_by(&rows, &t) else {
            return Err(conflict(
                ConflictReason::NothingToChoose,
                "the task it merges into isn't closed or deleted, so there's nothing to choose",
            ));
        };
        let gone_key = held
            .gone
            .as_ref()
            .map(|g| g.key.clone())
            .unwrap_or_else(|| {
                if held.stacked {
                    "the deleted task it was stacked on".into()
                } else {
                    "the deleted task it merged into".into()
                }
            });
        if choice == Choice::Close {
            if let Some(busy) = held.siblings.iter().find(|x| x.running) {
                return Err(conflict(
                    ConflictReason::AgentRunning,
                    format!(
                        "{}'s agent is running: stop it first, or wait for it to finish",
                        busy.key
                    ),
                ));
            }
            let resolution = held
                .gone
                .as_ref()
                .and_then(|g| g.resolution)
                .filter(|r| *r != Resolution::Done)
                .unwrap_or(Resolution::NotDone);
            let mut out = vec![];
            for x in &held.siblings {
                // As moving it to Done does (its status scripts, and the tasks merging into it in turn).
                let p = patch(json!({ "status": "done", "resolution": resolution }))?;
                match self.areas.tasks_update(&x.id, &p, &Actor::User).await {
                    Ok(u) => {
                        self.say(
                            &u.id,
                            NoticeLevel::Info,
                            &format!("Closed as {gone_key} was"),
                            None,
                        );
                        out.push(u);
                    }
                    Err(Fail::Error(RpcError::NotFound { .. })) => continue,
                    Err(e) => return Err(e),
                }
            }
            return Ok(out);
        }
        let heir = match &choice {
            Choice::Heir(want) => {
                let found = held
                    .siblings
                    .iter()
                    .find(|x| &x.id == want || &x.key == want)
                    .cloned();
                if found.is_none() {
                    return Err(invalid(
                        "to",
                        format!(
                            "task_id must be one of the open tasks that {} {gone_key}",
                            if held.stacked {
                                "are stacked on"
                            } else {
                                "merge into"
                            }
                        ),
                    ));
                }
                found
            }
            _ => None,
        };
        // Where each one's own work starts (its start ref), for those with a branch.
        let dir = expand_home(&project.repo_path, &self.base.home);
        let mut starts: HashMap<String, Option<String>> = HashMap::new();
        for x in &held.siblings {
            if x.branch.is_some() {
                starts.insert(
                    x.id.clone(),
                    self.base.git.commit(&dir, &start_ref(&x.id)).await,
                );
            }
        }
        let main = project.base_branch.clone().filter(|b| !b.is_empty());
        let moves = if held.stacked {
            let went = match &held.gone {
                None => main.clone(),
                Some(g) => self
                    .row(&g.id)
                    .and_then(|r| self.base.task_base(&r, Some(&project)))
                    .or_else(|| main.clone()),
            };
            restacks(&rows, &held, heir.as_ref(), &starts, went.as_deref())
        } else {
            retargets(&rows, &held, heir.as_ref(), &starts, main.as_deref())
        };
        let mut out = vec![];
        for m in &moves {
            if let Some(u) = self.apply(m).await {
                out.push(u);
            }
        }
        // Restacked where they go; the others follow the one taking its place once it's restacked (`Restack`'s after).
        if held.stacked {
            for u in &out {
                let first = match &heir {
                    None => true,
                    Some(h) => u.id == h.id || h.branch.is_none(),
                };
                if u.restack.is_some() && first {
                    self.restack.schedule(&u.id);
                }
            }
        }
        Ok(out)
    }

    /// Moves every open level of the stack `id` is in to Ready for merge, as one run, bottom first. The levels.
    pub async fn merge_stack(&self, id: &str) -> Result<Vec<Task>, Fail> {
        let t = self.load(id)?;
        let Some(project_id) = t.project_id.clone() else {
            return Err(invalid("id", "the task isn't in a stack"));
        };
        let refuse = |r: super::targets::StackRefused| {
            if r.invalid {
                invalid("id", r.reason)
            } else {
                conflict(ConflictReason::StackNotReady, r.reason)
            }
        };
        let rows = self
            .areas
            .db
            .read(|c| repo::project_tasks(c, &project_id))?;
        let open = stack_to_merge(&rows, &t).map_err(refuse)?;
        // What each move would refuse, before any is made: no changes to merge, a pull request not approved on GitHub.
        for x in &open {
            if x.status != Status::InReview {
                continue;
            }
            let Some(row) = self.row(&x.id) else { continue };
            if !self.base.has_work_to_merge(&row).await {
                return Err(conflict(
                    ConflictReason::StackNotReady,
                    format!(
                        "The stack can't merge yet: {} has no changes to merge (move it to Done first)",
                        named(x)
                    ),
                ));
            }
            match self.pull_requests.approval(&row, x.pr_url.as_deref()).await {
                PrApproval::Required {
                    error: Some(error), ..
                } => {
                    return Err(conflict(
                        ConflictReason::PrNotApproved,
                        format!(
                            "The stack can't merge yet: {}'s pull request isn't approved on GitHub ({error})",
                            named(x)
                        ),
                    ));
                }
                PrApproval::Required {
                    approved: false, ..
                } => {
                    return Err(conflict(
                        ConflictReason::PrNotApproved,
                        format!(
                            "The stack can't merge yet: {}'s pull request has no approving review on GitHub",
                            named(x)
                        ),
                    ));
                }
                _ => {}
            }
        }
        let run = new_id();
        {
            // Under the project's merges lock: the queue isn't looked at until every level has moved and joined the
            // run.
            let _held = self
                .areas
                .locks
                .lock(LockKey::Merges(project_id.clone()))
                .await;
            // As it stands now, after the reads of GitHub.
            let rows = self
                .areas
                .db
                .read(|c| repo::project_tasks(c, &project_id))?;
            let same = stack_to_merge(&rows, &t).is_ok_and(|again| {
                again.len() == open.len()
                    && again
                        .iter()
                        .zip(&open)
                        .all(|(a, o)| a.id == o.id && a.status == o.status)
            });
            if !same {
                return Err(conflict(
                    ConflictReason::ChangedMeanwhile,
                    "the stack changed meanwhile; try again",
                ));
            }
            let end = self
                .areas
                .db
                .read(|c| repo::end_position(c, Some(&project_id), Status::ReadyForMerge))?;
            let mut moved: Vec<&Task> = vec![];
            for (i, x) in open.iter().enumerate() {
                let join = |merging: bool| {
                    let run = run.clone();
                    move |now: &Task| {
                        (now.status == Status::ReadyForMerge && (!merging || now.merging)).then(
                            || TaskColumns {
                                stack_run: Some(Some(run)),
                                ..Default::default()
                            },
                        )
                    }
                };
                if x.status == Status::ReadyForMerge {
                    let _ = self
                        .areas
                        .tasks_change(&x.id, join(false), &Actor::User)
                        .await;
                    continue;
                }
                let p = patch(json!({ "status": "ready_for_merge", "position": end + i as f64 }))?;
                // Moved and joined to the run in one transaction: nothing reads it moved but not in the run.
                if let Err(e) = self
                    .areas
                    .tasks_update_then(&x.id, &p, &Actor::User, join(true))
                    .await
                {
                    // Those below it merge without it, as levels do; it and those above stay where they are.
                    if moved.is_empty() {
                        return Err(conflict(
                            ConflictReason::StackNotReady,
                            format!(
                                "The stack can't merge yet: {} couldn't move ({})",
                                named(x),
                                why(&e)
                            ),
                        ));
                    }
                    return Err(conflict(
                        ConflictReason::StackNotReady,
                        format!(
                            "Only {} moved to Ready for merge: {} couldn't ({})",
                            moved
                                .iter()
                                .map(|m| named(m))
                                .collect::<Vec<_>>()
                                .join(", "),
                            named(x),
                            why(&e)
                        ),
                    ));
                }
                // Bottom first, so the run is whole at each step.
                moved.push(x);
            }
        }
        for x in &open {
            self.say(
                &x.id,
                NoticeLevel::Info,
                &format!(
                    "Merging with its stack: {} levels, bottom first, with nothing else merging between them",
                    open.len()
                ),
                None,
            );
        }
        open.iter().map(|x| self.load(&x.id)).collect()
    }

    /// The board couldn't restack a level: its agent is asked to, out of the merge queue meanwhile; else it needs
    /// attention.
    pub async fn ask_to_restack(&self, task: &str, text: &str, reason: &str) {
        let Ok(t) = self.load(task) else { return };
        // Out of the merge queue meanwhile, back in it once its agent is done (`remerge`).
        if t.merging {
            let _ = self
                .areas
                .tasks_change(
                    &t.id,
                    |_| {
                        Some(TaskColumns {
                            status: Some(Status::InProgress),
                            merging: Some(false),
                            remerge: Some(true),
                            ..Default::default()
                        })
                    },
                    &Actor::Board,
                )
                .await;
        }
        let sent = self.runs.send(&t.id, Outgoing::board(text)).await;
        let Err(e) = sent else { return };
        self.say(
            &t.id,
            NoticeLevel::Error,
            "Couldn't ask the agent to restack it",
            Some(&FlowError::from(e).text()),
        );
        let now = self.load(&t.id).unwrap_or(t);
        let remerge = now.merging || now.remerge;
        let _ = self
            .areas
            .tasks_change(
                &now.id,
                |_| {
                    Some(TaskColumns {
                        status: Some(Status::NeedsAttention),
                        attention_reason: Some(Some(reason.to_owned())),
                        merging: Some(false),
                        remerge: Some(remerge),
                        ..Default::default()
                    })
                },
                &Actor::Board,
            )
            .await;
    }
}
