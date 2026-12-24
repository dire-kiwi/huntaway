//! What a change of a task comes to: which of its fields change with it, and whether it may be made.

use std::collections::BTreeMap;

use super::kind::{self, Thread, is_scratch};
use super::lanes::{Link, by_board, held_reason, is_merged, reaching, stack_state, stack_thread_heir, stack_waits, stacked_below, stacked_levels, start_task};
use super::repo::{Edit, Family, Index, NewRow, index, put};
use super::{checks, repo};
use crate::contract::types::{
    AssistantTaskMergeApproval, ConflictReason, NewTask, Project, Resolution, StartFrom, Status, Task, TaskKind, TaskPatch, TaskType, WorktreeState,
};
use crate::error::{Res, conflict, invalid};
use crate::platform::changes::Actor;
use crate::platform::text::some;

pub fn preview_for(template: &str, pr_url: Option<&str>) -> Option<String> {
    let (_, path) = pr_url?.strip_prefix("https://").or_else(|| pr_url?.strip_prefix("http://"))?.split_once('/')?;
    let mut parts = path.split('/');
    let (_owner, _repo) = (parts.next()?, parts.next()?);
    let n: String = (parts.next()? == "pull").then(|| parts.next())??.chars().take_while(char::is_ascii_digit).collect();
    (!n.is_empty()).then(|| template.replace("{pr}", &n))
}

/// Adds what follows from the changed fields.
pub fn derive(before: &Task, edit: &mut Edit, now: &str, previews: Option<&str>) {
    if let Some(previews) = previews
        && edit.has("pr_url")
        && !edit.has("preview_url")
    {
        let own = before.preview_url.is_some() && before.preview_url != preview_for(previews, before.pr_url.as_deref());
        let preview = preview_for(previews, edit.task.pr_url.as_deref());
        if !own && preview != before.preview_url {
            put!(edit.preview_url = preview);
        }
    }
    let status = edit.task.status;
    if edit.any(&["status", "resolution"]) {
        let done = status == Status::Done;
        let resolution = done.then(|| edit.task.resolution.unwrap_or(Resolution::Done));
        let done_at = if done { edit.task.done_at.clone().or_else(|| Some(now.to_owned())) } else { None };
        put!(edit.resolution = resolution);
        put!(edit.done_at = done_at);
    }
    if edit.has("status") && status == Status::Done && edit.task.restack.is_some() {
        put!(edit.restack = None);
    }
    if edit.any(&["status", "merging", "resolution"]) && edit.task.stack_run.is_some() {
        let t = &edit.task;
        if !(status == Status::ReadyForMerge || (status == Status::NeedsAttention && t.merging) || is_merged(t)) {
            put!(edit.stack_run = None);
        }
    }
    if edit.has("status") && !edit.has("remerge") && edit.task.remerge && !matches!(status, Status::InProgress | Status::NeedsAttention) {
        put!(edit.remerge = false);
    }
    if edit.any(&["status", "merging", "remerge"]) && edit.task.merge_approval.is_some() && !edit.task.merging && !edit.task.remerge {
        put!(edit.merge_approval = None);
    }
    if edit.has("status") && !edit.has("review_unread") {
        let into = status == Status::InReview;
        if into && before.status != Status::InReview {
            put!(edit.review_unread = Some(true));
        } else if !into && before.review_unread == Some(true) {
            put!(edit.review_unread = Some(false));
        }
    }
    if before.settled_at.is_some() && !edit.has("settled_at") {
        let into_attention = status == Status::NeedsAttention && before.status != Status::NeedsAttention;
        let new_attention = edit.task.attention_reason.is_some() && edit.task.attention_reason != before.attention_reason;
        if into_attention || new_attention || edit.task.running != before.running {
            put!(edit.settled_at = None);
        }
    }
}

/// What the project's settings say of a task's pull request before it may merge.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum PrApproval {
    #[default]
    NotRequired,
    Required {
        url: Option<String>,
        approved: bool,
        error: Option<String>,
    },
}

/// What git and GitHub say of a task, read before the change is made.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GitFacts {
    pub git_work: bool,
    pub worktree_folder_exists: bool,
    pub start_commit: Option<String>,
    pub pr_approval: PrApproval,
}

