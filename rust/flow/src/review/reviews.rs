//! Automatic code review (apps/server/src/review/Reviews.ts; inventory 04, 2.12). When a task moves to In review
//! (usually because its agent finished), each of the project's reviewers reviews the branch in the task's worktree, in
//! a review thread of its own under the task. The task's `review` holds the latest review: each reviewer's part and
//! their combined outcome. Once every reviewer has finished, the serious issues they reported with `submit_review` go
//! back to the task's agent to fix; when it finishes, the new commit is reviewed again. After the project's
//! `review_rounds` rounds of that in a row, the task is left for the user, who can give it as many more (`extend`).
//! Only code changes are reviewed automatically: a branch with no commits of its own is skipped unless the agent
//! changed code somewhere else (`changed_elsewhere`). The task stays in In progress while it's reviewed (HE-66): its
//! agent's run ends there when a review is due (`RunEnds`, `held`), and it goes on to In review once the review passes,
//! or ends without issues to send back; with issues, its agent works on them there.
//!
//! **Decided** (as 4.6): one review start per task at a time (`LockKey::Review`), the later-run check and the recording
//! one transaction under the task's lock. Telemetry's `review` event (R7.11) is sent once the submission's transaction
//! commits.

use std::sync::Arc;

use huntaway_agents::context_meter::ContextMeter;
use huntaway_board::tasks::columns::TaskColumns;
use huntaway_board::tasks::repo as tasks;
use huntaway_board::{Areas, now};
use huntaway_git::TaskBase;
use huntaway_platform::changes::ReviewOutcome;
use huntaway_platform::keyed_lock::LockKey;
use huntaway_prompts::build::project::reviewer_instructions;
use huntaway_prompts::js;
use huntaway_prompts::texts::review::{
    REPLIES, ReviewFacts, ReviewWork, UserReplies, review as review_prompt, review_fixes,
    review_skills,
};
use huntaway_protocol::contracts::{
    Review, ReviewState, ReviewerRun, Status, Task, TaskKind, TaskType, WorktreeState,
};
use huntaway_protocol::thread::NoticeLevel;
use huntaway_runs::Outcome;
use huntaway_runs::launch::LaunchFacts;
use huntaway_runs::permissions::DONT_ASK_DENIAL;
use huntaway_runs::queue::Outgoing;
use huntaway_runs::service::Runs;
use huntaway_store::rows::json::Agent;
use huntaway_store::rows::{agent_config, profile, run as run_rows, task as task_rows};
use huntaway_threads::readers::ThreadReaders;
use huntaway_threads::threads::Threads;
use serde_json::Value;

use super::model::{
    IssuesDecision, PartEnd, Submitted, decide_extend, decide_issues, end_part, found, in_progress,
    is_reviewer, label, listed, non_blank, recovered_outcome, reviewer_end, reviewers_for, same,
    stop_review, submission, submitted,
};
use super::repo::{self, NewThread};
use super::stats::{self, Submission};
use super::summaries::{Summaries, add_thread, in_project, short};
use super::work::{read_work, rev_parse};
use crate::writes::{FlowError, R, change_task, change_task_with, get, load, write_task};

/// What `submit_review` tells the reviewer.
pub const RECORDED: &str = "Recorded. End your turn now with a short summary of the review.";

fn skip<T>(manual: bool, why: &str) -> R<Option<T>> {
    if manual {
        Err(FlowError::conflict(format!("Can't review: {why}")))
    } else {
        Ok(None)
    }
}

/// The run outcome a `ReviewFinished` carries, as the runs area has it.
pub fn outcome_of(o: &ReviewOutcome) -> Outcome {
    match o {
        ReviewOutcome::Ok => Outcome::Ok,
        ReviewOutcome::Cancelled => Outcome::Cancelled,
        ReviewOutcome::Failed { reason } => Outcome::Failed {
            reason: reason.clone(),
        },
    }
}

// ---- "did the agent change code?" (review/changesCode.ts) ----------------------------------------------------

const DENIALS: [&str; 3] = [
    "The command was declined.",
    "The user denied this action.",
    DONT_ASK_DENIAL,
];

/// A tool result's text, however it was kept.
fn content_text(v: &Value) -> String {
    match v.get("content") {
        Some(Value::String(s)) => s.clone(),
        Some(other) => other.to_string(),
        None => String::new(),
    }
}

