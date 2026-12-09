//! The learning tables (apps/server/src/learning/LearningRepo.ts and GuideRepo.ts; HE-127, docs/plan/16-learning.md,
//! "Data"): `learning_subjects`, `learning_objectives`, `learning_questions`, (HE-134) `learning_prepared`, (HE-137)
//! `learning_guide_pages` and `learning_guide_comments`, and `tasks.learning_subject_id`.
//!
//! Single statements over a connection (a transaction's, for the writes that number a row: call them in one). A
//! question is read whole, its answer key with it: what a client is sent is the service's to decide. Kinds, marks and
//! statuses are their stored text here (this crate doesn't know the contract's types); JSON columns read leniently, as
//! `JsonColumn` does. `commit` and `check` are SQL keywords: the columns are `commit_sha` and `check_command`.

use rusqlite::types::Value as Sql;
use rusqlite::{Connection, OptionalExtension, Row, params, params_from_iter};
use serde_json::Value;

use crate::Result;
use crate::columns::{bit, json, json_or, to_json};

// ---- subjects ----------------------------------------------------------------------------------------------------

/// A subject as stored, without what is worked out from its objectives and questions (`StoredSubject`). `task_id` is
/// its thread while that is there (the column joined with `tasks`).
#[derive(Debug, Clone, PartialEq)]
pub struct SubjectRow {
    pub id: String,
    pub profile_id: String,
    /// HE-135: None for a subject of no project.
    pub project_id: Option<String>,
    pub name: String,
    pub scope: String,
    pub guide: Option<String>,
    pub guide_at: Option<String>,
    pub task_id: Option<String>,
    pub commit: Option<String>,
    /// `learning`, `paused` or `known`.
    pub status: String,
    pub known_at: Option<String>,
    pub summary: Option<String>,
    pub build_model: Option<String>,
    /// HE-138: other projects its thread reads.
    pub projects: Vec<String>,
    pub created_at: String,
    pub updated_at: String,
}

const SELECT_SUBJECT: &str = "SELECT s.id, s.profile_id, s.project_id, s.name, s.scope, s.guide, s.guide_at, t.id AS task_id, s.commit_sha AS \"commit\",
  s.status, s.known_at, s.summary, s.build_model, s.projects, s.created_at, s.updated_at
FROM learning_subjects s LEFT JOIN tasks t ON t.id = s.task_id";

impl SubjectRow {
    fn from_row(r: &Row) -> rusqlite::Result<SubjectRow> {
        Ok(SubjectRow {
            id: r.get("id")?,
            profile_id: r.get("profile_id")?,
            project_id: r.get("project_id")?,
            name: r.get("name")?,
            scope: r.get("scope")?,
            guide: r.get("guide")?,
            guide_at: r.get("guide_at")?,
            task_id: r.get("task_id")?,
            commit: r.get("commit")?,
            status: r.get("status")?,
            known_at: r.get("known_at")?,
            summary: r.get("summary")?,
            build_model: r.get("build_model")?,
            projects: json(r, "projects")?,
            created_at: r.get("created_at")?,
            updated_at: r.get("updated_at")?,
        })
    }
}

