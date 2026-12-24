//! Tasks and other threads: made, changed and deleted here, one at a time each (docs/plan/03-domain.md).

pub mod attachments;
pub mod checks;
pub mod decide;
pub mod kind;
pub mod lanes;
pub mod leftovers;
pub mod pens;
pub mod refs;
pub mod reminders;
pub mod repo;
pub mod sets;
pub mod stack_threads;
pub mod tmp;

use crate::app::App;
use crate::contract::types::{Agent, AgentConfig, ConflictReason, NewTask, Project, Status, Task, TaskFilter, TaskPatch, TaskType};
use crate::error::{Error, Res, conflict, defect, invalid, not_found};
use crate::platform::changes::{Actor, Change};
use crate::platform::db::Tx;
use crate::platform::lock::Lock;
use crate::platform::text::{some, uuid};
use crate::platform::time;
use decide::{CreateFacts, Place, UpdateFacts};
use repo::{Edit, NewRow, put};

pub fn get(app: &App, id: &str) -> Res<Task> {
    app.read(|t| repo::need(t, id))
}

pub fn list(app: &App, filter: &TaskFilter) -> Res<Vec<Task>> {
    app.read(|t| {
        if let TaskFilter::ByProject { project_id, .. } = filter
            && !refs::has_project(t, project_id)?
        {
            return Err(not_found("project", project_id));
        }
        repo::list(t, filter)
    })
}

/// Nothing, when the task was gone.
pub fn unless_gone<T>(done: Res<T>) -> Res<Option<T>> {
    match done {
        Ok(done) => Ok(Some(done)),
        Err(Error::NotFound { what, .. }) if what == "task" => Ok(None),
        Err(e) => Err(e),
    }
}

/// Hands on a change that was made here with `repo::commit`.
pub fn moved(t: &Tx<'_>, before: &Task, after: &Task, cause: &Actor) {
    offer(t, Some(before.clone()), Some(after.clone()), cause, vec![]);
}
fn offer(t: &Tx<'_>, before: Option<Task>, after: Option<Task>, cause: &Actor, notes: Vec<(bool, String)>) {
    t.change(Change::Task { before: before.map(Box::new), after: after.map(Box::new), cause: cause.clone(), notes });
}

/// The project's tasks, and those named that aren't of it, for what is said of them.
fn linkable(t: &Tx<'_>, project: Option<&str>, named: Vec<String>) -> Res<Vec<Task>> {
    let mut all = project.map(|p| repo::project_tasks(t, p)).transpose()?.unwrap_or_default();
    let more: Vec<String> = named.into_iter().filter(|id| !all.iter().any(|t| t.id == *id)).collect();
    all.extend(repo::many(t, &more)?);
    Ok(all)
}
fn named_by(depends_on: Option<&Vec<String>>, start_from: Option<&serde_json::Value>, merges_into: Option<&String>) -> Vec<String> {
    let start = start_from.and_then(|s| s["task_id"].as_str()).map(str::to_owned);
    depends_on.into_iter().flatten().cloned().chain(start).chain(merges_into.and_then(|m| some(m))).collect()
}

fn update_facts(t: &Tx<'_>, before: &Task, patch: &TaskPatch, git: decide::GitFacts, pen: Option<Option<String>>) -> Res<UpdateFacts> {
    let project = before.project_id.as_deref();
    let links = patch.depends_on.is_some() || patch.merges_into.is_some() || patch.start_from.is_some();
    let merge = patch.status == Some(Status::ReadyForMerge);
    let leaves = before.status == Status::Todo && patch.status.is_some_and(|s| s != Status::Todo);
    let named = named_by(patch.depends_on.as_ref(), patch.start_from.as_ref().and_then(Option::as_ref), patch.merges_into.as_ref().and_then(Option::as_ref));
    Ok(UpdateFacts {
        project: project.map(|id| crate::projects::repo::get(t, id)).transpose()?.flatten(),
        configs: if patch.claude_config_id.is_some() { repo::configs(t, &before.profile_id, project)? } else { vec![] },
        tasks: if links || merge { linkable(t, project, named)? } else { vec![] },
        git,
        end_of_merge_queue: if merge { repo::end_position(t, project, Status::ReadyForMerge)? } else { 0.0 },
        pen,
        lead_holds: if leaves && before.lead_id.is_some() { repo::held_by(t, &before.id)?.map(|t| t.key) } else { None },
    })
}