/// Whether a change needs those.
pub fn needs_git_facts(task: &Task, patch: &TaskPatch) -> bool {
    (patch.status == Some(Status::ReadyForMerge) && task.status != Status::ReadyForMerge && task.kind == TaskKind::Task)
        || (patch.merges_into.is_some() && task.branch.is_some())
        || (task.worktree_state == WorktreeState::Error && (patch.use_worktree.is_some() || patch.base_branch.is_some() || patch.start_from.is_some()))
}

#[derive(Default)]
pub struct UpdateFacts {
    pub project: Option<Project>,
    pub configs: Vec<String>,
    pub tasks: Vec<Task>,
    pub git: GitFacts,
    pub end_of_merge_queue: f64,
    /// The pen it goes in, when the change says one.
    pub pen: Option<Option<String>>,
    /// The key of the lead whose run works in this task's worktree.
    pub lead_holds: Option<String>,
}

fn lasting(kind: Thread) -> &'static str {
    match kind {
        Thread::Assistant => "the assistant",
        Thread::Pen => "a pen's thread",
        Thread::PensRoot => "the pens thread",
        Thread::Stack => "a stack's thread",
        Thread::Learning => "a learning thread",
        _ => "this thread",
    }
}

/// Makes a task merge into another, or into the base branch. What it starts from goes with it, unless that is kept.
pub fn retarget(edit: &mut Edit, target: Option<&Task>, tasks: &Index<'_>, start_commit: Option<&str>, keep_start: bool) {
    let old = edit.task.merges_into.take();
    let from_old = old.is_some() && start_task(&edit.task) == old.as_deref();
    put!(edit.merges_into = target.map(|t| t.id.clone()));
    if keep_start {
        return;
    }
    if edit.task.branch.is_none() {
        if edit.task.start_from.is_none() || from_old {
            put!(edit.start_from = target.map(|t| StartFrom::Task { task_id: t.id.clone() }));
            put!(edit.base_branch = None);
        }
        return;
    }
    let old = old.and_then(|id| tasks.get(id.as_str()).copied());
    let following = from_old || edit.task.base_branch.is_none() || old.is_none_or(|old| edit.task.base_branch == old.branch);
    if from_old {
        put!(edit.start_from = start_commit.map(|commit| StartFrom::Commit { commit: commit.to_owned() }));
    }
    if following {
        put!(edit.base_branch = target.and_then(|t| t.branch.clone()));
    }
}

fn new_target<'a>(
    before: &Task,
    given: Option<&String>,
    use_worktree: Option<bool>,
    facts: &'a UpdateFacts,
    tasks: &Index<'a>,
) -> Res<Option<Option<&'a Task>>> {
    let no = |why: &str| Err(invalid("merges_into", why));
    let Some(project) = facts.project.as_ref().filter(|_| before.kind == TaskKind::Task) else { return no("merges_into is for a task in a project") };
    let target = checks::merges_into(tasks, project, Some(before), given)?;
    if target.map(|t| t.id.as_str()) == before.merges_into.as_deref() {
        return Ok(None);
    }
    if target.is_some() && !use_worktree.unwrap_or(before.use_worktree || before.branch.is_some()) {
        return no("merges_into is for a task with a worktree");
    }
    if before.status == Status::Done {
        return no("the task is done, so what it merged into stays as it was");
    }
    if before.merging {
        return Err(conflict(ConflictReason::Merging, "the task is merging: move it out of Ready for merge to change what it merges into"));
    }
    Ok(Some(target))
}

pub struct Decision {
    pub edit: Edit,
    pub notes: Vec<String>,
}

