//! The tasks service (apps/server/src/tasks/Tasks.ts): every change takes the task's lock, loads it, decides
//! (`decide.rs`), commits in one transaction with its events, and offers the change to the reactor after the commit.
//!
//! What git and GitHub say of a task for a change (`MergeFacts`) is what the TypeScript reads with no merge area
//! registered: nothing (`GitFacts::default()`), until the merge area (R5) reads them. A set across repositories reads
//! its repositories' branches with the board's git helper (`crate::git::repo_facts`), the TypeScript's `branchReader`.

use huntaway_platform::changes::{Actor, Change, ChangeNote, NoteLevel};
use huntaway_platform::db::Tx;
use huntaway_platform::keyed_lock::LockKey;
use huntaway_protocol::contracts::{
    ConflictReason, NewTask, StartFrom, StartFromInput, Status, Task, TaskKind, TaskPatch, TaskType,
};
use huntaway_protocol::domain::thread_kind::ThreadKindFields;
use huntaway_protocol::errors::RpcError;
use huntaway_store::rows::pen;
use rusqlite::Connection;
use serde_json::json;

use super::columns::{TaskColumns, lead_id, set_branch};
use super::decide::{decide_create, decide_deleted, decide_update, derive_columns};
use super::facts::{CreateFacts, GitFacts, NewRow, Place, ProjectFacts, UpdateFacts};
use super::pen_checks::{PenWanted, can_be_in_pen, check_pen_name, next_pen_color, pen_wanted};
use super::repo;
use super::sets::{
    Gone, check_set, closed_unmerged, free_branch_name, hand_on_set, lead_of, set_branch_base,
    set_pen_name,
};
use crate::{Areas, Fail, new_id, now, wire};

fn task_not_found(id: &str) -> Fail {
    Fail::Error(RpcError::not_found("task", id))
}

fn invalid(field: &str, reason: impl Into<String>) -> Fail {
    Fail::Error(RpcError::invalid(field, reason))
}

fn conflict(reason: ConflictReason, detail: impl Into<String>) -> Fail {
    Fail::Error(RpcError::Conflict {
        reason,
        detail: detail.into(),
    })
}

/// The task, or `NotFound("task", id)`.
fn load(c: &Connection, id: &str) -> Result<Task, Fail> {
    repo::get(c, id)?.ok_or_else(|| task_not_found(id))
}

/// `{ type: "task", task }`, after the commit.
fn emit_task(tx: &mut Tx<'_>, task: &Task) -> Result<(), Fail> {
    let value = serde_json::to_value(task).map_err(|e| Fail::Defect(e.to_string()))?;
    tx.emit("task", [("task".to_owned(), value)]);
    Ok(())
}

/// What a change did, for the reactor.
type Changed = (Option<Task>, Option<Task>);

/// The tasks a request names by id: what it depends on, starts from or merges into.
fn named_by(
    depends_on: Option<&Vec<String>>,
    start_from: Option<&Option<StartFromInput>>,
    merges_into: Option<&Option<String>>,
) -> Vec<String> {
    let mut out: Vec<String> = depends_on.cloned().unwrap_or_default();
    if let Some(Some(StartFromInput::StartFrom(StartFrom::Task { task_id }))) = start_from {
        out.push(task_id.clone());
    }
    if let Some(Some(m)) = merges_into
        && !m.trim().is_empty()
    {
        out.push(m.trim().to_owned());
    }
    out
}

/// The pen a new task asks for by name (None: none), checked against what it is.
fn new_task_pen(task: &Task, name: Option<&Option<String>>) -> Result<Option<String>, Fail> {
    let Some(Some(name)) = name else {
        return Ok(None);
    };
    if name.trim().is_empty() {
        return Ok(None);
    }
    if !can_be_in_pen(&ThreadKindFields::from(task)) {
        return Err(invalid("pen", "only a task on the board can be in a pen"));
    }
    Ok(Some(check_pen_name(name)?))
}