fn subjects_where(
    c: &Connection,
    filter: &str,
    args: &[&dyn rusqlite::ToSql],
) -> Result<Vec<SubjectRow>> {
    let mut s = c.prepare_cached(&format!("{SELECT_SUBJECT} {filter}"))?;
    let rows = s.query_map(args, SubjectRow::from_row)?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

fn first<A>(v: Vec<A>) -> Option<A> {
    v.into_iter().next()
}

/// Whose subjects `subjects` lists.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubjectsOf<'a> {
    Project(&'a str),
    /// A profile's: its projects' and those of no project; with `alone`, only those of no project.
    Profile {
        id: &'a str,
        alone: bool,
    },
}

/// A project's subjects, a profile's, or only a profile's of no project, oldest first.
pub fn subjects(c: &Connection, of: SubjectsOf<'_>) -> Result<Vec<SubjectRow>> {
    match of {
        SubjectsOf::Project(p) => subjects_where(
            c,
            "WHERE s.project_id = ?1 ORDER BY s.created_at, s.rowid",
            &[&p],
        ),
        SubjectsOf::Profile { id, alone: true } => subjects_where(
            c,
            "WHERE s.profile_id = ?1 AND s.project_id IS NULL ORDER BY s.created_at, s.rowid",
            &[&id],
        ),
        SubjectsOf::Profile { id, alone: false } => subjects_where(
            c,
            "WHERE s.profile_id = ?1 ORDER BY s.created_at, s.rowid",
            &[&id],
        ),
    }
}

pub fn subject(c: &Connection, id: &str) -> Result<Option<SubjectRow>> {
    Ok(first(subjects_where(c, "WHERE s.id = ?1", &[&id])?))
}

/// A profile's subject of a project by its name, in any case; with no project, its subject of none by that name.
/// `name` is trimmed (by JavaScript's `trim`, which the caller has done).
pub fn by_name(
    c: &Connection,
    profile: &str,
    project: Option<&str>,
    name: &str,
) -> Result<Option<SubjectRow>> {
    Ok(first(subjects_where(
        c,
        "WHERE s.profile_id = ?1 AND s.project_id IS ?2 AND s.name = ?3 COLLATE NOCASE",
        &[&profile, &project, &name],
    )?))
}

/// The subject whose thread `task` is.
pub fn of_thread(c: &Connection, task: &str) -> Result<Option<SubjectRow>> {
    Ok(first(subjects_where(c, "WHERE s.task_id = ?1", &[&task])?))
}

/// HE-134: the model a learning thread's subject builds its guide and questions on (`TaskRepo.learningBuildModel`):
/// `learning_subjects.build_model` by the subject's `task_id`; None for none, or a task that isn't a subject's thread.
pub fn build_model_of_thread(c: &Connection, task: &str) -> Result<Option<String>> {
    Ok(
        c.prepare_cached("SELECT build_model FROM learning_subjects WHERE task_id = ?1")?
            .query_row([task], |r| r.get::<_, Option<String>>(0))
            .optional()?
            .flatten(),
    )
}

/// A project a learning thread reads besides its own (HE-138).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LearningProject {
    pub id: String,
    pub name: String,
    pub key: String,
    pub repo_path: String,
}

/// HE-138: the other projects the subject of a learning thread has it read (`TaskRepo.learningProjects`,
/// `learning_subjects.projects`), in the order given, without those deleted or archived since; none for any other task.
pub fn projects_of_thread(c: &Connection, task: &str) -> Result<Vec<LearningProject>> {
    let ids: Vec<String> = c
        .prepare_cached("SELECT projects FROM learning_subjects WHERE task_id = ?1")?
        .query_row([task], |r| json(r, "projects"))
        .optional()?
        .unwrap_or_default();
    let mut one = c.prepare_cached(
        "SELECT id, name, key, repo_path FROM projects WHERE id = ?1 AND archived_at IS NULL",
    )?;
    let mut found = vec![];
    for id in ids {
        found.extend(
            one.query_row([id], |r| {
                Ok(LearningProject {
                    id: r.get("id")?,
                    name: r.get("name")?,
                    key: r.get("key")?,
                    repo_path: r.get("repo_path")?,
                })
            })
            .optional()?,
        );
    }
    Ok(found)
}

/// A new subject's row.
#[derive(Debug, Clone, PartialEq)]
pub struct NewSubjectRow {
    pub id: String,
    pub profile_id: String,
    pub project_id: Option<String>,
    pub name: String,
    pub scope: String,
    pub guide: Option<String>,
    pub task_id: String,
    pub build_model: Option<String>,
    /// HE-138: other projects its thread reads.
    pub projects: Vec<String>,
}

pub fn insert_subject(c: &Connection, row: &NewSubjectRow, now: &str) -> Result<()> {
    c.prepare_cached(
        "INSERT INTO learning_subjects (id, profile_id, project_id, name, scope, guide, task_id, build_model, projects, created_at, updated_at)
          VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?10)",
    )?
    .execute(params![
        row.id,
        row.profile_id,
        row.project_id,
        row.name,
        row.scope,
        row.guide,
        row.task_id,
        row.build_model,
        to_json(&row.projects),
        now
    ])?;
    Ok(())
}

