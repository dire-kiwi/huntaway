//! Learning subjects (apps/server/src/learning; HE-125, docs/plan/16-learning.md): a profile has as many as the user
//! likes, each a part of one of its projects or of none (HE-135), each learnt in its own thread (`task_type`
//! `learning`), with its own objectives and record, and (HE-137) its own guide on the board.
//!
//! - [`decide`]: the rule for knowing a subject. [`text`]: what its thread is sent. [`guide_text`]: a guide's pages.
//! - [`Learning`]: the area as the composition root builds it, with `Learning.ts`' methods ([`service`]), `Quiz.ts`'
//!   (the learning tools, [`quiz`]), `Guide.ts`' ([`guide`]) and `GuideFiles.ts`' ([`files`]).
//!
//! Everything refuses while the `learning` experiment is off. Levels are worked out on every read, never stored.

pub mod decide;
pub mod files;
pub mod guide;
pub mod guide_text;
pub mod quiz;
pub mod service;
pub mod text;

use std::sync::{Arc, OnceLock};

use huntaway_board::{Areas, Fail};
use huntaway_platform::db::{Db, Tx};
use huntaway_protocol::contracts::{
    LearningObjective, LearningSubject, Level, LevelCounts, Mark, QuestionKind, QuizQuestion,
    SubjectStatus,
};
use huntaway_protocol::errors::RpcError;
use huntaway_runs::service::Runs;
use huntaway_store::datadir::DataDir;
use huntaway_store::rows::learning::{self as rows, ObjectiveRow, QuestionRow, SubjectRow};
use huntaway_threads::readers::ThreadReaders;
use huntaway_threads::threads::Threads;
use serde_json::json;

use crate::lsp::LanguageServers;
use decide::{RULE, RuleObjective, RuleQuestion, SubjectDecision};

/// Why the experiment's switch refuses.
pub fn learning_off() -> RpcError {
    RpcError::Unavailable {
        what: "learning".into(),
        reason: "Learning is an experiment: switch it on in Settings → Experiments".into(),
    }
}

/// What the learning tools tell an agent that isn't in a learning thread.
pub fn not_a_learning_thread(tool: &str) -> String {
    format!(
        "{tool} is for a learning subject's own thread (made from a Learn page), and this task isn't one. To register a subject's objectives from another task, use learning_set with the subject's name."
    )
}

/// Why a learning tool failed: what the agent is told (`QuizRefused`, or the experiment's `Unavailable` reason), or a
/// defect.
#[derive(Debug, Clone, PartialEq)]
pub enum ToolFail {
    Refused(String),
    Defect(String),
}

impl From<Fail> for ToolFail {
    fn from(f: Fail) -> Self {
        match f {
            Fail::Error(RpcError::Unavailable { reason, .. }) => ToolFail::Refused(reason),
            Fail::Error(e) => ToolFail::Defect(format!("{e:?}")),
            Fail::Defect(d) => ToolFail::Defect(d),
        }
    }
}

impl From<huntaway_store::Error> for ToolFail {
    fn from(e: huntaway_store::Error) -> Self {
        ToolFail::Defect(format!("database: {e}"))
    }
}

impl From<rusqlite::Error> for ToolFail {
    fn from(e: rusqlite::Error) -> Self {
        ToolFail::Defect(format!("database: {e}"))
    }
}

pub(crate) fn refuse<A>(message: impl Into<String>) -> Result<A, ToolFail> {
    Err(ToolFail::Refused(message.into()))
}

/// The thread a learning tool is called from: its task as the tools read it.
#[derive(Debug, Clone, PartialEq)]
pub struct Caller {
    pub id: String,
    /// Its `task_type` is `learning`.
    pub learning: bool,
    pub profile_id: String,
    pub project_id: Option<String>,
}

/// The learning area: subjects, their record and the tools on it, and their guides with their files and language
/// servers.
pub struct Learning {
    pub(crate) db: Arc<Db>,
    pub(crate) areas: Arc<Areas>,
    pub(crate) threads: Arc<Threads>,
    pub(crate) readers: ThreadReaders,
    pub(crate) data: DataDir,
    pub servers: Arc<LanguageServers>,
    runs: OnceLock<Arc<Runs>>,
}

impl Learning {
    pub fn new(
        areas: Arc<Areas>,
        threads: Arc<Threads>,
        servers: Arc<LanguageServers>,
    ) -> Learning {
        let db = areas.db.clone();
        Learning {
            readers: ThreadReaders::new(db.clone()),
            data: areas.data.clone(),
            db,
            areas,
            threads,
            servers,
            runs: OnceLock::new(),
        }
    }

