//! Summaries of a task's changes (apps/server/src/review/Summaries.ts; inventory 04, 2.13). Once a task's review
//! passes, each of the project's summarizers (else its profile's, else one with the task's config) reads the work and
//! writes a summary of what changed for the user to read before merging it. It works read-only in the task's worktree,
//! in a thread of its own: a `review` thread of type `summary` under the task, run like a reviewer but not one of its
//! reviewers. Its last message is the summary, kept in the task's `summaries` with the commit it describes. A summary
//! in progress is stopped when the task's agent starts working again.

use std::collections::HashMap;
use std::sync::Arc;

use huntaway_agents::context_meter::ContextMeter;
use huntaway_board::tasks::columns::TaskColumns;
use huntaway_board::tasks::repo as tasks;
use huntaway_board::{Areas, new_id, now};
use huntaway_git::TaskBase;
use huntaway_platform::keyed_lock::LockKey;
use huntaway_prompts::js;
use huntaway_prompts::texts::review::{SummaryFacts, summary as summary_prompt};
use huntaway_protocol::contracts::{
    ChangeSummary, ReviewState, Status, SummaryState, Task, TaskKind, WorktreeState,
};
use huntaway_protocol::thread::NoticeLevel;
use huntaway_runs::Outcome;
use huntaway_runs::launch::LaunchFacts;
use huntaway_runs::queue::Outgoing;
use huntaway_runs::service::Runs;
use huntaway_store::rows::json::{Agent, Reviewer};
use huntaway_store::rows::project::ProjectRow;
use huntaway_store::rows::{agent_config, profile, project, run as run_rows, task as task_rows};
use huntaway_threads::readers::ThreadReaders;
use huntaway_threads::threads::Threads;

use super::model::{
    SUMMARY, is_summary, label, non_blank, recovered_outcome, same, stop_summaries,
    summarizers_for, summary_end, variant_key,
};
use super::repo::{self, NewThread};
use super::work::{read_work, rev_parse};
use crate::writes::{FlowError, R, change_task, change_task_with, get, write_task};

/// What a summary's start needs to know of one summarizer.
struct Plan {
    spec: Reviewer,
    /// Its agent is Codex, which is asked for skills differently.
    codex: bool,
    config_id: Option<String>,
    model: Option<String>,
    effort: Option<String>,
    /// What tells its thread from the others' with the same agent (`variant_key`).
    variant: String,
    label: String,
}

fn skip<T>(manual: bool, why: &str) -> R<Option<T>> {
    if manual {
        Err(FlowError::conflict(format!("Can't summarise: {why}")))
    } else {
        Ok(None)
    }
}

/// The summaries' threads, in order, to tell whether summarizers were taken out or reordered.
fn thread_ids(all: &[ChangeSummary]) -> String {
    all.iter()
        .map(|s| s.thread_id.as_str())
        .collect::<Vec<_>>()
        .join(" ")
}

/// The first ten characters of a commit.
pub fn short(head: &str) -> String {
    head.chars().take(10).collect()
}

/// A thread added under a task, its row written and published.
pub(crate) fn add_thread(areas: &Areas, row: &NewThread) -> R<Task> {
    let id = new_id();
    areas.db.tx(|tx| -> R<Task> {
        repo::insert_thread(tx, &id, row, &now())?;
        let thread = tasks::load(tx, &id)?;
        if let Ok(v) = serde_json::to_value(&thread) {
            tx.emit("task", [("task".to_owned(), v)]);
        }
        Ok(thread)
    })
}

/// A task in a project, with its row and its project's: None for one in none (or a thread).
pub(crate) fn in_project(areas: &Areas, task: &Task) -> R<Option<ProjectRow>> {
    match (&task.project_id, task.kind) {
        (Some(p), TaskKind::Task) => Ok(areas.db.read(|c| project::get(c, p))?),
        _ => Ok(None),
    }
}

/// `ContextMeter.clear`: the thread starts a new conversation.
pub(super) fn clear_meter(meter: Option<&Arc<ContextMeter>>, thread: &str) {
    if let Some(m) = meter
        && let Err(e) = m.clear(thread)
    {
        tracing::error!(
            module = "reviews",
            "task={thread} clearing its context: {e:?}"
        );
    }
}