/// Whether a tool call, given its result if it has one, changed code. An edit is all or nothing, so it only did if it
/// succeeded. A shell command may have written files before it failed or was cut short, so it did unless it was
/// denied and never ran.
pub fn changes_code(call: &Value, result: Option<&Value>) -> bool {
    let is_error = |r: &Value| r.get("is_error").and_then(Value::as_bool) == Some(true);
    match call.get("name").and_then(Value::as_str).unwrap_or("") {
        "Edit" | "MultiEdit" | "Write" | "NotebookEdit" | "ApplyPatch" => {
            result.is_some_and(|r| !is_error(r))
        }
        "Bash" => {
            let command = call
                .get("input")
                .and_then(|i| i.get("command"))
                .and_then(Value::as_str)
                .unwrap_or("");
            let denied = result.is_some_and(|r| {
                is_error(r) && {
                    let text = content_text(r);
                    DENIALS.iter().any(|d| text.contains(d))
                }
            });
            !denied && huntaway_shared::shell::command_changes_code(command)
        }
        _ => false,
    }
}

pub struct Reviews {
    pub areas: Arc<Areas>,
    pub runs: Arc<Runs>,
    pub facts: Arc<LaunchFacts>,
    pub base: Arc<TaskBase>,
    pub threads: Arc<Threads>,
    pub readers: Arc<ThreadReaders>,
    /// Cleared with a thread's conversation, whose context it shows. None in tests that leave it out.
    pub meter: Option<Arc<ContextMeter>>,
    pub summaries: Arc<Summaries>,
}

impl Reviews {
    fn notice(&self, id: &str, level: NoticeLevel, text: &str, detail: Option<&str>) {
        let _ = self.threads.notice(id, level, text, detail);
    }

    /// Whether the agent of a task whose branch has no commits of its own changed code anywhere since its last
    /// finished review: it edited files, committed, pushed, opened a pull request or wrote files from the shell.
    /// Uncommitted changes in the worktree count too, and before the first review, a pull request on the task.
    async fn changed_elsewhere(&self, task: &Task, dir: &str, previous: Option<&Review>) -> bool {
        let since = previous
            .filter(|p| matches!(p.state, ReviewState::Passed | ReviewState::Issues))
            .map(|p| p.updated_at.clone());
        let calls = self
            .readers
            .tool_calls_since(&task.id, since.as_deref())
            .unwrap_or_default();
        if calls
            .iter()
            .any(|c| changes_code(&c.call, c.result.as_ref()))
        {
            return true;
        }
        if since.is_none()
            && task
                .pr_url
                .as_deref()
                .is_some_and(|u| !js::trim(u).is_empty())
        {
            return true;
        }
        match self.base.git.run(dir, &["status", "--porcelain"]).await {
            Ok(o) => o.ok && !js::trim(&o.stdout).is_empty(),
            Err(_) => false,
        }
    }

    /// End `thread`'s part of the review in progress with `end`: the part of run `run` if given (a later round's run
    /// only), else the thread's. The review once that was the last part to finish, combined, for the caller to act on.
    async fn end_thread_part(
        &self,
        parent: &str,
        thread: &str,
        run: Option<&str>,
        end: &(dyn Fn(&ReviewerRun) -> PartEnd + Sync),
    ) -> R<Option<(Task, Review)>> {
        let ended = change_task_with(&self.areas, parent, |tx, task| {
            let Some(r) = in_progress(task.review.as_ref(), thread) else {
                return Ok(None);
            };
            let Some(part) = r.reviewers.iter().find(|p| p.thread_id == thread) else {
                return Ok(None);
            };
            if let Some(run) = run
                && !repo::run_after(tx, thread, run, part.after_run.as_deref())?
            {
                return Ok(None);
            }
            Ok(end_part(Some(&r), thread, end, &now()).map(|next| {
                (
                    TaskColumns {
                        review: Some(Some(next.clone())),
                        ..Default::default()
                    },
                    next,
                )
            }))
        })
        .await?;
        Ok(ended.filter(|(_, r)| r.state != ReviewState::Running))
    }

