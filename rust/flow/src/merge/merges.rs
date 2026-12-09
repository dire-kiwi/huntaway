//! The merge queue (apps/server/src/merge/Merges.ts; docs/plan/06-server.md, Merge; inventory 04, 2.14): the agent
//! merges, the board queues, gates and observes. Tasks moved to Ready for merge merge one at a time per lane (the
//! branch they merge into), in column order; the queue is worked out from the task rows each time
//! (`huntaway_board::tasks::lanes`, [`super::decide`]), never kept. `reconcile_lane` looks at a project's queue under
//! its `LockKey::Merges(project)` lock, so two looks can't both give a lane's slot away: what it starts registers its
//! run (the task `running`) before the lock is let go.
//!
//! A project's workflow's merge prompt and finish are the board's `WorkflowFacts` (R7.4).

use std::collections::HashSet;
use std::sync::Arc;

use huntaway_board::tasks::checks::merged;
use huntaway_board::tasks::columns::{TaskColumns, lead_id, set_branch};
use huntaway_board::tasks::repo;
use huntaway_board::tasks::sets::{lead_of, set_waits_for};
use huntaway_board::{Areas, Fail};
use huntaway_git::TaskBase;
use huntaway_platform::changes::Actor;
use huntaway_platform::keyed_lock::LockKey;
use huntaway_protocol::contracts::{StartFrom, Status, Task, TaskMergeApproval};
use huntaway_protocol::thread::NoticeLevel;
use huntaway_runs::finish::APPROVAL;
use huntaway_runs::permissions::questions::Settled;
use huntaway_runs::queue::Outgoing;
use huntaway_runs::service::Runs;
use huntaway_store::rows::{project, task as task_rows};
use huntaway_threads::threads::Threads;
use rusqlite::{Connection, params};

use super::decide::{LaneFacts, decide_lanes};
use super::gate::MergeGate;
use super::request::{MergeRequestInput, merge_request_text};
use super::sets::{merge_failed, set_merge_failed_text, set_wait_text};
use crate::writes::{FlowError, R};

/// The tasks whose latest run said they're finished (`TaskRepo.finishedLast`).
pub(crate) fn finished_last(c: &Connection, project: &str) -> rusqlite::Result<HashSet<String>> {
    let mut st = c.prepare(
        "SELECT t.id FROM tasks t WHERE t.project_id = ?1 AND t.kind = 'task'
           AND (SELECT r.finished FROM runs r WHERE r.task_id = t.id ORDER BY r.seq DESC LIMIT 1) = 1",
    )?;
    let rows = st.query_map(params![project], |r| r.get(0))?;
    rows.collect()
}

fn start_task(t: &Task) -> Option<&str> {
    match &t.start_from {
        Some(StartFrom::Task { task_id }) => Some(task_id),
        _ => None,
    }
}

/// What a task's merge reads that may change who has a lane's slot or who waits for it.
fn lane_moved(before: Option<&Task>, after: Option<&Task>) -> bool {
    let (Some(b), Some(a)) = (before, after) else {
        return true;
    };
    b.status != a.status
        || b.resolution != a.resolution
        || b.merging != a.merging
        || b.running != a.running
        || b.merge_approval != a.merge_approval
        || b.remerge != a.remerge
        || b.restack != a.restack
        || b.stack_run != a.stack_run
        || b.merges_into != a.merges_into
        || b.lead_id != a.lead_id
        || start_task(b) != start_task(a)
}

/// Whether `t` may be in a set across repositories (HE-117): a follower, or a task made as one's lead.
fn in_some_set(t: &Task) -> bool {
    lead_id(t).is_some() || set_branch(t).is_some_and(|b| !b.is_empty())
}

pub struct Merges {
    pub areas: Arc<Areas>,
    pub runs: Arc<Runs>,
    pub gate: Arc<MergeGate>,
    pub base: Arc<TaskBase>,
    pub threads: Arc<Threads>,
}

impl Merges {
    fn say(&self, task: &str, level: NoticeLevel, text: &str) {
        let _ = self.threads.notice(task, level, text, None);
    }

    /// `task` needs attention for `reason`, still merging (it holds its lane until the user sorts it out).
    async fn attention(&self, task: &str, reason: &str) {
        let _ = self
            .areas
            .tasks_change(
                task,
                |_| {
                    Some(TaskColumns {
                        status: Some(Status::NeedsAttention),
                        attention_reason: Some(Some(reason.to_owned())),
                        ..Default::default()
                    })
                },
                &Actor::Board,
            )
            .await;
    }