#[allow(clippy::too_many_lines)] // One decision, in the order its refusals are given.
pub fn update(before: &Task, patch: &TaskPatch, facts: &UpdateFacts, actor: &Actor, now: &str) -> Res<Decision> {
    let kind = kind::of(before);
    let tasks = repo::index(&facts.tasks);
    let is_agent = matches!(actor, Actor::Agent(_));
    let is_user = matches!(actor, Actor::User | Actor::Device(_));

    if let Some(status) = patch.status {
        if is_agent || (is_user && patch.todos_override != Some(true)) {
            let items = checks::holding(before, status);
            if !items.is_empty() {
                return Err(conflict(ConflictReason::TodosUnfinished, checks::todos_refusal(&items, is_agent)));
            }
        }
        if status != before.status && kind.takes_status() && !kind.can_move_to(status) {
            return Err(invalid("status", format!("{} can't go to review, merge, Done or Backlog", lasting(kind))));
        }
        if status != before.status
            && before.status == Status::Todo
            && let Some(lead) = &facts.lead_holds
        {
            return Err(invalid("status", format!("its lead is working in it: {lead}'s run has its worktree, so move it once that run ends")));
        }
    }

    let mut edit = Edit::of(before);
    let timed = match &patch.remind_at {
        Some(given) => {
            put!(edit.remind_at = checks::remind_at(given.as_ref())?);
            edit.task.remind_at.is_some()
        }
        None => before.remind_at.is_some(),
    };
    if let Some(on) = patch.starred {
        put!(edit.starred = on);
    }
    if let Some(note) = &patch.reminder {
        put!(edit.reminder = checks::reminder(note.as_ref(), timed)?);
    } else if !timed && before.reminder.is_some() {
        put!(edit.reminder = None);
    }
    if let Some(title) = &patch.title {
        put!(edit.title = some(title).ok_or_else(|| invalid("title", "title must be a non-empty string"))?);
    }
    if let Some(pinned) = patch.title_pinned {
        put!(edit.title_pinned = pinned);
    } else if edit.task.title != before.title {
        put!(edit.title_pinned = true);
    }
    if let Some(text) = &patch.description {
        put!(edit.description = text.clone().unwrap_or_default());
    }
    if let Some(position) = patch.position {
        put!(edit.position = position);
    }
    if let Some(on) = patch.use_worktree {
        put!(edit.use_worktree = on);
    }
    if let Some(model) = &patch.model {
        put!(edit.model = model.clone());
    }
    if let Some(branch) = &patch.base_branch {
        put!(edit.base_branch = checks::base_branch(branch.as_ref())?);
    }
    let own_base = edit.has("base_branch") && edit.task.base_branch.is_some();
    if let Some(given) = &patch.start_from {
        let project = facts.project.as_ref().ok_or_else(|| invalid("start_from", "start_from is for a task in a project"))?;
        let start = checks::start_from(&tasks, project, Some(&before.id), given.as_ref())?;
        if start.is_some() && !edit.task.use_worktree {
            return Err(invalid("start_from", "start_from is for a task with a worktree"));
        }
        if start.is_some() && own_base {
            return Err(invalid("start_from", "give start_from or base_branch, not both"));
        }
        if let Some(branch) = &before.branch
            && start != before.start_from
        {
            return Err(conflict(ConflictReason::WorktreeMade, format!("the task's branch {branch} exists already, so it starts from where it did")));
        }
        if start.is_some() && !edit.has("base_branch") {
            put!(edit.base_branch = None);
        }
        put!(edit.start_from = start);
    } else if own_base && before.start_from.is_some() {
        put!(edit.start_from = None);
    }
    let worktree_settings = edit.any(&["use_worktree", "base_branch", "start_from"]);
    let target = match &patch.merges_into {
        Some(given) => new_target(before, given.as_ref(), patch.use_worktree, facts, &tasks)?,
        None => None,
    };

    if let Some(pen) = facts.pen.as_ref().filter(|p| **p != before.pen_id) {
        put!(edit.pen_id = pen.clone());
    }
    if let Some(labels) = &patch.labels {
        if before.kind != TaskKind::Task {
            return Err(invalid("labels", "only a task can have labels"));
        }
        put!(edit.labels = checks::labels(labels));
    }
    if patch.use_worktree == Some(true) {
        if before.project_id.is_none() {
            return Err(invalid("use_worktree", "a task without a project can't have a worktree"));
        }
        if kind.own_folder() {
            return Err(invalid("use_worktree", "a scratch task, or one that makes only documents, can't have a worktree"));
        }
    }
    if let Some(url) = &patch.preview_url {
        put!(edit.preview_url = checks::url("preview_url", url.as_ref())?);
    }
    if let Some(url) = &patch.pr_url {
        put!(edit.pr_url = checks::url("pr_url", url.as_ref())?);
    }
    if let Some(links) = &patch.external_links {
        put!(edit.external_links = checks::external_links(links.as_ref())?);
    }
    if let Some(effort) = patch.effort {
        put!(edit.effort = effort);
    }
    if let Some(mode) = patch.permission_mode {
        put!(edit.permission_mode = mode);
    }
    if let Some(config) = &patch.claude_config_id {
        if before.session_id.is_some() || before.running {
            return Err(conflict(ConflictReason::HasSession, "the agent has already started with its Claude config"));
        }
        if !facts.configs.contains(config) {
            return Err(invalid("claude_config_id", "claude_config_id must be one of the project's (or profile's) Claude configs"));
        }
        put!(edit.claude_config_id = Some(config.clone()));
    }
    if let Some(ids) = &patch.depends_on {
        if before.kind != TaskKind::Task {
            return Err(invalid("depends_on", "only tasks can have dependencies"));
        }
        put!(edit.depends_on = checks::dependencies(&tasks, Some(&before.id), before.project_id.as_deref(), ids)?);
    }
    let status = patch.status.unwrap_or(before.status);
    if let Some(resolution) = patch.resolution {
        if resolution.is_some() && status != Status::Done {
            return Err(invalid("resolution", "resolution can only be set on a done task"));
        }
        put!(edit.resolution = resolution);
    }
    if let Some(at) = &patch.done_at {
        if status != Status::Done {
            return Err(invalid("done_at", "done_at can only be set on a done task"));
        }
        put!(edit.done_at = Some(checks::rfc3339_utc(at).ok_or_else(|| invalid("done_at", "done_at must be an RFC 3339 time"))?));
    }

    let remerge = patch.remerge == Some(true);
    if remerge && !(before.merging && before.running && patch.status == Some(Status::InProgress)) {
        return Err(invalid("remerge", "remerge only takes a task out of the merge queue while its agent is merging it, with status in_progress"));
    }
    if remerge && before.merge_approval == Some(AssistantTaskMergeApproval::Pending) {
        return Err(invalid(
            "remerge",
            "the merge hasn't been approved yet, so it isn't in the merge queue to step out of: summarize what will be merged and end your turn",
        ));
    }

    let mut merge = patch.status == Some(Status::ReadyForMerge) && before.status != Status::ReadyForMerge && before.kind == TaskKind::Task;
    if let Some(status) = patch.status {
        put!(edit.status = status);
        if status != Status::NeedsAttention {
            put!(edit.attention_reason = None);
        }
        if status != Status::InProgress && before.waiting {
            put!(edit.waiting = false);
        }
        if merge || !matches!(status, Status::ReadyForMerge | Status::NeedsAttention) {
            put!(edit.merging = merge);
        }
        if merge && before.merge_approval != Some(AssistantTaskMergeApproval::Approved) {
            put!(edit.merge_approval = None);
        }
        if merge {
            put!(edit.stack_run = None);
        }
        if remerge {
            put!(edit.remerge = true);
        }
        if let Some(wait) = before.agent_wait.as_ref().filter(|_| status != before.status) {
            put!(edit.agent_wait = Some(crate::contract::types::AgentWait { moved_to: Some(status), ..wait.clone() }));
        }
        if status == Status::InReview && is_user {
            put!(edit.review_unread = Some(false));
        }
        if status == Status::NeedsAttention && before.status != Status::NeedsAttention && patch.settled.is_none() && is_user && before.settled_at.is_some() {
            edit.mark("settled_at");
        }
    }
    if let Some(unread) = patch.review_unread {
        put!(edit.review_unread = Some(unread));
    }
    match patch.settled {
        Some(true) if before.settled_at.is_none() => put!(edit.settled_at = Some(now.to_owned())),
        Some(false) if before.settled_at.is_some() => put!(edit.settled_at = None),
        _ => {}
    }

    let failed = before.worktree_state == WorktreeState::Error;
    let unmade = before.worktree_state == WorktreeState::None
        || (failed && before.branch.is_none() && (before.worktree_path.is_none() || !facts.git.worktree_folder_exists));
    if worktree_settings && failed && unmade {
        put!(edit.worktree_state = WorktreeState::None);
        put!(edit.worktree_error = None);
    }
    if worktree_settings && !unmade {
        return Err(conflict(ConflictReason::WorktreeMade, "tear down the worktree before changing worktree settings"));
    }
    if let Some(target) = target {
        let keep = edit.any(&["start_from", "base_branch"]);
        retarget(&mut edit, target, &tasks, facts.git.start_commit.as_deref(), keep);
    }
    if merge && before.running {
        return Err(conflict(ConflictReason::AgentRunning, "the agent is still running; wait for it to finish before moving the task to Ready for merge"));
    }

    let mut notes: Vec<String> = vec![];
    let incoming = || facts.tasks.iter().any(|t| t.merges_into.as_deref() == Some(&before.id) && t.kind == TaskKind::Task && !is_scratch(t));
    let has_work = || !kind.own_folder() && facts.project.as_ref().is_some_and(|p| p.is_git) && (facts.git.git_work || incoming());
    if merge && !has_work() {
        merge = false;
        edit.unmark("position");
        put!(edit.status = Status::Done);
        put!(edit.merging = false);
        notes.push(
            if kind == Thread::Scratch {
                "Nothing to merge (a scratch task has no repository), so it's done"
            } else if kind.own_folder() {
                "Nothing to merge (the board keeps the task's documents), so it's done"
            } else {
                "Nothing to merge (the task has no changes), so it's done"
            }
            .into(),
        );
    }
    if merge
        && !remerge
        && let PrApproval::Required { url, approved, error } = &facts.git.pr_approval
    {
        if patch.pr_url.is_none() && *url != before.pr_url {
            return Err(conflict(ConflictReason::ChangedMeanwhile, "the task's pull request changed meanwhile; try again"));
        }
        if let Some(error) = error {
            let why = format!("can't move the task to Ready for merge until its pull request is approved on GitHub: {error}");
            return Err(conflict(ConflictReason::PrNotApproved, why));
        }
        if !approved {
            return Err(conflict(
                ConflictReason::PrNotApproved,
                "the task's pull request has no approving review on GitHub yet, so it can't go to Ready for merge",
            ));
        }
    }
    if merge && !edit.has("position") {
        put!(edit.position = facts.end_of_merge_queue);
    }
    if remerge {
        notes.push("Stepped out of the merge queue to make changes; it rejoins the queue when its agent is done".into());
    }
    if merge && stack_waits(&facts.tasks, &edit.task) {
        let below = stacked_below(&facts.tasks, &edit.task).and_then(|l| l.task);
        let key = below.map_or("the task it lands after", |t| &t.key);
        notes.push(if matches!(stack_state(&facts.tasks, &edit.task), Link::Restack | Link::Conflict) {
            format!("Waits to be restacked onto where {key} went")
        } else {
            format!("Waits for {key}, which it lands after, to be merged")
        });
    }
    if let Some(target) = target {
        let place = target.map_or("the base branch", |t| &t.key);
        let and = if before.branch.is_some() { ": its pull request, if it has one, needs its base changed" } else { "" };
        notes.push(format!("Merges into {place} now{and}"));
    }
    if !edit.is_empty() {
        derive(before, &mut edit, now, facts.project.as_ref().and_then(|p| p.pr_preview_url.as_deref()));
    }
    Ok(Decision { edit, notes })
}