pub struct Summaries {
    pub areas: Arc<Areas>,
    pub runs: Arc<Runs>,
    pub facts: Arc<LaunchFacts>,
    pub base: Arc<TaskBase>,
    pub threads: Arc<Threads>,
    pub readers: Arc<ThreadReaders>,
    /// Cleared with a thread's conversation, whose context it shows. None in tests that leave it out.
    pub meter: Option<Arc<ContextMeter>>,
}

impl Summaries {
    fn notice(&self, id: &str, level: NoticeLevel, text: &str, detail: Option<&str>) {
        let _ = self.threads.notice(id, level, text, detail);
    }

    fn set_summaries(
        &self,
        id: &str,
        summaries: Vec<ChangeSummary>,
    ) -> impl Future<Output = R<Option<Task>>> {
        write_task(
            &self.areas,
            id,
            TaskColumns {
                summaries: Some(summaries),
                ..Default::default()
            },
        )
    }

    /// Summarise a task's changes. `manual` (the user asked) summarises whatever its review and column, and even a
    /// commit already summarised, and says why when it can't. The task, or None when there was nothing to do.
    pub async fn start(&self, id: &str, manual: bool) -> R<Option<Task>> {
        let _held = self.areas.locks.lock(LockKey::Summary(id.to_owned())).await;
        self.start_locked(id, manual).await
    }

