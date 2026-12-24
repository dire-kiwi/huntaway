//! What the user learns: subjects, each with its thread, its guide and its quiz.

pub mod decide;
pub mod files;
pub mod guide;
pub mod pages;
pub mod quiz;
#[cfg(test)]
mod tests;

use rusqlite::Connection;
use serde::Deserialize;
use serde_json::json;

use self::decide::{Decision, decide};
use crate::app::{App, Inner};
use crate::contract::types::{
    ConflictReason, LearningObjective, LearningSubject, LearningSubjectDetail, Mark, NewSubject, QuizQuestion, Status, SubjectPatch, SubjectStatus, Task,
    TaskType,
};
use crate::error::{Error, Res, conflict, defect, invalid, not_found, unavailable};
use crate::platform::changes::Actor;
use crate::platform::db::Tx;
use crate::platform::row::{Cols, Rows};
use crate::platform::text::{some, uuid};
use crate::platform::time;
use crate::runs::{self, queue::Outgoing};
use crate::settings::host;
use crate::tasks::repo::{self, Edit, Family, NewRow, put};
use crate::{profiles, projects, tasks};

const NAME_MAX: usize = 200;
const PROJECTS_MAX: usize = 8;

/// Learning is an experiment: everything about it is refused while it is off.
pub fn on(c: &Connection) -> Res<()> {
    let off = || unavailable("learning", "Learning is an experiment: switch it on in Settings → Experiments");
    host::has_experiment(c, "learning")?.then_some(()).ok_or_else(off)
}
/// Tells the boards that a subject changed.
pub fn changed(t: &Tx<'_>, s: &LearningSubject, removed: bool) {
    t.emit(json!({"type": "learning", "profile_id": s.profile_id, "project_id": s.project_id, "subject_id": s.id, "removed": removed}));
}

// The rows. A subject's levels, and an objective's, are worked out from the questions.

fn subjects(c: &Connection, rest: &str, with: impl rusqlite::Params) -> Res<Vec<LearningSubject>> {
    c.rows(
        &format!(
            "SELECT s.id, s.profile_id, s.project_id, s.name, s.scope, s.guide, s.guide_at, t.id AS task_id, s.commit_sha AS \"commit\", s.status,
              s.known_at, s.summary, s.build_model, s.projects, s.created_at, s.updated_at, '{{\"new\":0,\"shaky\":0,\"solid\":0}}' AS levels,
              NULL AS last_asked_at FROM learning_subjects s LEFT JOIN tasks t ON t.id = s.task_id WHERE {rest} ORDER BY s.created_at, s.rowid"
        ),
        with,
    )
}
pub fn subject(c: &Connection, id: &str) -> Res<LearningSubject> {
    subjects(c, "s.id = ?", [id])?.pop().ok_or_else(|| not_found("subject", id))
}
fn named(c: &Connection, profile: &str, project: Option<&str>, name: &str) -> Res<Option<LearningSubject>> {
    Ok(subjects(c, "s.profile_id = ? AND s.project_id IS ? AND s.name = ? COLLATE NOCASE", rusqlite::params![profile, project, name.trim()])?.pop())
}
/// The subject whose own thread this is.
pub fn of_thread(c: &Connection, thread: &Task) -> Res<Option<LearningSubject>> {
    if thread.task_type != Some(TaskType::Learning) {
        return Ok(None);
    }
    Ok(subjects(c, "s.task_id = ?", [&thread.id])?.pop())
}
fn change(c: &Connection, id: &str, cols: Cols) -> Res<()> {
    c.update("learning_subjects", id, &cols.set("updated_at", time::now())).map(drop)
}