pub enum Place {
    Project(Box<Project>),
    Scratch,
    Group { group: String, projects: i64 },
}

pub struct CreateFacts {
    pub place: Place,
    pub profile_id: String,
    pub configs: Vec<String>,
    pub tasks: Vec<Task>,
}

pub fn create(input: &NewTask, facts: &CreateFacts, now: &str) -> Res<NewRow> {
    let description = input.description.clone().unwrap_or_default();
    let given = input.title.as_deref().and_then(some);
    let generate_title = given.is_none() && !description.trim().is_empty();
    let title = match given {
        Some(title) => title,
        None if generate_title => checks::placeholder_title(&description),
        None if matches!(facts.place, Place::Scratch) => "New scratch task".into(),
        None => return Err(invalid("title", "title or description is required")),
    };
    if let Place::Project(project) = &facts.place
        && project.archived_at.is_some()
    {
        return Err(conflict(ConflictReason::Archived, format!("the project \"{}\" is archived; unarchive it in the board's settings first", project.name)));
    }
    let status = input.status.unwrap_or(Status::Todo);
    let done = status == Status::Done;
    let resolution = if matches!(facts.place, Place::Group { .. }) { None } else { input.resolution.flatten() };
    if resolution.is_some() && !done {
        return Err(invalid("resolution", "resolution can only be set on a done task"));
    }
    let config = match input.claude_config_id.as_ref().and_then(Option::as_ref).filter(|c| !c.is_empty()) {
        None => facts.configs.first().cloned(),
        Some(id) if facts.configs.contains(id) => Some(id.clone()),
        Some(_) => return Err(invalid("claude_config_id", "claude_config_id must be one of the project's (or profile's) Claude configs")),
    };
    let depends_on = input.depends_on.as_deref().unwrap_or_default();
    let mut edit = Edit::of(&Task { profile_id: facts.profile_id.clone(), ..Task::default() });
    put!(edit.title = title);
    put!(edit.description = description);
    put!(edit.status = status);
    put!(edit.resolution = done.then(|| resolution.unwrap_or(Resolution::Done)));
    put!(edit.done_at = done.then(|| now.to_owned()));
    put!(edit.model = input.model.clone().flatten());
    put!(edit.effort = input.effort.flatten());
    put!(edit.output_style = input.output_style.clone().flatten().and_then(|s| some(&s)));
    put!(edit.claude_config_id = config);
    put!(edit.labels = checks::labels(input.labels.as_deref().unwrap_or_default()));
    put!(edit.external_links = checks::external_links(input.external_links.as_ref())?);
    put!(edit.fanout_id = checks::fanout(input.fanout_id.as_ref().and_then(Option::as_ref))?);
    put!(edit.use_worktree = false);

    let project = match &facts.place {
        Place::Scratch => {
            if input.use_worktree.flatten() == Some(true) || !depends_on.is_empty() {
                return Err(invalid("use_worktree", "a scratch task can't have a worktree or dependencies"));
            }
            put!(edit.task_type = Some(TaskType::Scratch));
            return Ok(NewRow { family: Family::Scratch, edit, generate_title });
        }
        Place::Group { group, projects } => {
            let group = some(group).filter(|_| *projects > 0).ok_or_else(|| invalid("group", "group must name a group of the profile's projects"))?;
            if !depends_on.is_empty() {
                return Err(invalid("depends_on", "a group task can't have dependencies"));
            }
            if input.task_type.as_ref().and_then(Option::as_deref) == Some("scratch") {
                return Err(invalid("task_type", "a group task can't be a scratch task"));
            }
            put!(edit.group_name = Some(group));
            return Ok(NewRow { family: Family::Group, edit, generate_title });
        }
        Place::Project(project) => project,
    };
    let tasks = index(&facts.tasks);
    let task_type = input.task_type.as_ref().and_then(Option::as_deref).map(TaskType::read);
    if task_type == Some(None) {
        return Err(invalid("task_type", "task_type can only be scratch"));
    }
    let task_type = task_type.flatten();
    let use_worktree = task_type.is_none() && input.use_worktree.flatten().unwrap_or(project.use_worktrees && project.is_git);
    let start = checks::start_from(&tasks, project, None, input.start_from.as_ref().and_then(Option::as_ref))?;
    if start.is_some() && !use_worktree {
        return Err(invalid("start_from", "start_from is for a task with a worktree"));
    }
    let target = checks::merges_into(&tasks, project, None, input.merges_into.as_ref().and_then(Option::as_ref))?;
    if target.is_some() && !use_worktree {
        return Err(invalid("merges_into", "merges_into is for a task with a worktree"));
    }
    edit.task.project_id = Some(project.id.clone());
    put!(edit.use_worktree = use_worktree);
    put!(edit.task_type = task_type);
    put!(edit.depends_on = checks::dependencies(&tasks, None, Some(&project.id), depends_on)?);
    put!(edit.start_from = start.or_else(|| target.map(|t| StartFrom::Task { task_id: t.id.clone() })));
    put!(edit.merges_into = target.map(|t| t.id.clone()));
    Ok(NewRow { family: Family::Project, edit, generate_title })
}