fn create_facts(t: &Tx<'_>, input: &NewTask) -> Res<CreateFacts> {
    if let Some(id) = &input.project_id {
        let project = crate::projects::repo::need(t, id)?;
        let links = input.depends_on.is_some() || input.merges_into.is_some() || input.start_from.is_some();
        let named =
            named_by(input.depends_on.as_ref(), input.start_from.as_ref().and_then(Option::as_ref), input.merges_into.as_ref().and_then(Option::as_ref));
        return Ok(CreateFacts {
            profile_id: project.profile_id.clone(),
            configs: repo::configs(t, &project.profile_id, Some(id))?,
            tasks: if links { linkable(t, Some(id), named)? } else { vec![] },
            place: Place::Project(Box::new(project)),
        });
    }
    let id = input.profile_id.as_ref().ok_or_else(|| invalid("project_id", "give a project_id, or a profile_id"))?;
    crate::profiles::need(t, id)?;
    let place = match &input.group {
        None => Place::Scratch,
        Some(group) => Place::Group { group: group.clone(), projects: repo::group_projects(t, id, group.trim())? },
    };
    Ok(CreateFacts { place, profile_id: id.clone(), configs: repo::configs(t, id, None)?, tasks: vec![] })
}

/// Gives a set another lead when its own goes.
fn hand_on(t: &Tx<'_>, gone: &Task, deleted: bool, cause: &Actor, now: &str) -> Res<()> {
    if gone.lead_id.is_some() || gone.kind != crate::contract::types::TaskKind::Task {
        return Ok(());
    }
    for (id, lead) in sets::hand_on(&repo::in_set(t, &gone.id)?, gone, deleted) {
        let before = repo::need(t, &id)?;
        let mut edit = Edit::of(&before);
        put!(edit.lead_id = lead);
        let after = repo::commit(t, &id, &edit, now)?;
        offer(t, Some(before), Some(after), cause, vec![]);
    }
    Ok(())
}

fn created_by(row: &mut NewRow, by: &Actor) {
    if let Actor::Agent(Some(task)) = by {
        let edit = &mut row.edit;
        put!(edit.created_by = Some(task.clone()));
    }
}

/// Makes a task. Whether its title is only a placeholder is `NewRow::generate_title`, for who names it.
pub async fn create(app: &App, input: &NewTask, by: &Actor) -> Res<Task> {
    if let Some(also) = input.also_in.as_ref().filter(|a| !a.is_empty()) {
        return create_set(app, input, also, by).await;
    }
    let now = time::now();
    app.tx(|t| {
        let mut row = decide::create(input, &create_facts(t, input)?, &now)?;
        created_by(&mut row, by);
        let mut task = repo::insert(t, &uuid(), &row, &now)?;
        if let Some(name) = pens::of_new(&task, input.pen.as_ref().and_then(Option::as_ref))? {
            let mut edit = Edit::of(&task);
            put!(edit.pen_id = Some(pens::named(t, &task.profile_id, &name)?));
            repo::write(t, &task.id, &edit, &now)?;
            task = repo::need(t, &task.id)?;
        }
        repo::told(t, &task);
        offer(t, None, Some(task.clone()), by, vec![]);
        Ok(task)
    })
}

/// Whether what git said of a task may have changed since it was read.
fn moved_on(read: &Task, now: &Task) -> bool {
    let of = |t: &Task| (t.status, t.merging, t.merges_into.clone(), t.branch.clone(), t.pr_url.clone());
    of(read) != of(now)
}