/// What a change to a subject writes; what is None stays.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SubjectColumns {
    pub name: Option<String>,
    pub scope: Option<String>,
    pub guide: Option<Option<String>>,
    /// HE-137: when its guide was last published to the board.
    pub guide_at: Option<Option<String>>,
    pub commit: Option<Option<String>>,
    pub status: Option<String>,
    pub known_at: Option<Option<String>>,
    pub summary: Option<Option<String>>,
    pub build_model: Option<Option<String>>,
}

fn text(v: &Option<String>) -> Sql {
    v.clone().map_or(Sql::Null, Sql::Text)
}

/// `UPDATE <table> SET … WHERE id = ?1` for the columns given; nothing for none.
fn update(c: &Connection, table: &str, id: &str, set: Vec<(&str, Sql)>) -> Result<()> {
    if set.is_empty() {
        return Ok(());
    }
    let sets: Vec<String> = set
        .iter()
        .enumerate()
        .map(|(i, (k, _))| format!("{k} = ?{}", i + 2))
        .collect();
    let mut bound = vec![Sql::Text(id.to_owned())];
    bound.extend(set.into_iter().map(|(_, v)| v));
    c.execute(
        &format!("UPDATE {table} SET {} WHERE id = ?1", sets.join(", ")),
        params_from_iter(bound),
    )?;
    Ok(())
}

/// Writes `columns`, and `updated_at`.
pub fn update_subject(c: &Connection, id: &str, columns: &SubjectColumns, now: &str) -> Result<()> {
    let mut set: Vec<(&str, Sql)> = vec![];
    if let Some(v) = &columns.name {
        set.push(("name", Sql::Text(v.clone())));
    }
    if let Some(v) = &columns.scope {
        set.push(("scope", Sql::Text(v.clone())));
    }
    if let Some(v) = &columns.guide {
        set.push(("guide", text(v)));
    }
    if let Some(v) = &columns.guide_at {
        set.push(("guide_at", text(v)));
    }
    if let Some(v) = &columns.commit {
        set.push(("commit_sha", text(v)));
    }
    if let Some(v) = &columns.status {
        set.push(("status", Sql::Text(v.clone())));
    }
    if let Some(v) = &columns.known_at {
        set.push(("known_at", text(v)));
    }
    if let Some(v) = &columns.summary {
        set.push(("summary", text(v)));
    }
    if let Some(v) = &columns.build_model {
        set.push(("build_model", text(v)));
    }
    set.push(("updated_at", Sql::Text(now.to_owned())));
    update(c, "learning_subjects", id, set)
}

/// Deletes a subject with its objectives, questions and guide (the rows cascade); its thread no longer names it.
pub fn delete_subject(c: &Connection, id: &str) -> Result<()> {
    c.execute(
        "UPDATE tasks SET learning_subject_id = NULL WHERE learning_subject_id = ?1",
        [id],
    )?;
    c.execute("DELETE FROM learning_subjects WHERE id = ?1", [id])?;
    Ok(())
}

// ---- objectives --------------------------------------------------------------------------------------------------

/// An objective as stored, without its level (`StoredObjective`).
#[derive(Debug, Clone, PartialEq)]
pub struct ObjectiveRow {
    pub id: String,
    pub subject_id: String,
    pub number: i64,
    pub text: String,
    pub core: bool,
    pub refs: Vec<String>,
    /// The kinds of question that can test it, as stored (`[]` when the column doesn't read).
    pub kinds: Vec<String>,
    pub check: Option<String>,
    pub retired: bool,
    pub created_at: String,
    pub updated_at: String,
}

const SELECT_OBJECTIVE: &str = "SELECT id, subject_id, number, text, core, refs, kinds, check_command AS \"check\", retired, created_at, updated_at
FROM learning_objectives";

