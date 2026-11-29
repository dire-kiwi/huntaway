//! The end of a run (apps/server/src/runs/finish.ts; docs/plan/07-agents.md, When a run ends; inventory 01, section 9,
//! "What finish writes to the task"): plain functions over the facts the end gathers under the task's lock. Merges,
//! workflows, reviews and routines give facts that are false or absent until their areas come; their rows are kept, in
//! the old order.

use huntaway_board::tasks::columns::TaskColumns;
use huntaway_platform::changes::RunExitStatus;
use huntaway_prompts::js;
use huntaway_prompts::texts::misc::{TODO_NUDGE, TodoItem, todo_list};
use huntaway_protocol::contracts::{
    Status, Task, TaskKind, TaskMergeApproval, TaskType, Todo, TodoStatus,
};
use huntaway_protocol::thread::NoticeLevel;

use crate::{Outcome, Run, RunKind, StopState};

/// How much of `err.log` a failure quotes.
const STDERR_TAIL: usize = 4000;

/// The attention reason of a task whose plan waits for the user (HA-198).
pub const PLAN_READY: &str = "Plan ready for review";
/// The attention reason of a merging task whose merge waits for the user's approval.
pub const APPROVAL: &str = "Approve or deny the merge";

/// `s` cut to `max` UTF-16 units (JavaScript's length), marked.
pub fn cut(s: &str, max: usize) -> String {
    let mut units = 0;
    for (i, c) in s.char_indices() {
        units += c.len_utf16();
        if units > max {
            return format!("{}…", &s[..i]);
        }
    }
    s.to_owned()
}

/// The first line of `s`, or None for an empty one.
fn first_line(s: &str) -> Option<String> {
    if s.is_empty() {
        return None;
    }
    let line = s.split('\n').next().unwrap_or("");
    Some(line.strip_suffix('\r').unwrap_or(line).to_owned())
}

/// How a run ended (the old `on_exit`): a stop is cancelled; a last result that failed is a failure with its error;
/// exit 0 after a result is ok; anything else failed, with how it exited and the end of its `err.log`. A run the board
/// ended at its turn's end, leaving its dev servers running (`detached`, HA-409), is ok too.
pub fn outcome_of(run: &Run, exit: &RunExitStatus, error_tail: &str, detached: bool) -> Outcome {
    outcome_from(
        run.stop,
        run.result_error.as_deref(),
        run.saw_result,
        exit,
        error_tail,
        detached,
    )
}

/// `outcome_of` over the run's columns it reads.
pub fn outcome_from(
    stop: StopState,
    result_error: Option<&str>,
    saw_result: bool,
    exit: &RunExitStatus,
    error_tail: &str,
    detached: bool,
) -> Outcome {
    if stop != StopState::None {
        return Outcome::Cancelled;
    }
    if let Some(e) = result_error {
        return Outcome::Failed { reason: e.into() };
    }
    if exit.code == Some(0) && saw_result {
        return Outcome::Ok;
    }
    if detached && saw_result {
        return Outcome::Ok;
    }
    let how = exit
        .error
        .clone()
        .unwrap_or_else(|| match (exit.code, exit.signal) {
            (Some(code), _) => format!("the agent exited with code {code}"),
            (None, Some(signal)) => format!("the agent was killed by signal {signal}"),
            (None, None) => "the agent exited unexpectedly".into(),
        });
    let stderr = js::trim(error_tail);
    Outcome::Failed {
        reason: if stderr.is_empty() {
            how
        } else {
            format!("{how}\n{}", cut(stderr, STDERR_TAIL))
        },
    }
}

/// The items of a task's todo list that aren't completed.
pub fn unfinished(task: &Task) -> Vec<Todo> {
    if task.kind != TaskKind::Task {
        return vec![];
    }
    task.todos
        .iter()
        .filter(|x| x.status != TodoStatus::Completed)
        .cloned()
        .collect()
}

/// The prompts' form of todo items.
pub fn todo_items(items: &[Todo]) -> Vec<TodoItem> {
    items
        .iter()
        .map(|t| TodoItem {
            text: t.text.clone(),
            status: match t.status {
                TodoStatus::Pending => "pending",
                TodoStatus::InProgress => "in_progress",
                TodoStatus::Completed => "completed",
            }
            .into(),
        })
        .collect()
}