/// How the project's other tasks change when one is deleted.
pub fn deleted(gone: &Task, tasks: &[Task]) -> Vec<Edit> {
    let others: Vec<Task> = tasks.iter().filter(|t| t.id != gone.id).cloned().collect();
    let mut out: BTreeMap<usize, Edit> = BTreeMap::new();
    let at = |id: &str| others.iter().position(|t| t.id == id);
    let mut change = |i: usize, f: &dyn Fn(&mut Edit)| f(out.entry(i).or_insert_with(|| Edit::of(&others[i])));
    let heir = stack_thread_heir(&others, &gone.id).map(|t| t.id.clone());
    for (i, t) in others.iter().enumerate() {
        if t.depends_on.contains(&gone.id) {
            change(i, &|e| put!(e.depends_on = t.depends_on.iter().filter(|d| **d != gone.id).cloned().collect()));
        }
        if heir.is_some() && t.task_type == Some(TaskType::Stack) && t.parent_id.as_ref() == Some(&gone.id) {
            change(i, &|e| put!(e.parent_id = heir.clone()));
        }
    }
    if is_merged(gone) {
        let index = index(&others);
        let mut onward = gone.merges_into.as_deref().and_then(|id| index.get(id).copied());
        for _ in 0..16 {
            let Some(merged) = onward.filter(|t| is_merged(t)) else { break };
            onward = merged.merges_into.as_deref().and_then(|id| index.get(id).copied());
        }
        let next = onward.filter(|t| t.status != Status::Done);
        for (i, x) in others.iter().enumerate() {
            if x.merges_into.as_ref() != Some(&gone.id) || x.kind != TaskKind::Task || (x.status == Status::Done && !is_merged(x)) {
                continue;
            }
            change(i, &|e| {
                put!(e.merges_into = next.map(|t| t.id.clone()));
                if x.status != Status::Done && x.branch.is_some() && (x.base_branch.is_none() || x.base_branch == gone.branch) {
                    put!(e.base_branch = next.and_then(|t| t.branch.clone()).or_else(|| gone.base_branch.clone()));
                }
            });
        }
    } else {
        let held = reaching(&others, &gone.id).into_iter().map(|t| (t, false));
        for (x, stacked) in held.chain(stacked_levels(&others, &gone.id).into_iter().map(|t| (t, true))) {
            let Some(i) = at(&x.id).filter(|_| x.status != Status::Done && x.kind == TaskKind::Task && !x.running) else { continue };
            change(i, &|e| {
                put!(e.status = Status::NeedsAttention);
                put!(e.attention_reason = Some(held_reason(Some(&gone.key), true, stacked)));
                put!(e.merging = false);
                put!(e.remerge = false);
                put!(e.merge_approval = None);
            });
        }
    }
    let mut out: Vec<Edit> = out.into_values().collect();
    out.sort_by(|a, b| by_board(&&a.task, &&b.task));
    out
}