    async fn start_locked(&self, id: &str, manual: bool) -> R<Option<Task>> {
        let areas = &self.areas;
        let task = crate::writes::load(areas, id)?;
        let Some(project) = in_project(areas, &task)? else {
            return skip(
                manual,
                "only tasks in a project have their changes summarised",
            );
        };
        // Only a review that has passed (and the task's agent hasn't gone back to work since).
        if !manual
            && (!project.auto_summary
                || project.use_workflows
                || task.review.as_ref().map(|r| r.state) != Some(ReviewState::Passed)
                || task.status != Status::InReview)
        {
            return Ok(None);
        }
        let last_run = areas.db.read(|c| repo::latest_run(c, &task.id))?;
        if self.runs.is_running(&task.id) {
            return skip(manual, "the agent is still working");
        }
        if areas.no_agents {
            return skip(manual, "this host can't run agents");
        }
        let dir = match (&task.worktree_path, task.worktree_state) {
            (Some(p), WorktreeState::Ready) => Some(p.clone()),
            _ => None,
        };
        let (Some(dir), Some(branch)) = (dir, task.branch.clone()) else {
            return skip(manual, "the task has no worktree branch to summarise");
        };
        let previous = task.summaries.clone();
        if previous.iter().any(|s| s.state == SummaryState::Running) {
            return skip(manual, "a summary is already being written");
        }
        let Some(head) = rev_parse(&self.base.git, &dir, "HEAD").await else {
            return Err(FlowError::invalid(
                "couldn't read the worktree's HEAD commit",
            ));
        };
        let Some(row) = areas.db.read(|c| task_rows::get(c, id))? else {
            return Err(FlowError::not_found(id));
        };
        // What the reviewers had as its work, too.
        let work = read_work(&self.base, &dir, &row, &project, &head).await;

        // Each summarizer writes in a thread of its own, kept while its config, model, effort, name, skills and prompt
        // stay the same.
        let task_config = self.facts.config(&task);
        let profile = areas.db.read(|c| profile::get(c, &task.profile_id))?;
        let mut plans: Vec<Plan> = vec![];
        for spec in summarizers_for(&project, profile.as_ref()) {
            // A summarizer whose config was deleted writes with the task's.
            let own = match &spec.claude_config_id {
                Some(c) => areas.db.read(|conn| agent_config::get(conn, c))?,
                None => None,
            };
            let cfg = own.or_else(|| task_config.clone());
            let config_id = cfg.as_ref().map(|c| c.id.clone());
            let model = non_blank(spec.model.as_deref());
            let effort = non_blank(spec.effort.as_deref());
            let variant = variant_key(&spec);
            // Two the same would share a thread.
            if plans.iter().any(|p| {
                same(p.config_id.as_deref(), config_id.as_deref())
                    && same(p.model.as_deref(), model.as_deref())
                    && same(p.effort.as_deref(), effort.as_deref())
                    && p.variant == variant
            }) {
                continue;
            }
            plans.push(Plan {
                codex: cfg.as_ref().is_some_and(|c| c.agent != Agent::Claude),
                label: label(
                    cfg.as_ref().map(|c| c.name.as_str()),
                    model.as_deref(),
                    effort.as_deref(),
                ),
                spec,
                config_id,
                model,
                effort,
                variant,
            });
        }
        let existing: Vec<Task> = areas
            .db
            .read(|c| tasks::review_threads(c, &task.id))?
            .into_iter()
            .filter(is_summary)
            .collect();
        let mut writing: Vec<(Plan, Task)> = vec![];
        let mut summaries: Vec<ChangeSummary> = vec![];
        for plan in plans {
            let name = plan.spec.name.as_deref().map(js::trim).unwrap_or("");
            let title = if name.is_empty() {
                format!("Summary of {}", task.key)
            } else {
                format!("Summary of {} · {name}", task.key)
            };
            let found = existing
                .iter()
                .find(|t| {
                    same(t.claude_config_id.as_deref(), plan.config_id.as_deref())
                        && same(t.model.as_deref(), plan.model.as_deref())
                        && same(t.effort.map(|e| e.as_str()), plan.effort.as_deref())
                        && t.description == plan.variant
                })
                .cloned();
            let thread = match found {
                Some(t) => t,
                None => add_thread(
                    areas,
                    &NewThread {
                        profile_id: task.profile_id.clone(),
                        project_id: project.id.clone(),
                        parent_id: task.id.clone(),
                        task_type: Some(SUMMARY.into()),
                        title: title.clone(),
                        description: plan.variant.clone(),
                        model: plan.model.clone(),
                        effort: plan.effort.clone(),
                        claude_config_id: plan.config_id.clone(),
                    },
                )?,
            };
            // Already summarised at this commit, and not asked for again.
            if !manual
                && let Some(done) = previous.iter().find(|s| {
                    s.thread_id == thread.id
                        && s.state == SummaryState::Done
                        && s.head.as_deref() == Some(head.as_str())
                })
            {
                summaries.push(done.clone());
                continue;
            }
            if thread.title != title {
                write_task(
                    areas,
                    &thread.id,
                    TaskColumns {
                        title: Some(title.clone()),
                        ..Default::default()
                    },
                )
                .await?;
            }
            if self.runs.is_running(&thread.id) {
                return Err(FlowError::conflict(format!(
                    "the summary thread's agent ({}) is busy; wait for it to finish or stop it",
                    plan.label
                )));
            }
            let last_of_thread = areas
                .db
                .read(|c| repo::latest_run(c, &thread.id))?
                .unwrap_or_default();
            let skills = plan.spec.skills.clone().unwrap_or_default();
            // The board's skills it names are on in its thread, whether or not they are for the project.
            areas
                .db
                .tx(|tx| repo::set_skills(tx, &thread.id, &skills))?;
            summaries.push(ChangeSummary {
                thread_id: thread.id.clone(),
                label: plan.label.clone(),
                name: non_blank(plan.spec.name.as_deref()),
                skills: (!skills.is_empty()).then(|| skills.clone()),
                custom_prompt: plan.spec.prompt.is_some().then_some(true),
                state: SummaryState::Running,
                head: Some(head.clone()),
                text: None,
                after_run: Some(last_of_thread),
                updated_at: now(),
            });
            writing.push((plan, thread));
        }
        if writing.is_empty() {
            // Nothing to write, but summarizers taken out or reordered since change which summaries it has.
            if thread_ids(&summaries) != thread_ids(&previous) {
                self.set_summaries(&task.id, summaries).await?;
            }
            return Ok(None);
        }
        let commit = short(&head);
        let last_message = if work.elsewhere {
            self.readers.last_assistant_text(&task.id).ok().flatten()
        } else {
            None
        };
        let mut texts = vec![];
        for (plan, thread) in &writing {
            texts.push(summary_prompt(&SummaryFacts {
                key: task.key.clone(),
                title: task.title.clone(),
                description: task.description.clone(),
                pr_url: task.pr_url.clone(),
                review: task.review.as_ref().and_then(|r| r.summary.clone()),
                branch: branch.clone(),
                base: work.base.clone(),
                commit: commit.clone(),
                elsewhere: work.elsewhere,
                own_start: work.own_start,
                last_message: last_message.clone(),
                prompt: plan.spec.prompt.clone(),
                skills: plan.spec.skills.clone().unwrap_or_default(),
                codex: plan.codex,
            }));
            // A fresh conversation for each summary; the thread keeps every one's messages.
            write_task(
                areas,
                &thread.id,
                TaskColumns {
                    session_id: Some(None),
                    ..Default::default()
                },
            )
            .await?;
            clear_meter(self.meter.as_ref(), &thread.id);
        }
        // The agent may have started again meanwhile (and found no summary to stop): recorded only if it hasn't.
        // Its runs as this transaction sees them (`Runs::is_running` reads on a connection of its own).
        let recorded = change_task(areas, &task.id, |tx, _| {
            if repo::later_run(tx, &task.id, last_run.as_deref())?
                || run_rows::has_active(tx, &task.id)?
            {
                return Ok(None);
            }
            Ok(Some(TaskColumns {
                summaries: Some(summaries.clone()),
                ..Default::default()
            }))
        })
        .await?;
        if recorded.is_none() {
            return skip(manual, "the agent is working again");
        }
        let mut sent: Vec<Result<Task, FlowError>> = vec![];
        for (i, (_, thread)) in writing.iter().enumerate() {
            self.notice(
                &thread.id,
                NoticeLevel::Info,
                &format!("Summarising commit {commit}"),
                None,
            );
            let out = Outgoing {
                review: true,
                ..Outgoing::board(texts[i].clone())
            };
            sent.push(
                self.runs
                    .send(&thread.id, out)
                    .await
                    .map_err(FlowError::from),
            );
        }
        // Those that couldn't start have failed.
        let failed: HashMap<String, String> = writing
            .iter()
            .zip(&sent)
            .filter_map(|((_, t), r)| r.as_ref().err().map(|e| (t.id.clone(), e.text())))
            .collect();
        if !failed.is_empty() {
            let at = now();
            change_task(areas, &task.id, |_, t| {
                Ok(Some(TaskColumns {
                    summaries: Some(
                        t.summaries
                            .iter()
                            .map(|s| match failed.get(&s.thread_id) {
                                Some(why) if s.state == SummaryState::Running => ChangeSummary {
                                    state: SummaryState::Failed,
                                    text: Some(format!("Couldn't start the summary: {why}")),
                                    updated_at: at.clone(),
                                    ..s.clone()
                                },
                                _ => s.clone(),
                            })
                            .collect(),
                    ),
                    ..Default::default()
                }))
            })
            .await?;
        }
        if sent.iter().all(Result::is_err)
            && let Some(Err(first)) = sent.into_iter().next()
        {
            return Err(first);
        }
        self.notice(
            &task.id,
            NoticeLevel::Info,
            &format!("Summarising the changes (commit {commit})"),
            None,
        );
        get(areas, &task.id)
    }