/// The attention reason of a task its list still held after its agent was asked to finish it.
pub fn todo_reason(items: &[Todo]) -> String {
    let texts: Vec<&str> = items.iter().map(|x| x.text.as_str()).collect();
    cut(&format!("Todo list unfinished: {}", texts.join("; ")), 200)
}

/// Whether the last message the agent was sent is the board's nudge: it was asked to finish its list, and hasn't.
pub fn nudged(last: Option<(&str, bool)>) -> bool {
    last.is_some_and(|(text, auto)| auto && text.starts_with(TODO_NUDGE))
}

/// A thread that lasts: never held, never reviewed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lasting {
    Assistant,
    Pens,
    Routine,
    Stack,
    Learning,
}

pub fn lasting_of(task: &Task) -> Option<Lasting> {
    lasting(task.kind, task.task_type, task.project_id.is_some())
}

/// `lasting_of` over the fields it reads.
pub fn lasting(kind: TaskKind, task_type: Option<TaskType>, in_project: bool) -> Option<Lasting> {
    if kind == TaskKind::Task && task_type == Some(TaskType::Stack) {
        return Some(Lasting::Stack);
    }
    if kind == TaskKind::Task && task_type == Some(TaskType::Learning) {
        return Some(Lasting::Learning);
    }
    if kind != TaskKind::Task || in_project {
        return None;
    }
    match task_type {
        Some(TaskType::Assistant) => Some(Lasting::Assistant),
        Some(TaskType::Pens | TaskType::Pen) => Some(Lasting::Pens),
        Some(TaskType::Routine) => Some(Lasting::Routine),
        _ => None,
    }
}

/// 4.6: whether the task's project reviews its work when its agent finishes: a task in a project that reviews
/// automatically and doesn't use workflows, with a ready worktree on a branch, on a host that runs agents.
pub fn review_due(task: &Task, project: Option<(bool, bool)>, no_agents: bool) -> bool {
    use huntaway_protocol::contracts::WorktreeState;
    task.kind == TaskKind::Task
        && project.is_some_and(|(auto_review, use_workflows)| auto_review && !use_workflows)
        && !no_agents
        && task.worktree_state == WorktreeState::Ready
        && task.worktree_path.is_some()
        && task.branch.is_some()
}

/// 6.6: the workflow column that takes the task on once its agent's work is done.
#[derive(Debug, Clone, PartialEq)]
pub struct FinishDue {
    pub status: Status,
    pub asks_finish: bool,
}

/// What the end of a run knows.
#[derive(Debug, Clone)]
pub struct FinishFacts<'a> {
    pub outcome: Outcome,
    pub run_kind: RunKind,
    pub attention: Option<String>,
    pub finished: bool,
    pub task: &'a Task,
    /// The task's usage limit resets in the future (it ran out in this run).
    pub limit_ahead: bool,
    /// Its profile has a task out of usage wait for the reset rather than need attention.
    pub limit_wait: bool,
    /// Its config's name, for what the thread is told.
    pub config_name: String,
    /// Why it needs attention when its merge target was closed or deleted while it ran (`heldReasonOf`).
    pub merge_held: Option<String>,
    /// Its project's workflow moves a merged task to Done.
    pub merges_to_done: bool,
    pub finish_due: Option<FinishDue>,
    /// The run may have written or revised only the task's plan (HA-198).
    pub plan_only: bool,
    /// The last message its agent was sent was the board's nudge to finish its todo list.
    pub nudged: bool,
    /// The end of the Ready for merge column, for a task rejoining the merge queue.
    pub end_of_merge_queue: f64,
    /// 4.6: its project reviews its work automatically (`review_due`).
    pub review_due: bool,
}

/// A notice the end says in the thread.
#[derive(Debug, Clone, PartialEq)]
pub struct EndNotice {
    pub level: NoticeLevel,
    pub text: String,
    pub detail: Option<String>,
}

fn notice(level: NoticeLevel, text: impl Into<String>, detail: Option<String>) -> EndNotice {
    EndNotice {
        level,
        text: text.into(),
        detail,
    }
}