pub async fn update(app: &App, id: &str, patch: &TaskPatch, by: &Actor) -> Res<Task> {
    let read = get(app, id)?;
    let needs = decide::needs_git_facts(&read, patch);
    let git = if needs { crate::git::facts::of_task(app, &read, patch).await? } else { decide::GitFacts::default() };
    let _held = app.lock(Lock::Task, id).await;
    let now = time::now();
    app.tx(|t| {
        let before = repo::need(t, id)?;
        if needs && moved_on(&read, &before) {
            return Err(conflict(
                ConflictReason::ChangedMeanwhile,
                "the task changed meanwhile (it was moved, started merging, or its branch was made); try again",
            ));
        }
        let pen = pens::of_patch(t, &before, patch)?;
        let decided = decide::update(&before, patch, &update_facts(t, &before, patch, git, pen)?, by, &now)?;
        if decided.edit.is_empty() {
            return Ok(before);
        }
        let mut notes: Vec<(bool, String)> = decided.notes.into_iter().map(|text| (false, text)).collect();
        if decided.edit.task.merging && !before.merging && app.config.no_agents {
            notes.push((true, "Agents can't run on this host yet (no Claude Code or Codex found), so the task waits in the merge queue until they can".into()));
        }
        finish(t, before, &decided.edit, by, notes, &now)
    })
}

fn finish(t: &Tx<'_>, before: Task, edit: &Edit, by: &Actor, notes: Vec<(bool, String)>, now: &str) -> Res<Task> {
    let after = repo::commit(t, &before.id, edit, now)?;
    let closed = !sets::closed_unmerged(&before) && sets::closed_unmerged(&after);
    offer(t, Some(before), Some(after.clone()), by, notes);
    if closed {
        hand_on(t, &after, false, by, now)?;
    }
    Ok(after)
}

/// Changes a task from what it is now. Nothing is changed when `decide` has no edit.
pub async fn change(app: &App, id: &str, cause: Actor, decide: impl FnOnce(&Task) -> Option<Edit>) -> Res<Task> {
    let _held = app.lock(Lock::Task, id).await;
    app.tx(|t| change_in(t, id, &cause, decide))
}

/// The same inside other work on the database, whose caller holds the task.
pub fn change_in(t: &Tx<'_>, id: &str, cause: &Actor, decide: impl FnOnce(&Task) -> Option<Edit>) -> Res<Task> {
    let now = time::now();
    let before = repo::need(t, id)?;
    let Some(mut edit) = decide(&before) else { return Ok(before) };
    let previews = match &before.project_id {
        Some(project) if edit.has("pr_url") => crate::projects::repo::get(t, project)?.and_then(|p| p.pr_preview_url),
        _ => None,
    };
    decide::derive(&before, &mut edit, &now, previews.as_deref());
    finish(t, before, &edit, cause, vec![], &now)
}

/// Deletes a task's rows. What it had elsewhere (a worktree, a run) is `lifecycle::deletion`'s.
pub async fn delete(app: &App, id: &str, by: Actor) -> Res<()> {
    let _held = app.lock(Lock::Task, id).await;
    let now = time::now();
    app.tx(|t| {
        let gone = repo::need(t, id)?;
        if gone.task_type == Some(TaskType::Assistant) {
            return Err(conflict(ConflictReason::InUse, "the profile's assistant can't be deleted"));
        }
        let reviews = repo::review_threads(t, id)?;
        let siblings = gone.project_id.as_deref().map(|p| repo::project_tasks(t, p)).transpose()?.unwrap_or_default();
        let mut changed = vec![];
        for mut edit in decide::deleted(&gone, &siblings) {
            let Some(before) = siblings.iter().find(|t| t.id == edit.task.id) else { continue };
            decide::derive(before, &mut edit, &now, None);
            let after = repo::commit(t, &before.id, &edit, &now)?;
            changed.push(before.id.clone());
            offer(t, Some(before.clone()), Some(after), &by, vec![]);
        }
        let stack = |t: &&Task| t.task_type == Some(TaskType::Stack) && t.parent_id.as_deref() == Some(id) && !changed.contains(&t.id);
        let threads: Vec<&Task> = siblings.iter().filter(stack).collect();
        hand_on(t, &gone, true, &by, &now)?;
        repo::delete(t, id)?;
        for r in reviews.iter().chain(threads).chain([&gone]) {
            t.emit(serde_json::json!({"type": "task_deleted", "id": r.id, "project_id": r.project_id}));
        }
        offer(t, Some(gone.clone()), None, &by, vec![]);
        Ok(())
    })
}

