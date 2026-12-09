//! What the reactor does with `RunExited` (apps/server/src/runs/RunEnds.ts; docs/plan/07-agents.md, When a run ends;
//! inventory 01, section 9): under the task's lock, the run's outcome, the run recorded as exited, the steers it never
//! took in queued again ahead of what was queued since, and the task's column decided ([`decide_finish`]), unless a
//! later run has started, whose start and end set the task's state; then what is queued is sent before the column is
//! written (so the card stays where it is), and the column written, with a `TaskChanged` for the reactor.
//!
//! After the lock, the wait its agent was in is over ([`crate::waits::over`]), and the pull request it may have opened
//! is looked up ([`RunEnds::find_pull_request`]). The workflows' columns are the board's `WorkflowFacts` (R7.4), read
//! before the task's lock, as the reader reads on connections of its own: none without the workflows area. With no
//! reviews area ([`RunEnds::reviews`] false: tests that build none), a task its project reviews goes on to In review
//! unreviewed; the server's is the flow area's `Reviews` (R5.4).

use std::sync::Arc;

use huntaway_board::Areas;
use huntaway_board::tasks::columns::TaskColumns;
use huntaway_board::tasks::lanes::held_reason_of;
use huntaway_board::tasks::repo;
use huntaway_board::workflow_facts::{FinishDue as WorkflowDue, with_due_finish};
use huntaway_board::{Fail, now};
use huntaway_git::TaskBase;
use huntaway_git::checkpoints::{Checkpoints, StartedRun, TurnRun};
use huntaway_platform::changes::{Actor, Change, ReviewOutcome, RunExitStatus};
use huntaway_platform::keyed_lock::LockKey;
use huntaway_prompts::js;
use huntaway_prompts::texts::misc::todo_nudge;
use huntaway_protocol::contracts::{Status, Task, TaskKind, Todo};
use huntaway_protocol::thread::NoticeLevel;
use huntaway_store::rows::checkpoint::TurnStatus;
use huntaway_store::rows::task::{self as task_rows, MessageSource, Queued};
use huntaway_store::rows::{agent_config, profile, project, run as run_rows};
use huntaway_threads::readers::ThreadReaders;
use huntaway_threads::threads::Threads;

use crate::finish::{
    FinishDecision, FinishFacts, decide_finish, is_ahead, nudge_notice, nudged, outcome_of,
    review_due, todo_items, todo_reason,
};
use crate::hooks::{Background, TurnHooks};
use crate::queue::Outgoing;
use crate::requests::AgentRequests;
use crate::service::{Runs, RunsError, write};
use crate::sets::{
    FollowerMove, NO_CHANGES, awaits_lead, decide_followers, is_lead, lead_finished,
};
use crate::{Outcome, Run, RunKind, RunPhase};

/// The run's end as the reactor takes it (`Change::RunExited`).
#[derive(Debug, Clone)]
pub struct RunExited {
    pub run: String,
    pub task: String,
    pub exit: RunExitStatus,
    pub error_tail: String,
}

/// The first part's findings, under the lock.
struct Ended {
    run: Run,
    decision: FinishDecision,
    /// A run of the task has started since: the task's state is that run's.
    later: bool,
    queued: Option<String>,
}

/// What the project's workflows make of a run's end (`WorkflowFacts.finishDue`, `mergeFinish`).
#[derive(Default)]
struct WorkflowEnd {
    /// The column that takes the task on once its run's work is done.
    due: Option<WorkflowDue>,
    /// Its workflow moves the merging task to Done once its agent says it's merged.
    merges_to_done: bool,
}