    /// The task's review is over: on to In review from In progress, where it was reviewed, unless it moved on, its
    /// agent is working (or waiting) again, or another review is running.
    async fn leave(&self, id: &str) {
        let _ = change_task(&self.areas, id, |tx, task| {
            if task.kind != TaskKind::Task
                || task.status != Status::InProgress
                || task.running
                || task.waiting
                || task.merging
            {
                return Ok(None);
            }
            // Its runs as this transaction sees them (`Runs::is_running` reads them on a connection of its own).
            if task.review.as_ref().map(|r| r.state) == Some(ReviewState::Running)
                || run_rows::has_active(tx, id)?
            {
                return Ok(None);
            }
            Ok(Some(TaskColumns {
                status: Some(Status::InReview),
                attention_reason: Some(None),
                ..Default::default()
            }))
        })
        .await;
    }

    /// Ask the task's agent to fix what the review found, if it waits in In progress with rounds left; else leave it
    /// for the user.
    async fn send_issues(&self, id: &str, review: &Review) -> R<()> {
        let Some(task) = get(&self.areas, id)? else {
            return Ok(());
        };
        let rounds = match &task.project_id {
            Some(p) => self
                .areas
                .db
                .read(|c| huntaway_store::rows::project::get(c, p))?
                .map(|p| p.review_rounds)
                .unwrap_or(0),
            None => 0,
        };
        let running = task.running || self.runs.is_running(id);
        match decide_issues(task.status, running, review, rounds) {
            IssuesDecision::MovedOn => {
                // The user (or the agent) has moved on; the findings are left for them.
                self.notice(
                    id,
                    NoticeLevel::Warning,
                    &found(review),
                    Some(&listed(review)),
                );
            }
            IssuesDecision::OutOfRounds { reason } => {
                self.notice(
                    id,
                    NoticeLevel::Warning,
                    &found(review),
                    Some(&listed(review)),
                );
                write_task(
                    &self.areas,
                    id,
                    TaskColumns {
                        status: Some(Status::NeedsAttention),
                        attention_reason: Some(Some(reason)),
                        ..Default::default()
                    },
                )
                .await?;
            }
            IssuesDecision::SendFixes { review } => {
                write_task(
                    &self.areas,
                    id,
                    TaskColumns {
                        review: Some(Some(review.clone())),
                        ..Default::default()
                    },
                )
                .await?;
                let sent = self
                    .runs
                    .send(
                        id,
                        Outgoing {
                            review_round: Some(review.fixes as f64),
                            ..Outgoing::board(review_fixes(
                                &review.issues,
                                review.reviewers.len() as i64,
                            ))
                        },
                    )
                    .await;
                if let Err(e) = sent {
                    let why = FlowError::from(e).text();
                    self.notice(
                        id,
                        NoticeLevel::Error,
                        "Couldn't send the review's issues to the agent",
                        Some(&why),
                    );
                    self.leave(id).await;
                }
            }
        }
        Ok(())
    }

    /// Every reviewer has finished: act on their combined review.
    async fn act(&self, task: &Task, review: &Review) -> R<()> {
        match review.state {
            ReviewState::Passed => {
                self.leave(&task.id).await;
                self.notice(
                    &task.id,
                    NoticeLevel::Info,
                    "Review passed",
                    review.summary.as_deref(),
                );
                self.summaries.review_passed(&task.id).await;
            }
            ReviewState::Issues => self.send_issues(&task.id, review).await?,
            _ => {
                self.leave(&task.id).await;
                self.notice(
                    &task.id,
                    NoticeLevel::Warning,
                    "Review didn't finish",
                    review.summary.as_deref(),
                );
            }
        }
        Ok(())
    }

    /// Review a task's work. `manual` (the user's Review now) reviews even when the project doesn't review
    /// automatically or the commit was already reviewed, and says why when it can't. The task, or None with nothing to
    /// do.
    pub async fn start(&self, id: &str, manual: bool) -> R<Option<Task>> {
        let _held = self.areas.locks.lock(LockKey::Review(id.to_owned())).await;
        self.start_locked(id, manual).await
    }

