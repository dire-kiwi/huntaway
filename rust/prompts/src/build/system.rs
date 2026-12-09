//! What a run is told on top of its agent's own system prompt (agents/prompts/system.ts): Claude Code's
//! `--append-system-prompt-file`, or Codex's developer instructions. A match over `ThreadKind`.

use super::context::{PromptContext, ThreadKind, grants, key_prefix};
use crate::texts::code_task::{CodeProject, CodeTaskFacts, code_task};
use crate::texts::documents::{
    DocumentsGroup, DocumentsGroupProject, DocumentsOnlyFacts, DocumentsProject, documents_only,
    labels,
};
use crate::texts::learning::{LearningFacts, LearningProject, learning_thread};
use crate::texts::notes::{
    CODEX_PLAN_MODE, a2ui_note, browser_note, codex_github_note, desktop_note, docs_note,
    github_note, profiles_note, spaces_note, temp_folder,
};
use crate::texts::stack::{StackProject, StackThreadFacts, stack_thread};
use crate::texts::threads::{
    AssistantFacts, GroupFacts, GroupProject, PenFacts, ReviewRole, ReviewThreadFacts,
    RoutineFacts, ScratchFacts, ScratchProject, Worktree, assistant, group, pen, pens,
    review_thread, routine, scratch,
};

fn key_of(kind: ThreadKind, c: &PromptContext, number: i64) -> String {
    format!(
        "{}-{number}",
        key_prefix(kind, c.task.group_name.as_deref(), c.project.as_ref())
    )
}

fn under_task(role: ReviewRole, c: &PromptContext) -> String {
    let parent = c.parent.as_ref();
    review_thread(&ReviewThreadFacts {
        role,
        key: format!(
            "{}-{}",
            c.project.as_ref().map_or("T", |p| p.key.as_str()),
            parent.map_or(0, |p| p.number)
        ),
        title: parent.map_or("?", |p| p.title.as_str()).to_string(),
        worktree: parent.filter(|p| p.worktree_ready).map(|p| Worktree {
            path: p.worktree_path.clone(),
            branch: p.branch.clone(),
        }),
    })
}

/// Each kind's own prompt, from who it is to how it finishes.
fn own_prompt(kind: ThreadKind, c: &PromptContext) -> String {
    let t = &c.task;
    let project = c.project.as_ref();
    match kind {
        ThreadKind::Code => code_task(&CodeTaskFacts {
            key: project.map_or("T", |p| p.key.as_str()).to_string(),
            number: t.number,
            title: t.title.clone(),
            project: project.map(|p| CodeProject {
                name: p.name.clone(),
                repo_path: p.repo_path.clone(),
                base_branch: p.base_branch.clone(),
            }),
            pull_requests: project.is_none_or(|p| p.pull_requests),
            worktree_path: t.worktree_path.clone(),
            branch: t.branch.clone(),
            base_branch: t.base_branch.clone(),
            start_from: t.start_from.clone(),
            merges_into: t.merges_into.clone(),
            github_stack: t.github_stack,
            target: c.target.clone(),
            github: c.github.clone(),
            gh_tools: c.gh_tools,
            board_pr: c.board_pr,
            stack: c.stack_level.clone(),
            set: c.set.clone(),
        }),
        ThreadKind::Document => documents_only(&DocumentsOnlyFacts {
            key: key_of(kind, c, t.number),
            title: t.title.clone(),
            id: t.id.clone(),
            files: c.docs.clone(),
            project: project.map(|p| DocumentsProject {
                name: p.name.clone(),
                repo_path: p.repo_path.clone(),
            }),
            group: t.group_name.as_ref().map(|name| DocumentsGroup {
                name: name.clone(),
                projects: c
                    .group
                    .iter()
                    .map(|g| DocumentsGroupProject {
                        name: g.name.clone(),
                        key: g.key.clone(),
                        repo_path: g.repo_path.clone(),
                    })
                    .collect(),
            }),
        }),
        ThreadKind::Scratch => scratch(&ScratchFacts {
            key: key_of(kind, c, t.number),
            title: t.title.clone(),
            id: t.id.clone(),
            shared_folder: t.work_dir.is_some(),
            project: project.map(|p| ScratchProject {
                name: p.name.clone(),
                key: p.key.clone(),
                id: p.id.clone(),
                repo_path: p.repo_path.clone(),
            }),
        }),
        ThreadKind::Group => group(&GroupFacts {
            number: t.number,
            title: t.title.clone(),
            id: t.id.clone(),
            group: t.group_name.clone().unwrap_or_default(),
            projects: c
                .group
                .iter()
                .map(|g| GroupProject {
                    name: g.name.clone(),
                    key: g.key.clone(),
                    id: g.id.clone(),
                    repo_path: g.repo_path.clone(),
                })
                .collect(),
        }),
        ThreadKind::Assistant => assistant(&AssistantFacts {
            number: t.number,
            id: t.id.clone(),
            work_dir: t.work_dir.clone(),
            codex: c.codex,
            acp: c.acp,
        }),
        ThreadKind::Routine => routine(&RoutineFacts {
            number: t.number,
            id: t.id.clone(),
            parent_id: t.parent_id.clone().unwrap_or_default(),
            work_dir: t.work_dir.clone(),
        }),
        ThreadKind::PensRoot => pens(&PenFacts {
            number: t.number,
            id: t.id.clone(),
            codex: c.codex,
            acp: c.acp,
        }),
        ThreadKind::Pen => pen(&PenFacts {
            number: t.number,
            id: t.id.clone(),
            codex: c.codex,
            acp: c.acp,
        }),
        ThreadKind::Stack => stack_thread(&StackThreadFacts {
            key: key_of(kind, c, t.number),
            title: t.title.clone(),
            id: t.id.clone(),
            project: project.map(|p| StackProject {
                name: p.name.clone(),
                repo_path: p.repo_path.clone(),
            }),
        }),
        ThreadKind::Learning => learning_thread(&LearningFacts {
            key: key_of(kind, c, t.number),
            id: t.id.clone(),
            subject: t.title.clone(),
            project: project.map(|p| LearningProject {
                name: p.name.clone(),
                key: p.key.clone(),
                id: p.id.clone(),
                repo_path: p.repo_path.clone(),
            }),
            acp: c.acp == Some(true),
            builder: if c.codex { None } else { c.builder.clone() },
            reads: c
                .learning_projects
                .iter()
                .map(|p| LearningProject {
                    name: p.name.clone(),
                    key: p.key.clone(),
                    id: p.id.clone(),
                    repo_path: p.repo_path.clone(),
                })
                .collect(),
        }),
        ThreadKind::Review => under_task(ReviewRole::Review, c),
        ThreadKind::Summary => under_task(ReviewRole::Summary, c),
        ThreadKind::WorkflowStep => under_task(ReviewRole::Workflow, c),
    }
}