pub struct RunEnds {
    pub areas: Arc<Areas>,
    pub runs: Arc<Runs>,
    pub threads: Arc<Threads>,
    pub readers: Arc<ThreadReaders>,
    pub requests: Arc<AgentRequests>,
    pub background: Arc<dyn Background>,
    pub turn_hooks: Arc<TurnHooks>,
    pub checkpoints: Option<Arc<Checkpoints>>,
    pub task_base: Option<Arc<TaskBase>>,
    /// The reviews area runs (`Reviews`, R5.4): a task its project reviews stays in In progress for its review. Without
    /// it, the task goes on to In review as it would with no review due, rather than wait for one that never starts.
    pub reviews: bool,
    /// The tokens a run used, counted once it has ended (R3.6): none in tests that leave it out.
    pub tokens: Option<Arc<huntaway_agents::tokens::Tokens>>,
    /// The dev servers a run leaves, looked for a while longer (R3.7): none in tests that leave them out.
    pub dev_servers: Option<Arc<crate::dev_servers::DevServers>>,
    /// 4.5: `PullRequests.findLater`, the pull request of a task with a branch and none, looked up in the background:
    /// the run's task's, and the set's tasks its end moves to In review (HE-118). None in tests that leave it out.
    pub find_pull_request: Option<FindPullRequest>,
}

/// See [`RunEnds::find_pull_request`].
pub type FindPullRequest = Arc<dyn Fn(&str) + Send + Sync>;

type R<T> = Result<T, RunsError>;

impl RunEnds {
    /// 6.6: the column of the project's workflows that takes the task on once its run ends, and whether its workflow
    /// moves it to Done once merged: none without the workflows area.
    fn workflow_end(&self, task: &str) -> WorkflowEnd {
        let Some(facts) = self.areas.workflow_facts() else {
            return WorkflowEnd::default();
        };
        let Ok(Some(t)) = self.areas.db.read(|c| repo::get(c, task)) else {
            return WorkflowEnd::default();
        };
        if t.kind != TaskKind::Task {
            return WorkflowEnd::default();
        }
        if t.merging {
            WorkflowEnd {
                due: None,
                merges_to_done: facts.merge_finish(&t).is_some(),
            }
        } else {
            WorkflowEnd {
                due: facts.finish_due(&t),
                merges_to_done: false,
            }
        }
    }

    fn notice(&self, task: &str, level: NoticeLevel, text: &str, detail: Option<&str>) {
        if let Err(e) = self.threads.notice(task, level, text, detail) {
            tracing::debug!(module = "runs", "task={task} a notice: {e}");
        }
    }

    fn find_pull_request(&self, task: &str) {
        if let Some(find) = &self.find_pull_request {
            find(task);
        }
    }