#[cfg(test)]
mod tests {
    use super::super::lanes::tests::task;
    use super::*;
    use crate::contract::types::{Todo, TodoStatus};

    const NOW: &str = "2026-01-01T00:00:00.000Z";

    fn project() -> Project {
        Project { id: "p".into(), key: "HE".into(), name: "P".into(), is_git: true, use_worktrees: true, ..Project::default() }
    }
    fn of(id: &str) -> Task {
        Task { project_id: Some("p".into()), ..task(id) }
    }
    fn facts(tasks: Vec<Task>, git_work: bool) -> UpdateFacts {
        UpdateFacts { project: Some(project()), tasks, git: GitFacts { git_work, ..GitFacts::default() }, end_of_merge_queue: 9.0, ..UpdateFacts::default() }
    }
    fn to(status: Status) -> TaskPatch {
        TaskPatch { status: Some(status), ..TaskPatch::default() }
    }

    #[test]
    fn a_task_with_work_joins_the_merge_queue() {
        let t = Task { status: Status::InReview, review_unread: Some(true), ..of("a") };
        let d = update(&t, &to(Status::ReadyForMerge), &facts(vec![t.clone()], true), &Actor::User, NOW).unwrap();
        let after = &d.edit.task;
        assert_eq!((after.status, after.merging, after.position, after.review_unread), (Status::ReadyForMerge, true, 9.0, Some(false)));
        assert!(d.notes.is_empty());
        let d = update(&t, &to(Status::ReadyForMerge), &facts(vec![t.clone()], false), &Actor::User, NOW).unwrap();
        assert_eq!((d.edit.task.status, d.edit.task.resolution, d.edit.task.done_at.as_deref()), (Status::Done, Some(Resolution::Done), Some(NOW)));
        assert_eq!(d.notes, ["Nothing to merge (the task has no changes), so it's done"]);
    }