fn objectives(c: &Connection, subject: &str) -> Res<Vec<LearningObjective>> {
    c.rows(
        "SELECT id, subject_id, number, text, core, refs, kinds, check_command AS \"check\", retired, created_at, updated_at, 'new' AS level,
          '[]' AS counting, NULL AS needs FROM learning_objectives WHERE subject_id = ? ORDER BY number",
        [subject],
    )
}
fn questions(c: &Connection, rest: &str, with: &str) -> Res<Vec<QuizQuestion>> {
    c.rows(
        &format!(
            "SELECT id, subject_id, number, objectives, kind, final, prompt, options, starter, language, expected, check_command AS \"check\",
              commit_sha AS \"commit\", request_id, asked_at, answer, answered_at, mark, hinted, feedback, marked_at FROM learning_questions
              WHERE {rest} ORDER BY number"
        ),
        [with],
    )
}
/// Adds a row numbered after its subject's last, or as it says: its number.
fn insert_numbered(c: &Connection, table: &str, subject: &str, number: Option<i64>, cols: Cols) -> Res<i64> {
    let next = || c.count(&format!("SELECT COALESCE(MAX(number), 0) + 1 FROM {table} WHERE subject_id = ?"), [subject]);
    let number = number.map_or_else(next, Ok)?;
    c.insert(table, &cols.set("subject_id", subject).set("number", number))?;
    Ok(number)
}

/// A subject with everything asked about it, and what that comes to.
#[derive(Clone, Debug)]
pub struct Judged {
    pub subject: LearningSubject,
    pub objectives: Vec<LearningObjective>,
    pub questions: Vec<QuizQuestion>,
    pub decision: Decision,
}
pub fn judge(c: &Connection, mut subject: LearningSubject) -> Res<Judged> {
    let mut objectives = objectives(c, &subject.id)?;
    let questions = questions(c, "subject_id = ?", &subject.id)?;
    let ruled: Vec<decide::Objective<'_>> =
        objectives.iter().map(|o| decide::Objective { id: &o.id, core: o.core, kinds: &o.kinds, retired: o.retired }).collect();
    let decision = decide(&ruled, &questions);
    for o in &mut objectives {
        if let Some(d) = decision.objectives.get(&o.id) {
            (o.level, o.counting, o.needs) = (d.level, d.counting.clone(), d.needs.clone());
        }
    }
    subject.levels = decision.counts.clone();
    subject.last_asked_at = questions.iter().map(|q| q.asked_at.clone()).max();
    Ok(Judged { subject, objectives, questions, decision })
}

fn is_marked(q: &QuizQuestion) -> bool {
    q.mark.is_some_and(|m| m != Mark::Unanswered)
}