    /// Part one, under the lock: the outcome, the run ended, its steers queued again, the decision and its notices.
    fn record_end(
        &self,
        change: &RunExited,
        plan_only: bool,
        detached: bool,
        was_nudged: bool,
        workflow: &WorkflowEnd,
    ) -> R<Option<Ended>> {
        let no_agents = self.areas.no_agents;
        let reviews = self.reviews;
        self.areas.db.tx(|tx| -> R<Option<Ended>> {
            let Some(run) = run_rows::get(tx, &change.run)? else {
                return Ok(None);
            };
            let at = now();
            if !run_rows::end(tx, &run.id, &at)? {
                return Ok(None);
            }
            let Some(task) = repo::get(tx, &run.task_id)? else {
                return Ok(None);
            };
            // What the agent never took in goes with the next prompt, ahead of anything queued since.
            let steers = task_rows::take_steers(tx, &task.id, Some(&run.id))?;
            let ahead: Vec<Queued> = steers
                .iter()
                .map(|s| Queued {
                    text: s.text.clone(),
                    source: s.source,
                    automation_run_id: s.automation_run_id.clone(),
                    hops: s.hops,
                })
                .collect();
            task_rows::queue_ahead(tx, &task.id, &ahead, &at)?;
            let later = run_rows::later_than(tx, &run)?;
            let profile = profile::get(tx, &task.profile_id)?;
            let config_name = match &task.claude_config_id {
                Some(c) => agent_config::get(tx, c)?.map(|c| c.name),
                None => None,
            };
            let project_row = match (&task.kind, &task.project_id) {
                (TaskKind::Task, Some(p)) => project::get(tx, p)?,
                _ => None,
            };
            let merge_held = match (&task.kind, &task.project_id) {
                (TaskKind::Task, Some(p)) => held_reason_of(&repo::project_tasks(tx, p)?, &task),
                _ => None,
            };
            let decision = decide_finish(&FinishFacts {
                outcome: outcome_of(&run, &change.exit, &change.error_tail, detached),
                run_kind: run.kind,
                attention: run.attention.clone(),
                finished: run.finished,
                task: &task,
                limit_ahead: is_ahead(task.limit_reset_at.as_deref(), &at),
                limit_wait: profile.as_ref().is_some_and(|p| p.limit_wait),
                config_name: config_name.unwrap_or_else(|| "Its config".into()),
                merge_held,
                merges_to_done: workflow.merges_to_done,
                finish_due: workflow.due.as_ref().map(|d| crate::finish::FinishDue {
                    status: d.status,
                    asks_finish: d.asks_finish,
                }),
                plan_only,
                nudged: was_nudged,
                end_of_merge_queue: repo::end_position(
                    tx,
                    task.project_id.as_deref(),
                    Status::ReadyForMerge,
                )?,
                review_due: reviews
                    && review_due(
                        &task,
                        project_row
                            .as_ref()
                            .map(|p| (p.auto_review, p.use_workflows)),
                        no_agents,
                    ),
            });
            // Said once, by the run's own end: a later run's start doesn't unsay it.
            for n in &decision.notices {
                self.threads
                    .notice_in(tx, &task.id, n.level, &n.text, n.detail.as_deref())?;
            }
            let queued: Vec<String> = task_rows::queued(tx, &task.id)?
                .into_iter()
                .map(|q| q.text)
                .filter(|t| !js::trim(t).is_empty())
                .collect();
            let queued = queued.join("\n\n");
            Ok(Some(Ended {
                run,
                decision,
                later,
                queued: (!queued.is_empty()).then_some(queued),
            }))
        })
    }

    /// Part two, under the lock: the column, unless a run has started since.
    fn write_column(&self, run: &Run, columns: &TaskColumns) -> R<Option<(Task, Task)>> {
        self.areas.db.tx(|tx| {
            if run_rows::later_than(tx, run)? {
                return Ok(None);
            }
            let Some(before) = repo::get(tx, &run.task_id)? else {
                return Ok(None);
            };
            let after = write(tx, &before, columns.clone(), &now())?;
            Ok(Some((before, after)))
        })
    }

    /// Ask the agent to finish its todo list; one that can't be asked needs attention. `hops`: the run's.
    async fn nudge(&self, task: &str, items: &[Todo], due: Option<&WorkflowDue>, hops: i64) {
        let n = nudge_notice(items);
        self.notice(task, n.level, &n.text, n.detail.as_deref());
        let mut text = todo_nudge(&todo_items(items));
        // 6.6: `finish_work` is the run's that called it, so the run this message starts is told again how to say it's
        // done.
        if let Some(facts) = self.areas.workflow_facts()
            && let Ok(Some(row)) = self.areas.db.read(|c| repo::get(c, task))
        {
            text = with_due_finish(&*facts, &row, due, &text);
        }
        let sent = self
            .runs
            .send(
                task,
                Outgoing {
                    hops,
                    ..Outgoing::board(text)
                },
            )
            .await;
        if sent.is_ok() {
            return;
        }
        tracing::warn!(
            module = "runs",
            "task={task} asking its agent to finish its todo list failed"
        );
        let _held = self.areas.locks.lock(LockKey::Task(task.to_owned())).await;
        let done = self.areas.db.tx(|tx| -> R<Option<(Task, Task)>> {
            let Some(before) = repo::get(tx, task)? else {
                return Ok(None);
            };
            if before.status != Status::InProgress || before.running {
                return Ok(None);
            }
            let after = write(
                tx,
                &before,
                TaskColumns {
                    status: Some(Status::NeedsAttention),
                    attention_reason: Some(Some(todo_reason(items))),
                    ..Default::default()
                },
                &now(),
            )?;
            Ok(Some((before, after)))
        });
        drop(_held);
        if let Ok(Some((before, after))) = done {
            self.offer(before, after);
        }
    }