impl ObjectiveRow {
    fn from_row(r: &Row) -> rusqlite::Result<ObjectiveRow> {
        Ok(ObjectiveRow {
            id: r.get("id")?,
            subject_id: r.get("subject_id")?,
            number: r.get("number")?,
            text: r.get("text")?,
            core: bit(r, "core")?,
            refs: json(r, "refs")?,
            kinds: json(r, "kinds")?,
            check: r.get("check")?,
            retired: bit(r, "retired")?,
            created_at: r.get("created_at")?,
            updated_at: r.get("updated_at")?,
        })
    }
}

/// `subject_id IN (?1, ?2…)`.
fn in_subjects(ids: &[String]) -> String {
    let marks: Vec<String> = (1..=ids.len()).map(|i| format!("?{i}")).collect();
    format!("subject_id IN ({})", marks.join(", "))
}

/// The objectives of these subjects, in their numbers' order.
pub fn objectives(c: &Connection, subjects: &[String]) -> Result<Vec<ObjectiveRow>> {
    if subjects.is_empty() {
        return Ok(vec![]);
    }
    let mut s = c.prepare(&format!(
        "{SELECT_OBJECTIVE} WHERE {} ORDER BY subject_id, number",
        in_subjects(subjects)
    ))?;
    let rows = s.query_map(params_from_iter(subjects), ObjectiveRow::from_row)?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

fn objective(c: &Connection, id: &str) -> Result<Option<ObjectiveRow>> {
    Ok(
        c.prepare_cached(&format!("{SELECT_OBJECTIVE} WHERE id = ?1"))?
            .query_row([id], ObjectiveRow::from_row)
            .optional()?,
    )
}

/// A new objective: numbered after the subject's others (`O<n>`, never reused), or with the free `number` given.
#[derive(Debug, Clone, PartialEq)]
pub struct NewObjectiveRow {
    pub id: String,
    pub subject_id: String,
    pub number: Option<i64>,
    pub text: String,
    pub core: bool,
    pub refs: Vec<String>,
    pub kinds: Vec<String>,
    pub check: Option<String>,
    pub retired: bool,
}

/// The next number of a subject's rows in `table`.
fn next_number(c: &Connection, table: &str, subject: &str) -> Result<i64> {
    Ok(c.query_row(
        &format!("SELECT COALESCE(MAX(number), 0) + 1 AS n FROM {table} WHERE subject_id = ?1"),
        [subject],
        |r| r.get(0),
    )?)
}

/// Adds an objective; in the caller's transaction, so two don't take one number.
pub fn insert_objective(c: &Connection, row: &NewObjectiveRow, now: &str) -> Result<ObjectiveRow> {
    let number = match row.number {
        Some(n) => n,
        None => next_number(c, "learning_objectives", &row.subject_id)?,
    };
    c.prepare_cached(
        "INSERT INTO learning_objectives (id, subject_id, text, core, refs, kinds, check_command, retired, created_at, updated_at, number)
          VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?9, ?10)",
    )?
    .execute(params![
        row.id,
        row.subject_id,
        row.text,
        row.core,
        to_json(&row.refs),
        to_json(&row.kinds),
        row.check,
        row.retired,
        now,
        number
    ])?;
    objective(c, &row.id)?.ok_or_else(|| crate::Error::Sql(rusqlite::Error::QueryReturnedNoRows))
}

/// What a change to an objective writes: what is None stays.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ObjectiveColumns {
    pub text: Option<String>,
    pub core: Option<bool>,
    pub refs: Option<Vec<String>>,
    pub kinds: Option<Vec<String>>,
    pub check: Option<Option<String>>,
    pub retired: Option<bool>,
}

/// Writes `columns`, and `updated_at`.
pub fn update_objective(
    c: &Connection,
    id: &str,
    columns: &ObjectiveColumns,
    now: &str,
) -> Result<()> {
    let mut set: Vec<(&str, Sql)> = vec![];
    if let Some(v) = &columns.text {
        set.push(("text", Sql::Text(v.clone())));
    }
    if let Some(v) = columns.core {
        set.push(("core", Sql::Integer(i64::from(v))));
    }
    if let Some(v) = &columns.refs {
        set.push(("refs", Sql::Text(to_json(v))));
    }
    if let Some(v) = &columns.kinds {
        set.push(("kinds", Sql::Text(to_json(v))));
    }
    if let Some(v) = &columns.check {
        set.push(("check_command", text(v)));
    }
    if let Some(v) = columns.retired {
        set.push(("retired", Sql::Integer(i64::from(v))));
    }
    set.push(("updated_at", Sql::Text(now.to_owned())));
    update(c, "learning_objectives", id, set)
}