    /// The runs area, once the composition root has built it: threads are started on their subjects and sent their
    /// guides' questions with it, and stopped before they're deleted. Without it a message waits (no agents here).
    pub fn set_runs(&self, runs: Arc<Runs>) {
        let _ = self.runs.set(runs);
    }

    pub(crate) fn runs_area(&self) -> Option<&Arc<Runs>> {
        self.runs.get()
    }

    /// Sends `task`'s agent `text` as the user's; refused (no agents here, say), the thread waits for the user.
    pub(crate) async fn send(&self, task: &str, text: &str) {
        let Some(runs) = self.runs.get() else { return };
        if let Err(e) = runs
            .send(task, huntaway_runs::queue::Outgoing::user(text))
            .await
        {
            tracing::info!(
                module = "learning",
                "task={task} not sent: {}",
                e.first_line()
            );
        }
    }

    /// Refuses while the `learning` experiment is off.
    pub(crate) fn on(&self) -> Result<(), Fail> {
        let s = self
            .db
            .read(|c| huntaway_store::rows::settings::host_settings(c).map_err(Fail::from))?;
        if s.experiments.iter().any(|e| e == "learning") {
            Ok(())
        } else {
            Err(Fail::Error(learning_off()))
        }
    }

    /// The subject `id`, or `NotFound` (`what: "subject"`).
    pub(crate) fn load(&self, id: &str) -> Result<SubjectRow, Fail> {
        self.db
            .read(|c| rows::subject(c, id).map_err(Fail::from))?
            .ok_or_else(|| Fail::Error(RpcError::not_found("subject", id)))
    }

    /// The subject of a learning thread (None for any other task).
    pub(crate) fn of_thread_row(&self, caller: &Caller) -> Result<Option<SubjectRow>, Fail> {
        if !caller.learning {
            return Ok(None);
        }
        self.db
            .read(|c| rows::of_thread(c, &caller.id).map_err(Fail::from))
    }

    /// A subject's objectives and questions with the rule's decision.
    pub(crate) fn judge(&self, subject: SubjectRow) -> Result<Judged, Fail> {
        let ids = [subject.id.clone()];
        let (objectives, questions) = self
            .db
            .read(|c| Ok::<_, Fail>((rows::objectives(c, &ids)?, rows::questions(c, &ids)?)))?;
        Ok(Judged::new(subject, objectives, questions))
    }
}

/// Tells the boards a subject changed (after the commit).
pub(crate) fn changed(tx: &mut Tx<'_>, s: &SubjectRow, removed: bool) {
    tx.emit(
        "learning",
        [
            ("profile_id".to_owned(), json!(s.profile_id)),
            ("project_id".to_owned(), json!(s.project_id)),
            ("subject_id".to_owned(), json!(s.id)),
            ("removed".to_owned(), json!(removed)),
        ],
    );
}

/// A column of kinds as `JsonColumn(Schema.Array(QuestionKind), [])` reads it: `[]` when one of them isn't a kind.
pub(crate) fn kinds_of(stored: &[String]) -> Vec<QuestionKind> {
    stored
        .iter()
        .map(|k| QuestionKind::parse(k))
        .collect::<Option<Vec<_>>>()
        .unwrap_or_default()
}

pub(crate) fn kind_of(stored: &str) -> QuestionKind {
    QuestionKind::parse(stored).unwrap_or(QuestionKind::Pick)
}

pub(crate) fn mark_of(stored: Option<&str>) -> Option<Mark> {
    stored.and_then(Mark::parse)
}

/// A subject's objectives and questions, with what the rule makes of them.
pub(crate) struct Judged {
    pub subject: SubjectRow,
    pub objectives: Vec<ObjectiveRow>,
    pub questions: Vec<QuestionRow>,
    pub decision: SubjectDecision,
}

impl Judged {
    pub fn new(
        subject: SubjectRow,
        objectives: Vec<ObjectiveRow>,
        questions: Vec<QuestionRow>,
    ) -> Judged {
        let mine: Vec<ObjectiveRow> = objectives
            .into_iter()
            .filter(|o| o.subject_id == subject.id)
            .collect();
        let asked: Vec<QuestionRow> = questions
            .into_iter()
            .filter(|q| q.subject_id == subject.id)
            .collect();
        let rule_objectives: Vec<RuleObjective> = mine
            .iter()
            .map(|o| RuleObjective {
                id: o.id.clone(),
                core: o.core,
                kinds: kinds_of(&o.kinds),
                retired: o.retired,
            })
            .collect();
        let rule_questions: Vec<RuleQuestion> = asked
            .iter()
            .map(|q| RuleQuestion {
                id: q.id.clone(),
                number: q.number,
                objectives: q.objectives.clone(),
                kind: kind_of(&q.kind),
                r#final: q.r#final,
                mark: mark_of(q.mark.as_deref()),
                hinted: q.hinted,
            })
            .collect();
        let decision = decide::decide(&rule_objectives, &rule_questions, &RULE);
        Judged {
            subject,
            objectives: mine,
            questions: asked,
            decision,
        }
    }