    async fn start_locked(&self, id: &str, manual: bool) -> R<Option<Task>> {
        let areas = &self.areas;
        let task = load(areas, id)?;
        let Some(project) = in_project(areas, &task)? else {
            return skip(manual, "only tasks in a project can be reviewed");
        };
        // What's read of the work below is what this run left, unless another starts meanwhile: read before the check
        // that none is running, so one that starts in between counts as later.
        let last_run = areas.db.read(|c| repo::latest_run(c, &task.id))?;
        // A task its agent moved to In review mid-run is reviewed when the run ends.
        if self.runs.is_running(&task.id) {
            return skip(
                manual,
                "the agent is still working; its changes are reviewed when it finishes",
            );
        }
        // A project that uses workflows has them review its tasks instead, as steps of theirs (HA-277).
        if !manual && (!project.auto_review || project.use_workflows) {
            return Ok(None);
        }
        if areas.no_agents {
            return skip(manual, "this host can't run agents");
        }
        let dir = match (&task.worktree_path, task.worktree_state) {
            (Some(p), WorktreeState::Ready) => Some(p.clone()),
            _ => None,
        };
        let (Some(dir), Some(branch)) = (dir, task.branch.clone()) else {
            return skip(manual, "the task has no worktree branch to review");
        };
        let previous = task.review.clone();
        if previous.as_ref().map(|r| r.state) == Some(ReviewState::Running) {
            return skip(manual, "a review is already running");
        }
        let Some(head) = rev_parse(&self.base.git, &dir, "HEAD").await else {
            return Err(FlowError::invalid(
                "couldn't read the worktree's HEAD commit",
            ));
        };
        let Some(row) = areas.db.read(|c| task_rows::get(c, id))? else {
            return Err(FlowError::not_found(id));
        };
        let work = read_work(&self.base, &dir, &row, &project, &head).await;
        // Without commits of its own, the head doesn't change when the agent fixes the issues found elsewhere, so it's
        // reviewed again after a round of fixes (review_rounds still caps those).
        let reviewed = previous.as_ref().is_some_and(|p| {
            p.head.as_deref() == Some(head.as_str())
                && (p.state == ReviewState::Passed
                    || (!work.elsewhere && p.state == ReviewState::Issues))
        });
        if reviewed && !manual {
            return Ok(None);
        }
        if work.elsewhere
            && !manual
            && !self.changed_elsewhere(&task, &dir, previous.as_ref()).await
        {
            self.notice(
                &task.id,
                NoticeLevel::Info,
                "Not reviewed: no code changes",
                Some("The branch has no commits of its own, and the agent didn't edit files, commit, push or open a pull request. Use Review now to review it anyway."),
            );
            return Ok(None);
        }

        // Each reviewer reviews in its own thread, kept from one review to the next.
        let profile = areas.db.read(|c| profile::get(c, &task.profile_id))?;
        let specs = reviewers_for(&project, profile.as_ref());
        let task_config = self.facts.config(&task);
        // Summary and workflow threads aren't reviewers'.
        let mut existing: Vec<Task> = areas
            .db
            .read(|c| tasks::review_threads(c, &task.id))?
            .into_iter()
            .filter(is_reviewer)
            .collect();
        let mut parts: Vec<ReviewerRun> = vec![];
        // What each reviewer looks for: its own instructions, else the project's.
        let mut instructions: Vec<String> = vec![];
        for spec in &specs {
            // A reviewer whose config was deleted reviews with the task's.
            let own = match &spec.claude_config_id {
                Some(c) => areas.db.read(|conn| agent_config::get(conn, c))?,
                None => None,
            };
            let cfg = own.or_else(|| task_config.clone());
            let config_id = cfg.as_ref().map(|c| c.id.clone());
            let model = non_blank(spec.model.as_deref());
            let effort = non_blank(spec.effort.as_deref());
            let lbl = label(
                cfg.as_ref().map(|c| c.name.as_str()),
                model.as_deref(),
                effort.as_deref(),
            );
            let at = existing.iter().position(|t| {
                same(t.claude_config_id.as_deref(), config_id.as_deref())
                    && same(t.model.as_deref(), model.as_deref())
                    && same(t.effort.map(|e| e.as_str()), effort.as_deref())
            });
            let thread = match at {
                Some(i) => existing.remove(i),
                None => add_thread(
                    areas,
                    &NewThread {
                        profile_id: task.profile_id.clone(),
                        project_id: project.id.clone(),
                        parent_id: task.id.clone(),
                        task_type: None,
                        title: if specs.len() > 1 {
                            format!("Review of {} ({lbl})", task.key)
                        } else {
                            format!("Review of {}", task.key)
                        },
                        description: String::new(),
                        model: model.clone(),
                        effort: effort.clone(),
                        claude_config_id: config_id.clone(),
                    },
                )?,
            };
            if self.runs.is_running(&thread.id) {
                return Err(FlowError::conflict(format!(
                    "the review thread's agent ({lbl}) is busy; wait for it to finish or stop it"
                )));
            }
            let after_run = areas
                .db
                .read(|c| repo::latest_run(c, &thread.id))?
                .unwrap_or_default();
            let skills = spec.skills.clone().unwrap_or_default();
            areas
                .db
                .tx(|tx| repo::set_skills(tx, &thread.id, &skills))?;
            let codex = cfg.as_ref().is_some_and(|c| c.agent != Agent::Claude);
            instructions.push(
                reviewer_instructions(project.review_prompt.as_deref(), spec.prompt.as_deref())
                    + &review_skills(&skills, codex),
            );
            parts.push(ReviewerRun {
                thread_id: thread.id.clone(),
                label: lbl,
                state: ReviewState::Running,
                summary: None,
                issues: vec![],
                verdict: None,
                after_run: Some(after_run),
            });
        }
        let Some(first) = parts.first() else {
            return Ok(None);
        };

        // Issues the agent was asked to fix are checked again; a review the user asked for starts a fresh round of
        // fixes.
        let fixed = match &previous {
            Some(p) if p.state == ReviewState::Issues => p.issues.clone(),
            _ => vec![],
        };
        let at = now();
        let review = Review {
            thread_id: first.thread_id.clone(),
            state: ReviewState::Running,
            head: Some(head.clone()),
            summary: None,
            issues: vec![],
            verdict: None,
            fixes: if manual {
                0
            } else {
                previous.as_ref().map(|p| p.fixes).unwrap_or(0)
            },
            extra_rounds: if manual {
                0
            } else {
                previous.as_ref().map(|p| p.extra_rounds).unwrap_or(0)
            },
            updated_at: at.clone(),
            started_at: Some(at),
            reviewers: parts.clone(),
        };
        // The agent may have started again while git was read: `supersede` found no review to stop then, so this one
        // would review work that's changing, or has changed since it was read if that run has ended too. Once this is
        // recorded, a run that starts has it to stop.
        let recorded = change_task(areas, &task.id, |tx, _| {
            if repo::later_run(tx, &task.id, last_run.as_deref())?
                || run_rows::has_active(tx, &task.id)?
            {
                return Ok(None);
            }
            Ok(Some(TaskColumns {
                review: Some(Some(review.clone())),
                ..Default::default()
            }))
        })
        .await?;
        if recorded.is_none() {
            return skip(
                manual,
                "the agent is working again; its changes are reviewed when it finishes",
            );
        }
        let commit = short(&head);
        let work_is = if work.elsewhere {
            ReviewWork::Elsewhere {
                last_message: self.readers.last_assistant_text(&task.id).ok().flatten(),
            }
        } else {
            ReviewWork::Branch {
                own_start: work.own_start,
            }
        };
        let replies = self
            .readers
            .user_replies(&task.id, Some(REPLIES))
            .map(|r| UserReplies {
                replies: r.replies,
                earlier: r.earlier as i64,
            })
            .unwrap_or_default();
        let mut started = 0;
        let mut failed: Option<FlowError> = None;
        for (i, part) in parts.iter().enumerate() {
            let text = review_prompt(&ReviewFacts {
                key: task.key.clone(),
                title: task.title.clone(),
                description: task.description.clone(),
                pr_url: task.pr_url.clone(),
                branch: branch.clone(),
                base: work.base.clone(),
                commit: commit.clone(),
                work: work_is.clone(),
                fixed: fixed.clone(),
                replies: replies.clone(),
                instructions: instructions[i].clone(),
            });
            // Each review starts from a clean slate; the thread keeps every round's messages.
            write_task(
                areas,
                &part.thread_id,
                TaskColumns {
                    session_id: Some(None),
                    ..Default::default()
                },
            )
            .await?;
            super::summaries::clear_meter(self.meter.as_ref(), &part.thread_id);
            // A reviewer of a review `supersede` has stopped doesn't start.
            let still = |me: &Self| -> R<bool> {
                Ok(in_progress(
                    get(&me.areas, &task.id)?.and_then(|t| t.review).as_ref(),
                    &part.thread_id,
                )
                .is_some())
            };
            if !still(self)? {
                return get(areas, &task.id);
            }
            self.notice(
                &part.thread_id,
                NoticeLevel::Info,
                &format!("Reviewing commit {commit}"),
                None,
            );
            let sent = self
                .runs
                .send(
                    &part.thread_id,
                    Outgoing {
                        review: true,
                        ..Outgoing::board(text)
                    },
                )
                .await;
            match sent {
                Ok(_) => {
                    started += 1;
                    // One that started as `supersede` stopped the review is stopped with it.
                    if !still(self)? {
                        let _ = self.runs.stop(&part.thread_id).await;
                    }
                }
                Err(e) => {
                    let e = FlowError::from(e);
                    let why = format!("Couldn't start the review: {}", e.text());
                    let ended = self
                        .end_thread_part(&task.id, &part.thread_id, None, &|_| PartEnd {
                            state: ReviewState::Failed,
                            summary: Some(why.clone()),
                        })
                        .await?;
                    // The others have already finished.
                    if let Some((t, r)) = ended
                        && started > 0
                    {
                        self.act(&t, &r).await?;
                    }
                    failed.get_or_insert(e);
                }
            }
        }
        if let Some(e) = failed
            && started == 0
        {
            return Err(e);
        }
        let who = if parts.len() > 1 {
            format!(" with {} reviewers", parts.len())
        } else {
            String::new()
        };
        self.notice(
            &task.id,
            NoticeLevel::Info,
            &format!("Reviewing the changes (commit {commit}){who}"),
            None,
        );
        // A task under review sits in In progress (HE-66: one moved to In review, or reviewed again from Needs
        // attention after its rounds of fixes, say), so the issues found can go back to its agent. Unless its agent has
        // started again since (stopping the review): its column is that run's.
        change_task(areas, &task.id, |tx, now_| {
            if !matches!(now_.status, Status::InReview | Status::NeedsAttention)
                || now_.merging
                || now_.review.as_ref().map(|r| r.state) != Some(ReviewState::Running)
            {
                return Ok(None);
            }
            if repo::later_run(tx, &task.id, last_run.as_deref())? {
                return Ok(None);
            }
            Ok(Some(TaskColumns {
                status: Some(Status::InProgress),
                attention_reason: Some(None),
                ..Default::default()
            }))
        })
        .await?;
        get(areas, &task.id)
    }