    fn offer(&self, before: Task, after: Task) {
        self.areas.changes.offer(Change::TaskChanged {
            before: Some(Box::new(before)),
            after: Some(Box::new(after)),
            cause: Actor::Board,
            notes: vec![],
        });
    }

    /// 4.3: the checkpoints of the run's turns. A turn the agent never ended (stopped, failed or killed) gets its
    /// checkpoint here, while the run still holds the thread. Then whether the run only wrote its plan (HA-198).
    async fn turn_checkpoints(&self, change: &RunExited) -> bool {
        let Some(checkpoints) = &self.checkpoints else {
            return false;
        };
        let Ok(Some(run)) = self.areas.db.read(|c| run_rows::get(c, &change.run)) else {
            return false;
        };
        if !run.is_live() {
            return false;
        }
        if run.phase == RunPhase::Running && !run.between_turns && run.kind != RunKind::Compact {
            let failed = matches!(
                outcome_of(&run, &change.exit, &change.error_tail, false),
                Outcome::Failed { .. }
            );
            checkpoints.after_turn(
                &TurnRun {
                    id: run.id.clone(),
                    task_id: run.task_id.clone(),
                    kind: run.kind.as_str().to_owned(),
                    write_no: run.write_no,
                    agent_at: run.agent_at.clone(),
                },
                if failed {
                    TurnStatus::Failed
                } else {
                    TurnStatus::Stopped
                },
            );
        }
        let Ok(Some(task)) = self
            .areas
            .db
            .read(|c| huntaway_store::rows::task::get(c, &run.task_id))
        else {
            return false;
        };
        checkpoints
            .plan_only(
                &task,
                &StartedRun {
                    id: run.id.clone(),
                    kind: run.kind.as_str().to_owned(),
                    created_at: run.created_at.clone(),
                },
            )
            .await
    }

    /// The wait the run's agent was in is over (`RunWaits.over`): the task published if it was written.
    fn wait_over(&self, run: &Run) {
        let done = self.areas.db.tx(|tx| -> Result<(), Fail> {
            let wrote = crate::waits::over(tx, &run.task_id, &run.id)
                .map_err(|e| Fail::Defect(e.to_string()))?;
            if wrote {
                let after = repo::load(tx, &run.task_id)?;
                let value =
                    serde_json::to_value(&after).map_err(|e| Fail::Defect(e.to_string()))?;
                tx.emit("task", [("task".to_owned(), value)]);
            }
            Ok(())
        });
        if let Err(e) = done {
            tracing::warn!(module = "runs", "run={} ending its wait: {e:?}", run.id);
        }
    }

    /// HE-118: the end of a set's lead's run lets go the tasks it held: what was queued for one meanwhile, still in
    /// To do, is sent as any message is.
    async fn release_followers(&self, run: &Run) {
        let granted = self
            .areas
            .db
            .read(|c| run_rows::granted(c, &run.id))
            .unwrap_or_default();
        for id in granted {
            let Ok(Some(f)) = self.areas.db.read(|c| repo::get(c, &id)) else {
                continue;
            };
            if f.status != Status::Todo || f.running {
                continue;
            }
            let queued = self
                .areas
                .db
                .read(|c| task_rows::queued(c, &f.id))
                .unwrap_or_default();
            if queued.is_empty() {
                continue;
            }
            // Only blank rows (a Start held for it): a Start again, not the board's own (which skips the dependencies'
            // wait), which takes the blank rows with it.
            let sent = if queued.iter().all(|q| js::trim(&q.text).is_empty()) {
                self.runs
                    .send(&f.id, Outgoing::new("", MessageSource::Board))
                    .await
            } else {
                self.runs.send_queued(&f.id).await
            };
            if let Err(e) = sent {
                tracing::warn!(
                    module = "runs",
                    "task={}: sending what was queued while its lead worked failed: {e:?}",
                    f.id
                );
                let text = format!("Couldn't send the queued message: {}", e.first_line());
                self.notice(&f.id, NoticeLevel::Error, &text, None);
            }
        }
    }

