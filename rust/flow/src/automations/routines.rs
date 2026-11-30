//! Routines: a profile's automations, which wake its assistant (apps/server/src/automations/Routines.ts). A routine's
//! message goes to the assistant's own thread (`thread`), or by default (`fresh`) to a new thread under it
//! (`task_type` `routine`, `parent_id` the assistant, off the board), which works in the assistant's workspace with its
//! config and model. When that thread's agent stops, its last message is posted in the assistant's thread as a report,
//! unless it's `NO_REPLY` or empty. Routine threads are pruned `KEEP_THREAD_DAYS` after they finish.
//!
//! The assistant's launch prefaces its prompt with the reports it hasn't read (`unread_reports`, then `mark_read`
//! once its agent has started: huntaway-assistant's launcher, R7.5).

use huntaway_board::Fail;
use huntaway_board::tasks::columns::TaskColumns;
use huntaway_board::tasks::facts::{NewRow, NumberFamily};
use huntaway_platform::changes::{Actor, RunExitStatus};
use huntaway_protocol::contracts::{AssistantMode, RunOutcome, Status, Task, TaskKind, TaskType};
use huntaway_protocol::thread::NoticeLevel;
use huntaway_runs::queue::Outgoing;
use huntaway_runs::{Outcome, RunKind};
use huntaway_store::rows::automation as rows;
use huntaway_store::rows::task::MessageSource;
use serde_json::{Value, json};

use super::delivery::{Out, Vars, cut, render, untrusted_note};
use super::precheck::{RunStopped, failed};
use super::schedule::{DAY, iso_of, parse_time, when_text};
use super::service::{Automations, SendFail, Stored};

/// What a routine's agent says when it has nothing to report.
pub const NO_REPLY: &str = "NO_REPLY";
/// Finished routine threads older than this are deleted (their runs and reports stay).
pub const KEEP_THREAD_DAYS: i64 = 14;
/// A report in the assistant's thread is cut to this.
const MAX_REPORT_CHARS: usize = 20_000;

/// Whether a routine's last message says it has nothing to report: empty, or `NO_REPLY` (on its own, or as its last
/// line, in backticks or bold or not).
pub fn is_quiet(text: &str) -> bool {
    let Some(last) = text.split('\n').map(str::trim).rfind(|l| !l.is_empty()) else {
        return true;
    };
    let strip = |c: char| "`*_.\"' ".contains(c);
    last.trim_matches(strip) == NO_REPLY
}

/// Why a message to the assistant couldn't be sent, as a run's detail says it.
fn send_error(e: &SendFail) -> RunStopped {
    failed(e.detail.clone().unwrap_or_else(|| {
        if e.tag == "TaskNotFound" {
            "the assistant is gone".into()
        } else {
            e.tag.clone()
        }
    }))
}

/// How a routine thread's agent stopped.
#[derive(Debug, Clone, PartialEq)]
pub enum ThreadOutcome {
    Ok,
    Cancelled,
    Failed(String),
}

impl Automations {
    /// A thread of its own under the assistant for a fresh run, linked to the run: in one transaction.
    fn new_thread(&self, assistant: &Task, run: &str, title: &str) -> Result<Option<Task>, Fail> {
        let id = huntaway_board::new_id();
        let at = self.now_iso();
        let profile = self
            .db
            .read(|c| huntaway_store::rows::profile::get(c, &assistant.profile_id))?;
        let columns = TaskColumns {
            title: Some(title.to_owned()),
            description: Some(String::new()),
            status: Some(Status::Todo),
            use_worktree: Some(false),
            task_type: Some(Some(TaskType::Routine)),
            parent_id: Some(Some(assistant.id.clone())),
            work_dir: Some(assistant.work_dir.clone()),
            permission_mode: Some(assistant.permission_mode),
            title_pinned: Some(true),
            model: Some(assistant.model.clone()),
            effort: Some(assistant.effort),
            // Each is a new conversation: with the config the profile picks for its assistant, if it picks one.
            claude_config_id: Some(
                profile
                    .and_then(|p| p.assistant_config_id)
                    .or_else(|| assistant.claude_config_id.clone()),
            ),
            ..TaskColumns::default()
        };
        let made = self.db.tx(|tx| -> Result<Option<Task>, Fail> {
            huntaway_board::tasks::repo::insert(
                tx,
                &id,
                &NewRow {
                    family: NumberFamily::Assistant,
                    profile_id: assistant.profile_id.clone(),
                    project_id: None,
                    columns,
                    generate_title: false,
                },
                &at,
            )?;
            rows::set_run_task(tx, run, Some(&id))?;
            let t = huntaway_board::tasks::repo::get(tx, &id)?;
            if let Some(t) = &t
                && let Ok(v) = serde_json::to_value(t)
            {
                tx.emit("task", [("task".to_owned(), v)]);
            }
            Ok(t)
        })?;
        Ok(made)
    }