// ---- questions ---------------------------------------------------------------------------------------------------

/// A question as asked, with its answer key.
#[derive(Debug, Clone, PartialEq)]
pub struct QuestionRow {
    pub id: String,
    pub subject_id: String,
    pub number: i64,
    pub objectives: Vec<String>,
    pub kind: String,
    pub r#final: bool,
    pub prompt: String,
    pub options: Option<Vec<String>>,
    pub starter: Option<String>,
    pub language: Option<String>,
    pub expected: Option<String>,
    pub check: Option<String>,
    pub commit: Option<String>,
    pub request_id: Option<String>,
    pub asked_at: String,
    pub answer: Option<String>,
    pub answered_at: Option<String>,
    pub mark: Option<String>,
    pub hinted: bool,
    pub feedback: Option<String>,
    pub marked_at: Option<String>,
}

const SELECT_QUESTION: &str = "SELECT id, subject_id, number, objectives, kind, final, prompt, options, starter, language, expected,
  check_command AS \"check\", commit_sha AS \"commit\", request_id, asked_at, answer, answered_at, mark, hinted, feedback, marked_at
FROM learning_questions";

impl QuestionRow {
    fn from_row(r: &Row) -> rusqlite::Result<QuestionRow> {
        Ok(QuestionRow {
            id: r.get("id")?,
            subject_id: r.get("subject_id")?,
            number: r.get("number")?,
            objectives: json(r, "objectives")?,
            kind: r.get("kind")?,
            r#final: bit(r, "final")?,
            prompt: r.get("prompt")?,
            options: json_or(r, "options")?,
            starter: r.get("starter")?,
            language: r.get("language")?,
            expected: r.get("expected")?,
            check: r.get("check")?,
            commit: r.get("commit")?,
            request_id: r.get("request_id")?,
            asked_at: r.get("asked_at")?,
            answer: r.get("answer")?,
            answered_at: r.get("answered_at")?,
            mark: r.get("mark")?,
            hinted: bit(r, "hinted")?,
            feedback: r.get("feedback")?,
            marked_at: r.get("marked_at")?,
        })
    }
}

/// The questions of these subjects, in the order asked.
pub fn questions(c: &Connection, subjects: &[String]) -> Result<Vec<QuestionRow>> {
    if subjects.is_empty() {
        return Ok(vec![]);
    }
    let mut s = c.prepare(&format!(
        "{SELECT_QUESTION} WHERE {} ORDER BY subject_id, number",
        in_subjects(subjects)
    ))?;
    let rows = s.query_map(params_from_iter(subjects), QuestionRow::from_row)?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// A question, with its answer key.
pub fn question(c: &Connection, id: &str) -> Result<Option<QuestionRow>> {
    Ok(
        c.prepare_cached(&format!("{SELECT_QUESTION} WHERE id = ?1"))?
            .query_row([id], QuestionRow::from_row)
            .optional()?,
    )
}

/// What a question is asked with (and a prepared one prepared with).
#[derive(Debug, Clone, PartialEq)]
pub struct QuestionFields {
    pub objectives: Vec<String>,
    pub kind: String,
    pub r#final: bool,
    pub prompt: String,
    pub options: Option<Vec<String>>,
    pub starter: Option<String>,
    pub language: Option<String>,
    pub expected: String,
    pub check: Option<String>,
    pub commit: Option<String>,
}

/// Adds a question as it is asked, numbered after the subject's others; in the caller's transaction.
pub fn insert_question(
    c: &Connection,
    id: &str,
    subject: &str,
    q: &QuestionFields,
    request_id: Option<&str>,
    now: &str,
) -> Result<QuestionRow> {
    let number = next_number(c, "learning_questions", subject)?;
    c.prepare_cached(
        "INSERT INTO learning_questions (id, subject_id, objectives, kind, final, prompt, options, starter, language, expected,
           check_command, commit_sha, request_id, asked_at, number)
          VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)",
    )?
    .execute(params![
        id,
        subject,
        to_json(&q.objectives),
        q.kind,
        q.r#final,
        q.prompt,
        q.options.as_ref().map(to_json),
        q.starter,
        q.language,
        q.expected,
        q.check,
        q.commit,
        request_id,
        now,
        number
    ])?;
    question(c, id)?.ok_or_else(|| crate::Error::Sql(rusqlite::Error::QueryReturnedNoRows))
}