fn same(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

/// What a set's task in project `project` is made from, beside its lead made from `input` (`followerInput`).
fn follower_input(input: &NewTask, project: &str) -> NewTask {
    NewTask {
        project_id: Some(project.to_owned()),
        profile_id: None,
        group: None,
        title: input.title.clone(),
        description: input.description.clone(),
        status: input.status.map(|s| {
            if s == Status::InProgress {
                Status::Todo
            } else {
                s
            }
        }),
        resolution: input.resolution,
        use_worktree: input.use_worktree,
        model: input.model.clone(),
        effort: input.effort,
        output_style: input.output_style.clone(),
        start: None,
        claude_config_id: None,
        depends_on: None,
        task_type: None,
        labels: input.labels.clone(),
        external_links: input.external_links.clone(),
        fanout_id: None,
        start_from: None,
        merges_into: None,
        pen: None,
        also_in: None,
    }
}

/// Whether `now` isn't the task `read` was, as far as what was read of git and GitHub for it goes.
fn moved_on(read: &Task, now: &Task) -> bool {
    now.status != read.status
        || now.merging != read.merging
        || now.merges_into != read.merges_into
        || now.branch != read.branch
        || now.pr_url != read.pr_url
}

/// The tasks a change may name: its project's, and those named by id that aren't.
fn linkable(c: &Connection, project_id: Option<&str>, named: &[String]) -> Result<Vec<Task>, Fail> {
    let mut own = match project_id {
        Some(p) => repo::project_tasks(c, p)?,
        None => vec![],
    };
    let others: Vec<String> = named
        .iter()
        .filter(|id| !own.iter().any(|t| &t.id == *id))
        .cloned()
        .collect();
    own.extend(repo::get_many(c, &others)?);
    Ok(own)
}

/// The profile's pen called `name` (a checked name), made (with a `pens` event) if it has none.
fn pen_named(tx: &mut Tx<'_>, profile: &str, name: &str, at: &str) -> Result<String, Fail> {
    if let Some(found) = pen::by_name(tx, profile, name)? {
        return Ok(found.id);
    }
    let id = new_id();
    let used: Vec<String> = pen::of_profile(tx, profile)?
        .iter()
        .map(|p| p.color.as_str().to_owned())
        .collect();
    let color = next_pen_color(&used);
    pen::insert_last(tx, &id, profile, name, true, color.as_str(), at)?;
    let pens = wire::pens_of(tx, profile)?;
    tx.emit(
        "pens",
        [
            ("profile_id".to_owned(), json!(profile)),
            (
                "pens".to_owned(),
                serde_json::to_value(pens).map_err(|e| Fail::Defect(e.to_string()))?,
            ),
        ],
    );
    Ok(id)
}

/// The pen `patch` puts `before` in, made if it names one the profile hasn't; None when it asks for none.
fn resolve_pen(
    tx: &mut Tx<'_>,
    before: &Task,
    patch: &TaskPatch,
    at: &str,
) -> Result<Option<Option<String>>, Fail> {
    match pen_wanted(&ThreadKindFields::from(before), patch)? {
        PenWanted::Keep => Ok(None),
        PenWanted::Out => Ok(Some(None)),
        PenWanted::ById(id) => match pen::get(tx, &id)? {
            Some(p) if p.profile_id == before.profile_id => Ok(Some(Some(p.id))),
            _ => Err(Fail::Error(RpcError::not_found("pen", id))),
        },
        PenWanted::ByName(name) => Ok(Some(Some(pen_named(tx, &before.profile_id, &name, at)?))),
    }
}

/// What `decide_update` needs beyond the row (`updateFacts`).
fn update_facts(
    c: &Connection,
    before: &Task,
    patch: &TaskPatch,
    git: GitFacts,
) -> Result<UpdateFacts, Fail> {
    let project = match &before.project_id {
        Some(p) => repo::project(c, p)?,
        None => None,
    };
    let links =
        patch.depends_on.is_some() || patch.merges_into.is_some() || patch.start_from.is_some();
    let merge = patch.status == Some(Status::ReadyForMerge);
    let leaves = before.status == Status::Todo
        && patch.status.is_some()
        && patch.status != Some(Status::Todo);
    let configs = if patch.claude_config_id.is_some() {
        repo::configs(c, &before.profile_id, project.as_ref())?
    } else {
        vec![]
    };
    let tasks = if links || merge {
        let named = named_by(
            patch.depends_on.as_ref(),
            patch.start_from.as_ref(),
            patch.merges_into.as_ref(),
        );
        linkable(c, before.project_id.as_deref(), &named)?
    } else {
        vec![]
    };
    let end_of_merge_queue = if merge {
        repo::end_position(c, before.project_id.as_deref(), Status::ReadyForMerge)?
    } else {
        0.0
    };
    let lead_holds = if leaves && lead_id(before).is_some() {
        repo::held_by(c, &before.id)?.map(|t| t.key)
    } else {
        None
    };
    Ok(UpdateFacts {
        project,
        running: before.running,
        configs,
        tasks,
        end_of_merge_queue,
        lead_holds,
        ..Default::default()
    }
    .with_git(git))
}

/// What `decide_create` needs (`createFacts`): the place, its configs and the tasks it may name.
fn create_facts(c: &Connection, input: &NewTask) -> Result<CreateFacts, Fail> {
    if let Some(project_id) = &input.project_id {
        let Some(project) = repo::project(c, project_id)? else {
            return Err(Fail::Error(RpcError::not_found(
                "project",
                project_id.as_str(),
            )));
        };
        let links =
            input.depends_on.is_some() || input.merges_into.is_some() || input.start_from.is_some();
        let tasks = if links {
            let named = named_by(
                input.depends_on.as_ref(),
                input.start_from.as_ref(),
                input.merges_into.as_ref(),
            );
            linkable(c, Some(&project.id), &named)?
        } else {
            vec![]
        };
        let configs = repo::configs(c, &project.profile_id, Some(&project))?;
        return Ok(CreateFacts {
            place: Place::Project(project),
            configs,
            tasks,
        });
    }
    let Some(profile_id) = &input.profile_id else {
        return Err(invalid("project_id", "give a project_id, or a profile_id"));
    };
    let Some(profile) = repo::profile(c, profile_id)? else {
        return Err(Fail::Error(RpcError::not_found(
            "profile",
            profile_id.as_str(),
        )));
    };
    let place = match &input.group {
        None => Place::Scratch {
            profile_id: profile.id.clone(),
        },
        Some(group) => Place::Group {
            profile_id: profile.id.clone(),
            group: group.clone(),
            projects: repo::group_projects(c, &profile.id, group.trim())?,
        },
    };
    Ok(CreateFacts {
        place,
        configs: repo::configs(c, &profile.id, None)?,
        tasks: vec![],
    })
}

/// Writes `columns` on `before`, emits the task, and returns it as it is now (`commit`).
fn commit(tx: &mut Tx<'_>, before: &Task, columns: &TaskColumns, at: &str) -> Result<Task, Fail> {
    repo::write(tx, &before.id, columns, at)?;
    let after = repo::load(tx, &before.id)?;
    emit_task(tx, &after)?;
    Ok(after)
}

/// HE-119: a set's lead deleted or closed (`gone`, as it is now) hands its set on, in the transaction that deleted or
/// closed it (`handOn`).
fn hand_on(tx: &mut Tx<'_>, gone: &Task, how: Gone, at: &str) -> Result<Vec<Changed>, Fail> {
    if gone.kind != TaskKind::Task || lead_id(gone).is_some() {
        return Ok(vec![]);
    }
    let set = repo::in_set(tx, lead_of(gone))?;
    let mut out = vec![];
    for (id, lead) in hand_on_set(&set, gone, how) {
        let before = repo::load(tx, &id)?;
        let columns = TaskColumns {
            lead_id: Some(lead),
            ..Default::default()
        };
        let after = commit(tx, &before, &columns, at)?;
        out.push((Some(before), Some(after)));
    }
    Ok(out)
}

/// `handOn` for a change that closed `after` without merging it.
fn hand_on_closed(
    tx: &mut Tx<'_>,
    before: &Task,
    after: &Task,
    at: &str,
) -> Result<Vec<Changed>, Fail> {
    if !closed_unmerged(before) && closed_unmerged(after) {
        hand_on(tx, after, Gone::Closed, at)
    } else {
        Ok(vec![])
    }
}

impl Areas {
    fn offer(&self, cause: &Actor, done: Vec<Changed>, notes: &[ChangeNote]) {
        for (before, after) in done {
            self.changes.offer(Change::TaskChanged {
                before: before.map(Box::new),
                after: after.map(Box::new),
                cause: cause.clone(),
                notes: notes.to_vec(),
            });
        }
    }

    /// `Tasks.get`: by id.
    pub fn tasks_get_by_id(&self, id: &str) -> Result<Task, Fail> {
        self.db.read(|c| load(c, id))
    }

    /// `Tasks.create`: a task in a project, a scratch task in none, or a group task, in the pen `pen` names. With
    /// `also_in`, a set across repositories (HE-117); the lead is returned.
    pub async fn tasks_create(&self, input: &NewTask, by: &Actor) -> Result<Task, Fail> {
        if let Some(also) = &input.also_in
            && !also.is_empty()
        {
            return self.tasks_create_set(input, also, by).await;
        }
        let at = now();
        let id = new_id();
        let created_by = match by {
            Actor::Agent { task_id: Some(t) } => Some(t.clone()),
            _ => None,
        };
        let task = self.db.tx(|tx| {
            let facts = create_facts(tx, input)?;
            let mut row = decide_create(input, &facts, &at)?;
            if let Some(t) = &created_by {
                row.columns.created_by = Some(Some(t.clone()));
            }
            repo::insert(tx, &id, &row, &at)?;
            let mut created = repo::load(tx, &id)?;
            if let Some(name) = new_task_pen(&created, input.pen.as_ref())? {
                let pen_id = pen_named(tx, &created.profile_id, &name, &at)?;
                let columns = TaskColumns {
                    pen_id: Some(Some(pen_id)),
                    ..Default::default()
                };
                repo::write(tx, &id, &columns, &at)?;
                created = repo::load(tx, &id)?;
            }
            emit_task(tx, &created)?;
            Ok::<_, Fail>(created)
        })?;
        self.offer(by, vec![(None, Some(task.clone()))], &[]);
        Ok(task)
    }

    /// The projects `refs` (ids or keys) name in `lead`'s profile, each once and none of them `lead`.
    fn set_projects(
        &self,
        lead: &ProjectFacts,
        refs: &[String],
    ) -> Result<Vec<ProjectFacts>, Fail> {
        let mine: Vec<ProjectFacts> = self
            .db
            .read(repo::projects)?
            .into_iter()
            .filter(|p| p.profile_id == lead.profile_id)
            .collect();
        let mut out: Vec<ProjectFacts> = vec![];
        for r in refs.iter().map(|r| r.trim()) {
            let p = mine
                .iter()
                .find(|x| x.id == r)
                .or_else(|| mine.iter().find(|x| same(&x.key, r)))
                .or_else(|| {
                    mine.iter()
                        .find(|x| x.former_keys.iter().any(|k| same(k, r)))
                });
            let Some(p) = p else {
                return Err(invalid(
                    "also_in",
                    format!("no project \"{r}\" on this board"),
                ));
            };
            if p.id == lead.id {
                return Err(invalid(
                    "also_in",
                    format!("{} is the set's own project: name only the others", p.name),
                ));
            }
            if out.iter().any(|x| x.id == p.id) {
                return Err(invalid("also_in", format!("{} is named twice", p.name)));
            }
            out.push(p.clone());
        }
        Ok(out)
    }

    /// A set across repositories (HE-117, `createSet`): the lead in `input`'s project, a task in each of `also`'s,
    /// all on one branch name and in one pen, in one transaction. The repositories' branches are read first.
    async fn tasks_create_set(
        &self,
        input: &NewTask,
        also: &[String],
        by: &Actor,
    ) -> Result<Task, Fail> {
        check_set(input, also)?;
        let lead_project = match &input.project_id {
            Some(p) => self.db.read(|c| repo::project(c, p))?,
            None => None,
        };
        let Some(lead_project) = lead_project else {
            return Err(Fail::Error(RpcError::not_found(
                "project",
                input.project_id.clone().unwrap_or_default(),
            )));
        };
        let mut projects = vec![lead_project.clone()];
        projects.extend(self.set_projects(&lead_project, also)?);
        let mut repos = vec![];
        for p in &projects {
            repos.push(crate::git::repo_facts(self, &p.id).await?);
        }
        // One task per repository: two projects on one would have two worktrees on one branch, which git refuses.
        for (i, r) in repos.iter().enumerate() {
            let j = repos
                .iter()
                .position(|o| o.repository == r.repository)
                .unwrap_or(i);
            if j < i {
                return Err(invalid(
                    "also_in",
                    format!(
                        "{} and {} are on the same repository, and a set has one task per repository: leave one out",
                        projects[j].name, projects[i].name
                    ),
                ));
            }
        }
        let from_git: Vec<String> = repos.into_iter().flat_map(|r| r.branches).collect();
        let at = now();
        let created_by = match by {
            Actor::Agent { task_id: Some(t) } => Some(t.clone()),
            _ => None,
        };
        let (lead, all) = self.db.tx(|tx| {
            // Every task is decided before any is inserted. The others start nothing of their own.
            let mut planned: Vec<(String, NewRow)> = vec![];
            for p in &projects {
                let is_lead = p.id == lead_project.id;
                let own = if is_lead {
                    input.clone()
                } else {
                    follower_input(input, &p.id)
                };
                let facts = if is_lead {
                    create_facts(tx, &own)?
                } else {
                    CreateFacts {
                        place: Place::Project(p.clone()),
                        configs: repo::configs(tx, &p.profile_id, Some(p))?,
                        tasks: vec![],
                    }
                };
                let mut row = decide_create(&own, &facts, &at)?;
                if row.columns.use_worktree != Some(true) {
                    return Err(invalid(
                        "also_in",
                        format!(
                            "{} doesn't use worktrees (it has no git repository, or they're off), so it can't be in a set",
                            p.name
                        ),
                    ));
                }
                if let Some(t) = &created_by {
                    row.columns.created_by = Some(Some(t.clone()));
                }
                planned.push((new_id(), row));
            }
            let Some((first_id, first_row)) = planned.first() else {
                return Err(Fail::Defect("a set with no lead".into()));
            };
            repo::insert(tx, first_id, first_row, &at)?;
            let lead = repo::load(tx, first_id)?;
            // Free in every repository, and of the branches these projects' tasks have or are to be made on.
            let mut given = vec![];
            for p in &projects {
                for t in repo::project_tasks(tx, &p.id)? {
                    for b in [t.branch.as_deref(), set_branch(&t)].into_iter().flatten() {
                        if !b.is_empty() {
                            given.push(b.to_owned());
                        }
                    }
                }
            }
            let base = set_branch_base(&lead.key, &lead.title);
            let mut taken = from_git.clone();
            taken.extend(given);
            let Some(branch) = free_branch_name(&base, &taken) else {
                return Err(conflict(
                    ConflictReason::DuplicateName,
                    format!("{base} and its -2 to -50 are all taken in the set's repositories"),
                ));
            };
            let pen_name = match new_task_pen(&lead, input.pen.as_ref())? {
                Some(n) => n,
                None => check_pen_name(&set_pen_name(&lead.title))?,
            };
            let pen_id = pen_named(tx, &lead.profile_id, &pen_name, &at)?;
            let columns = TaskColumns {
                set_branch: Some(Some(branch.clone())),
                pen_id: Some(Some(pen_id.clone())),
                ..Default::default()
            };
            repo::write(tx, &lead.id, &columns, &at)?;
            for (id, row) in planned.iter().skip(1) {
                let mut row = row.clone();
                row.columns.lead_id = Some(Some(lead.id.clone()));
                row.columns.set_branch = Some(Some(branch.clone()));
                row.columns.pen_id = Some(Some(pen_id.clone()));
                repo::insert(tx, id, &row, &at)?;
            }
            let mut all = vec![];
            for (id, _) in &planned {
                all.push(repo::load(tx, id)?);
            }
            for t in &all {
                emit_task(tx, t)?;
            }
            Ok::<_, Fail>((repo::load(tx, &lead.id)?, all))
        })?;
        self.offer(by, all.into_iter().map(|a| (None, Some(a))).collect(), &[]);
        Ok(lead)
    }

    /// `Tasks.update`: what `patch` writes on the task, decided under its lock.
    pub async fn tasks_update(
        &self,
        id: &str,
        patch: &TaskPatch,
        by: &Actor,
    ) -> Result<Task, Fail> {
        self.tasks_update_then(id, patch, by, |_| None).await
    }

    /// [`Self::tasks_update`], then `then`'s columns for the task as the update left it, in the same transaction: a
    /// read never sees it between the two (a stack level moved to Ready for merge and joined to its run, which the
    /// web app's `tasks.update` then `tasks.change` leaves visible between them). Each write is told as its own change,
    /// as the two calls tell them.
    pub async fn tasks_update_then(
        &self,
        id: &str,
        patch: &TaskPatch,
        by: &Actor,
        then: impl FnOnce(&Task) -> Option<TaskColumns>,
    ) -> Result<Task, Fail> {
        let read = self.db.read(|c| load(c, id))?;
        // What git and GitHub say, read before the task's lock by the merge area (`MergeFacts.read`): the facts with
        // nothing read (`NO_GIT_FACTS`) when the change needs none or no merge area is registered.
        let reader = self
            .merge_facts
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let git = match reader {
            Some(r) if super::decide::needs_git_facts(&read, patch) => r.read(&read, patch).await,
            _ => GitFacts::default(),
        };
        let _held = self.locks.lock(LockKey::Task(id.to_owned())).await;
        let at = now();
        let no_agents = self.no_agents;
        let done = self.db.tx(|tx| {
            let before = load(tx, id)?;
            if super::decide::needs_git_facts(&read, patch) && moved_on(&read, &before) {
                return Err(conflict(
                    ConflictReason::ChangedMeanwhile,
                    "the task changed meanwhile (it was moved, started merging, or its branch was made); try again",
                ));
            }
            let pen = resolve_pen(tx, &before, patch, &at)?;
            let mut facts = update_facts(tx, &before, patch, git)?;
            facts.pen = pen;
            let decision = decide_update(&before, patch, &facts, by, &at)?;
            // Nothing to write: nothing changed, and nothing is told.
            if decision.columns.is_empty() {
                return Ok::<_, Fail>((before, None, vec![], vec![]));
            }
            let mut notes: Vec<ChangeNote> = decision
                .notes
                .iter()
                .map(|text| ChangeNote {
                    level: NoteLevel::Info,
                    text: text.clone(),
                })
                .collect();
            if decision.columns.merging == Some(true) && !before.merging && no_agents {
                notes.push(ChangeNote {
                    level: NoteLevel::Warning,
                    text: "Agents can't run on this host yet (no Claude Code or Codex found), so the task waits in the merge queue until they can".into(),
                });
            }
            let after = commit(tx, &before, &decision.columns, &at)?;
            let mut set = hand_on_closed(tx, &before, &after, &at)?;
            if let Some(columns) = then(&after) {
                let columns = derive_columns(&after, columns, &at, None);
                let last = commit(tx, &after, &columns, &at)?;
                set.extend(hand_on_closed(tx, &after, &last, &at)?);
                set.insert(0, (Some(after.clone()), Some(last)));
            }
            Ok((before, Some(after), notes, set))
        })?;
        let (before, after, notes, set) = done;
        let Some(after) = after else {
            return Ok(before);
        };
        let last = set
            .first()
            .filter(|(b, _)| b.as_ref().is_some_and(|b| b.id == after.id))
            .and_then(|(_, a)| a.clone())
            .unwrap_or_else(|| after.clone());
        self.offer(by, vec![(Some(before), Some(after))], &notes);
        self.offer(by, set, &[]);
        Ok(last)
    }

    /// `Tasks.change`: for other services, columns the patch doesn't expose, with the same derived columns. `decide`
    /// sees the task as it is under its lock and returns the columns to write, or None to leave it.
    pub async fn tasks_change(
        &self,
        id: &str,
        decide: impl FnOnce(&Task) -> Option<TaskColumns>,
        cause: &Actor,
    ) -> Result<Task, Fail> {
        let _held = self.locks.lock(LockKey::Task(id.to_owned())).await;
        let at = now();
        let (before, after, set) = self.db.tx(|tx| {
            let before = load(tx, id)?;
            let Some(columns) = decide(&before) else {
                return Ok::<_, Fail>((before, None, vec![]));
            };
            let previews = match (&before.project_id, columns.pr_url.is_some()) {
                (Some(p), true) => repo::project(tx, p)?.and_then(|p| p.pr_preview_url),
                _ => None,
            };
            let columns = derive_columns(&before, columns, &at, previews.as_deref());
            let after = commit(tx, &before, &columns, &at)?;
            let set = hand_on_closed(tx, &before, &after, &at)?;
            Ok((before, Some(after), set))
        })?;
        let Some(after) = after else {
            return Ok(before);
        };
        let mut done = vec![(Some(before), Some(after.clone()))];
        done.extend(set);
        self.offer(cause, done, &[]);
        Ok(after)
    }

    /// `Tasks.delete`: what points at it is put right (dependants, tasks merging into it, stack levels on it), its
    /// queue and steer rows go, then its row (its review threads with it). The assistant is never deleted.
    /// `delete_branch` is for its worktree's branch, which the server's `TaskDeletion` removes before this.
    pub async fn tasks_delete(
        &self,
        id: &str,
        _delete_branch: bool,
        by: &Actor,
    ) -> Result<(), Fail> {
        let _held = self.locks.lock(LockKey::Task(id.to_owned())).await;
        let at = now();
        let done = self.db.tx(|tx| {
            let gone = load(tx, id)?;
            // The profile's assistant lasts: it goes only with its profile.
            if gone.kind == TaskKind::Task && gone.task_type == Some(TaskType::Assistant) {
                return Err(conflict(
                    ConflictReason::InUse,
                    "the profile's assistant can't be deleted",
                ));
            }
            let reviews = repo::review_threads(tx, id)?;
            let siblings = match &gone.project_id {
                Some(p) => repo::project_tasks(tx, p)?,
                None => vec![],
            };
            let mut changed: Vec<Changed> = vec![];
            for (other, columns) in decide_deleted(&gone, &siblings) {
                let Some(before) = siblings.iter().find(|t| t.id == other) else {
                    continue;
                };
                let columns = derive_columns(before, columns, &at, None);
                let after = commit(tx, before, &columns, &at)?;
                changed.push((Some(before.clone()), Some(after)));
            }
            // HE-105: its stack's thread, when no level is left to take it, goes with it (the row cascades).
            let threads: Vec<&Task> = siblings
                .iter()
                .filter(|t| {
                    t.task_type == Some(TaskType::Stack)
                        && t.parent_id.as_deref() == Some(id)
                        && !changed
                            .iter()
                            .any(|(b, _)| b.as_ref().is_some_and(|b| b.id == t.id))
                })
                .collect();
            let threads: Vec<Task> = threads.into_iter().cloned().collect();
            // HE-119: a set's lead hands its set on.
            changed.extend(hand_on(tx, &gone, Gone::Deleted, &at)?);
            repo::delete(tx, id)?;
            for r in reviews.iter().chain(threads.iter()).chain([&gone]) {
                tx.emit(
                    "task_deleted",
                    [
                        ("id".to_owned(), json!(r.id)),
                        ("project_id".to_owned(), json!(r.project_id)),
                    ],
                );
            }
            changed.push((Some(gone), None));
            Ok::<_, Fail>(changed)
        })?;
        self.offer(by, done, &[]);
        Ok(())
    }
}