    #[test]
    fn unfinished_work_keeps_it_in_progress() {
        let todo = Todo { text: "test it".into(), status: TodoStatus::InProgress };
        let t = Task { status: Status::InProgress, todos: vec![todo], ..of("a") };
        let refused = |actor: &Actor, patch: &TaskPatch| update(&t, patch, &facts(vec![], true), actor, NOW).map(|_| ()).map_err(|e| e.text());
        let why = refused(&Actor::User, &to(Status::InReview)).unwrap_err();
        assert!(why.starts_with("the task's todo list has 1 unfinished item,") && why.contains("- [in progress] test it"), "{why}");
        let anyway = TaskPatch { todos_override: Some(true), ..to(Status::InReview) };
        assert_eq!(refused(&Actor::User, &anyway), Ok(()));
        assert!(refused(&Actor::Agent(None), &anyway).is_err());
        assert_eq!(refused(&Actor::Board, &to(Status::InReview)), Ok(()));
    }

    #[test]
    fn it_can_merge_into_another() {
        let target = Task { number: 2, branch: Some("ia/he-2".into()), ..of("b") };
        let t = of("a");
        let patch = TaskPatch { merges_into: Some(Some("HE-2".into())), ..TaskPatch::default() };
        let d = update(&t, &patch, &facts(vec![t.clone(), target.clone()], false), &Actor::User, NOW).unwrap();
        assert_eq!(d.edit.task.merges_into.as_deref(), Some("b"));
        assert_eq!(d.edit.task.start_from, Some(StartFrom::Task { task_id: "b".into() }));
        assert_eq!(d.notes, ["Merges into T-b now"]);
        // One with a branch keeps where it started, and follows the other's branch.
        let made = Task { branch: Some("ia/he-1".into()), ..t };
        let d = update(&made, &patch, &facts(vec![made.clone(), target], false), &Actor::User, NOW).unwrap();
        assert_eq!((d.edit.task.start_from, d.edit.task.base_branch.as_deref()), (None, Some("ia/he-2")));
    }