    /// The task's review passed: summarise its changes, if its project wants that; a failure is told in its thread.
    pub async fn review_passed(&self, id: &str) {
        if let Err(e) = self.start(id, false).await {
            let why = e.text();
            tracing::warn!(
                module = "review",
                "task={id} couldn't start a summary: {why}"
            );
            self.notice(
                id,
                NoticeLevel::Warning,
                "Couldn't summarise the changes",
                Some(&why),
            );
        }
    }

    /// A summary thread's run ended: its last message since it was asked is the summary.
    pub async fn finished(
        &self,
        thread: &Task,
        run: &str,
        outcome: &Outcome,
        attention: Option<&str>,
    ) {
        let Some(parent_id) = thread.parent_id.clone() else {
            return;
        };
        // What it said after it was asked for this summary.
        let written = match (outcome, attention) {
            (Outcome::Ok, None) => self.readers.said_since_asked(&thread.id).ok().flatten(),
            _ => None,
        };
        let ended = change_task_with(&self.areas, &parent_id, |tx, parent| {
            let Some(summary) = parent
                .summaries
                .iter()
                .find(|s| s.state == SummaryState::Running && s.thread_id == thread.id)
            else {
                return Ok(None);
            };
            // From an earlier run of the thread (one stopped late, say): this summary isn't its.
            if !repo::run_after(tx, &thread.id, run, summary.after_run.as_deref())? {
                return Ok(None);
            }
            let end = summary_end(outcome, attention, written.as_deref());
            let done = ChangeSummary {
                state: end.state,
                text: Some(end.text),
                updated_at: now(),
                ..summary.clone()
            };
            let summaries = parent
                .summaries
                .iter()
                .map(|s| {
                    if s.thread_id == thread.id {
                        done.clone()
                    } else {
                        s.clone()
                    }
                })
                .collect();
            Ok(Some((
                TaskColumns {
                    summaries: Some(summaries),
                    ..Default::default()
                },
                (done, parent.summaries.len() > 1),
            )))
        })
        .await;
        let Ok(Some((_, (done, several)))) = ended else {
            return;
        };
        // With several, the event says whose it is.
        let title = |what: &str| {
            if several {
                format!("{what} ({})", done.label)
            } else {
                what.to_owned()
            }
        };
        match done.state {
            SummaryState::Done => self.notice(
                &parent_id,
                NoticeLevel::Info,
                &title("Changes summarised"),
                None,
            ),
            SummaryState::Stopped => {}
            _ => self.notice(
                &parent_id,
                NoticeLevel::Warning,
                &title("Couldn't summarise the changes"),
                done.text.as_deref(),
            ),
        }
    }

