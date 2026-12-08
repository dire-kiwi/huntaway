//! `Learning.ts`' methods (HE-127): a profile's subjects, one with its record, and making, changing and removing one
//! with its thread. Behind `learning.subjects`, `learning.subject`, `learning.create`, `learning.update` and
//! `learning.remove`.

use huntaway_board::tasks::columns::TaskColumns;
use huntaway_board::tasks::facts::{NewRow, NumberFamily};
use huntaway_board::tasks::repo as task_repo;
use huntaway_board::{Fail, new_id, now};
use huntaway_platform::changes::Actor;
use huntaway_protocol::contracts::{
    ConflictReason, LearningSubject, LearningSubjectDetail, NewSubject, SUBJECT_PROJECTS_MAX,
    Status, SubjectPatch, SubjectStatus, Task, TaskType,
};
use huntaway_protocol::errors::RpcError;
use huntaway_store::rows::learning::{
    self as rows, NewSubjectRow, SubjectColumns, SubjectRow, SubjectsOf,
};
use serde_json::json;

use super::text::{StartFacts, start_message};
use super::{Judged, Learning, changed, client_question};
use crate::js;

/// The longest a subject's name may be.
const NAME_MAX: usize = 200;

/// A subject's name, trimmed, or why it can't be one.
fn check_name(name: &str) -> Result<String, Fail> {
    let trimmed = js::trim(name);
    if trimmed.is_empty() {
        return Err(RpcError::invalid("name", "a subject needs a name").into());
    }
    if js::len(trimmed) > NAME_MAX {
        return Err(RpcError::invalid(
            "name",
            format!("a subject's name is {NAME_MAX} characters at most"),
        )
        .into());
    }
    Ok(trimmed.to_owned())
}

fn taken(name: &str, in_project: bool) -> Fail {
    Fail::Error(RpcError::Conflict {
        reason: ConflictReason::DuplicateName,
        detail: if in_project {
            format!("the project has a subject named {name} already")
        } else {
            format!("the profile has a subject of no project named {name} already")
        },
    })
}

/// A blank guide (or HE-134 model) is none.
fn none_if_blank(v: Option<&str>) -> Option<String> {
    js::blank(v)
}