/// What a change to a question writes (its answer and mark): what is None stays.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct QuestionColumns {
    pub answer: Option<Option<String>>,
    pub answered_at: Option<Option<String>>,
    pub mark: Option<Option<String>>,
    pub hinted: Option<bool>,
    pub feedback: Option<Option<String>>,
    pub marked_at: Option<Option<String>>,
    pub expected: Option<String>,
    pub request_id: Option<Option<String>>,
}

pub fn update_question(c: &Connection, id: &str, columns: &QuestionColumns) -> Result<()> {
    let mut set: Vec<(&str, Sql)> = vec![];
    if let Some(v) = &columns.answer {
        set.push(("answer", text(v)));
    }
    if let Some(v) = &columns.answered_at {
        set.push(("answered_at", text(v)));
    }
    if let Some(v) = &columns.mark {
        set.push(("mark", text(v)));
    }
    if let Some(v) = columns.hinted {
        set.push(("hinted", Sql::Integer(i64::from(v))));
    }
    if let Some(v) = &columns.feedback {
        set.push(("feedback", text(v)));
    }
    if let Some(v) = &columns.marked_at {
        set.push(("marked_at", text(v)));
    }
    if let Some(v) = &columns.expected {
        set.push(("expected", Sql::Text(v.clone())));
    }
    if let Some(v) = &columns.request_id {
        set.push(("request_id", text(v)));
    }
    update(c, "learning_questions", id, set)
}

// ---- prepared questions (HE-134) ----------------------------------------------------------------------------------

/// A question its subject's builder prepared (`quiz_prepare`), with its answer key: asked once `question_id` says which
/// it became.
#[derive(Debug, Clone, PartialEq)]
pub struct PreparedRow {
    pub id: String,
    pub subject_id: String,
    pub number: i64,
    pub fields: QuestionFields,
    pub question_id: Option<String>,
    pub created_at: String,
}

const SELECT_PREPARED: &str = "SELECT id, subject_id, number, objectives, kind, final, prompt, options, starter, language, expected,
  check_command AS \"check\", commit_sha AS \"commit\", question_id, created_at
FROM learning_prepared";

impl PreparedRow {
    fn from_row(r: &Row) -> rusqlite::Result<PreparedRow> {
        Ok(PreparedRow {
            id: r.get("id")?,
            subject_id: r.get("subject_id")?,
            number: r.get("number")?,
            fields: QuestionFields {
                objectives: json(r, "objectives")?,
                kind: r.get("kind")?,
                r#final: bit(r, "final")?,
                prompt: r.get("prompt")?,
                options: json_or(r, "options")?,
                starter: r.get("starter")?,
                language: r.get("language")?,
                expected: r.get("expected")?,
                check: r.get("check")?,
                commit: r.get("commit")?,
            },
            question_id: r.get("question_id")?,
            created_at: r.get("created_at")?,
        })
    }
}