    /// The subject as a client gets it, with its levels and when it was last asked.
    pub fn view(&self) -> LearningSubject {
        let last = self.questions.iter().map(|q| q.asked_at.as_str()).fold(
            None::<&str>,
            |at, q| match at {
                Some(a) if q <= a => Some(a),
                _ => Some(q),
            },
        );
        subject_wire(
            &self.subject,
            self.decision.counts.clone(),
            last.map(str::to_owned),
        )
    }

    pub fn objective_wire(&self, o: &ObjectiveRow) -> LearningObjective {
        let d = self.decision.objectives.get(&o.id);
        LearningObjective {
            id: o.id.clone(),
            subject_id: o.subject_id.clone(),
            number: o.number,
            text: o.text.clone(),
            core: o.core,
            refs: o.refs.clone(),
            kinds: kinds_of(&o.kinds),
            check: o.check.clone(),
            retired: o.retired,
            created_at: o.created_at.clone(),
            updated_at: o.updated_at.clone(),
            level: d.map_or(Level::New, |d| d.level),
            counting: d.map(|d| d.counting.clone()).unwrap_or_default(),
            needs: d.and_then(|d| d.needs.clone()),
        }
    }

    /// The first question waiting for its mark.
    pub fn open(&self) -> Option<&QuestionRow> {
        self.questions.iter().find(|q| q.mark.is_none())
    }

    /// `O3` of an objective id of the subject.
    pub fn oid_of(&self, id: &str) -> Option<String> {
        self.objectives.iter().find(|o| o.id == id).map(oid)
    }
}

pub(crate) fn oid(o: &ObjectiveRow) -> String {
    format!("O{}", o.number)
}

pub(crate) fn qid(number: i64) -> String {
    format!("Q{number}")
}

pub(crate) fn subject_wire(
    s: &SubjectRow,
    levels: LevelCounts,
    last_asked_at: Option<String>,
) -> LearningSubject {
    LearningSubject {
        id: s.id.clone(),
        profile_id: s.profile_id.clone(),
        project_id: s.project_id.clone(),
        name: s.name.clone(),
        scope: s.scope.clone(),
        guide: s.guide.clone(),
        guide_at: Some(s.guide_at.clone()),
        task_id: s.task_id.clone(),
        commit: s.commit.clone(),
        status: SubjectStatus::parse(&s.status).unwrap_or(SubjectStatus::Learning),
        known_at: s.known_at.clone(),
        summary: s.summary.clone(),
        build_model: Some(s.build_model.clone()),
        projects: Some(s.projects.clone()),
        created_at: s.created_at.clone(),
        updated_at: s.updated_at.clone(),
        levels,
        last_asked_at,
    }
}

/// Whether a question's answer may be shown: once it's marked (an unanswered one may be asked again).
fn is_marked(q: &QuestionRow) -> bool {
    q.mark.as_deref().is_some_and(|m| m != "unanswered")
}

/// A question as the wire has it, its answer key with it.
pub(crate) fn question_wire(q: &QuestionRow) -> QuizQuestion {
    QuizQuestion {
        id: q.id.clone(),
        subject_id: q.subject_id.clone(),
        number: q.number,
        objectives: q.objectives.clone(),
        kind: kind_of(&q.kind),
        r#final: q.r#final,
        prompt: q.prompt.clone(),
        options: q.options.clone(),
        starter: q.starter.clone(),
        language: q.language.clone(),
        expected: q.expected.clone(),
        check: q.check.clone(),
        commit: q.commit.clone(),
        request_id: q.request_id.clone(),
        asked_at: q.asked_at.clone(),
        answer: q.answer.clone(),
        answered_at: q.answered_at.clone(),
        mark: mark_of(q.mark.as_deref()),
        hinted: q.hinted,
        feedback: q.feedback.clone(),
        marked_at: q.marked_at.clone(),
    }
}

/// A question as a client gets it: its answer key and check only once it's marked (`clientQuestion`).
pub fn client_question(q: &QuestionRow) -> QuizQuestion {
    let mut w = question_wire(q);
    if !is_marked(q) {
        w.expected = None;
        w.check = None;
    }
    w
}