pub enum Of<'a> {
    Project(&'a str),
    Profile(&'a str),
}
pub fn list(app: &App, of: &Of<'_>) -> Res<Vec<LearningSubject>> {
    app.read(|t| {
        on(t)?;
        let all = match of {
            Of::Project(id) => {
                projects::repo::need(t, id)?;
                subjects(t, "s.project_id = ?", [id])?
            }
            Of::Profile(id) => {
                profiles::need(t, id)?;
                subjects(t, "s.profile_id = ?", [id])?
            }
        };
        all.into_iter().map(|s| Ok(judge(t, s)?.subject)).collect()
    })
}
/// A subject as the user sees it: without the answers of the questions that aren't marked yet.
pub fn get(app: &App, id: &str) -> Res<LearningSubjectDetail> {
    app.read(|t| {
        on(t)?;
        let mut j = judge(t, subject(t, id)?)?;
        for q in j.questions.iter_mut().filter(|q| !is_marked(q)) {
            (q.expected, q.check) = (None, None);
        }
        Ok(LearningSubjectDetail { subject: j.subject, objectives: j.objectives, questions: j.questions, known: j.decision.known, r#final: j.decision.r#final })
    })
}

fn name_of(given: &str) -> Res<String> {
    let name = some(given).ok_or_else(|| invalid("name", "a subject needs a name"))?;
    if name.chars().count() > NAME_MAX {
        return Err(invalid("name", format!("a subject's name is {NAME_MAX} characters at most")));
    }
    Ok(name)
}
fn taken(name: &str, project: Option<&String>) -> Error {
    let whose = if project.is_some() { "the project has a subject" } else { "the profile has a subject of no project" };
    conflict(ConflictReason::DuplicateName, format!("{whose} named {name} already"))
}
fn text_of(given: Option<&Option<String>>) -> Option<String> {
    given?.as_deref().and_then(some)
}

/// What a subject's agent is told first.
fn start_message(s: &LearningSubject) -> String {
    let mut said = format!("Start the subject \"{}\".", s.name);
    if !s.scope.is_empty() {
        said.push_str(&format!("\n\nWhat it should cover, and what for: {}", s.scope));
    }
    if s.project_id.is_none() {
        said.push_str("\n\nIt isn't a part of a project: there is no repository for it. Teach it from sources you find and read.");
    }
    said.push_str("\n\nIt has no guide yet: propose its outline and objectives, then write one and publish it with `guide_publish`.");
    if let Some(guide) = &s.guide {
        let of = if s.project_id.is_some() { " of the code" } else { "" };
        said.push_str(&format!("\n\nThe Docs document `{guide}` is about it: read it first, and work from it where it's still true{of}."));
    }
    said
}

/// The other projects that a new subject reads.
fn others(c: &Connection, new: &NewSubject, profile: &str, own: Option<&str>) -> Res<Vec<String>> {
    let mut ids: Vec<String> = vec![];
    for id in new.projects.iter().flatten().filter(|p| Some(p.as_str()) != own) {
        if !ids.contains(id) {
            ids.push(id.clone());
        }
    }
    if ids.len() > PROJECTS_MAX {
        return Err(invalid("projects", format!("a subject reads {PROJECTS_MAX} other projects at most")));
    }
    for id in &ids {
        let p = projects::repo::need(c, id)?;
        if p.profile_id != profile {
            return Err(invalid("projects", format!("the project \"{}\" is another profile's", p.name)));
        }
        if p.archived_at.is_some() {
            return Err(invalid("projects", format!("the project \"{}\" is archived", p.name)));
        }
    }
    Ok(ids)
}

/// Makes a subject with its thread, whose agent starts on it.
pub async fn create(app: &App, new: &NewSubject) -> Res<LearningSubject> {
    let (id, thread) = (uuid(), uuid());
    let made = app.tx(|t| {
        on(t)?;
        let name = name_of(&new.name)?;
        let project = new.project_id.iter().flatten().next().map(|p| projects::repo::need(t, p)).transpose()?;
        if let Some(p) = project.as_ref().filter(|p| p.archived_at.is_some()) {
            return Err(invalid("project_id", format!("the project \"{}\" is archived", p.name)));
        }
        if let Some(p) = project.as_ref().filter(|p| new.profile_id.as_ref().is_some_and(|own| *own != p.profile_id)) {
            return Err(invalid("profile_id", format!("the project \"{}\" is another profile's", p.name)));
        }
        let profile = project.as_ref().map(|p| &p.profile_id).or(new.profile_id.as_ref());
        let profile = profile.ok_or_else(|| invalid("profile_id", "a subject of no project needs its profile"))?;
        profiles::need(t, profile)?;
        let project = project.as_ref().map(|p| &p.id);
        let others = others(t, new, profile, project.map(String::as_str))?;
        if named(t, profile, project.map(String::as_str), &name)?.is_some() {
            return Err(taken(&name, project));
        }
        let now = time::now();
        let scope = new.scope.as_deref().unwrap_or_default().trim();
        let mut edit = Edit::of(&Task::default());
        put!(edit.title = name.clone());
        put!(edit.title_pinned = true);
        put!(edit.description = scope.to_owned());
        put!(edit.status = Status::Todo);
        put!(edit.task_type = Some(TaskType::Learning));
        put!(edit.learning_subject_id = Some(id.clone()));
        put!(edit.use_worktree = false);
        put!(edit.claude_config_id = repo::configs(t, profile, project.map(String::as_str))?.into_iter().next());
        put!(edit.model = text_of(new.model.as_ref()));
        put!(edit.effort = new.effort.flatten());
        edit.task.profile_id.clone_from(profile);
        edit.task.project_id = project.cloned();
        let family = if project.is_some() { Family::Project } else { Family::Scratch };
        let task = repo::insert(t, &thread, &NewRow { family, edit, generate_title: false }, &now)?;
        let row = Cols::new()
            .set("id", &id)
            .set("profile_id", profile)
            .set("project_id", project)
            .set("name", &name)
            .set("scope", scope)
            .set("guide", text_of(new.guide.as_ref()))
            .set("task_id", &thread)
            .set("build_model", text_of(new.build_model.as_ref()))
            .json("projects", &others)
            .set("created_at", &now)
            .set("updated_at", &now);
        t.insert("learning_subjects", &row)?;
        repo::told(t, &task);
        let made = subject(t, &id)?;
        changed(t, &made, false);
        Ok(made)
    })?;
    // On a host without agents it waits in To do.
    if let Err(e) = runs::send(app, &thread, Outgoing::user(start_message(&made))).await {
        crate::info!("learning", "task={thread} the subject's agent wasn't started: {e}");
    }
    app.read(|t| Ok(judge(t, made)?.subject))
}

pub async fn update(app: &App, id: &str, patch: &SubjectPatch) -> Res<LearningSubject> {
    let (before, after) = app.tx(|t| {
        on(t)?;
        let was = subject(t, id)?;
        let mut cols = Cols::new();
        if let Some(given) = &patch.name {
            let name = name_of(given)?;
            if name.to_lowercase() != was.name.to_lowercase() && named(t, &was.profile_id, was.project_id.as_deref(), &name)?.is_some() {
                return Err(taken(&name, was.project_id.as_ref()));
            }
            cols.put("name", name);
        }
        cols.put_given("scope", &patch.scope.as_ref().map(|s| s.trim().to_owned()));
        for (name, given) in [("guide", &patch.guide), ("commit_sha", &patch.commit), ("build_model", &patch.build_model)] {
            if given.is_some() {
                cols.put(name, text_of(given.as_ref()));
            }
        }
        if let Some(status) = patch.status.filter(|s| *s != was.status) {
            if status == SubjectStatus::Known {
                let decision = judge(t, was.clone())?.decision;
                if !decision.known {
                    let what = match decision.missing.len() {
                        0 => "the final task isn't passed".into(),
                        n => format!("{n} core objective(s) aren't solid"),
                    };
                    return Err(invalid("status", format!("the subject isn't known yet: {what}")));
                }
                cols.put("known_at", time::now());
            }
            cols.put("status", status);
        }
        change(t, id, cols)?;
        let is = subject(t, id)?;
        changed(t, &is, false);
        Ok((was, is))
    })?;
    if let Some(thread) = after.task_id.as_ref().filter(|_| after.name != before.name) {
        let rename = |task: &Task| {
            let mut edit = Edit::of(task);
            put!(edit.title = after.name.clone());
            (task.title != after.name).then_some(edit)
        };
        tasks::unless_gone(tasks::change(app, thread, Actor::Board, rename).await)?;
    }
    app.read(|t| Ok(judge(t, after)?.subject))
}

/// Deletes a subject with all it has, its thread too.
pub async fn remove(app: &App, id: &str, by: Actor) -> Res<()> {
    let gone = app.read(|t| on(t).and_then(|()| subject(t, id)))?;
    if let Some(thread) = &gone.task_id {
        match tasks::unless_gone(runs::deletion::delete(app, thread, false, by).await) {
            Err(Error::Conflict { detail, .. }) => crate::warn!("learning", "task={thread} the subject's thread stays: {detail}"),
            other => drop(other?),
        }
    }
    app.tx(|t| {
        t.run("UPDATE tasks SET learning_subject_id = NULL WHERE learning_subject_id = ?", [id])?;
        t.run("DELETE FROM learning_subjects WHERE id = ?", [id])?;
        changed(t, &gone, true);
        Ok(())
    })
}

/// What a learning thread works with beside its own project.
#[derive(Default)]
pub struct Reads {
    /// The model its guide and questions are built on, when it isn't its own.
    pub builder: Option<String>,
    /// The folders of the other projects it reads.
    pub folders: Vec<String>,
}
pub fn reads(app: &Inner, c: &Connection, thread: &str) -> Res<Reads> {
    #[derive(Deserialize)]
    struct Row {
        build_model: Option<String>,
        projects: Option<Vec<String>>,
    }
    let Some(row) = c.row::<Row>("SELECT build_model, projects FROM learning_subjects WHERE task_id = ?", [thread])? else { return Ok(Reads::default()) };
    let mut folders = vec![];
    for id in row.projects.unwrap_or_default() {
        folders.extend(c.one::<String>("SELECT repo_path FROM projects WHERE id = ? AND archived_at IS NULL", [id])?.map(|p| app.config.expand(&p)));
    }
    Ok(Reads { builder: row.build_model.as_deref().and_then(some), folders })
}

/// The folder of a learning thread's own files.
pub fn folder(app: &Inner, s: &LearningSubject) -> Res<String> {
    let thread = s.task_id.as_ref().ok_or_else(|| defect("the subject has no thread"))?;
    Ok(app.dir.documents(thread).display().to_string())
}
