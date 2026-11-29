//! The rules of a task's changes (apps/server/src/tasks/decide.ts; docs/plan/06-server.md, Tasks), as plain functions
//! of the rows they read: what an update writes ([`decide_update`]), what a new task is ([`decide_create`]), what a
//! deletion changes on the others ([`decide_deleted`]), and what follows from any write ([`derive_columns`]). Nothing
//! here does I/O: what a rule needs from other tables or from git and GitHub comes in its facts.

use huntaway_platform::changes::Actor;
use huntaway_protocol::contracts::{
    AgentWait, ConflictReason, NewTask, Resolution, StartFrom, Status, Task, TaskKind,
    TaskMergeApproval, TaskPatch, TaskType, WorktreeState,
};
use huntaway_protocol::domain::thread_kind::{
    ThreadKind, ThreadKindFields, can_move_to, takes_status, thread_kind_of,
};
use huntaway_protocol::errors::RpcError;

use super::checks::{
    Marks, TaskIndex, check_base_branch, check_dependencies, check_external_links, check_fanout,
    check_marks, check_merges_into, check_start_from, check_url, holding, index_tasks, invalid,
    is_scratch, merged, order_labels, placeholder_title, rfc3339_utc, todos_refusal,
};
use super::columns::{TaskColumns, review_unread, with_columns};
use super::facts::{CreateFacts, Decision, NewRow, NumberFamily, Place, PrApproval, UpdateFacts};
use super::lanes::{
    held_reason, reaching, stack_thread_heir, stack_waits, stacked_below, stacked_levels,
};

fn conflict(reason: ConflictReason, detail: impl Into<String>) -> RpcError {
    RpcError::Conflict {
        reason,
        detail: detail.into(),
    }
}

/// Whether two places to start from are the same one.
pub fn same_start(a: Option<&StartFrom>, b: Option<&StartFrom>) -> bool {
    match (a, b) {
        (None, None) => true,
        (None, _) | (_, None) => false,
        (Some(a), Some(b)) => match (a, b) {
            (StartFrom::Branch { branch: x }, StartFrom::Branch { branch: y }) => x == y,
            (StartFrom::Task { task_id: x }, StartFrom::Task { task_id: y }) => x == y,
            (StartFrom::Commit { commit: x }, StartFrom::Commit { commit: y }) => x == y,
            (
                StartFrom::PullRequest { number: n, repo: r },
                StartFrom::PullRequest { number: m, repo: s },
            ) => n == m && r == s,
            _ => false,
        },
    }
}

/// The preview of pull request `pr_url` (`…/pull/<n>`) by the project's template, if both are there.
pub fn preview_for(template: &str, pr_url: Option<&str>) -> Option<String> {
    static RE: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"^https?://[^/]+/[^/]+/[^/]+/pull/(\d+)").expect("a regex")
    });
    let n = RE.captures(pr_url?)?.get(1)?.as_str().to_owned();
    Some(template.replace("{pr}", &n))
}

// ---- derived columns -------------------------------------------------------------------------------------------