/// What the end of a run writes to its task, says in its thread, and does next.
#[derive(Debug, Clone, PartialEq)]
pub struct FinishDecision {
    /// Said in the thread, in order, before what is queued is sent.
    pub notices: Vec<EndNotice>,
    /// The task's columns, `running: false` among them.
    pub columns: TaskColumns,
    /// Send what is queued first (the card then stays where it is), unless the config is out of usage.
    pub send_queued: bool,
    /// Ask the agent to finish its todo list: the items it hasn't.
    pub nudge: Option<Vec<Todo>>,
    /// 6.6: the task stays in its column for the workflow column whose work this was.
    pub work_done: bool,
    /// 6.6: its merging agent said it's merged, for its workflow to move it to Done.
    pub merge_finished: bool,
    /// 4.6: the task stays in In progress for its review, which is started next.
    pub review: bool,
}

/// The old `finish`, first match wins.
pub fn decide_finish(f: &FinishFacts) -> FinishDecision {
    use NoticeLevel::{Error, Info, Warning};
    let mut notices = vec![];
    let failed = match &f.outcome {
        Outcome::Failed { reason } => Some(reason.clone()),
        _ => None,
    };
    let task = f.task;
    let is_task = task.kind == TaskKind::Task;
    if f.run_kind == RunKind::Compact {
        // A compaction never moves the card.
        if f.outcome == Outcome::Cancelled {
            notices.push(notice(Warning, "Compacting stopped", None));
        } else if let Some(failed) = &failed {
            notices.push(notice(Error, "Compacting failed", Some(failed.clone())));
        }
        return FinishDecision {
            notices,
            columns: TaskColumns {
                running: Some(false),
                ..Default::default()
            },
            send_queued: true,
            nudge: None,
            work_done: false,
            merge_finished: false,
            review: false,
        };
    }
    let limit = if failed.is_some() && f.limit_ahead {
        task.limit_reset_at.clone()
    } else {
        None
    };
    let wait_reset = limit.is_some() && is_task && !task.merging && f.limit_wait;
    let lasting = lasting_of(task);
    let mut merge_finished = false;
    let mut column: (Option<Status>, Option<String>);
    if f.outcome == Outcome::Cancelled {
        notices.push(notice(Warning, "Run stopped", None));
        column = (Some(Status::NeedsAttention), Some("Stopped by user".into()));
    } else if let (Some(failed), Some(limit)) = (&failed, &limit) {
        notices.push(notice(
            Warning,
            format!("{} is out of usage", f.config_name),
            Some(failed.clone()),
        ));
        if wait_reset {
            notices.push(notice(
                Info,
                format!("Waiting for {}'s usage limit to reset", f.config_name),
                Some(format!("It resets at {limit}")),
            ));
            column = (Some(Status::InProgress), None);
        } else {
            column = (
                Some(Status::NeedsAttention),
                Some(first_line(failed).unwrap_or_else(|| "Out of usage".into())),
            );
        }
    } else if let Some(failed) = &failed {
        notices.push(notice(Error, "Run failed", Some(failed.clone())));
        column = (
            Some(Status::NeedsAttention),
            Some(format!(
                "Run failed: {}",
                first_line(failed).unwrap_or_default()
            )),
        );
    } else if let Some(attention) = &f.attention {
        column = (Some(Status::NeedsAttention), Some(attention.clone()));
    } else if task.status == Status::Done {
        // The agent marked its own task done (after merging it, say).
        column = (None, None);
    } else if is_task && let Some(held) = &f.merge_held {
        column = (Some(Status::NeedsAttention), Some(held.clone()));
    } else if task.merging && task.merge_approval == Some(TaskMergeApproval::Pending) {
        column = (Some(Status::NeedsAttention), Some(APPROVAL.into()));
    } else if task.merging && f.finished && f.merges_to_done {
        column = (None, None);
        merge_finished = true;
    } else if task.merging {
        column = (
            Some(Status::NeedsAttention),
            Some(
                if f.merges_to_done {
                    "The agent finished without saying the task is merged (with finish_work)"
                } else {
                    "The agent finished without marking the task merged"
                }
                .into(),
            ),
        );
    } else if task.remerge {
        column = (Some(Status::ReadyForMerge), None);
    } else if matches!(
        lasting,
        Some(Lasting::Assistant | Lasting::Pens | Lasting::Stack | Lasting::Learning)
    ) {
        column = (Some(Status::Todo), None);
    } else if lasting == Some(Lasting::Routine) {
        column = (Some(Status::Done), None);
    } else {
        column = (Some(Status::InReview), None);
    }
    // The workflow column whose work this was takes the task on once it's done (HA-276).
    let mut work_done = false;
    if is_task
        && column.0 == Some(Status::InReview)
        && !task.merging
        && !f.plan_only
        && let Some(due) = &f.finish_due
    {
        if due.asks_finish && !f.finished {
            column = (
                Some(Status::NeedsAttention),
                Some(unfinished_work(due.status)),
            );
        } else {
            column = (None, None);
            work_done = true;
        }
    }
    // A run that only wrote or revised the plan: it waits for the user.
    if is_task && column.0 == Some(Status::InReview) && f.plan_only {
        column = (Some(Status::NeedsAttention), Some(PLAN_READY.into()));
    }
    // An unfinished todo list holds the task in In progress (HA-330): its agent is asked to finish it, once.
    let mut nudge = None;
    let leaving = is_task
        && (work_done
            || column
                .0
                .is_some_and(|s| s != Status::InProgress && s != Status::NeedsAttention));
    let items = if leaving && task.status == Status::InProgress && lasting.is_none() {
        unfinished(task)
    } else {
        vec![]
    };
    if !items.is_empty() {
        work_done = false;
        if f.nudged {
            column = (Some(Status::NeedsAttention), Some(todo_reason(&items)));
        } else {
            column = (None, column.1);
            nudge = Some(items);
        }
    }
    // A task its project reviews stays in In progress while it's reviewed (HE-66).
    let review = is_task && column.0 == Some(Status::InReview) && f.review_due;
    if review {
        column = (Some(Status::InProgress), None);
    }
    let (status, reason) = column;
    let mut columns = TaskColumns {
        running: Some(false),
        attention_reason: Some(reason),
        ..Default::default()
    };
    if wait_reset {
        columns.waiting = Some(true);
    }
    // Out of the merge queue, so it isn't asked to merge again while the workflow moves it on.
    if merge_finished {
        columns.merging = Some(false);
    }
    if is_task && status == Some(Status::NeedsAttention) && f.merge_held.is_some() {
        columns.merging = Some(false);
        columns.remerge = Some(false);
        columns.merge_approval = Some(None);
    }
    if is_task && let Some(s) = status {
        columns.status = Some(s);
    }
    if is_task && status == Some(Status::ReadyForMerge) {
        // At the back of the queue, as the tasks behind it moved up while it was away.
        columns.merging = Some(true);
        columns.remerge = Some(false);
        columns.position = Some(f.end_of_merge_queue);
        notices.push(notice(Info, "Back in the merge queue", None));
    }
    FinishDecision {
        notices,
        columns,
        send_queued: limit.is_none(),
        nudge,
        work_done,
        merge_finished,
        review,
    }
}

/// Why a task whose agent ended its turn without saying its work in a workflow's column was done needs attention.
pub fn unfinished_work(status: Status) -> String {
    let label = match status {
        Status::Backlog => "Backlog",
        Status::Todo => "To do",
        Status::InProgress => "In progress",
        Status::NeedsAttention => "Needs attention",
        Status::InReview => "In review",
        Status::ReadyForMerge => "Ready for merge",
        Status::Done => "Done",
    };
    format!(
        "The agent ended its turn without saying its work in {label} is done (with finish_work)"
    )
}

/// The notice before the nudge: the list the task stays in progress for.
pub fn nudge_notice(items: &[Todo]) -> EndNotice {
    notice(
        NoticeLevel::Info,
        "The todo list isn't complete, so the task stays in progress",
        Some(todo_list(&todo_items(items))),
    )
}

/// Whether a stored limit is still ahead of `now` (as strings, as the TypeScript compares them).
pub fn is_ahead(at: Option<&str>, now: &str) -> bool {
    at.is_some_and(|a| a > now)
}