/// A subject's prepared questions, in the order prepared, those asked too.
pub fn prepared(c: &Connection, subject: &str) -> Result<Vec<PreparedRow>> {
    let mut s = c.prepare_cached(&format!(
        "{SELECT_PREPARED} WHERE subject_id = ?1 ORDER BY number"
    ))?;
    let rows = s.query_map([subject], PreparedRow::from_row)?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// Adds a prepared question, numbered after the subject's others (asked ones too); in the caller's transaction.
pub fn insert_prepared(
    c: &Connection,
    id: &str,
    subject: &str,
    q: &QuestionFields,
    now: &str,
) -> Result<PreparedRow> {
    let number = next_number(c, "learning_prepared", subject)?;
    c.prepare_cached(
        "INSERT INTO learning_prepared (id, subject_id, objectives, kind, final, prompt, options, starter, language, expected,
           check_command, commit_sha, created_at, number)
          VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
    )?
    .execute(params![
        id,
        subject,
        to_json(&q.objectives),
        q.kind,
        q.r#final,
        q.prompt,
        q.options.as_ref().map(to_json),
        q.starter,
        q.language,
        q.expected,
        q.check,
        q.commit,
        now,
        number
    ])?;
    c.prepare_cached(&format!("{SELECT_PREPARED} WHERE id = ?1"))?
        .query_row([id], PreparedRow::from_row)
        .optional()?
        .ok_or_else(|| crate::Error::Sql(rusqlite::Error::QueryReturnedNoRows))
}

/// A prepared question was asked, as `question`.
pub fn asked_prepared(c: &Connection, id: &str, question: &str) -> Result<()> {
    c.execute(
        "UPDATE learning_prepared SET question_id = ?2 WHERE id = ?1",
        [id, question],
    )?;
    Ok(())
}

// ---- the guide (HE-137) ------------------------------------------------------------------------------------------

/// A page of a guide as last published.
#[derive(Debug, Clone, PartialEq)]
pub struct PageRow {
    pub path: String,
    pub title: String,
    pub content: String,
    pub updated_at: String,
}