    /// The task's agent started working again (`superseded`) or the user stopped it: stop the summaries being written.
    /// Whether any was.
    pub async fn stop(&self, id: &str, superseded: bool) -> bool {
        let why = if superseded {
            "Stopped because the agent started working on the task again."
        } else {
            "Stopped by the user."
        };
        let stopped = change_task_with(&self.areas, id, |_, task| {
            Ok(
                stop_summaries(&task.summaries, why, &now()).map(|(summaries, running)| {
                    (
                        TaskColumns {
                            summaries: Some(summaries),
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

    /// Summaries a stopped server left running whose thread has no run going: ended as their runs did (Recovery).
    pub async fn recover(&self, id: &str) -> R<()> {
        let Some(task) = get(&self.areas, id)? else {
            return Ok(());
        };
        for s in task
            .summaries
            .iter()
            .filter(|x| x.state == SummaryState::Running)
        {
            let Some(thread) = get(&self.areas, &s.thread_id)? else {
                continue;
            };
            if self.runs.is_running(&s.thread_id) {
                continue;
            }
            let latest = self.areas.db.read(|c| repo::latest_run(c, &s.thread_id))?;
            let row = match &latest {
                Some(l)
                    if self.areas.db.read(|c| {
                        repo::run_after(c, &s.thread_id, l, s.after_run.as_deref())
                    })? =>
                {
                    self.areas.db.read(|c| run_rows::get(c, l))?
                }
                _ => None,
            };
            match row {
                Some(run) => {
                    self.finished(
                        &thread,
                        &run.id,
                        &recovered_outcome(&run),
                        run.attention.as_deref(),
                    )
                    .await
                }
                None => {
                    let at = now();
                    change_task(&self.areas, id, |_, t| {
                        Ok(Some(TaskColumns {
                            summaries: Some(
                                t.summaries
                                    .iter()
                                    .map(|x| {
                                        if x.thread_id == s.thread_id && x.state == SummaryState::Running {
                                            ChangeSummary {
                                                state: SummaryState::Failed,
                                                text: Some(
                                                    "Couldn't start the summary: the server stopped first".into(),
                                                ),
                                                updated_at: at.clone(),
                                                ..x.clone()
                                            }
                                        } else {
                                            x.clone()
                                        }
                                    })
                                    .collect(),
                            ),
                            ..Default::default()
                        }))
                    })
                    .await?;
                }
            }
        }
        Ok(())
    }
}
