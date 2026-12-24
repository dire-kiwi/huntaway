//! What a run's end does to its task: the card's column, what the thread says, and what happens next.

use crate::contract::types::{AssistantTaskMergeApproval as MergeApproval, Project, Status, Task, TaskKind, TaskType, Todo, TodoStatus, WorktreeState};
use crate::platform::changes::RunExit;
use crate::prompts::todo_nudge::{TODO_NUDGE, TodoListFactsOne as Item, todo_list, todo_nudge};
use crate::runs::run::{Kind, Outcome, Run, Stop};
use crate::tasks::repo::{Edit, put};

const STDERR_TAIL: usize = 4000;
pub const PLAN_READY: &str = "Plan ready for review";
pub const APPROVAL: &str = "Approve or deny the merge";

fn cut(s: &str, max: usize) -> String {
    let kept = crate::platform::text::head(s, max);
    if kept.len() == s.len() { s.to_owned() } else { format!("{kept}…") }
}
fn first_line(s: &str) -> &str {
    s.lines().next().unwrap_or_default()
}

/// `detached` when the board ended it itself, leaving only servers running.
pub fn outcome_of(run: &Run, exit: &RunExit, error_tail: &str, detached: bool) -> Outcome {
    if run.stop != Stop::None {
        return Outcome::Cancelled;
    }
    if let Some(why) = &run.result_error {
        return Outcome::Failed(why.clone());
    }
    if (exit.code == Some(0) || detached) && run.saw_result {
        return Outcome::Ok;
    }
    let how = match (&exit.error, exit.code, exit.signal) {
        (Some(why), ..) => why.clone(),
        (None, Some(code), _) => format!("the agent exited with code {code}"),
        (None, None, Some(signal)) => format!("the agent was killed by signal {signal}"),
        (None, None, None) => "the agent exited unexpectedly".to_owned(),
    };
    let said = error_tail.trim();
    Outcome::Failed(if said.is_empty() { how } else { format!("{how}\n{}", cut(said, STDERR_TAIL)) })
}