    /// Stop the task's review in progress, if there is one, saying `why`. Whether there was.
    async fn stop_review_of(&self, id: &str, why: &str) -> bool {
        let stopped = change_task_with(&self.areas, id, |_, task| {
            Ok(
                stop_review(task.review.as_ref(), why, &now()).map(|(review, running)| {
                    (
                        TaskColumns {
                            review: Some(Some(review)),
                            ..Default::default()
                        },
                        running,
                    )
                }),
            )
        })
        .await;
        let running = match stopped {
            Ok(Some((_, running))) => running,
            _ => vec![],
        };
        for thread in &running {
            let _ = self.runs.stop(thread).await;
        }
        !running.is_empty()
    }

    /// A review or summary thread's run ended: its part of the review (or its summary) ends; the last part acts on the
    /// review.
    pub async fn finished(
        &self,
        thread_id: &str,
        run: &str,
        outcome: &Outcome,
        attention: Option<&str>,
    ) -> R<()> {
        let Some(thread) = get(&self.areas, thread_id)? else {
            return Ok(());
        };
        let Some(parent) = thread
            .parent_id
            .clone()
            .filter(|_| thread.kind == TaskKind::Review)
        else {
            return Ok(());
        };
        // A workflow's agent step is the workflow engine's (6.6).
        match thread.task_type {
            Some(TaskType::Workflow) => return Ok(()),
            Some(TaskType::Summary) => {
                self.summaries
                    .finished(&thread, run, outcome, attention)
                    .await;
                return Ok(());
            }
            _ => {}
        }
        let ended = self
            .end_thread_part(&parent, &thread.id, Some(run), &|p| {
                reviewer_end(outcome, attention, p)
            })
            .await?;
        if let Some((t, r)) = ended {
            self.act(&t, &r).await?;
        }
        Ok(())
    }