    /// Have the agent of `task`, whose merge needs the user's approval, summarise it; out of the queue until the user
    /// decides.
    async fn ask_approval(&self, task: &Task) {
        let pending = self
            .areas
            .tasks_change(
                &task.id,
                |t| {
                    (t.merge_approval.is_none() && t.merging && !t.running).then(|| TaskColumns {
                        merge_approval: Some(Some(TaskMergeApproval::Pending)),
                        ..Default::default()
                    })
                },
                &Actor::Board,
            )
            .await;
        let Ok(pending) = pending else { return };
        if pending.merge_approval != Some(TaskMergeApproval::Pending)
            || task.merge_approval == Some(TaskMergeApproval::Pending)
        {
            return;
        }
        self.say(
            &task.id,
            NoticeLevel::Info,
            "The merge waits for your approval: its agent summarizes what will be merged first",
        );
        if let Err(e) = self.gate.request_summary(&pending).await {
            let reason = format!("Couldn't ask for a summary of the merge: {}", e.text());
            self.say(&task.id, NoticeLevel::Error, &reason);
            self.attention(&task.id, &reason).await;
        }
    }

    /// Ask the agent of `task`, whose turn has come, to merge it (the old `request_merge`).
    async fn request_merge(&self, rows: &[Task], task: &Task) {
        let (row, project) = self
            .areas
            .db
            .read(|c| -> huntaway_store::Result<_> {
                let row = task_rows::get(c, &task.id)?;
                let project = match &task.project_id {
                    Some(p) => project::get(c, p)?,
                    None => None,
                };
                Ok((row, project))
            })
            .unwrap_or((None, None));
        let base = row
            .as_ref()
            .and_then(|r| self.base.task_base(r, project.as_ref()));
        // 6.6: the project's workflow's Ready for merge prompt, and its move to Done once the agent says it's merged.
        let facts = self.areas.workflow_facts();
        let text = merge_request_text(
            rows,
            &MergeRequestInput {
                task,
                merge_prompt: project.as_ref().and_then(|p| p.merge_prompt.as_deref()),
                base: base.as_deref(),
                workflow_instructions: facts.as_ref().and_then(|f| f.merge_instructions(task)),
                workflow_finish: facts.as_ref().and_then(|f| f.merge_finish(task)),
            },
        );
        let failed = match text {
            Err(why) => why,
            Ok(text) => match self.runs.send(&task.id, Outgoing::board(text)).await {
                Ok(_) => {
                    // 6.9: telemetry's `merge`, requested.
                    if let Some(t) = self.areas.db.telemetry() {
                        let approved = task.merge_approval == Some(TaskMergeApproval::Approved);
                        t.task_event(
                            &task.id,
                            huntaway_platform::telemetry::row(serde_json::json!({
                                "event": "merge", "outcome": "requested",
                                "attrs": {"base": task.base_branch.as_deref().unwrap_or_default(), "approved": approved},
                            })),
                        );
                    }
                    return;
                }
                Err(e) => FlowError::from(e).text(),
            },
        };
        // Stays merging, so the lane waits for the user to sort it out.
        let reason = format!("Couldn't start the merge: {failed}");
        self.say(&task.id, NoticeLevel::Error, &reason);
        self.attention(&task.id, &reason).await;
    }

    /// Starts what a project's merge queue is ready for (the old `start_next_merge`): in each lane whose slot is free,
    /// the first task queued gets its agent asked to merge; tasks whose merges need approval have their agents
    /// summarise them. Safe to call at any time; nothing on a host that runs no agents.
    pub async fn reconcile_lane(&self, project_id: Option<&str>) {
        let Some(project_id) = project_id else { return };
        if self.areas.no_agents {
            return;
        }
        if let Err(e) = self.reconcile_locked(project_id).await {
            tracing::error!(
                module = "merge",
                "project={project_id} looking at its merge queue: {e:?}"
            );
        }
    }