    /// A thread that never started (the host can't run agents, say) would only be in the way.
    fn drop_thread(&self, thread: &Task, run: &str) {
        let gone = self.db.tx(|tx| -> Result<bool, Fail> {
            rows::set_run_task(tx, run, None)?;
            match huntaway_board::tasks::repo::get(tx, &thread.id)? {
                Some(t) if !t.running => {
                    tx.execute("DELETE FROM tasks WHERE id = ?1", [&thread.id])?;
                    tx.emit(
                        "task_deleted",
                        [
                            ("id".to_owned(), json!(thread.id)),
                            ("project_id".to_owned(), Value::Null),
                        ],
                    );
                    Ok(true)
                }
                _ => Ok(false),
            }
        });
        if let Err(e) = gone {
            tracing::error!(
                module = "automations",
                "task={} dropping a routine thread: {e:?}",
                thread.id
            );
        }
    }

    /// Sends routine `a`'s message (for its run `run`) to its profile's assistant, `mode` deciding where: the thread
    /// it made or messaged, or why it couldn't. The run is linked to that thread before its agent starts.
    pub(crate) async fn message(
        &self,
        a: &Stored,
        run: &str,
        vars: &Vars<'_>,
        how: &str,
        text: &str,
        mode: AssistantMode,
    ) -> Result<String, RunStopped> {
        let assistant = self.host.assistant(&a.row.profile_id).map_err(failed)?;
        let (body, untrusted) = render(text, vars, Out::Text);
        let note = if untrusted {
            untrusted_note(vars, false)
        } else {
            String::new()
        };
        let body = huntaway_prompts::js::trim(&body);
        if mode == AssistantMode::Thread {
            let _ = self
                .db
                .tx(|tx| rows::set_run_task(tx, run, Some(&assistant.id)));
            let mut m = Outgoing::new(
                format!(
                    "From your routine \"{}\", {how}:\n\n{note}{body}",
                    a.row.name
                ),
                MessageSource::Routine,
            );
            m.automation_run_id = Some(run.to_owned());
            if let Err(e) = self.send(&assistant.id, m).await {
                let _ = self.db.tx(|tx| rows::set_run_task(tx, run, None));
                return Err(send_error(&e));
            }
            return Ok(assistant.id);
        }
        let when = when_text(&self.zone, vars.now);
        let thread = self
            .new_thread(&assistant, run, &format!("{} · {when}", a.row.name))
            .ok()
            .flatten()
            .ok_or_else(|| failed("the routine's thread couldn't be made"))?;
        let msg = format!(
            "This is a run of your routine \"{}\", {how} ({when}), in a thread of its own (A-{}).\n\n{note}{body}\n\nWhen you're done, reply with a short report for the user: it's posted to your main thread. If there's nothing new or worth telling them, reply with just {NO_REPLY}, and nothing is posted.",
            a.row.name, thread.number
        );
        // Nobody's there to answer its prompts.
        if let Err(e) = self
            .send(&thread.id, Outgoing::new(msg, MessageSource::Routine))
            .await
        {
            self.drop_thread(&thread, run);
            return Err(send_error(&e));
        }
        Ok(thread.id)
    }