    /// `submit_review` from a reviewer's run: its verdict, acted on when its run ends. The tool's answer.
    pub async fn submit(&self, thread: &Task, run: &str, args: &Submitted) -> R<(bool, String)> {
        if thread.kind != TaskKind::Review {
            return Err(FlowError::invalid(
                "submit_review is only for review threads",
            ));
        }
        let none = || FlowError::conflict("no review is in progress, so there's nothing to submit");
        let Some(parent) = &thread.parent_id else {
            return Err(none());
        };
        let recorded = change_task(&self.areas, parent, |tx, task| {
            let r = in_progress(task.review.as_ref(), &thread.id);
            let Some((r, part)) = r.as_ref().and_then(|r| {
                r.reviewers
                    .iter()
                    .find(|p| p.thread_id == thread.id)
                    .map(|p| (r, p))
            }) else {
                return Err(none());
            };
            // From a run of an earlier round (a call retried late, say): this round isn't its.
            if !repo::run_after(tx, &thread.id, run, part.after_run.as_deref())? {
                return Err(FlowError::conflict(
                    "the review this run was asked for has ended, so there's nothing to submit",
                ));
            }
            let s = submission(args);
            let at = now();
            let submitted_now = Submission {
                task_id: task.id.clone(),
                thread_id: thread.id.clone(),
                round: r.started_at.clone().unwrap_or_else(|| r.updated_at.clone()),
                run_id: run.to_owned(),
                verdict: s.verdict.to_owned(),
                serious: s.issues.len() as i64,
                minor: Some(s.minor.as_ref().map(|m| m.len() as i64).unwrap_or(0)),
                summary: s.summary.clone(),
                label: Some(part.label.clone()),
            };
            let effort = stats::record(tx, submitted_now.clone(), &at)?;
            // 6.9: telemetry's `review`, once the submission is kept.
            if let Some(t) = self.areas.db.telemetry().cloned() {
                let x = submitted_now;
                let row = huntaway_platform::telemetry::row(serde_json::json!({
                    "ts": at, "event": "review", "run_id": x.run_id, "status": x.verdict,
                    "effort": effort.unwrap_or_default(),
                    "attrs": {"round": x.round, "serious": x.serious, "minor": x.minor.map(serde_json::Value::from)
                        .unwrap_or_else(|| "".into()), "reviewer": x.label.unwrap_or_default(), "thread_id": x.thread_id},
                }));
                let task_id = x.task_id;
                tx.after_commit(move || t.task_event(&task_id, row));
            }
            Ok(Some(TaskColumns {
                review: Some(Some(submitted(r, &thread.id, &s, &at))),
                ..Default::default()
            }))
        })
        .await?;
        if recorded.is_none() {
            return Err(none());
        }
        Ok((true, RECORDED.to_owned()))
    }