/// The projects a set is in besides its lead's.
fn set_projects(t: &Tx<'_>, lead: &Project, refs: &[String]) -> Res<Vec<Project>> {
    let mine = crate::projects::repo::of_profile(t, &lead.profile_id)?;
    let mut out: Vec<Project> = vec![];
    for word in refs.iter().map(|r| r.trim()) {
        let same = |k: &String| k.to_lowercase() == word.to_lowercase();
        let found =
            mine.iter().find(|p| p.id == word).or_else(|| mine.iter().find(|p| same(&p.key))).or_else(|| mine.iter().find(|p| p.former_keys.iter().any(same)));
        let p = found.ok_or_else(|| invalid("also_in", format!("no project \"{word}\" on this board")))?;
        if p.id == lead.id {
            return Err(invalid("also_in", format!("{} is the set's own project: name only the others", p.name)));
        }
        if out.iter().any(|x| x.id == p.id) {
            return Err(invalid("also_in", format!("{} is named twice", p.name)));
        }
        out.push(p.clone());
    }
    Ok(out)
}

fn custom_api(c: &AgentConfig) -> bool {
    c.agent == Agent::Claude && c.api_url.as_deref().and_then(some).is_some()
}
fn agent_has(config: Option<&AgentConfig>, model: &str) -> Option<bool> {
    use crate::agents::models::{is_claude, is_codex};
    let Some(config) = config else { return Some(!is_codex(model)) };
    match config.agent {
        Agent::Claude if is_claude(model) || custom_api(config) => Some(true),
        Agent::Claude if is_codex(model) => Some(false),
        Agent::Codex if is_codex(model) => Some(true),
        Agent::Codex if is_claude(model) => Some(false),
        _ => None,
    }
}

/// The config and model of a set's follower, which has its own project's configs to choose from.
fn follower(lead: Option<&AgentConfig>, rows: &[AgentConfig], model: Option<&str>) -> (Option<String>, Option<String>) {
    let model = model.and_then(some);
    let keep = |on: bool| model.clone().filter(|_| on);
    let Some(lead) = lead else {
        let Some(wanted) = &model else { return (None, None) };
        if agent_has(rows.first(), wanted) != Some(false) {
            return (None, model);
        }
        let fits = rows.iter().find(|c| agent_has(Some(c), wanted) == Some(true));
        return (fits.map(|c| c.id.clone()), keep(fits.is_some()));
    };
    if rows.iter().any(|c| c.id == lead.id) {
        return (Some(lead.id.clone()), model);
    }
    if let Some(same) = rows.iter().find(|c| c.agent == lead.agent) {
        let proxys = custom_api(lead) && !custom_api(same) && model.as_deref().is_some_and(|m| !crate::agents::models::is_claude(m));
        return (Some(same.id.clone()), keep(!proxys));
    }
    let fits = model.as_deref().is_some_and(|m| agent_has(rows.first(), m) == Some(true));
    (None, keep(fits))
}

