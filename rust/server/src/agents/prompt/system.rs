//! An agent's system prompt: what its thread is for, then the notes on what else it can use.

use super::mentions::grants;
use super::{Files, key_of};
use crate::contract::types::{Profile, Project, StartFrom, Task, WorktreeState};
use crate::prompts::a2ui_note::a2ui_note;
use crate::prompts::assistant::{AssistantFacts, AssistantProject, assistant};
use crate::prompts::board_tools::CONFIG_CHANGES_NOTE;
use crate::prompts::browser_note::browser_note;
use crate::prompts::code_task::{self, CodeTaskFacts, CodeTaskFactsProject, CodeTaskFactsTarget, Github, StackLevel};
use crate::prompts::codex_plan_mode::CODEX_PLAN_MODE;
use crate::prompts::desktop_note::desktop_note;
use crate::prompts::docs_note::docs_note;
use crate::prompts::documents_only::{
    DocumentsOnlyFacts, DocumentsOnlyFactsGroup, DocumentsOnlyFactsGroupProjectsOne, DocumentsOnlyFactsProject, documents_only,
};
use crate::prompts::github::{codex_github_note, github_note};
use crate::prompts::group::{GroupFacts, GroupFactsProjectsOne, group};
use crate::prompts::labels::labels;
use crate::prompts::learning::{LearningFacts, LearningFactsProject, learning_thread};
use crate::prompts::pen::{PenFacts, pen};
use crate::prompts::pens::{PensFacts, pens};
use crate::prompts::profiles_note::profiles_note;
use crate::prompts::review_thread::{ReviewThreadFacts, ReviewThreadFactsWorktree, review_thread};
use crate::prompts::routine::{RoutineFacts, routine};
use crate::prompts::scratch::{ScratchFacts, ScratchFactsProject, scratch};
use crate::prompts::set_note::SetBrief;
use crate::prompts::spaces_note::spaces_note;
use crate::prompts::stack_thread::{StackThreadFacts, StackThreadFactsProject, stack_thread};
use crate::prompts::temp_folder::temp_folder;
use crate::tasks::kind::Thread;

/// All that a system prompt is made of.
#[derive(Clone, Debug, Default)]
pub struct Facts {
    pub task: Task,
    pub project: Option<Project>,
    /// The task a review, a summary or a workflow's step is of.
    pub parent: Option<Task>,
    pub group: Vec<Project>,
    pub docs: Files,
    /// The open task it merges into.
    pub target: Option<Task>,
    pub codex: bool,
    pub acp: bool,
    pub plan: bool,
    pub profile: Profile,
    pub profiles: Vec<Profile>,
    pub github_account: Option<String>,
    /// What the pen, the stack or the assistant's memory is now, after everything else.
    pub pen: String,
    pub stack_brief: String,
    pub memory: String,
    pub stack_level: Option<StackLevel>,
    pub set: Option<SetBrief>,
    pub builder: Option<String>,
    pub learning_projects: Vec<Project>,
    pub assistant_project: Option<AssistantProject>,
    pub github: Option<Github>,
    pub gh_tools: bool,
    pub board_pr: bool,
    pub docs_tools: bool,
    pub desktop_host: Option<String>,
    pub spaces_host: Option<String>,
    pub browser_tools: bool,
    pub a2ui: bool,
    pub tmp: Option<String>,
}

fn under_task(role: &str, c: &Facts) -> String {
    let parent = c.parent.as_ref();
    let ready = parent.filter(|p| p.worktree_state == WorktreeState::Ready);
    review_thread(&ReviewThreadFacts {
        role: role.into(),
        key: format!("{}-{}", c.project.as_ref().map_or("T", |p| &p.key), parent.map_or(0, |p| p.number)),
        title: parent.map_or_else(|| "?".into(), |p| p.title.clone()),
        worktree: ready.map(|p| ReviewThreadFactsWorktree { path: p.worktree_path.clone(), branch: p.branch.clone() }),
    })
}