    /// Give a task out of rounds of fixes as many again (at least one): its agent is sent the issues once more.
    pub async fn extend(&self, id: &str) -> R<Task> {
        let extended = change_task_with(&self.areas, id, |tx, task| {
            let project = match (&task.project_id, task.kind) {
                (Some(p), TaskKind::Task) => huntaway_store::rows::project::get(tx, p)?,
                _ => None,
            };
            let Some(project) = project else {
                return Err(FlowError::conflict("only tasks in a project are reviewed"));
            };
            let running = task.running || run_rows::has_active(tx, &task.id)?;
            let (review, more) =
                decide_extend(task, running, project.review_rounds).map_err(FlowError::conflict)?;
            Ok(Some((
                TaskColumns {
                    review: Some(Some(review.clone())),
                    ..Default::default()
                },
                (task.review.clone(), review, more),
            )))
        })
        .await?;
        let Some((_, (before, given, more))) = extended else {
            return Err(FlowError::not_found(id));
        };
        let sent = self
            .runs
            .send(
                id,
                Outgoing {
                    review_round: Some(given.fixes as f64),
                    ..Outgoing::board(review_fixes(&given.issues, given.reviewers.len() as i64))
                },
            )
            .await;
        match sent {
            Ok(t) => {
                let text = if more == 1 {
                    "Given another round of fixes".to_owned()
                } else {
                    format!("Given {more} more rounds of fixes")
                };
                self.notice(id, NoticeLevel::Info, &text, None);
                Ok(t)
            }
            Err(e) => {
                // Unless something changed it meanwhile, it's as it was, so it can be tried again.
                let _ = change_task(&self.areas, id, |_, task| {
                    Ok(task
                        .review
                        .as_ref()
                        .filter(|r| {
                            r.fixes == given.fixes
                                && r.extra_rounds == given.extra_rounds
                                && r.updated_at == given.updated_at
                        })
                        .map(|_| TaskColumns {
                            review: Some(before.clone()),
                            ..Default::default()
                        }))
                })
                .await;
                Err(e.into())
            }
        }
    }