    #[test]
    fn a_new_task() {
        let input = NewTask { description: Some("Do it\nwell".into()), ..NewTask::default() };
        let facts = CreateFacts { place: Place::Project(Box::new(project())), profile_id: "me".into(), configs: vec!["c".into()], tasks: vec![] };
        let row = create(&input, &facts, NOW).unwrap();
        let t = &row.edit.task;
        assert_eq!((t.title.as_str(), row.generate_title, t.use_worktree, t.claude_config_id.as_deref()), ("Do it", true, true, Some("c")));
        assert_eq!(row.edit.cols().unwrap().get("labels"), Some(&rusqlite::types::Value::Text("[]".into())));
        assert_eq!(create(&NewTask::default(), &facts, NOW).unwrap_err().text(), "title or description is required");
    }

    #[test]
    fn what_merged_into_a_deleted_task_needs_a_place() {
        let into = Task { merges_into: Some("a".into()), merging: true, status: Status::ReadyForMerge, ..of("b") };
        let after = Task { depends_on: vec!["a".into(), "b".into()], ..of("c") };
        let edits = deleted(&of("a"), &[of("a"), into, after]);
        assert_eq!(edits.len(), 2);
        assert_eq!((edits[0].task.status, edits[0].task.merging), (Status::NeedsAttention, false));
        assert_eq!(edits[0].task.attention_reason.as_deref(), Some("T-a, which this task merges into, was deleted: choose where it merges now"));
        assert_eq!(edits[1].task.depends_on, ["b"]);
    }

    #[test]
    fn a_preview_follows_its_pull_request() {
        let template = "https://pr-{pr}.example";
        assert_eq!(preview_for(template, Some("https://github.com/o/r/pull/12/files")).as_deref(), Some("https://pr-12.example"));
        assert_eq!(preview_for(template, Some("https://github.com/o/r/issues/12")), None);
        let t = of("a");
        let mut edit = Edit::of(&t);
        put!(edit.pr_url = Some("https://github.com/o/r/pull/7".into()));
        derive(&t, &mut edit, NOW, Some(template));
        assert_eq!(edit.task.preview_url.as_deref(), Some("https://pr-7.example"));
    }
}