/// What a thread's agent is told, in paragraphs separated by blank lines (`instructions` adds more): its kind's own
/// prompt, then what its labels ask for (a task that makes only documents was told already).
pub fn base_prompt(kind: ThreadKind, c: &PromptContext) -> String {
    let own = own_prompt(kind, c);
    if kind == ThreadKind::Document {
        own
    } else {
        own + &labels(&c.docs)
    }
}

/// What a run is told after `base`: Codex's plan mode, GitHub, the docs, desktop and spaces servers, its temp folder,
/// which profiles' boards it reaches, a pen thread's pen, a stack thread's stack and the assistant's memory (last).
pub fn instructions(base: &str, kind: ThreadKind, c: &PromptContext) -> String {
    let mut s = base.to_string();
    let under = kind.is_under_task();
    if c.codex && c.plan {
        s += CODEX_PLAN_MODE;
    }
    if c.gh_tools && c.codex {
        s += &codex_github_note(c.github_account.as_deref(), c.acp == Some(true));
    } else if c.gh_tools {
        s += &github_note(c.github_account.as_deref());
    }
    if c.docs_tools && !under {
        s += &docs_note(c.codex);
    }
    if let Some(host) = c.desktop_host.as_deref().filter(|h| !h.is_empty()) {
        s += &desktop_note(c.codex, host);
    }
    if let Some(host) = c.spaces_host.as_deref().filter(|h| !h.is_empty()) {
        s += &spaces_note(c.codex, host);
    }
    if c.browser_tools {
        s += &browser_note(c.codex);
    }
    if c.a2ui && !under {
        s += &a2ui_note(c.codex);
    }
    if let Some(tmp) = &c.tmp {
        s += &temp_folder(tmp, under);
    }
    // Which profiles' boards it can't use, so it asks rather than make a project that may be there.
    if !under {
        let others: Vec<_> = c.profiles.iter().filter(|p| p.id != c.profile.id).collect();
        let shared: Vec<&str> = others
            .iter()
            .filter(|p| grants(p, &c.profile.name))
            .map(|p| p.name.as_str())
            .collect();
        let closed: Vec<&str> = others
            .iter()
            .filter(|p| !grants(p, &c.profile.name))
            .map(|p| p.name.as_str())
            .collect();
        s += &profiles_note(&c.profile.name, &shared, &closed);
    }
    s += &c.pen;
    s += &c.stack_brief;
    s += &c.memory;
    s
}

/// The whole of what a run of a thread of `kind` is told on top of its agent's own system prompt.
pub fn system_prompt(kind: ThreadKind, c: &PromptContext) -> String {
    instructions(&base_prompt(kind, c), kind, c)
}