    /// HE-118: a set's lead's run that ended with its work finished moves each of the set's tasks waiting for it: with
    /// work to In review, else closed as not done; the lead's thread says what it did.
    async fn settle_followers(&self, lead_id: &str, decision: &FinishDecision) {
        if !lead_finished(decision) {
            return;
        }
        let Some(base) = &self.task_base else { return };
        let Ok(Some(lead)) = self.areas.db.read(|c| repo::get(c, lead_id)) else {
            return;
        };
        if !is_lead(&lead) {
            return;
        }
        let set = self
            .areas
            .db
            .read(|c| repo::in_set(c, &lead.id))
            .unwrap_or_default();
        let waiting: Vec<Task> = set.into_iter().skip(1).filter(awaits_lead).collect();
        let mut facts = vec![];
        for t in &waiting {
            let work = match self.areas.db.read(|c| task_rows::get(c, &t.id)) {
                Ok(Some(row)) => base.has_work_to_merge(&row).await,
                _ => true,
            };
            facts.push((t, work));
        }
        for m in decide_followers(decision, &facts) {
            let (id, review) = match &m {
                FollowerMove::Review(id) => (id.clone(), true),
                FollowerMove::Close(id) => (id.clone(), false),
            };
            let key = waiting
                .iter()
                .find(|t| t.id == id)
                .map(|t| t.key.clone())
                .unwrap_or_else(|| id.clone());
            let after = self
                .areas
                .tasks_change(
                    &id,
                    |t| {
                        if !awaits_lead(t) {
                            None
                        } else if review {
                            Some(TaskColumns {
                                status: Some(Status::InReview),
                                ..Default::default()
                            })
                        } else {
                            Some(TaskColumns {
                                status: Some(Status::Done),
                                resolution: Some(Some(
                                    huntaway_protocol::contracts::Resolution::NotDone,
                                )),
                                ..Default::default()
                            })
                        }
                    },
                    &Actor::Board,
                )
                .await;
            let after = match after {
                Ok(a) => a,
                Err(Fail::Error(_)) => continue,
                Err(e) => {
                    tracing::warn!(module = "runs", "task={id} moving a follower: {e:?}");
                    continue;
                }
            };
            if after.status == Status::Todo {
                continue;
            }
            if review {
                self.notice(
                    &lead.id,
                    NoticeLevel::Info,
                    &format!("Moved {key} to In review: it has changes in its repository, reviewed and merged as its own task"),
                    None,
                );
                self.find_pull_request(&id);
            } else {
                self.notice(
                    &lead.id,
                    NoticeLevel::Info,
                    &format!("Closed {key} as not done: {NO_CHANGES}"),
                    None,
                );
                self.notice(
                    &id,
                    NoticeLevel::Info,
                    &format!(
                        "Closed as not done when {}'s run ended: {NO_CHANGES}",
                        lead.key
                    ),
                    None,
                );
            }
        }
    }