/// What follows from `columns` written over `before`, whoever writes them (huntaway's db/tasks/write.ts
/// `update_task`); see decide.ts `deriveColumns`. Returns `columns` with those added.
pub fn derive_columns(
    before: &Task,
    columns: TaskColumns,
    now: &str,
    previews: Option<&str>,
) -> TaskColumns {
    let mut out = columns.clone();
    if let Some(previews) = previews
        && columns.pr_url.is_some()
        && columns.preview_url.is_none()
    {
        let own = before.preview_url.is_some()
            && before.preview_url != preview_for(previews, before.pr_url.as_deref());
        let preview = preview_for(previews, columns.pr_url.clone().flatten().as_deref());
        if !own && preview != before.preview_url {
            out.preview_url = Some(preview);
        }
    }
    let after = |out: &TaskColumns| with_columns(before, out);
    if columns.status.is_some() || columns.resolution.is_some() {
        let t = after(&out);
        if t.status == Status::Done {
            out.resolution = Some(Some(t.resolution.unwrap_or(Resolution::Done)));
            out.done_at = Some(Some(t.done_at.unwrap_or_else(|| now.to_owned())));
        } else {
            out.resolution = Some(None);
            out.done_at = Some(None);
        }
    }
    if columns.status.is_some() {
        let t = after(&out);
        if t.status == Status::Done && t.restack.is_some() {
            out.restack = Some(None);
        }
    }
    if columns.status.is_some() || columns.merging.is_some() || columns.resolution.is_some() {
        let t = after(&out);
        let merge = t.status == Status::ReadyForMerge
            || (t.status == Status::NeedsAttention && t.merging)
            || merged(&t);
        if t.stack_run.is_some() && !merge {
            out.stack_run = Some(None);
        }
    }
    if columns.status.is_some() && columns.remerge.is_none() {
        let t = after(&out);
        if t.remerge && t.status != Status::InProgress && t.status != Status::NeedsAttention {
            out.remerge = Some(false);
        }
    }
    if columns.status.is_some() || columns.merging.is_some() || columns.remerge.is_some() {
        let t = after(&out);
        if t.merge_approval.is_some() && !t.merging && !t.remerge {
            out.merge_approval = Some(None);
        }
    }
    // Each time it comes into In review it's new there until the user opens it (HE-65); out of In review it's not.
    if columns.status.is_some() && columns.review_unread.is_none() {
        let into = after(&out).status == Status::InReview;
        if into && before.status != Status::InReview {
            out.review_unread = Some(true);
        } else if !into && review_unread(before) {
            out.review_unread = Some(false);
        }
    }
    out
}

// ---- update ----------------------------------------------------------------------------------------------------

/// Whether a change needs anything read from git or GitHub, before the task's lock is taken (MergeFacts.ts).
pub fn needs_git_facts(task: &Task, patch: &TaskPatch) -> bool {
    (patch.status == Some(Status::ReadyForMerge)
        && task.status != Status::ReadyForMerge
        && task.kind == TaskKind::Task)
        || (patch.merges_into.is_some() && task.branch.is_some())
        || (task.worktree_state == WorktreeState::Error
            && (patch.use_worktree.is_some()
                || patch.base_branch.is_some()
                || patch.start_from.is_some()))
}

/// Threads that work in a folder of their own, and so have nothing to merge.
fn own_folder(kind: &ThreadKind) -> bool {
    matches!(
        kind,
        ThreadKind::Scratch { .. }
            | ThreadKind::Assistant
            | ThreadKind::Routine { .. }
            | ThreadKind::PensRoot
            | ThreadKind::Pen { .. }
            | ThreadKind::Stack { .. }
            | ThreadKind::Learning { .. }
            | ThreadKind::Document { .. }
    )
}

/// The fields that make task `t` merge into `target` (None: the base branch) instead of what it merges into now
/// (huntaway's api/incoming.ts `retarget_fields`).
pub fn retarget_columns(
    t: &Task,
    target: Option<&Task>,
    tasks: &TaskIndex<'_>,
    start_commit: Option<&str>,
) -> TaskColumns {
    let mut out = TaskColumns {
        merges_into: Some(target.map(|x| x.id.clone())),
        ..Default::default()
    };
    let sf = t.start_from.as_ref();
    let from_old =
        matches!(sf, Some(StartFrom::Task { task_id }) if Some(task_id) == t.merges_into.as_ref());
    if t.branch.is_none() {
        if sf.is_none() || from_old {
            out.start_from = Some(target.map(|x| StartFrom::Task {
                task_id: x.id.clone(),
            }));
            out.base_branch = Some(None);
        }
        return out;
    }
    let old = t.merges_into.as_deref().and_then(|id| tasks.get(id));
    let following =
        from_old || t.base_branch.is_none() || old.is_none_or(|o| t.base_branch == o.branch);
    if from_old {
        out.start_from = Some(start_commit.map(|c| StartFrom::Commit { commit: c.into() }));
    }
    if following {
        out.base_branch = Some(target.and_then(|x| x.branch.clone()));
    }
    out
}