    /// A routine thread's agent stopped: its report goes to the assistant, unless it had nothing to say, and its run
    /// records how it ended and what it cost.
    pub fn finished(
        &self,
        thread: &Task,
        outcome: &ThreadOutcome,
        attention: Option<&str>,
    ) -> Result<(), Fail> {
        let Some(assistant) = &thread.parent_id else {
            return Ok(());
        };
        let run = self.db.read(|c| rows::run_of_task(c, &thread.id))?;
        let automation = match &run {
            Some(r) => self.get_row(&r.automation_id)?,
            None => None,
        };
        let name = automation
            .as_ref()
            .map(|a| a.row.name.clone())
            .unwrap_or_else(|| {
                thread
                    .title
                    .split(" · ")
                    .next()
                    .unwrap_or(&thread.title)
                    .to_owned()
            });
        let (kind, text): (RunOutcome, Option<String>) = match outcome {
            ThreadOutcome::Cancelled => (RunOutcome::Stopped, None),
            ThreadOutcome::Failed(reason) => (
                RunOutcome::Failed,
                Some(reason.split('\n').next().unwrap_or("").to_owned()),
            ),
            ThreadOutcome::Ok => match attention {
                Some(asked) => (RunOutcome::Asked, Some(asked.to_owned())),
                None => {
                    let said = self
                        .readers
                        .said_since_asked(&thread.id)
                        .map_err(|e| Fail::Defect(format!("{e:?}")))?
                        .unwrap_or_default();
                    if is_quiet(&said) {
                        (RunOutcome::Quiet, None)
                    } else {
                        (
                            RunOutcome::Reported,
                            Some(cut(huntaway_prompts::js::trim(&said), MAX_REPORT_CHARS)),
                        )
                    }
                }
            },
        };
        if let Some(text) = &text {
            let mut data = huntaway_protocol::contracts::ThreadMetadata::new();
            data.insert(
                "automation_id".into(),
                json!(automation.as_ref().map(|a| a.row.id.clone())),
            );
            data.insert("automation".into(), json!(name));
            data.insert("task_id".into(), json!(thread.id));
            data.insert("key".into(), json!(thread.key));
            data.insert("outcome".into(), json!(kind.as_str()));
            data.insert("text".into(), json!(text));
            let level = if kind == RunOutcome::Failed {
                NoticeLevel::Error
            } else {
                NoticeLevel::Info
            };
            match self.threads.report(assistant, level, text, data) {
                Ok(n) => {
                    if matches!(
                        kind,
                        RunOutcome::Reported | RunOutcome::Failed | RunOutcome::Asked
                    ) {
                        self.db.events().emit(
                            "routine_report",
                            [
                                (
                                    "id".to_owned(),
                                    json!(huntaway_threads::model::legacy_id(n)),
                                ),
                                ("task_id".to_owned(), json!(thread.id)),
                                ("automation".to_owned(), json!(name)),
                                ("outcome".to_owned(), json!(kind.as_str())),
                                ("text".to_owned(), json!(text)),
                            ],
                        );
                    }
                }
                Err(huntaway_threads::threads::Error::TaskNotFound(_)) => {
                    tracing::warn!(
                        module = "automations",
                        "task={} posting a routine's report: the assistant is gone",
                        thread.id
                    )
                }
                Err(e) => return Err(Fail::Defect(format!("{e:?}"))),
            }
        }
        if let Some(run) = &run {
            let cost = self
                .task(&thread.id)?
                .unwrap_or_else(|| thread.clone())
                .cost_usd;
            self.db
                .tx(|tx| rows::set_outcome(tx, &run.id, kind.as_str(), Some(cost)))?;
            if let Some(a) = &automation {
                self.changed(&a.row);
            }
        }
        Ok(())
    }

    /// The reactor's step for `RunExited` (after the run's end): the automation runs whose messages the run took in
    /// record its cost, and a routine thread's run reports.
    pub fn run_ended(&self, run: &str, exit: &RunExitStatus, error_tail: &str) -> Result<(), Fail> {
        let Some(found) = self.run_repo.get(run)? else {
            return Ok(());
        };
        if found.kind == RunKind::Compact {
            return Ok(());
        }
        let ids = self.db.tx(|tx| rows::agent_run_ended(tx, &found.id))?;
        for id in ids {
            if let Some(a) = self.get_row(&id)? {
                self.changed(&a.row);
            }
        }
        let Some(thread) = self.task(&found.task_id)? else {
            return Ok(());
        };
        if thread.kind != TaskKind::Task || thread.task_type != Some(TaskType::Routine) {
            return Ok(());
        }
        // A later run of its thread reports for itself.
        if self.run_repo.later_than(&found)? {
            return Ok(());
        }
        let outcome = match huntaway_runs::finish::outcome_of(&found, exit, error_tail, false) {
            Outcome::Ok => ThreadOutcome::Ok,
            Outcome::Cancelled => ThreadOutcome::Cancelled,
            Outcome::Failed { reason } => ThreadOutcome::Failed(reason),
        };
        self.finished(&thread, &outcome, found.attention.as_deref())
    }