/// A subject's pages, in reading order.
pub fn pages(c: &Connection, subject: &str) -> Result<Vec<PageRow>> {
    let mut s = c.prepare_cached(
        "SELECT path, title, content, updated_at FROM learning_guide_pages WHERE subject_id = ?1 ORDER BY position, path",
    )?;
    let rows = s.query_map([subject], |r| {
        Ok(PageRow {
            path: r.get(0)?,
            title: r.get(1)?,
            content: r.get(2)?,
            updated_at: r.get(3)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// A page as it's published: its place in the guide is its place in the list.
#[derive(Debug, Clone, PartialEq)]
pub struct NewPage {
    pub path: String,
    pub title: String,
    pub content: String,
}

/// Makes `given` the subject's guide, in that order: a page whose title or content differs from what was there is
/// written with `now`, one that's the same keeps its time, and the pages not among them go. In the caller's transaction.
pub fn replace_pages(c: &Connection, subject: &str, given: &[NewPage], now: &str) -> Result<()> {
    let before = pages(c, subject)?;
    c.execute(
        "DELETE FROM learning_guide_pages WHERE subject_id = ?1",
        [subject],
    )?;
    for (position, page) in given.iter().enumerate() {
        let same = before
            .iter()
            .find(|p| p.path == page.path && p.title == page.title && p.content == page.content);
        let at = same.map_or(now, |p| p.updated_at.as_str());
        c.prepare_cached(
            "INSERT INTO learning_guide_pages (subject_id, path, title, position, content, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        )?
        .execute(params![subject, page.path, page.title, position as i64, page.content, at])?;
    }
    Ok(())
}

/// A question asked on a guide, with what was said under it. `anchor` and `messages` are their JSON as stored.
#[derive(Debug, Clone, PartialEq)]
pub struct CommentRow {
    pub id: String,
    pub subject_id: String,
    pub number: i64,
    pub page: String,
    pub quote: String,
    /// `{}` when the column doesn't read.
    pub anchor: Value,
    /// `[]` when the column doesn't read.
    pub messages: Value,
    pub resolved: bool,
    pub created_at: String,
    pub updated_at: String,
}

const SELECT_COMMENT: &str = "SELECT id, subject_id, number, page, quote, anchor, messages, resolved, created_at, updated_at FROM learning_guide_comments";

impl CommentRow {
    fn from_row(r: &Row) -> rusqlite::Result<CommentRow> {
        let anchor: Option<Value> = json_or(r, "anchor")?;
        let messages: Option<Value> = json_or(r, "messages")?;
        Ok(CommentRow {
            id: r.get("id")?,
            subject_id: r.get("subject_id")?,
            number: r.get("number")?,
            page: r.get("page")?,
            quote: r.get("quote")?,
            anchor: anchor
                .filter(Value::is_object)
                .unwrap_or_else(|| Value::Object(Default::default())),
            messages: messages
                .filter(Value::is_array)
                .unwrap_or_else(|| Value::Array(vec![])),
            resolved: bit(r, "resolved")?,
            created_at: r.get("created_at")?,
            updated_at: r.get("updated_at")?,
        })
    }
}

fn comments_where(
    c: &Connection,
    filter: &str,
    args: &[&dyn rusqlite::ToSql],
) -> Result<Vec<CommentRow>> {
    let mut s = c.prepare_cached(&format!("{SELECT_COMMENT} {filter}"))?;
    let rows = s.query_map(args, CommentRow::from_row)?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// A subject's questions, in the order asked.
pub fn comments(c: &Connection, subject: &str) -> Result<Vec<CommentRow>> {
    comments_where(c, "WHERE subject_id = ?1 ORDER BY number", &[&subject])
}

pub fn comment(c: &Connection, id: &str) -> Result<Option<CommentRow>> {
    Ok(first(comments_where(c, "WHERE id = ?1", &[&id])?))
}

/// A subject's question by its number (`C3`).
pub fn comment_numbered(c: &Connection, subject: &str, number: i64) -> Result<Option<CommentRow>> {
    Ok(first(comments_where(
        c,
        "WHERE subject_id = ?1 AND number = ?2",
        &[&subject, &number],
    )?))
}

/// A new question's row: numbered from its subject's count of them (`C<n>`, never reused).
#[derive(Debug, Clone, PartialEq)]
pub struct NewComment {
    pub id: String,
    pub subject_id: String,
    pub page: String,
    pub quote: String,
    pub anchor: Value,
    pub messages: Value,
}

/// Adds a question, numbered from `learning_subjects.guide_comment_seq` (which only grows); in the caller's
/// transaction, so two don't take one number. None when its subject is gone.
pub fn insert_comment(c: &Connection, row: &NewComment, now: &str) -> Result<Option<CommentRow>> {
    let number: Option<i64> = c
        .prepare_cached(
            "UPDATE learning_subjects SET guide_comment_seq = guide_comment_seq + 1 WHERE id = ?1 RETURNING guide_comment_seq AS n",
        )?
        .query_row([&row.subject_id], |r| r.get(0))
        .optional()?;
    let Some(number) = number else {
        return Ok(None);
    };
    c.prepare_cached(
        "INSERT INTO learning_guide_comments (id, subject_id, page, quote, anchor, messages, created_at, updated_at, number)
          VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7, ?8)",
    )?
    .execute(params![
        row.id,
        row.subject_id,
        row.page,
        row.quote,
        to_json(&row.anchor),
        to_json(&row.messages),
        now,
        number
    ])?;
    comment(c, &row.id)
}

/// Writes what's given of a question (its messages, whether it's resolved), and `updated_at`.
pub fn update_comment(
    c: &Connection,
    id: &str,
    messages: Option<&Value>,
    resolved: Option<bool>,
    now: &str,
) -> Result<()> {
    let mut set: Vec<(&str, Sql)> = vec![];
    if let Some(m) = messages {
        set.push(("messages", Sql::Text(to_json(m))));
    }
    if let Some(r) = resolved {
        set.push(("resolved", Sql::Integer(i64::from(r))));
    }
    set.push(("updated_at", Sql::Text(now.to_owned())));
    update(c, "learning_guide_comments", id, set)
}

pub fn delete_comment(c: &Connection, id: &str) -> Result<()> {
    c.execute("DELETE FROM learning_guide_comments WHERE id = ?1", [id])?;
    Ok(())
}

/// Puts a question on another page (its own was taken out of the guide). What was said under it, and when, stays.
pub fn move_comment(c: &Connection, id: &str, page: &str) -> Result<()> {
    c.execute(
        "UPDATE learning_guide_comments SET page = ?2 WHERE id = ?1",
        [id, page],
    )?;
    Ok(())
}