/// `merges_into` in an update: the columns that change what `before` merges into, or None when it merges there
/// already.
fn merges_into_columns(
    before: &Task,
    given: Option<&str>,
    columns: &TaskColumns,
    facts: &UpdateFacts,
    tasks: &TaskIndex<'_>,
) -> Result<Option<TaskColumns>, RpcError> {
    let project = match &facts.project {
        Some(p) if before.kind == TaskKind::Task => p,
        _ => {
            return Err(invalid(
                "merges_into",
                "merges_into is for a task in a project",
            ));
        }
    };
    let target = check_merges_into(tasks, project, Some(before), given)?;
    if target.map(|t| &t.id) == before.merges_into.as_ref() {
        return Ok(None);
    }
    if target.is_some() {
        let in_worktree = columns
            .use_worktree
            .unwrap_or(before.use_worktree || before.branch.is_some());
        if !in_worktree {
            return Err(invalid(
                "merges_into",
                "merges_into is for a task with a worktree",
            ));
        }
    }
    if before.status == Status::Done {
        return Err(invalid(
            "merges_into",
            "the task is done, so what it merged into stays as it was",
        ));
    }
    if before.merging {
        return Err(conflict(
            ConflictReason::Merging,
            "the task is merging: move it out of Ready for merge to change what it merges into",
        ));
    }
    let out = retarget_columns(before, target, tasks, facts.start_commit.as_deref());
    // Where it starts, if the same change says, is what it says.
    if columns.start_from.is_some() || columns.base_branch.is_some() {
        return Ok(Some(TaskColumns {
            merges_into: Some(out.merges_into.flatten()),
            ..Default::default()
        }));
    }
    Ok(Some(out))
}

fn is_user(actor: &Actor) -> bool {
    matches!(actor, Actor::User | Actor::Device { .. })
}