    /// The end of a run (its exit, or its launch given up on). Idempotent: a run already ended is left alone.
    pub async fn ended(&self, change: &RunExited) {
        // 6.2: what a stopped or failed run had written of its documents, kept as its turn's.
        self.turn_hooks.turn_ended(&change.task, None).await;
        let plan_only = self.turn_checkpoints(change).await;
        // HA-409: the board ended it at its turn's end, leaving its dev servers running.
        let detached = !self.background.detached(&change.run).is_empty();
        let was_nudged = nudged(
            self.readers
                .last_user_message(&change.task)
                .ok()
                .flatten()
                .as_ref()
                .map(|m| (m.text.as_str(), m.auto == Some(true))),
        );
        // 6.6: what the project's workflows make of the run's end, read before the task's lock (not in its transaction).
        let workflow = self.workflow_end(&change.task);
        let first = {
            let _held = self
                .areas
                .locks
                .lock(LockKey::Task(change.task.clone()))
                .await;
            self.record_end(change, plan_only, detached, was_nudged, &workflow)
        };
        let first = match first {
            Ok(Some(f)) => f,
            Ok(None) => return,
            Err(e) => {
                tracing::error!(
                    module = "runs",
                    "run={} recording its end failed: {e:?}",
                    change.run
                );
                return;
            }
        };
        let Ended {
            run,
            decision,
            later,
            queued,
        } = first;
        // What the run had going goes with it: its wait is over, its tokens are counted, its servers looked for a while
        // longer, its prompts expire, the reply being written ends.
        self.wait_over(&run);
        if let Some(t) = &self.tokens {
            t.run_ended(&run.task_id);
        }
        self.background.run_ended(&run);
        if let Some(d) = &self.dev_servers {
            d.notify_run_ended(&run.task_id);
        }
        self.requests.ended(&run, !later).await;
        self.threads.end_preview(&run.task_id);
        // 4.6: a review or summary thread's run only stops running here; its outcome is the review's.
        if run.kind == RunKind::Review {
            let outcome = match outcome_of(&run, &change.exit, &change.error_tail, false) {
                Outcome::Ok => ReviewOutcome::Ok,
                Outcome::Cancelled => ReviewOutcome::Cancelled,
                Outcome::Failed { reason } => ReviewOutcome::Failed { reason },
            };
            self.areas.changes.offer(Change::ReviewFinished {
                thread: run.task_id.clone(),
                run: run.id.clone(),
                outcome,
                attention: run.attention.clone(),
            });
        }
        // HE-118: a lead's run lets the set's tasks it held go.
        self.release_followers(&run).await;
        if later {
            return;
        }
        // 4.5: the pull request its agent may have opened.
        self.find_pull_request(&run.task_id);
        // The queued message carries on the conversation, so the task stays where it is.
        if let Some(q) = &queued
            && decision.send_queued
        {
            match self.runs.send_queued(&run.task_id).await {
                Ok(sent) if sent.running || sent.waiting => return,
                Ok(_) => {}
                Err(e) => {
                    if !self.runs.is_running(&run.task_id) {
                        let text = format!("Couldn't send the queued message: {}", e.first_line());
                        self.notice(&run.task_id, NoticeLevel::Error, &text, Some(q));
                    }
                }
            }
        }
        let done = {
            let _held = self
                .areas
                .locks
                .lock(LockKey::Task(run.task_id.clone()))
                .await;
            self.write_column(&run, &decision.columns)
        };
        let Ok(Some((before, after))) = done else {
            return;
        };
        self.offer(before, after);
        if let Some(items) = &decision.nudge {
            self.nudge(&run.task_id, items, workflow.due.as_ref(), run.hops)
                .await;
        }
        // 4.6: the task stays in In progress while it's reviewed (HE-66); the reactor starts the review.
        if decision.review {
            self.areas.changes.offer(Change::ReviewDue {
                task: run.task_id.clone(),
            });
        }
        // 6.6: the workflow column that held the task goes on from there, or its workflow moves the merged task.
        if (decision.work_done && workflow.due.is_some()) || decision.merge_finished {
            let due = workflow.due.filter(|_| decision.work_done);
            self.areas.changes.offer(Change::WorkflowWorkDone {
                task: run.task_id.clone(),
                due: due.map(|d| huntaway_platform::changes::WorkflowDue {
                    workflow_id: d.workflow_id,
                    node: d.node,
                    run_id: d.run_id,
                }),
                merge_finished: decision.merge_finished,
            });
        }
        // HE-118: after the lead's own move, the set's tasks it worked in follow it.
        self.settle_followers(&run.task_id, &decision).await;
    }
}