    /// Startup: reviews and summaries a stopped server left running whose threads have no run going end as their runs
    /// did.
    pub async fn reconcile_all(&self) {
        let ids = self.areas.db.read(repo::unsettled).unwrap_or_default();
        for id in ids {
            if let Err(e) = self.reconcile_one(&id).await {
                tracing::error!(
                    module = "review",
                    "task={id} settling a review the server stopped during: {e:?}"
                );
            }
        }
    }

    async fn reconcile_one(&self, id: &str) -> R<()> {
        let review = get(&self.areas, id)?.and_then(|t| t.review);
        if let Some(review) = review.filter(|r| r.state == ReviewState::Running) {
            for part in review
                .reviewers
                .iter()
                .filter(|p| p.state == ReviewState::Running)
            {
                if self.runs.is_running(&part.thread_id) {
                    continue;
                }
                let latest = self
                    .areas
                    .db
                    .read(|c| repo::latest_run(c, &part.thread_id))?;
                let row = match &latest {
                    Some(l)
                        if self.areas.db.read(|c| {
                            repo::run_after(c, &part.thread_id, l, part.after_run.as_deref())
                        })? =>
                    {
                        self.areas.db.read(|c| run_rows::get(c, l))?
                    }
                    _ => None,
                };
                match row {
                    Some(run) => {
                        self.finished(
                            &part.thread_id,
                            &run.id,
                            &recovered_outcome(&run),
                            run.attention.as_deref(),
                        )
                        .await?
                    }
                    None => {
                        let ended = self
                            .end_thread_part(id, &part.thread_id, None, &|_| PartEnd {
                                state: ReviewState::Failed,
                                summary: Some(
                                    "Couldn't start the review: the server stopped first".into(),
                                ),
                            })
                            .await?;
                        if let Some((t, r)) = ended {
                            self.act(&t, &r).await?;
                        }
                    }
                }
            }
        }
        self.summaries.recover(id).await
    }

    /// A task entered In review (or a run of it ended there): review it if a review is due. Safe to call at any time.
    pub async fn reconcile(&self, id: &str) {
        if let Err(e) = self.start(id, false).await {
            let why = e.text();
            tracing::warn!(
                module = "review",
                "task={id} couldn't start a review: {why}"
            );
            self.notice(
                id,
                NoticeLevel::Warning,
                "Couldn't start the review",
                Some(&why),
            );
        }
    }

    /// A task's agent finished, the task left in In progress for its review (`ReviewDue`): review it, or move it on to
    /// In review when there's nothing to review or the review couldn't start.
    pub async fn held(&self, id: &str) {
        self.reconcile(id).await;
        self.leave(id).await;
    }

    /// The task's agent started a prompt run: the review and summaries in progress are out of date and stop.
    pub async fn supersede(&self, id: &str) {
        self.stop_review_of(
            id,
            "Stopped because the agent started working on the task again.",
        )
        .await;
        self.summaries.stop(id, true).await;
    }

    /// The user's Stop: the task's agent, its review and its summaries. Whether any was going.
    pub async fn stop_task(&self, id: &str) -> R<bool> {
        let agent = self.runs.stop(id).await?;
        let reviewing = self.stop_review_of(id, "Stopped by the user.").await;
        if reviewing {
            self.notice(id, NoticeLevel::Warning, "Review stopped", None);
            self.leave(id).await;
        }
        let summarising = self.summaries.stop(id, false).await;
        Ok(agent || reviewing || summarising)
    }
}