/// Whose subjects `learning.subjects` lists.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Of<'a> {
    Project(&'a str),
    Profile(&'a str),
}

fn emit_task(tx: &mut huntaway_platform::db::Tx<'_>, task: &Task) {
    tx.emit(
        "task",
        [(
            "task".to_owned(),
            serde_json::to_value(task).unwrap_or_default(),
        )],
    );
}

impl Learning {
    /// Subjects with their levels.
    fn views(&self, subjects: Vec<SubjectRow>) -> Result<Vec<Judged>, Fail> {
        let ids: Vec<String> = subjects.iter().map(|s| s.id.clone()).collect();
        let (objectives, questions) = self
            .db
            .read(|c| Ok::<_, Fail>((rows::objectives(c, &ids)?, rows::questions(c, &ids)?)))?;
        Ok(subjects
            .into_iter()
            .map(|s| Judged::new(s, objectives.clone(), questions.clone()))
            .collect())
    }

    /// A project's subjects, or a profile's (every project's, and those of no project), oldest first.
    pub fn subjects(&self, of: Of<'_>) -> Result<Vec<LearningSubject>, Fail> {
        self.on()?;
        let found = self.db.read(|c| match of {
            Of::Project(p) => {
                if task_repo::project(c, p)?.is_none() {
                    return Err(Fail::Error(RpcError::not_found("project", p)));
                }
                Ok(rows::subjects(c, SubjectsOf::Project(p))?)
            }
            Of::Profile(p) => {
                if task_repo::profile(c, p)?.is_none() {
                    return Err(Fail::Error(RpcError::not_found("profile", p)));
                }
                Ok(rows::subjects(
                    c,
                    SubjectsOf::Profile {
                        id: p,
                        alone: false,
                    },
                )?)
            }
        })?;
        Ok(self.views(found)?.iter().map(Judged::view).collect())
    }

    /// A subject with its objectives and questions as a client gets them, and whether the rule says it's known.
    pub fn subject(&self, id: &str) -> Result<LearningSubjectDetail, Fail> {
        self.on()?;
        let j = self.judge(self.load(id)?)?;
        Ok(LearningSubjectDetail {
            subject: j.view(),
            objectives: j.objectives.iter().map(|o| j.objective_wire(o)).collect(),
            questions: j.questions.iter().map(client_question).collect(),
            known: j.decision.known,
            r#final: j.decision.r#final.clone(),
        })
    }

    /// The subject whose thread `task` is, if it's one.
    pub fn of_thread(&self, task: &str) -> Result<Option<LearningSubject>, Fail> {
        self.on()?;
        match self
            .db
            .read(|c| rows::of_thread(c, task).map_err(Fail::from))?
        {
            Some(s) => Ok(Some(self.judge(s)?.view())),
            None => Ok(None),
        }
    }

    /// HE-138: refuses other projects for a subject of `profile` to read: too many, one that isn't there, another
    /// profile's, or an archived one.
    fn check_reads(&self, profile: &str, projects: &[String]) -> Result<(), Fail> {
        if projects.len() as i64 > SUBJECT_PROJECTS_MAX {
            return Err(RpcError::invalid(
                "projects",
                format!("a subject reads {SUBJECT_PROJECTS_MAX} other projects at most"),
            )
            .into());
        }
        for p in projects {
            let other = self
                .db
                .read(|c| task_repo::project(c, p))?
                .ok_or_else(|| Fail::Error(RpcError::not_found("project", p)))?;
            let why = if other.profile_id != profile {
                "is another profile's"
            } else if other.archived {
                "is archived"
            } else {
                continue;
            };
            return Err(RpcError::invalid(
                "projects",
                format!("the project \"{}\" {why}", other.name),
            )
            .into());
        }
        Ok(())
    }

    /// Makes a subject and its thread in one transaction (`task` and `learning` events), then starts the thread on the
    /// subject. HE-138: the thread runs with `effort` and reads `projects` too. A thread that can't start is left in To do: the subject is made all the same.
    pub async fn create(&self, input: &NewSubject) -> Result<LearningSubject, Fail> {
        self.on()?;
        let name = check_name(&input.name)?;
        let project_id = input.project_id.clone().flatten();
        let project = match &project_id {
            Some(p) => Some(
                self.db
                    .read(|c| task_repo::project(c, p))?
                    .ok_or_else(|| Fail::Error(RpcError::not_found("project", p)))?,
            ),
            None => None,
        };
        if let Some(p) = &project {
            if p.archived {
                return Err(RpcError::invalid(
                    "project_id",
                    format!("the project \"{}\" is archived", p.name),
                )
                .into());
            }
            if let Some(given) = &input.profile_id
                && *given != p.profile_id
            {
                return Err(RpcError::invalid(
                    "profile_id",
                    format!("the project \"{}\" is another profile's", p.name),
                )
                .into());
            }
        }
        let profile_id = match (&project, &input.profile_id) {
            (Some(p), _) => p.profile_id.clone(),
            (None, Some(p)) => p.clone(),
            (None, None) => {
                return Err(RpcError::invalid(
                    "profile_id",
                    "a subject of no project needs its profile",
                )
                .into());
            }
        };
        if project.is_none()
            && self
                .db
                .read(|c| task_repo::profile(c, &profile_id))?
                .is_none()
        {
            return Err(RpcError::not_found("profile", &profile_id).into());
        }
        let id = new_id();
        let thread_id = new_id();
        let scope = js::trim(input.scope.as_deref().unwrap_or("")).to_owned();
        let guide = none_if_blank(input.guide.clone().flatten().as_deref());
        // HE-134: its thread's own model, which talks with the user, and the one its guide and questions are built on.
        let model = none_if_blank(input.model.clone().flatten().as_deref());
        let build_model = none_if_blank(input.build_model.clone().flatten().as_deref());
        // HE-138: the other projects its thread reads, each its profile's and not archived; its own is its already.
        let mut projects: Vec<String> = vec![];
        for p in input.projects.iter().flatten() {
            if Some(p) != project_id.as_ref() && !projects.contains(p) {
                projects.push(p.clone());
            }
        }
        self.check_reads(&profile_id, &projects)?;
        let at = now();
        let made = self.db.tx(|tx| {
            if rows::by_name(tx, &profile_id, project_id.as_deref(), &name)?.is_some() {
                return Err(taken(&name, project.is_some()));
            }
            let configs = task_repo::configs(tx, &profile_id, project.as_ref())?;
            let row = NewRow {
                // One in no project is numbered with its profile's scratch tasks (`S-<n>`).
                family: if project.is_none() {
                    NumberFamily::Scratch
                } else {
                    NumberFamily::Project
                },
                profile_id: profile_id.clone(),
                project_id: project_id.clone(),
                generate_title: false,
                // Its title is its subject's, and stays so (renamed with it).
                columns: TaskColumns {
                    title: Some(name.clone()),
                    title_pinned: Some(true),
                    description: Some(scope.clone()),
                    status: Some(Status::Todo),
                    task_type: Some(Some(TaskType::Learning)),
                    learning_subject_id: Some(Some(id.clone())),
                    use_worktree: Some(false),
                    claude_config_id: Some(configs.first().cloned()),
                    model: Some(model.clone()),
                    effort: Some(input.effort.flatten()),
                    ..Default::default()
                },
            };
            task_repo::insert(tx, &thread_id, &row, &at)?;
            rows::insert_subject(
                tx,
                &NewSubjectRow {
                    id: id.clone(),
                    profile_id: profile_id.clone(),
                    project_id: project_id.clone(),
                    name: name.clone(),
                    scope: scope.clone(),
                    guide: guide.clone(),
                    task_id: thread_id.clone(),
                    build_model: build_model.clone(),
                    projects: projects.clone(),
                },
                &at,
            )?;
            let thread = task_repo::get(tx, &thread_id)?;
            let stored = rows::subject(tx, &id)?;
            let (Some(thread), Some(stored)) = (thread, stored) else {
                return Err(Fail::Defect("the subject's rows are gone".into()));
            };
            emit_task(tx, &thread);
            changed(tx, &stored, false);
            Ok(stored)
        })?;
        // Its agent starts on the subject. Refused (no agents here, say), the thread waits in To do for the user's message.
        let text = start_message(&StartFacts {
            name: &name,
            scope: &scope,
            guide: guide.as_deref(),
            project: project.is_some(),
        });
        self.send(&thread_id, &text).await;
        Ok(self.judge(made)?.view())
    }

    /// Changes a subject (its thread is renamed with it). `known` only while the rule says it is. Emits `learning`.
    pub async fn update(&self, id: &str, patch: &SubjectPatch) -> Result<LearningSubject, Fail> {
        self.on()?;
        let name = match &patch.name {
            Some(n) => Some(check_name(n)?),
            None => None,
        };
        let at = now();
        let (before, after) = self.db.tx(|tx| {
            let was = rows::subject(tx, id)?
                .ok_or_else(|| Fail::Error(RpcError::not_found("subject", id)))?;
            if let Some(n) = &name
                && n.to_lowercase() != was.name.to_lowercase()
                && rows::by_name(tx, &was.profile_id, was.project_id.as_deref(), n)?.is_some()
            {
                return Err(taken(n, was.project_id.is_some()));
            }
            let mut columns = SubjectColumns {
                name: name.clone(),
                scope: patch.scope.as_deref().map(|s| js::trim(s).to_owned()),
                guide: patch.guide.as_ref().map(|g| none_if_blank(g.as_deref())),
                commit: patch.commit.as_ref().map(|c| none_if_blank(c.as_deref())),
                build_model: patch
                    .build_model
                    .as_ref()
                    .map(|m| none_if_blank(m.as_deref())),
                ..Default::default()
            };
            if let Some(status) = patch.status
                && status.as_str() != was.status
            {
                // Known is the rule's to say, not anyone's choice.
                if status == SubjectStatus::Known {
                    let ids = [was.id.clone()];
                    let j = Judged::new(
                        was.clone(),
                        rows::objectives(tx, &ids)?,
                        rows::questions(tx, &ids)?,
                    );
                    if !j.decision.known {
                        let what = if j.decision.missing.is_empty() {
                            "the final task isn't passed".to_owned()
                        } else {
                            format!(
                                "{} core objective(s) aren't solid",
                                j.decision.missing.len()
                            )
                        };
                        return Err(RpcError::invalid(
                            "status",
                            format!("the subject isn't known yet: {what}"),
                        )
                        .into());
                    }
                    columns.known_at = Some(Some(at.clone()));
                }
                columns.status = Some(status.as_str().to_owned());
            }
            rows::update_subject(tx, id, &columns, &at)?;
            let is =
                rows::subject(tx, id)?.ok_or_else(|| Fail::Defect("the subject is gone".into()))?;
            changed(tx, &is, false);
            Ok::<_, Fail>((was, is))
        })?;
        // Its thread is named after it.
        if let Some(thread) = &after.task_id
            && after.name != before.name
        {
            let title = after.name.clone();
            let rename = |t: &Task| {
                (t.title != title).then(|| TaskColumns {
                    title: Some(title.clone()),
                    ..Default::default()
                })
            };
            match self.areas.tasks_change(thread, rename, &Actor::Board).await {
                Ok(_) | Err(Fail::Error(RpcError::NotFound { .. })) => {}
                Err(e) => return Err(e),
            }
        }
        Ok(self.judge(after)?.view())
    }

    /// Deletes a subject's thread (its agent stopped), then the subject with its objectives and questions.
    pub async fn remove(&self, id: &str, by: &Actor) -> Result<(), Fail> {
        self.on()?;
        let gone = self.load(id)?;
        // Its thread first (its agent stopped), so no run of it works on a subject that's gone.
        if let Some(thread) = &gone.task_id {
            if let Some(runs) = self.runs_area() {
                let _ = runs.abort(thread).await;
            }
            match self.areas.delete_task(thread, false, by).await {
                Ok(())
                | Err(Fail::Error(RpcError::NotFound { .. } | RpcError::Conflict { .. })) => {}
                Err(e) => return Err(e),
            }
        }
        self.db.tx(|tx| {
            rows::delete_subject(tx, id)?;
            changed(tx, &gone, true);
            Ok::<_, Fail>(())
        })
    }
}

/// `{"ok": true}`-free helpers the tools share.
pub(crate) fn levels_json(c: &huntaway_protocol::contracts::LevelCounts) -> serde_json::Value {
    json!({ "new": c.new, "shaky": c.shaky, "solid": c.solid })
}