    async fn reconcile_locked(&self, project_id: &str) -> R<()> {
        let _held = self
            .areas
            .locks
            .lock(LockKey::Merges(project_id.to_owned()))
            .await;
        let areas = &self.areas;
        let Some(facts) = areas.db.read(|c| repo::project(c, project_id))? else {
            return Ok(());
        };
        let rows = areas.db.read(|c| repo::project_tasks(c, project_id))?;
        let Some(first) = rows.first() else {
            return Ok(());
        };
        // HE-119: the sets of the tasks waiting in Ready for merge, whichever projects their other tasks are in.
        let mut leads: Vec<String> = vec![];
        for t in &rows {
            if t.status == Status::ReadyForMerge && t.merging && in_some_set(t) {
                let l = lead_of(t).to_owned();
                if !leads.contains(&l) {
                    leads.push(l);
                }
            }
        }
        let mut sets: Vec<Task> = vec![];
        for lead in &leads {
            sets.extend(areas.db.read(|c| repo::in_set(c, lead))?);
        }
        let finished = areas
            .db
            .read(|c| finished_last(c, project_id))
            .map_err(Fail::from)?;
        let plan = decide_lanes(&LaneFacts {
            tasks: &rows,
            finished: &finished,
            archived: facts.archived,
            approval_required: self.gate.required(first)?,
            sets: &sets,
        });
        for l in &plan.leave_run {
            let left = areas
                .tasks_change(
                    &l.id,
                    |t| {
                        t.stack_run.is_some().then(|| TaskColumns {
                            stack_run: Some(None),
                            ..Default::default()
                        })
                    },
                    &Actor::Board,
                )
                .await;
            if l.said && left.is_ok() {
                self.say(
                    &l.id,
                    NoticeLevel::Info,
                    "No longer merging with its stack as one: the level below it left the merge. It merges after that one, in its turn",
                );
            }
        }
        for t in &plan.summarise {
            self.ask_approval(t).await;
        }
        for t in &plan.start {
            // As it is now: moved out of the queue meanwhile, it isn't asked.
            let Some(now) = areas.db.read(|c| repo::get(c, &t.id))? else {
                continue;
            };
            if !now.merging
                || now.running
                || now.status != Status::ReadyForMerge
                || now.merge_approval == Some(TaskMergeApproval::Pending)
            {
                continue;
            }
            self.request_merge(&rows, &now).await;
        }
        Ok(())
    }

    /// Every project's queue, as the server starts (the old `start_queued_merges`).
    pub async fn reconcile_all(&self) {
        let projects = self.areas.db.read(repo::projects).unwrap_or_default();
        for p in projects {
            self.reconcile_lane(Some(&p.id)).await;
        }
    }

    /// The reactor's merge steps for a task's change: a replaced approval settled, the approval card once its summary
    /// run has ended, and its project's queue looked at when the change may have freed or taken a slot.
    pub async fn task_changed(&self, before: Option<&Task>, after: Option<&Task>) {
        if let Some(a) = after {
            // The approval it waited for is asked again, or not at all.
            if before.is_some_and(|b| b.merge_approval == Some(TaskMergeApproval::Pending))
                && a.merge_approval != Some(TaskMergeApproval::Pending)
            {
                self.gate.settle(&a.id, Settled::Replaced);
            }
            // Its agent summarised the merge, which waits for the user's approval: the card.
            let summarised = before.is_some_and(|b| b.running)
                && !a.running
                && a.merging
                && a.merge_approval == Some(TaskMergeApproval::Pending);
            if summarised
                && a.status == Status::NeedsAttention
                && a.attention_reason.as_deref() == Some(APPROVAL)
            {
                self.gate.ask(&a.id);
            }
        }
        if !lane_moved(before, after) {
            return;
        }
        let Some(task) = after.or(before) else { return };
        let own = task.project_id.clone();
        self.reconcile_lane(own.as_deref()).await;
        if !in_some_set(task) {
            return;
        }
        self.set_changed(before, after, task).await;
        // A set's task that came, went or failed may let the rest of its set merge, or hold them: their queues look
        // again.
        let set = self
            .areas
            .db
            .read(|c| repo::in_set(c, lead_of(task)))
            .unwrap_or_default();
        let mut seen: Vec<Option<String>> = vec![];
        for t in &set {
            if t.project_id != own && !seen.contains(&t.project_id) {
                seen.push(t.project_id.clone());
                self.reconcile_lane(t.project_id.as_deref()).await;
            }
        }
    }

    /// HE-119: what a set's task's change tells its threads: why it waits to merge, or the lead that its merge failed.
    async fn set_changed(&self, before: Option<&Task>, after: Option<&Task>, task: &Task) {
        let Some(after) = after else { return };
        let set = self
            .areas
            .db
            .read(|c| repo::in_set(c, lead_of(task)))
            .unwrap_or_default();
        if set.len() < 2 {
            return;
        }
        let refs: Vec<&Task> = set.iter().collect();
        if after.status == Status::ReadyForMerge
            && after.merging
            && before.map(|b| b.status) != Some(Status::ReadyForMerge)
        {
            let waits = set_waits_for(&refs, after);
            if !waits.is_empty() {
                self.say(&after.id, NoticeLevel::Info, &set_wait_text(&waits));
            }
        }
        let Some(before) = before else { return };
        if !merge_failed(before, after) {
            return;
        }
        let merged_ones: Vec<&Task> = set
            .iter()
            .filter(|t| t.id != after.id && merged(t))
            .collect();
        if merged_ones.is_empty() {
            return;
        }
        let lead = set.iter().find(|t| t.id == lead_of(after)).unwrap_or(after);
        self.say(
            &lead.id,
            NoticeLevel::Warning,
            &set_merge_failed_text(after, &merged_ones),
        );
    }
}