async fn create_set(app: &App, input: &NewTask, also: &[String], by: &Actor) -> Res<Task> {
    sets::check(input, also)?;
    let projects = app.read(|t| {
        let lead = crate::projects::repo::need(t, input.project_id.as_deref().unwrap_or_default())?;
        let others = set_projects(t, &lead, also)?;
        Ok([vec![lead], others].concat())
    })?;
    let mut repos: Vec<(String, String)> = vec![];
    let mut branches: Vec<String> = vec![];
    for p in &projects {
        let facts = crate::git::facts::of_repository(app, p).await?;
        if let Some((_, name)) = repos.iter().find(|(repo, _)| *repo == facts.repository) {
            let why = format!("{name} and {} are on the same repository, and a set has one task per repository: leave one out", p.name);
            return Err(invalid("also_in", why));
        }
        repos.push((facts.repository, p.name.clone()));
        branches.extend(facts.branches);
    }
    let now = time::now();
    app.tx(|t| {
        let configs = crate::profiles::configs::rows(t)?;
        let mut rows: Vec<NewRow> = vec![];
        let explicit = input.claude_config_id.clone().flatten().is_some_and(|c| some(&c).is_some());
        let mut lead_config = None;
        for p in &projects {
            let mut row = if rows.is_empty() {
                let row = decide::create(input, &create_facts(t, input)?, &now)?;
                lead_config = configs.iter().find(|c| explicit && Some(&c.id) == row.edit.task.claude_config_id.as_ref());
                row
            } else {
                let own = repo::configs(t, &p.profile_id, Some(&p.id))?;
                let theirs: Vec<AgentConfig> = own.iter().filter_map(|id| configs.iter().find(|c| c.id == *id).cloned()).collect();
                let (config, model) = follower(lead_config, &theirs, input.model.as_ref().and_then(Option::as_deref));
                let status = input.status.map(|s| if s == Status::InProgress { Status::Todo } else { s });
                let input = NewTask {
                    project_id: Some(p.id.clone()),
                    status,
                    model: Some(model),
                    claude_config_id: config.map(Some),
                    title: input.title.clone(),
                    description: input.description.clone(),
                    resolution: input.resolution,
                    use_worktree: input.use_worktree,
                    effort: input.effort,
                    output_style: input.output_style.clone(),
                    labels: input.labels.clone(),
                    external_links: input.external_links.clone(),
                    ..NewTask::default()
                };
                let facts = CreateFacts { place: Place::Project(Box::new(p.clone())), profile_id: p.profile_id.clone(), configs: own, tasks: vec![] };
                decide::create(&input, &facts, &now)?
            };
            if !row.edit.task.use_worktree {
                let why = format!("{} doesn't use worktrees (it has no git repository, or they're off), so it can't be in a set", p.name);
                return Err(invalid("also_in", why));
            }
            created_by(&mut row, by);
            rows.push(row);
        }
        let mut rows = rows.into_iter();
        let first = rows.next().ok_or_else(|| defect("a set with no lead"))?;
        let lead = repo::insert(t, &uuid(), &first, &now)?;
        for p in &projects {
            branches.extend(repo::project_tasks(t, &p.id)?.into_iter().flat_map(|t| [t.branch, t.set_branch]).flatten());
        }
        let base = sets::branch_base(&lead.key, &lead.title);
        let branch = sets::free_branch(&base, &branches).ok_or_else(|| {
            let last = sets::BRANCH_SUFFIX_MAX;
            conflict(ConflictReason::DuplicateName, format!("{base} and its -2 to -{last} are all taken in the set's repositories"))
        })?;
        let pen = match pens::of_new(&lead, input.pen.as_ref().and_then(Option::as_ref))? {
            Some(name) => name,
            None => pens::check_name(&sets::pen_name(&lead.title))?,
        };
        let pen = pens::named(t, &lead.profile_id, &pen)?;
        let mut edit = Edit::of(&lead);
        put!(edit.set_branch = Some(branch.clone()));
        put!(edit.pen_id = Some(pen.clone()));
        repo::write(t, &lead.id, &edit, &now)?;
        let mut ids = vec![lead.id.clone()];
        for mut row in rows {
            let edit = &mut row.edit;
            put!(edit.lead_id = Some(lead.id.clone()));
            put!(edit.set_branch = Some(branch.clone()));
            put!(edit.pen_id = Some(pen.clone()));
            ids.push(repo::insert(t, &uuid(), &row, &now)?.id);
        }
        for id in &ids {
            let task = repo::need(t, id)?;
            repo::told(t, &task);
            offer(t, None, Some(task), by, vec![]);
        }
        repo::need(t, &lead.id)
    })
}