/// The columns `patch` writes on `before`, with what follows from them, or why it's refused (huntaway's api/tasks.ts
/// `update_task_inner` and `check_todos`). `actor` decides whether the agent's todo list holds the task in In
/// progress (a user's move unless it says `todos_override`, an agent's always; the board's own moves never).
pub fn decide_update(
    before: &Task,
    patch: &TaskPatch,
    facts: &UpdateFacts,
    actor: &Actor,
    now: &str,
) -> Result<Decision, RpcError> {
    let kind = thread_kind_of(&ThreadKindFields::from(before));
    let status = patch.status;
    let tasks = index_tasks(&facts.tasks);
    let agent = matches!(actor, Actor::Agent { .. });

    // The agent's unfinished todo list holds it in In progress (HA-330).
    if let Some(status) = status
        && (agent || (is_user(actor) && patch.todos_override != Some(true)))
    {
        let items = holding(before, status);
        if !items.is_empty() {
            return Err(conflict(
                ConflictReason::TodosUnfinished,
                todos_refusal(&items, agent),
            ));
        }
    }
    // Lasting threads are never reviewed, merged, done or parked.
    if let Some(status) = status
        && status != before.status
        && takes_status(&kind)
        && !can_move_to(&kind, status)
    {
        let who = match kind {
            ThreadKind::Assistant => "the assistant",
            ThreadKind::Pen { .. } => "a pen's thread",
            ThreadKind::PensRoot => "the pens thread",
            ThreadKind::Stack { .. } => "a stack's thread",
            ThreadKind::Learning { .. } => "a learning thread",
            _ => "this thread",
        };
        return Err(invalid(
            "status",
            format!("{who} can't go to review, merge, Done or Backlog"),
        ));
    }

    // HE-118: a set's task its lead's run works in stays in To do while that run goes.
    if let Some(status) = status
        && status != before.status
        && before.status == Status::Todo
        && let Some(lead) = &facts.lead_holds
    {
        return Err(invalid(
            "status",
            format!(
                "its lead is working in it: {lead}'s run has its worktree, so move it once that run ends"
            ),
        ));
    }

    // A task with no changes to merge (and so no pull request) skips the merge and is done.
    let to_merge = status == Some(Status::ReadyForMerge)
        && before.status != Status::ReadyForMerge
        && before.kind == TaskKind::Task;
    let own_folder = own_folder(&kind);
    let incoming_work = facts.tasks.iter().any(|t| {
        t.merges_into.as_deref() == Some(before.id.as_str())
            && t.kind == TaskKind::Task
            && !is_scratch(t)
    });
    let work_to_merge = facts
        .project
        .as_ref()
        .is_some_and(|p| p.is_git && (incoming_work || facts.git_work));
    let nothing_to_merge = to_merge && (own_folder || !work_to_merge);

    let mut columns = check_marks(Some(before), Marks::of(patch))?;
    if let Some(title) = &patch.title {
        let title = title.trim();
        if title.is_empty() {
            return Err(invalid("title", "title must be a non-empty string"));
        }
        columns.title = Some(title.to_owned());
    }
    if let Some(p) = patch.title_pinned {
        columns.title_pinned = Some(p);
    }
    if let Some(d) = &patch.description {
        columns.description = Some(d.clone().unwrap_or_default());
    }
    if let Some(p) = patch.position {
        columns.position = Some(p);
    }
    if let Some(w) = patch.use_worktree {
        columns.use_worktree = Some(w);
    }
    if let Some(m) = &patch.model {
        columns.model = Some(m.clone());
    }
    if let Some(b) = &patch.base_branch {
        columns.base_branch = Some(check_base_branch(b.as_deref())?);
    }
    let base_given = |c: &TaskColumns| matches!(c.base_branch, Some(Some(_)));

    if let Some(given) = &patch.start_from {
        let Some(project) = &facts.project else {
            return Err(invalid(
                "start_from",
                "start_from is for a task in a project",
            ));
        };
        let sf = check_start_from(&tasks, project, Some(&before.id), given.as_ref())?;
        if sf.is_some() {
            if !columns.use_worktree.unwrap_or(before.use_worktree) {
                return Err(invalid(
                    "start_from",
                    "start_from is for a task with a worktree",
                ));
            }
            if base_given(&columns) {
                return Err(invalid(
                    "start_from",
                    "give start_from or base_branch, not both",
                ));
            }
        }
        // Its branch started where it did, and is set up again from there.
        if let Some(branch) = &before.branch
            && !same_start(sf.as_ref(), before.start_from.as_ref())
        {
            return Err(conflict(
                ConflictReason::WorktreeMade,
                format!(
                    "the task's branch {branch} exists already, so it starts from where it did"
                ),
            ));
        }
        // What it starts from decides its base branch, as the worktree is made.
        if sf.is_some() && columns.base_branch.is_none() {
            columns.base_branch = Some(None);
        }
        columns.start_from = Some(sf);
    } else if base_given(&columns) && before.start_from.is_some() {
        columns.start_from = Some(None);
    }
    // Changing what it merges into moves where it starts with it, which isn't a change to its worktree's settings.
    let worktree_settings = columns.use_worktree.is_some()
        || columns.base_branch.is_some()
        || columns.start_from.is_some();
    let retarget = match &patch.merges_into {
        None => None,
        Some(given) => merges_into_columns(before, given.as_deref(), &columns, facts, &tasks)?,
    };

    if let Some(pen) = &facts.pen
        && *pen != before.pen_id
    {
        columns.pen_id = Some(pen.clone());
    }
    if let Some(labels) = &patch.labels {
        if before.kind != TaskKind::Task {
            return Err(invalid("labels", "only a task can have labels"));
        }
        columns.labels = Some(order_labels(labels));
    }
    // A title renamed by hand stays as it is, unless the same change says otherwise.
    if let Some(title) = &columns.title
        && *title != before.title
        && patch.title_pinned.is_none()
    {
        columns.title_pinned = Some(true);
    }
    if before.project_id.is_none() && columns.use_worktree == Some(true) {
        return Err(invalid(
            "use_worktree",
            "a task without a project can't have a worktree",
        ));
    }
    if own_folder && columns.use_worktree == Some(true) {
        return Err(invalid(
            "use_worktree",
            "a scratch task, or one that makes only documents, can't have a worktree",
        ));
    }
    if let Some(u) = &patch.preview_url {
        columns.preview_url = Some(check_url("preview_url", u.as_deref())?);
    }
    if let Some(u) = &patch.pr_url {
        columns.pr_url = Some(check_url("pr_url", u.as_deref())?);
    }
    if let Some(l) = &patch.external_links {
        columns.external_links = Some(check_external_links(l.as_deref())?);
    }
    if let Some(e) = &patch.effort {
        columns.effort = Some(*e);
    }
    if let Some(m) = &patch.permission_mode {
        columns.permission_mode = Some(*m);
    }
    if let Some(config) = &patch.claude_config_id {
        // Its conversation is kept in the config it started in, so it can only move before then.
        if before.session_id.is_some() || before.running || facts.running {
            return Err(conflict(
                ConflictReason::HasSession,
                "the agent has already started with its Claude config",
            ));
        }
        if !facts.configs.contains(config) {
            return Err(invalid(
                "claude_config_id",
                "claude_config_id must be one of the project's (or profile's) Claude configs",
            ));
        }
        columns.claude_config_id = Some(Some(config.clone()));
    }
    if let Some(ids) = &patch.depends_on {
        if before.kind != TaskKind::Task {
            return Err(invalid("depends_on", "only tasks can have dependencies"));
        }
        columns.depends_on = Some(check_dependencies(
            &tasks,
            Some(&before.id),
            before.project_id.as_deref(),
            ids,
        )?);
    }
    let ends_done = status.unwrap_or(before.status) == Status::Done;
    if let Some(r) = &patch.resolution {
        // Checked against where the task ends up; moving it in or out of Done sets or clears it.
        if r.is_some() && !ends_done {
            return Err(invalid(
                "resolution",
                "resolution can only be set on a done task",
            ));
        }
        columns.resolution = Some(*r);
    }
    if let Some(at) = &patch.done_at {
        if !ends_done {
            return Err(invalid("done_at", "done_at can only be set on a done task"));
        }
        let Some(at) = rfc3339_utc(at) else {
            return Err(invalid("done_at", "done_at must be an RFC 3339 time"));
        };
        columns.done_at = Some(Some(at));
    }

    // A merging task's agent can step out of the merge queue to fix what the merge turned up, and rejoin it.
    let remerge = patch.remerge == Some(true);
    if remerge && !(before.merging && facts.running && status == Some(Status::InProgress)) {
        return Err(invalid(
            "remerge",
            "remerge only takes a task out of the merge queue while its agent is merging it, with status in_progress",
        ));
    }
    if remerge && before.merge_approval == Some(TaskMergeApproval::Pending) {
        return Err(invalid(
            "remerge",
            "the merge hasn't been approved yet, so it isn't in the merge queue to step out of: summarize what will be merged and end your turn",
        ));
    }

    let mut merge = false;
    if let Some(status) = status {
        columns.status = Some(status);
        merge = to_merge;
        if status != Status::NeedsAttention {
            columns.attention_reason = Some(None);
        }
        // Only In progress holds a task queued for its dependencies.
        if status != Status::InProgress && before.waiting {
            columns.waiting = Some(false);
        }
        // Anywhere but Ready for merge (or waiting on the user while merging) ends a merge.
        if merge || (status != Status::ReadyForMerge && status != Status::NeedsAttention) {
            columns.merging = Some(merge);
        }
        // Moved there again, a merge that needs approval is summarised again, unless it's approved already.
        if merge && before.merge_approval != Some(TaskMergeApproval::Approved) {
            columns.merge_approval = Some(None);
        }
        // Moved there on its own, it's in no stack's run.
        if merge {
            columns.stack_run = Some(None);
        }
        if remerge {
            columns.remerge = Some(true);
        }
        // Moving it ends its agent's wait, told so in the same write.
        if let Some(wait) = &before.agent_wait
            && status != before.status
        {
            columns.agent_wait = Some(Some(AgentWait {
                moved_to: Some(status),
                ..wait.clone()
            }));
        }
        // The user moving it into In review has seen it there (HE-65).
        if status == Status::InReview && is_user(actor) {
            columns.review_unread = Some(false);
        }
    }
    // Opened by the user, or marked new again.
    if let Some(u) = patch.review_unread {
        columns.review_unread = Some(u);
    }

    // A setup that failed before making the branch left nothing to tear down, so it can be put right and set up again.
    let unmade = before.worktree_state == WorktreeState::None
        || (before.worktree_state == WorktreeState::Error
            && before.branch.is_none()
            && (before.worktree_path.is_none() || !facts.worktree_folder_exists));
    if worktree_settings && before.worktree_state == WorktreeState::Error && unmade {
        columns.worktree_state = Some(WorktreeState::None);
        columns.worktree_error = Some(None);
    }
    if worktree_settings && !unmade {
        return Err(conflict(
            ConflictReason::WorktreeMade,
            "tear down the worktree before changing worktree settings",
        ));
    }
    let retargeted = retarget.is_some();
    if let Some(r) = retarget {
        columns.merge(r);
    }
    if merge && (before.running || facts.running) {
        return Err(conflict(
            ConflictReason::AgentRunning,
            "the agent is still running; wait for it to finish before moving the task to Ready for merge",
        ));
    }

    let mut notes: Vec<String> = vec![];
    if merge && nothing_to_merge {
        merge = false;
        columns.position = None;
        columns.status = Some(Status::Done);
        columns.merging = Some(false);
        notes.push(
            if matches!(kind, ThreadKind::Scratch { .. }) {
                "Nothing to merge (a scratch task has no repository), so it's done"
            } else if own_folder {
                "Nothing to merge (the board keeps the task's documents), so it's done"
            } else {
                "Nothing to merge (the task has no changes), so it's done"
            }
            .to_owned(),
        );
    }
    // Where the project or profile asks for it, the pull request needs an approving review on GitHub first.
    if merge
        && !remerge
        && let PrApproval::Required {
            url,
            approved,
            error,
        } = &facts.pr_approval
    {
        if patch.pr_url.is_none() && *url != before.pr_url {
            return Err(conflict(
                ConflictReason::ChangedMeanwhile,
                "the task's pull request changed meanwhile; try again",
            ));
        }
        if let Some(error) = error {
            return Err(conflict(
                ConflictReason::PrNotApproved,
                format!(
                    "can't move the task to Ready for merge until its pull request is approved on GitHub: {error}"
                ),
            ));
        }
        if !approved {
            return Err(conflict(
                ConflictReason::PrNotApproved,
                "the task's pull request has no approving review on GitHub yet, so it can't go to Ready for merge",
            ));
        }
    }
    // Moved without a position (by an agent, say), it joins the back of the merge queue.
    if merge && columns.position.is_none() {
        columns.position = Some(facts.end_of_merge_queue);
    }
    if remerge {
        notes.push(
            "Stepped out of the merge queue to make changes; it rejoins the queue when its agent is done"
                .into(),
        );
    }
    // A stack level moved to Ready for merge waits for the level below it (4.8).
    let after = with_columns(before, &columns);
    if merge && stack_waits(&facts.tasks, &after) {
        let below = stacked_below(&facts.tasks, &after).and_then(|b| b.task);
        let key = below.map_or("the task it lands after", |b| b.key.as_str());
        notes.push(if after.restack.is_some() {
            format!("Waits to be restacked onto where {key} went")
        } else {
            format!("Waits for {key}, which it lands after, to be merged")
        });
    }
    if retargeted && let Some(into) = &columns.merges_into {
        let target = into.as_deref().and_then(|id| tasks.get(id));
        let place = target.map_or("the base branch", |t| t.key.as_str());
        notes.push(if before.branch.is_some() {
            format!(
                "Merges into {place} now: its pull request, if it has one, needs its base changed"
            )
        } else {
            format!("Merges into {place} now")
        });
    }
    let previews = facts
        .project
        .as_ref()
        .and_then(|p| p.pr_preview_url.as_deref());
    Ok(Decision {
        columns: derive_columns(before, columns, now, previews),
        notes,
    })
}