    /// A fresh-thread routine's thread from an earlier run that's still working, or waiting for its usage limit.
    pub fn still_running(&self, a: &Stored) -> Result<Option<Task>, Fail> {
        if !matches!(
            a.action,
            huntaway_protocol::contracts::Action::MessageAssistant {
                mode: AssistantMode::Fresh,
                ..
            }
        ) {
            return Ok(None);
        }
        match self.db.read(|c| rows::still_running(c, a.id()))? {
            Some(id) => self.task(&id),
            None => Ok(None),
        }
    }

    /// Deletes routine threads that finished more than `KEEP_THREAD_DAYS` ago (their runs and reports stay).
    pub async fn prune_threads(&self, now: i64) {
        let cutoff = iso_of(now - KEEP_THREAD_DAYS * DAY);
        let old = self
            .db
            .read(|c| rows::old_routine_threads(c, &cutoff))
            .unwrap_or_default();
        for id in old {
            // `TaskDeletion`: its agent stopped and its worktree removed first.
            if let Err(e) = self.areas.delete_task(&id, false, &Actor::Board).await {
                tracing::warn!(
                    module = "automations",
                    "task={id} pruning an old routine thread: {e:?}"
                );
            }
        }
    }

    /// When the user last messaged the assistant in its own thread (epoch milliseconds); None if never.
    pub fn user_last_wrote(&self, assistant: &str) -> Option<i64> {
        self.readers
            .user_last_wrote(assistant)
            .ok()
            .flatten()
            .and_then(|at| parse_time(&at))
    }

    /// The routines' reports in the assistant's thread since its last turn, as its next prompt is prefaced with them;
    /// None when there are none (`unreadReports`).
    pub fn unread_reports(
        &self,
        assistant: &str,
    ) -> Option<(String, Vec<huntaway_protocol::contracts::Notice>)> {
        let reports = self.readers.unread_reports(assistant).ok()?;
        if reports.is_empty() {
            return None;
        }
        let str_of = |v: Option<&Value>, fallback: &str| {
            v.and_then(Value::as_str).unwrap_or(fallback).to_owned()
        };
        let mut text = String::from(
            "Since your last turn, your routines posted these in this thread (the user has seen them):\n",
        );
        for m in &reports {
            let d = m.metadata.clone().unwrap_or_default();
            let at = m
                .created_at
                .as_deref()
                .and_then(parse_time)
                .map(|t| super::schedule::day_time_text(&self.zone, t))
                .unwrap_or_default();
            let what = match d.get("outcome").and_then(Value::as_str) {
                Some("failed") => "failed",
                Some("asked") => "is waiting for the user",
                _ => "reported",
            };
            text += &format!(
                "\n### \"{}\" {what} ({}, {at})\n\n{}\n",
                str_of(d.get("automation"), "A routine"),
                str_of(d.get("key"), ""),
                str_of(d.get("text"), &m.text).trim()
            );
        }
        text += "\n---\n\n";
        Some((text, reports))
    }

    /// The reports are read: the assistant's agent started with them (`markRead`).
    pub fn mark_read(&self, assistant: &str, reports: &[huntaway_protocol::contracts::Notice]) {
        for m in reports {
            let mut metadata = m.metadata.clone().unwrap_or_default();
            metadata.insert("read".into(), Value::Bool(true));
            let mut patch = indexmap::IndexMap::new();
            patch.insert(
                "metadata".to_owned(),
                serde_json::to_value(metadata).unwrap_or_default(),
            );
            let _ = self.threads.update_item(assistant, &m.id, patch);
        }
    }
}