fn code(c: &Facts) -> String {
    let t = &c.task;
    let start = |s: &StartFrom| match s {
        StartFrom::Branch { .. } => "branch",
        StartFrom::Task { .. } => "task",
        StartFrom::PullRequest { .. } => "pull_request",
        StartFrom::Commit { .. } => "commit",
    };
    code_task::code_task(&CodeTaskFacts {
        key: c.project.as_ref().map_or_else(|| "T".into(), |p| p.key.clone()),
        number: t.number,
        title: t.title.clone(),
        project: c.project.as_ref().map(|p| CodeTaskFactsProject { name: p.name.clone(), repo_path: p.repo_path.clone(), base_branch: p.base_branch.clone() }),
        pull_requests: c.project.as_ref().is_none_or(|p| p.pull_requests),
        worktree_path: t.worktree_path.clone(),
        branch: t.branch.clone(),
        base_branch: t.base_branch.clone(),
        start_from: t.start_from.as_ref().map(|s| code_task::StartFrom { r#type: start(s).into() }),
        merges_into: t.merges_into.clone(),
        github_stack: t.github_stack,
        target: c.target.as_ref().map(|x| CodeTaskFactsTarget { number: x.number, title: x.title.clone(), branch: x.branch.clone() }),
        github: c.github.clone(),
        gh_tools: c.gh_tools,
        board_pr: c.board_pr,
        stack: c.stack_level.clone(),
        set: c.set.clone(),
    })
}

fn learning(c: &Facts, key: String) -> String {
    let told = |p: &Project| LearningFactsProject { name: p.name.clone(), key: p.key.clone(), id: p.id.clone(), repo_path: p.repo_path.clone() };
    learning_thread(&LearningFacts {
        key,
        id: c.task.id.clone(),
        subject: c.task.title.clone(),
        project: c.project.as_ref().map(told),
        acp: c.acp,
        builder: c.builder.clone().filter(|_| !c.codex),
        reads: Some(c.learning_projects.iter().map(told).collect()),
    })
}

fn document(c: &Facts, key: String) -> String {
    let in_group = |p: &Project| DocumentsOnlyFactsGroupProjectsOne { name: p.name.clone(), key: p.key.clone(), repo_path: p.repo_path.clone() };
    documents_only(&DocumentsOnlyFacts {
        key,
        title: c.task.title.clone(),
        id: c.task.id.clone(),
        files: c.docs.clone(),
        project: c.project.as_ref().map(|p| DocumentsOnlyFactsProject { name: p.name.clone(), repo_path: p.repo_path.clone() }),
        group: c.task.group_name.clone().map(|name| DocumentsOnlyFactsGroup { name, projects: c.group.iter().map(in_group).collect() }),
    })
}

/// What a thread of this kind is told it is for.
pub fn base(kind: Thread, c: &Facts) -> String {
    let t = &c.task;
    let (number, id, title, project) = (t.number, t.id.clone(), t.title.clone(), c.project.as_ref());
    let key = key_of(kind, t, project, number);
    let own = match kind {
        Thread::Code => code(c),
        Thread::Document => return document(c, key),
        Thread::Scratch => scratch(&ScratchFacts {
            key,
            title,
            id,
            shared_folder: t.work_dir.is_some(),
            project: project.map(|p| ScratchFactsProject { name: p.name.clone(), key: p.key.clone(), id: p.id.clone(), repo_path: p.repo_path.clone() }),
        }),
        Thread::Group => {
            let one = |p: &Project| GroupFactsProjectsOne { name: p.name.clone(), key: p.key.clone(), id: p.id.clone(), repo_path: p.repo_path.clone() };
            group(&GroupFacts { number, title, id, group: t.group_name.clone().unwrap_or_default(), projects: c.group.iter().map(one).collect() })
        }
        Thread::Assistant => {
            assistant(&AssistantFacts { number, id, work_dir: t.work_dir.clone(), codex: c.codex, acp: Some(c.acp), project: c.assistant_project.clone() })
        }
        Thread::Routine => routine(&RoutineFacts { number, id, parent_id: t.parent_id.clone().unwrap_or_default(), work_dir: t.work_dir.clone() }),
        Thread::PensRoot => pens(&PensFacts { number, id, codex: c.codex, acp: Some(c.acp) }),
        Thread::Pen => pen(&PenFacts { number, id, codex: c.codex, acp: Some(c.acp) }),
        Thread::Stack => {
            let project = project.map(|p| StackThreadFactsProject { name: p.name.clone(), repo_path: p.repo_path.clone() });
            stack_thread(&StackThreadFacts { key, title, id, project })
        }
        Thread::Learning => learning(c, key),
        Thread::Review => under_task("review", c),
        Thread::Summary => under_task("summary", c),
        Thread::WorkflowStep => under_task("workflow", c),
    };
    own + &labels(&c.docs)
}

pub fn system(kind: Thread, c: &Facts) -> String {
    let under = matches!(kind, Thread::Review | Thread::Summary | Thread::WorkflowStep);
    let host = |h: &Option<String>| h.clone().filter(|h| !h.is_empty());
    let mut s = base(kind, c);
    let mut add = |when: bool, note: &dyn Fn() -> String| {
        if when {
            s += &note();
        }
    };
    add(c.codex && c.plan, &|| CODEX_PLAN_MODE.into());
    add(c.gh_tools, &|| if c.codex { codex_github_note(&c.github_account, c.acp) } else { github_note(&c.github_account) });
    add(c.docs_tools && !under, &|| docs_note(c.codex));
    add(host(&c.desktop_host).is_some(), &|| desktop_note(c.codex, &host(&c.desktop_host).unwrap_or_default()));
    add(host(&c.spaces_host).is_some(), &|| spaces_note(c.codex, &host(&c.spaces_host).unwrap_or_default()));
    add(c.browser_tools, &|| browser_note(c.codex));
    add(c.a2ui && !under, &|| a2ui_note(c.codex));
    add(c.tmp.is_some(), &|| temp_folder(c.tmp.as_ref().unwrap_or(&String::new()), under));
    add(!under && !matches!(kind, Thread::Assistant | Thread::Routine), &|| CONFIG_CHANGES_NOTE.into());
    add(!under, &|| {
        let others = |open: bool| {
            let is = |p: &&Profile| p.id != c.profile.id && grants(p, &c.profile.name) == open;
            c.profiles.iter().filter(is).map(|p| p.name.clone()).collect::<Vec<_>>()
        };
        profiles_note(&c.profile.name, &others(true), &others(false))
    });
    s + &c.pen + &c.stack_brief + &c.memory
}