// ---- create ----------------------------------------------------------------------------------------------------

/// The config a new thread asks for, against those it may use; unset is the first of them.
fn pick_config(configs: &[String], given: Option<&str>) -> Result<Option<String>, RpcError> {
    match given {
        None | Some("") => Ok(configs.first().cloned()),
        Some(given) if !configs.iter().any(|c| c == given) => Err(invalid(
            "claude_config_id",
            "claude_config_id must be one of the project's (or profile's) Claude configs",
        )),
        Some(given) => Ok(Some(given.to_owned())),
    }
}

/// The row a new task is (huntaway's api/new_task.ts): a task in a project, a scratch task in none, or a group task.
/// `start` is accepted and not acted on here: starting the agent is the runs area's.
pub fn decide_create(input: &NewTask, facts: &CreateFacts, now: &str) -> Result<NewRow, RpcError> {
    let place = &facts.place;
    let description = input.description.clone().unwrap_or_default();
    let given = input.title.as_deref().unwrap_or("").trim().to_owned();
    let generate_title = given.is_empty() && !description.trim().is_empty();
    let mut title = given;
    if title.is_empty() {
        if generate_title {
            title = placeholder_title(&description);
        } else if matches!(place, Place::Scratch { .. }) {
            title = "New scratch task".into();
        } else {
            return Err(invalid("title", "title or description is required"));
        }
    }
    if let Place::Project(project) = place
        && project.archived
    {
        return Err(conflict(
            ConflictReason::Archived,
            format!(
                "the project \"{}\" is archived; unarchive it in the board's settings first",
                project.name
            ),
        ));
    }
    let status = input.status.unwrap_or(Status::Todo);
    // A group task takes no resolution (as before): done, it's done.
    let resolution = match place {
        Place::Group { .. } => None,
        _ => input.resolution.flatten(),
    };
    if resolution.is_some() && status != Status::Done {
        return Err(invalid(
            "resolution",
            "resolution can only be set on a done task",
        ));
    }
    let depends_on: &[String] = input.depends_on.as_deref().unwrap_or(&[]);
    let done = status == Status::Done;
    let mut columns = TaskColumns {
        title: Some(title),
        description: Some(description),
        status: Some(status),
        resolution: Some(done.then(|| resolution.unwrap_or(Resolution::Done))),
        done_at: Some(done.then(|| now.to_owned())),
        model: Some(input.model.clone().flatten()),
        effort: Some(input.effort.flatten()),
        output_style: Some(
            input
                .output_style
                .clone()
                .flatten()
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty()),
        ),
        claude_config_id: Some(pick_config(
            &facts.configs,
            input.claude_config_id.as_ref().and_then(|c| c.as_deref()),
        )?),
        labels: Some(order_labels(input.labels.as_deref().unwrap_or(&[]))),
        external_links: Some(check_external_links(input.external_links.as_deref())?),
        fanout_id: Some(check_fanout(
            input.fanout_id.as_ref().and_then(|f| f.as_deref()),
        )?),
        use_worktree: Some(false),
        ..Default::default()
    };
    let row = |family, profile_id: &str, project_id: Option<&str>, columns| NewRow {
        family,
        profile_id: profile_id.to_owned(),
        project_id: project_id.map(str::to_owned),
        columns,
        generate_title,
    };
    let scratch_asked = matches!(input.task_type, Some(Some(_)));

    match place {
        Place::Scratch { profile_id } => {
            if input.use_worktree == Some(Some(true)) || !depends_on.is_empty() {
                return Err(invalid(
                    "use_worktree",
                    "a scratch task can't have a worktree or dependencies",
                ));
            }
            columns.task_type = Some(Some(TaskType::Scratch));
            Ok(row(NumberFamily::Scratch, profile_id, None, columns))
        }
        Place::Group {
            profile_id,
            group,
            projects,
        } => {
            let group = group.trim();
            if group.is_empty() || *projects == 0 {
                return Err(invalid(
                    "group",
                    "group must name a group of the profile's projects",
                ));
            }
            if !depends_on.is_empty() {
                return Err(invalid(
                    "depends_on",
                    "a group task can't have dependencies",
                ));
            }
            if scratch_asked {
                return Err(invalid("task_type", "a group task can't be a scratch task"));
            }
            columns.group_name = Some(Some(group.to_owned()));
            Ok(row(NumberFamily::Group, profile_id, None, columns))
        }
        Place::Project(project) => {
            let tasks = index_tasks(&facts.tasks);
            let task_type = scratch_asked.then_some(TaskType::Scratch);
            // A scratch task works in its own folder instead of a worktree.
            let use_worktree = task_type.is_none()
                && input
                    .use_worktree
                    .flatten()
                    .unwrap_or(project.use_worktrees && project.is_git);
            let start_from = check_start_from(
                &tasks,
                project,
                None,
                input.start_from.as_ref().and_then(|s| s.as_ref()),
            )?;
            if start_from.is_some() && !use_worktree {
                return Err(invalid(
                    "start_from",
                    "start_from is for a task with a worktree",
                ));
            }
            let target = check_merges_into(
                &tasks,
                project,
                None,
                input.merges_into.as_ref().and_then(|m| m.as_deref()),
            )?;
            if target.is_some() && !use_worktree {
                return Err(invalid(
                    "merges_into",
                    "merges_into is for a task with a worktree",
                ));
            }
            columns.use_worktree = Some(use_worktree);
            columns.task_type = Some(task_type);
            columns.depends_on = Some(if depends_on.is_empty() {
                vec![]
            } else {
                check_dependencies(&tasks, None, Some(&project.id), depends_on)?
            });
            // It builds on the target's work, unless it was given somewhere else to start from.
            columns.start_from = Some(start_from.or_else(|| {
                target.map(|t| StartFrom::Task {
                    task_id: t.id.clone(),
                })
            }));
            columns.merges_into = Some(target.map(|t| t.id.clone()));
            Ok(row(
                NumberFamily::Project,
                &project.profile_id,
                Some(&project.id),
                columns,
            ))
        }
    }
}

