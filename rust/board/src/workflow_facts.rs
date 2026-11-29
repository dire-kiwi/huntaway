//! What a task's prompts, its run's end and its merge request need from its project's workflows
//! (apps/server/src/agents/WorkflowFacts.ts). The prompts (`huntaway-agents`), a run's end (`huntaway-runs`) and the merge
//! queue (`huntaway-flow::merge`) can't call the workflows area, which needs them, so the workflow engine registers its
//! reader on the board's `Areas` (`Areas::register_workflow_facts`), as the merge area registers its `MergeFacts`. Until
//! then (and in tests that build no workflows) a project has no workflow: [`Areas::workflow_facts`] is None, the old
//! defaults.
//!
//! The reader reads the database on connections of its own (`Db::read`): never call it inside a transaction (on a
//! database in memory that panics) or inside another read.
//!
//! [`Areas::workflow_facts`]: crate::Areas::workflow_facts

use huntaway_protocol::contracts::{Status, Task};

/// The column node whose work a task's agent's run did, which takes the task on once that run ends (the old `Due`).
#[derive(Debug, Clone, PartialEq)]
pub struct FinishDue {
    pub workflow_id: String,
    pub node: String,
    /// The column's status.
    pub status: Status,
    /// The run waiting at the node, which the agent was sent its prompt by; None for In progress's node with no run yet.
    pub run_id: Option<String>,
    /// The agent was asked to say its work there is done with `finish_work` (`asks_finish`).
    pub asks_finish: bool,
    /// What the column's prompt ends with: how to say it's done, and what the board does then.
    pub note: String,
}

/// The workflows area's reader (`WorkflowFactsReader`). A read that fails is logged and taken as no workflow.
pub trait WorkflowFactsReader: Send + Sync {
    /// What a task's agent is told to do when it starts, if its project's workflow has an In progress node.
    fn start_instructions(&self, task: &Task) -> Option<String>;
    /// Whether the project's workflow opens the task's pull request once its agent's work in In progress is done.
    fn board_opens_pr(&self, task: &Task) -> bool;
    /// How the task's agent merges it, if the workflow's Ready for merge node has a prompt.
    fn merge_instructions(&self, task: &Task) -> Option<String>;
    /// How the merging agent says it's merged, when the workflow moves the task to Done; None otherwise.
    fn merge_finish(&self, task: &Task) -> Option<String>;
    /// The column that takes the task on once its agent's run ends with its work done.
    fn finish_due(&self, task: &Task) -> Option<FinishDue>;
    /// `text` ending with how to say the work in In progress is done, when that waits for `finish_work`.
    fn with_finish(&self, task: &Task, text: &str) -> String;
}

/// `text` ending with how to say the work is done where `due` waits for `finish_work`: that column's note; without
/// one, `with_finish` (`WorkflowFacts.withDueFinish`: the message asking the agent to finish its todo list, as
/// `finish_work` is the run's that called it).
pub fn with_due_finish(
    reader: &dyn WorkflowFactsReader,
    task: &Task,
    due: Option<&FinishDue>,
    text: &str,
) -> String {
    match due {
        Some(d) if d.asks_finish => {
            if !d.note.is_empty() && !text.contains(&d.note) {
                format!("{text}\n\n{}", d.note)
            } else {
                text.to_owned()
            }
        }
        _ => reader.with_finish(task, text),
    }
}
