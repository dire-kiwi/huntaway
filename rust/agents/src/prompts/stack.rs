//! HE-105: what a stack's thread and its levels are told of the stack, as plain functions of its project's task rows
//! (apps/server/src/agents/prompts/stack.ts; `lanes::stack_of`).

use huntaway_board::tasks::dependencies::is_merged;
use huntaway_board::tasks::lanes::{held_level, stack_of, stacked_below};
use huntaway_prompts::js;
use huntaway_prompts::texts::code_task::StackLevel;
use huntaway_prompts::texts::stack::{StackBrief, StackBriefLevel, held_brief, stack_brief};
use huntaway_protocol::contracts::{Status, Task, TaskRestack, WorktreeState};

/// Trimmed, or None when blank.
fn said(s: Option<&str>) -> Option<String> {
    s.map(js::trim).filter(|t| !t.is_empty()).map(str::to_owned)
}

/// The stack's title: its own, else its bottom task's.
fn title_of(bottom: &Task) -> String {
    said(bottom.stack_title.as_deref()).unwrap_or_else(|| bottom.title.clone())
}

/// Where `task` is in its stack, told it's managed by thread `thread` (its key); None for a task in no stack
/// (`stackLevelOf`).
pub fn stack_level_of(rows: &[Task], task: &Task, thread: &str) -> Option<StackLevel> {
    let st = stack_of(rows, task)?;
    let below = st.levels.iter().take_while(|l| l.id != task.id).count();
    Some(StackLevel {
        title: title_of(st.bottom),
        level: below as i64 + 1,
        levels: st.levels.len() as i64,
        thread: thread.to_owned(),
    })
}

/// What a stack thread under `parent` (a level of its stack) is told of the stack; `parent` None once it's gone
/// (`stackBriefOf`).
pub fn stack_brief_of(rows: &[Task], parent: Option<&Task>) -> String {
    let Some(parent) = parent else {
        return stack_brief(None);
    };
    let Some(st) = stack_of(rows, parent) else {
        return if held_level(rows, parent) {
            held_brief(&parent.key, &parent.title, &parent.id)
        } else {
            stack_brief(None)
        };
    };
    let levels = st
        .levels
        .iter()
        .map(|t| StackBriefLevel {
            key: t.key.clone(),
            id: t.id.clone(),
            title: t.title.clone(),
            status: t.status.as_str().to_owned(),
            done: if is_merged(t.status, t.resolution) {
                Some("merged".into())
            } else if t.status == Status::Done {
                Some("closed".into())
            } else {
                None
            },
            running: t.running,
            branch: t.branch.clone(),
            base_branch: t.base_branch.clone(),
            worktree: (t.worktree_state == WorktreeState::Ready)
                .then(|| t.worktree_path.clone())
                .flatten(),
            pr_url: t.pr_url.clone(),
            github_stack: t.github_stack,
            restack: t.restack.map(|r| match r {
                TaskRestack::Due => "due".into(),
                TaskRestack::Conflict => "conflict".into(),
            }),
            after: stacked_below(rows, t)
                .and_then(|l| l.task)
                .filter(|b| st.levels.iter().any(|l| l.id == b.id))
                .map(|b| b.key.clone()),
        })
        .collect();
    stack_brief(Some(&StackBrief {
        title: title_of(st.bottom),
        description: said(st.bottom.stack_description.as_deref()),
        levels,
    }))
}