pub fn unfinished(task: &Task) -> Vec<Todo> {
    if task.kind == TaskKind::Task { task.todos.iter().filter(|x| x.status != TodoStatus::Completed).cloned().collect() } else { vec![] }
}
pub fn todo_reason(items: &[Todo]) -> String {
    cut(&format!("Todo list unfinished: {}", items.iter().map(|x| x.text.as_str()).collect::<Vec<_>>().join("; ")), 200)
}
/// Whether the last message was the board asking for the todo list to be finished.
pub fn nudged(auto: bool, text: &str) -> bool {
    auto && text.starts_with(TODO_NUDGE)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lasting {
    Waits,
    Routine,
}
/// A thread that isn't work to review: one that waits for the next message, or a routine's, which is done.
pub fn lasting(task: &Task) -> Option<Lasting> {
    if task.kind != TaskKind::Task {
        return None;
    }
    match task.task_type? {
        TaskType::Stack | TaskType::Learning => Some(Lasting::Waits),
        TaskType::Assistant | TaskType::Pens | TaskType::Pen if task.project_id.is_none() => Some(Lasting::Waits),
        TaskType::Routine if task.project_id.is_none() => Some(Lasting::Routine),
        _ => None,
    }
}

pub fn review_due(task: &Task, project: Option<&Project>, no_agents: bool) -> bool {
    task.kind == TaskKind::Task
        && project.is_some_and(|p| p.auto_review && !p.use_workflows)
        && !no_agents
        && task.worktree_state == WorktreeState::Ready
        && task.worktree_path.is_some()
        && task.branch.is_some()
}

#[derive(Debug)]
pub struct Facts<'a> {
    pub outcome: Outcome,
    pub run: &'a Run,
    pub task: &'a Task,
    pub limit_ahead: bool,
    pub limit_wait: bool,
    pub config_name: &'a str,
    pub merge_held: Option<String>,
    pub merges_to_done: bool,
    /// The workflow's column the work is in, and whether its agent must say that it is done.
    pub finish_due: Option<(Status, bool)>,
    pub plan_only: bool,
    pub nudged: bool,
    pub end_of_merge_queue: f64,
    pub review_due: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Note {
    pub level: &'static str,
    pub text: String,
    pub detail: Option<String>,
}
fn note(level: &'static str, text: impl Into<String>, detail: Option<String>) -> Note {
    Note { level, text: text.into(), detail }
}

#[derive(Debug)]
pub struct Decision {
    pub notices: Vec<Note>,
    pub edit: Edit,
    pub send_queued: bool,
    pub nudge: Option<Vec<Todo>>,
    pub work_done: bool,
    pub merge_finished: bool,
    pub review: bool,
}

pub fn decide(f: &Facts<'_>) -> Decision {
    let task = f.task;
    let mut edit = Edit::of(task);
    put!(edit.running = false);
    let mut out = Decision { notices: vec![], edit, send_queued: true, nudge: None, work_done: false, merge_finished: false, review: false };
    let failed = if let Outcome::Failed(why) = &f.outcome { Some(why.as_str()) } else { None };
    let is_task = task.kind == TaskKind::Task;
    if f.run.kind == Kind::Compact {
        match &f.outcome {
            Outcome::Cancelled => out.notices.push(note("warning", "Compacting stopped", None)),
            Outcome::Failed(why) => out.notices.push(note("error", "Compacting failed", Some(why.clone()))),
            Outcome::Ok => {}
        }
        return out;
    }
    let limit = task.limit_reset_at.as_ref().filter(|_| failed.is_some() && f.limit_ahead);
    let wait_reset = limit.is_some() && is_task && !task.merging && f.limit_wait;
    let lasting = lasting(task);
    let attention = |why: &str| (Some(Status::NeedsAttention), Some(why.to_owned()));
    let (mut status, mut reason) = if f.outcome == Outcome::Cancelled {
        out.notices.push(note("warning", "Run stopped", None));
        attention("Stopped by user")
    } else if let (Some(why), Some(limit)) = (failed, limit) {
        out.notices.push(note("warning", format!("{} is out of usage", f.config_name), Some(why.to_owned())));
        if wait_reset {
            let text = format!("Waiting for {}'s usage limit to reset", f.config_name);
            out.notices.push(note("info", text, Some(format!("It resets at {limit}"))));
            (Some(Status::InProgress), None)
        } else {
            attention(if why.is_empty() { "Out of usage" } else { first_line(why) })
        }
    } else if let Some(why) = failed {
        out.notices.push(note("error", "Run failed", Some(why.to_owned())));
        attention(&format!("Run failed: {}", first_line(why)))
    } else if let Some(asks) = &f.run.attention {
        attention(asks)
    } else if task.status == Status::Done {
        (None, None)
    } else if let (true, Some(held)) = (is_task, &f.merge_held) {
        attention(held)
    } else if task.merging && task.merge_approval == Some(MergeApproval::Pending) {
        attention(APPROVAL)
    } else if task.merging && f.run.finished && f.merges_to_done {
        out.merge_finished = true;
        (None, None)
    } else if task.merging {
        attention(if f.merges_to_done {
            "The agent finished without saying the task is merged (with finish_work)"
        } else {
            "The agent finished without marking the task merged"
        })
    } else if task.remerge {
        (Some(Status::ReadyForMerge), None)
    } else {
        match lasting {
            Some(Lasting::Waits) => (Some(Status::Todo), None),
            Some(Lasting::Routine) => (Some(Status::Done), None),
            None => (Some(Status::InReview), None),
        }
    };

    if let Some((column, asks_finish)) = f.finish_due
        && is_task
        && status == Some(Status::InReview)
        && !task.merging
        && !f.plan_only
    {
        if asks_finish && !f.run.finished {
            (status, reason) = attention(&unfinished_work(column));
        } else {
            (status, reason) = (None, None);
            out.work_done = true;
        }
    }
    if is_task && status == Some(Status::InReview) && f.plan_only {
        (status, reason) = attention(PLAN_READY);
    }
    let leaving = is_task && (out.work_done || status.is_some_and(|s| s != Status::InProgress && s != Status::NeedsAttention));
    let items = if leaving && task.status == Status::InProgress && lasting.is_none() { unfinished(task) } else { vec![] };
    if !items.is_empty() {
        out.work_done = false;
        if f.nudged {
            (status, reason) = attention(&todo_reason(&items));
        } else {
            status = None;
            out.nudge = Some(items);
        }
    }
    out.review = is_task && status == Some(Status::InReview) && f.review_due;
    if out.review {
        (status, reason) = (Some(Status::InProgress), None);
    }

    let edit = &mut out.edit;
    let (attention, to) = (status == Some(Status::NeedsAttention), status);
    put!(edit.attention_reason = reason);
    if wait_reset {
        put!(edit.waiting = true);
    }
    if out.merge_finished {
        put!(edit.merging = false);
    }
    if is_task && attention && f.merge_held.is_some() {
        put!(edit.merging = false);
        put!(edit.remerge = false);
        put!(edit.merge_approval = None);
    }
    if let (true, Some(to)) = (is_task, to) {
        put!(edit.status = to);
        if to == Status::ReadyForMerge {
            put!(edit.merging = true);
            put!(edit.remerge = false);
            put!(edit.position = f.end_of_merge_queue);
            out.notices.push(note("info", "Back in the merge queue", None));
        }
    }
    out.send_queued = limit.is_none();
    out
}

pub fn unfinished_work(status: Status) -> String {
    let column = match status {
        Status::Backlog => "Backlog",
        Status::Todo => "To do",
        Status::InProgress => "In progress",
        Status::NeedsAttention => "Needs attention",
        Status::InReview => "In review",
        Status::ReadyForMerge => "Ready for merge",
        Status::Done => "Done",
    };
    format!("The agent ended its turn without saying its work in {column} is done (with finish_work)")
}
fn told(items: &[Todo]) -> Vec<Item> {
    items.iter().map(|x| Item { text: x.text.clone(), status: x.status.to_string() }).collect()
}
/// What the board asks the agent when its todo list isn't finished.
pub fn nudge(items: &[Todo]) -> String {
    todo_nudge(&told(items))
}
pub fn nudge_note(items: &[Todo]) -> Note {
    note("info", "The todo list isn't complete, so the task stays in progress", Some(todo_list(&told(items))))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run() -> Run {
        Run::default()
    }
    fn task() -> Task {
        Task { status: Status::InProgress, ..Task::default() }
    }
    struct Case {
        facts: Facts<'static>,
    }
    fn case(task: Task, run: Run) -> Case {
        Case {
            facts: Facts {
                outcome: Outcome::Ok,
                run: Box::leak(Box::new(run)),
                task: Box::leak(Box::new(task)),
                limit_ahead: false,
                limit_wait: false,
                config_name: "Work",
                merge_held: None,
                merges_to_done: false,
                finish_due: None,
                plan_only: false,
                nudged: false,
                end_of_merge_queue: 9.0,
                review_due: false,
            },
        }
    }
    impl Case {
        fn with(mut self, f: impl FnOnce(&mut Facts<'static>)) -> Self {
            f(&mut self.facts);
            self
        }
        fn decide(&self) -> Decision {
            decide(&self.facts)
        }
        /// Where the card goes, if anywhere, and why it needs attention.
        fn column(&self) -> (Option<Status>, Option<String>) {
            let d = self.decide();
            assert!(d.edit.has("running") && !d.edit.task.running);
            (d.edit.has("status").then_some(d.edit.task.status), d.edit.task.attention_reason)
        }
    }
    fn attention(why: &str) -> (Option<Status>, Option<String>) {
        (Some(Status::NeedsAttention), Some(why.to_owned()))
    }
    fn failed(why: &str) -> Outcome {
        Outcome::Failed(why.to_owned())
    }
    fn todos() -> Vec<Todo> {
        [("one", TodoStatus::Completed), ("two", TodoStatus::InProgress), ("three", TodoStatus::Pending)]
            .map(|(text, status)| Todo { text: text.into(), status })
            .to_vec()
    }

    #[test]
    fn a_runs_outcome() {
        let r = Run { saw_result: true, ..run() };
        let ok = RunExit { code: Some(0), ..RunExit::default() };
        let of = |r: &Run, exit: &RunExit, tail: &str| outcome_of(r, exit, tail, false);
        assert_eq!(of(&Run { stop: Stop::Interrupted, ..r.clone() }, &ok, ""), Outcome::Cancelled);
        assert_eq!(of(&Run { result_error: Some("boom".into()), ..r.clone() }, &ok, ""), failed("boom"));
        assert_eq!(of(&r, &ok, ""), Outcome::Ok);
        assert_eq!(of(&run(), &ok, ""), failed("the agent exited with code 0"));
        assert_eq!(of(&r, &RunExit { signal: Some(9), ..RunExit::default() }, " oops \n"), failed("the agent was killed by signal 9\noops"));
        assert_eq!(of(&r, &RunExit { error: Some("gone".into()), ..RunExit::default() }, ""), failed("gone"));
    }

    #[test]
    fn stopped_failed_asking_or_done() {
        let stopped = case(task(), run()).with(|f| f.outcome = Outcome::Cancelled);
        assert_eq!(stopped.column(), attention("Stopped by user"));
        assert_eq!(stopped.decide().notices, [note("warning", "Run stopped", None)]);
        let no_login = case(task(), run()).with(|f| f.outcome = failed("no login\nmore"));
        assert_eq!(no_login.column(), attention("Run failed: no login"));
        assert_eq!(no_login.decide().notices, [note("error", "Run failed", Some("no login\nmore".into()))]);
        assert_eq!(case(task(), Run { attention: Some("Which one?".into()), ..run() }).column(), attention("Which one?"));
        assert_eq!(case(Task { status: Status::Done, ..task() }, run()).column(), (None, None));
    }

    #[test]
    fn out_of_usage() {
        let out = |t: Task, wait: bool| {
            case(Task { limit_reset_at: Some("2026-11-12T17:00:00.000Z".into()), ..t }, run()).with(|f| {
                f.outcome = failed("You've hit your limit · resets 5pm");
                f.limit_ahead = true;
                f.limit_wait = wait;
            })
        };
        let waits = out(task(), true);
        assert_eq!(waits.column(), (Some(Status::InProgress), None));
        let d = waits.decide();
        assert!(d.edit.task.waiting && !d.send_queued);
        assert_eq!(d.notices.iter().map(|n| n.text.as_str()).collect::<Vec<_>>(), ["Work is out of usage", "Waiting for Work's usage limit to reset"]);
        assert_eq!(out(task(), false).column(), attention("You've hit your limit · resets 5pm"));
        assert_eq!(out(Task { merging: true, ..task() }, true).column().0, Some(Status::NeedsAttention));
    }

    #[test]
    fn merging() {
        let merging = Task { merging: true, ..task() };
        let finished = || Run { finished: true, ..run() };
        assert_eq!(case(Task { merge_approval: Some(MergeApproval::Pending), ..merging.clone() }, run()).column(), attention(APPROVAL));
        let said = case(merging.clone(), finished()).with(|f| f.merges_to_done = true);
        assert_eq!(said.column(), (None, None));
        assert!(said.decide().merge_finished && !said.decide().edit.task.merging);
        assert_eq!(case(merging.clone(), run()).column(), attention("The agent finished without marking the task merged"));
        let unsaid = case(merging.clone(), run()).with(|f| f.merges_to_done = true);
        assert_eq!(unsaid.column(), attention("The agent finished without saying the task is merged (with finish_work)"));
        let back = case(Task { remerge: true, ..task() }, run());
        assert_eq!(back.column(), (Some(Status::ReadyForMerge), None));
        let d = back.decide();
        assert!(d.edit.task.merging && !d.edit.task.remerge && d.edit.has("position"));
        assert_eq!(d.notices, [note("info", "Back in the merge queue", None)]);
        let held = case(merging, run()).with(|f| f.merge_held = Some("WEB-3 was closed".into()));
        assert_eq!(held.column(), attention("WEB-3 was closed"));
        assert!(!held.decide().edit.task.merging);
    }

    #[test]
    fn threads_that_last_wait_and_a_task_goes_to_review() {
        for (kind, status) in
            [(Some(TaskType::Assistant), Status::Todo), (Some(TaskType::Pen), Status::Todo), (Some(TaskType::Routine), Status::Done), (None, Status::InReview)]
        {
            assert_eq!(case(Task { task_type: kind, ..task() }, run()).column(), (Some(status), None));
        }
        assert_eq!(case(task(), run()).with(|f| f.plan_only = true).column(), attention(PLAN_READY));
        assert_eq!(case(Task { kind: TaskKind::Review, ..task() }, run()).column(), (None, None));
    }

    #[test]
    fn an_unfinished_todo_list_is_asked_for_once() {
        let listed = || Task { todos: todos(), ..task() };
        let first = case(listed(), run());
        assert_eq!(first.column(), (None, None));
        assert_eq!(first.decide().nudge.unwrap().len(), 2);
        let again = case(listed(), run()).with(|f| f.nudged = true);
        assert_eq!(again.column(), attention("Todo list unfinished: two; three"));
        assert!(again.decide().nudge.is_none());
        assert!(case(Task { task_type: Some(TaskType::Assistant), ..listed() }, run()).decide().nudge.is_none());
        assert!(case(listed(), run()).with(|f| f.outcome = Outcome::Cancelled).decide().nudge.is_none());
        assert!(nudged(true, "Your todo list still has unfinished items, so…") && !nudged(false, "Your todo list still has unfinished items"));
    }

    #[test]
    fn a_compaction_never_moves_the_card() {
        let compact = || Run { kind: Kind::Compact, ..run() };
        assert_eq!(case(task(), compact()).column(), (None, None));
        let broken = case(task(), compact()).with(|f| f.outcome = failed("x")).decide();
        assert_eq!(broken.notices, [note("error", "Compacting failed", Some("x".into()))]);
        assert!(!broken.edit.has("attention_reason"));
    }

    #[test]
    fn a_workflows_column_holds_the_task() {
        let due = |asks: bool, r: Run, t: Task| case(t, r).with(|f| f.finish_due = Some((Status::InProgress, asks)));
        let held = due(false, run(), task());
        assert_eq!((held.column(), held.decide().work_done), ((None, None), true));
        let unsaid = due(true, run(), task());
        assert_eq!(unsaid.column(), attention("The agent ended its turn without saying its work in In progress is done (with finish_work)"));
        assert!(due(true, Run { finished: true, ..run() }, task()).decide().work_done);
        assert_eq!(due(true, run(), task()).with(|f| f.plan_only = true).column(), attention(PLAN_READY));
        let listed = due(false, run(), Task { todos: todos(), ..task() }).decide();
        assert!(!listed.work_done && listed.nudge.is_some());
        assert!(!due(false, run(), task()).with(|f| f.outcome = failed("x")).decide().work_done);
    }

    #[test]
    fn a_review_that_is_due_holds_the_task_in_progress() {
        let reviewed = case(task(), run()).with(|f| f.review_due = true);
        assert_eq!((reviewed.column(), reviewed.decide().review), ((Some(Status::InProgress), None), true));
        assert!(!case(Task { remerge: true, ..task() }, run()).with(|f| f.review_due = true).decide().review);
        let t = Task { worktree_state: WorktreeState::Ready, worktree_path: Some("/w".into()), branch: Some("b".into()), ..task() };
        let p = Project { auto_review: true, use_workflows: false, ..Project::default() };
        assert!(review_due(&t, Some(&p), false));
        assert!(!review_due(&t, Some(&p), true) && !review_due(&t, None, false));
        assert!(!review_due(&Task { branch: None, ..t.clone() }, Some(&p), false));
        assert!(!review_due(&t, Some(&Project { use_workflows: true, ..p }), false));
    }
}