// ---- delete ----------------------------------------------------------------------------------------------------

/// What changes on the other tasks of `gone`'s project as it is deleted (huntaway's api/tasks.ts `delete_one`, with
/// api/incoming.ts `follow_deleted` and `flag_incoming`): its dependants no longer wait for it; merged, the tasks
/// merging into it go where it went; not merged, those whose work went to it and the stack levels on it are flagged
/// in Needs attention for the user to say where they go, unless their agent is running. In the order the TypeScript's
/// `Map` keeps them (each task where it was first changed).
pub fn decide_deleted(gone: &Task, tasks: &[Task]) -> Vec<(String, TaskColumns)> {
    let others: Vec<Task> = tasks.iter().filter(|t| t.id != gone.id).cloned().collect();
    let mut out: Vec<(String, TaskColumns)> = vec![];
    let mut add = |id: &str, columns: TaskColumns| match out.iter_mut().find(|(i, _)| i == id) {
        Some((_, c)) => c.merge(columns),
        None => out.push((id.to_owned(), columns)),
    };
    for t in &others {
        if t.depends_on.contains(&gone.id) {
            add(
                &t.id,
                TaskColumns {
                    depends_on: Some(
                        t.depends_on
                            .iter()
                            .filter(|d| **d != gone.id)
                            .cloned()
                            .collect(),
                    ),
                    ..Default::default()
                },
            );
        }
    }
    // HE-105: its stack's thread stays with the stack, under the level that is its bottom now.
    if let Some(heir) = stack_thread_heir(&others, &gone.id) {
        for t in &others {
            if t.task_type == Some(TaskType::Stack) && t.parent_id.as_deref() == Some(&gone.id) {
                add(
                    &t.id,
                    TaskColumns {
                        parent_id: Some(Some(heir.id.clone())),
                        ..Default::default()
                    },
                );
            }
        }
    }
    if merged(gone) {
        let index = index_tasks(&others);
        // Where it went: what it merges into, past those merged since.
        let mut onward = gone.merges_into.as_deref().and_then(|id| index.get(id));
        for _ in 0..16 {
            match onward {
                Some(o) if merged(o) => {
                    onward = o.merges_into.as_deref().and_then(|id| index.get(id));
                }
                _ => break,
            }
        }
        let next = onward.filter(|o| o.status != Status::Done);
        for x in &others {
            if x.merges_into.as_deref() != Some(&gone.id)
                || x.kind != TaskKind::Task
                || (x.status == Status::Done && !merged(x))
            {
                continue;
            }
            let mut columns = TaskColumns {
                merges_into: Some(next.map(|n| n.id.clone())),
                ..Default::default()
            };
            if x.status != Status::Done
                && x.branch.is_some()
                && (x.base_branch.is_none() || x.base_branch == gone.branch)
            {
                columns.base_branch = Some(
                    next.and_then(|n| n.branch.clone())
                        .or_else(|| gone.base_branch.clone()),
                );
            }
            add(&x.id, columns);
        }
    } else {
        let mut flag = |x: &Task, stacked: bool| {
            if x.status == Status::Done || x.kind != TaskKind::Task || x.running {
                return;
            }
            add(
                &x.id,
                TaskColumns {
                    status: Some(Status::NeedsAttention),
                    attention_reason: Some(Some(held_reason(Some(&gone.key), true, stacked))),
                    merging: Some(false),
                    remerge: Some(false),
                    merge_approval: Some(None),
                    ..Default::default()
                },
            );
        };
        for x in reaching(&others, &gone.id) {
            flag(x, false);
        }
        for x in stacked_levels(&others, &gone.id) {
            flag(x, true);
        }
    }
    out
}

#[cfg(test)]
#[path = "decide_tests.rs"]
mod tests;
