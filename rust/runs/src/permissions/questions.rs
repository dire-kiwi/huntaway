//! Questions agents ask with the board's `request_user_input` (apps/server/src/permissions/Questions.ts;
//! docs/plan/07-agents.md, Permissions, questions, approvals; docs/plan/inventory/03-mcp.md 2.7): the question, and the
//! options to pick from if the agent gave them, as a card in the thread. The agent ends its turn after asking, so a
//! question isn't waited on like a permission prompt: it stays answerable after the run ends, and answering it sends
//! the user's message that resumes the agent. A reply typed in the thread instead settles it too.
//!
//! A card is a question request in the thread (`legacy:<n>`, one question with id `q`), its metadata the card as the
//! agent gave it with the call that asked (`call_id`). The request is the card's one record: open, it's pending; its
//! resolution says how it was settled (`answer`: answered, with the picks and the text in `answers.q`; `cancel`:
//! replied in the thread, replaced, or expired, its message says which).

use std::sync::{Arc, RwLock};

use huntaway_board::Fail;
use huntaway_platform::db::Db;
use huntaway_protocol::contracts::{ConflictReason, Task};
use huntaway_protocol::errors::RpcError;
use huntaway_protocol::thread::{
    Question, QuestionOption, QuestionRequest, RequestResolution, RequestResolutionOutcome,
    ThreadMetadata, ThreadRequest,
};
use huntaway_threads::readers::ThreadReaders;
use huntaway_threads::store as thread_store;
use huntaway_threads::threads::{Error as ThreadError, Threads};
use serde_json::json;

use super::RunLink;
use crate::output::BoxFuture;

/// The merge approval card's options (huntaway's review/merge_gate.ts `APPROVE`, `DENY`).
pub const APPROVE: &str = "Approve";
pub const DENY: &str = "Deny";

/// The most options a question can have: keys 1–9 pick them.
pub const MAX_OPTIONS: usize = 9;

/// The id of a board card's one question, the key of its answer.
pub const QUESTION_ID: &str = "q";

/// Why `answer` refused.
#[derive(Debug, Clone, PartialEq)]
pub enum QuestionError {
    TaskNotFound(String),
    /// The task's thread has no board question by that id.
    NotFound {
        request_id: String,
    },
    /// It can't be answered from its card any more: answered (or settled), or the conversation moved on.
    Closed {
        moved_on: bool,
        detail: String,
    },
    /// The answer doesn't fit the question.
    Invalid(String),
    /// The message couldn't be sent, or the merge decided otherwise, or the board failed.
    Fail(Fail),
}

impl QuestionError {
    /// As `threads.answerQuestion` answers it.
    pub fn rpc(self) -> Fail {
        match self {
            QuestionError::TaskNotFound(id) => Fail::Error(RpcError::not_found("task", id)),
            QuestionError::NotFound { request_id } => {
                Fail::Error(RpcError::not_found("question", request_id))
            }
            QuestionError::Closed { moved_on, detail } => Fail::Error(RpcError::Conflict {
                reason: if moved_on {
                    ConflictReason::MovedOn
                } else {
                    ConflictReason::NotPending
                },
                detail,
            }),
            QuestionError::Invalid(reason) => Fail::Error(RpcError::invalid("answer", reason)),
            QuestionError::Fail(f) => f,
        }
    }
}

impl From<huntaway_store::Error> for QuestionError {
    fn from(e: huntaway_store::Error) -> Self {
        QuestionError::Fail(e.into())
    }
}

impl From<Fail> for QuestionError {
    fn from(f: Fail) -> Self {
        QuestionError::Fail(f)
    }
}

fn answered() -> QuestionError {
    QuestionError::Closed {
        moved_on: false,
        detail: "this question has been answered already".into(),
    }
}

/// The user's answer from a card: the options picked, by label, and what they typed.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Answer {
    pub choices: Vec<String>,
    pub text: Option<String>,
}

/// `answer` checked against the card's question: the picks (trimmed, once each) and the text (trimmed, None for none).
pub fn check_answer(
    q: &Question,
    answer: &Answer,
) -> Result<(Vec<String>, Option<String>), String> {
    let options: Vec<&str> = q
        .options
        .iter()
        .flatten()
        .map(|o| o.label.as_str())
        .collect();
    let mut choices: Vec<String> = vec![];
    for raw in &answer.choices {
        let c = raw.trim();
        if !options.contains(&c) {
            return Err(format!("\"{c}\" isn't one of the question's options"));
        }
        if !choices.iter().any(|x| x == c) {
            choices.push(c.to_owned());
        }
    }
    let typed = answer.text.as_deref().map(str::trim).unwrap_or("");
    let text = (!typed.is_empty()).then(|| typed.to_owned());
    if text.is_some() && !options.is_empty() && q.allow_other == Some(false) {
        return Err("this question takes one of its options, not an answer of your own".into());
    }
    let picked = choices.len() + usize::from(text.is_some());
    if picked == 0 {
        return Err("pick an option or write an answer".into());
    }
    if picked > 1 && q.multi_select != Some(true) {
        return Err("this question takes one answer".into());
    }
    Ok((choices, text))
}

/// A question as its card shows it.
#[derive(Debug, Clone, PartialEq)]
pub struct QuestionCard {
    pub question: String,
    pub options: Vec<QuestionOption>,
    /// More than one option can be picked.
    pub multi_select: bool,
    /// A free-text answer is offered besides the options.
    pub allow_other: bool,
}

/// What `request_user_input` was given, as its schema decoded it.
#[derive(Debug, Clone, Default)]
pub struct QuestionArgs {
    pub question: String,
    pub options: Vec<(String, Option<String>)>,
    pub multi_select: Option<bool>,
    pub allow_other: Option<bool>,
}

/// The card for `request_user_input`'s arguments, or why they're wrong.
pub fn card(args: &QuestionArgs) -> Result<QuestionCard, String> {
    let question = args.question.trim();
    if question.is_empty() {
        return Err("request_user_input needs a question".into());
    }
    let mut options: Vec<QuestionOption> = vec![];
    for (label, description) in &args.options {
        let label = label.trim();
        if label.is_empty() {
            return Err("each of request_user_input's options needs a label".into());
        }
        if options.iter().any(|x| x.label == label) {
            return Err(format!(
                "request_user_input's options must have different labels (\"{label}\" is there twice)"
            ));
        }
        let description = description.as_deref().map(str::trim).unwrap_or("");
        options.push(QuestionOption {
            label: label.to_owned(),
            description: (!description.is_empty()).then(|| description.to_owned()),
        });
    }
    if options.len() > MAX_OPTIONS {
        return Err(format!(
            "request_user_input takes at most {MAX_OPTIONS} options"
        ));
    }
    Ok(QuestionCard {
        question: question.to_owned(),
        options,
        multi_select: args.multi_select.unwrap_or(false),
        allow_other: args.allow_other.unwrap_or(true),
    })
}

/// How an open question is settled without its card being answered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Settled {
    Replied,
    Replaced,
    Expired,
}

impl Settled {
    /// What it tells the card (the cancellation's message).
    pub fn message(self) -> &'static str {
        match self {
            Settled::Replied => "Answered with a message instead",
            Settled::Replaced => "Replaced by a later question",
            Settled::Expired => "Expired: its run ended before it was answered",
        }
    }
}

/// A card's question request, as it is opened in the thread (its id is the write's, `legacy:<n>`).
pub fn question_request(c: &QuestionCard, call_id: &str) -> ThreadRequest {
    let mut metadata = ThreadMetadata::new();
    metadata.insert("question".into(), json!(c.question));
    metadata.insert("options".into(), json!(c.options));
    metadata.insert("multi_select".into(), json!(c.multi_select));
    metadata.insert("allow_other".into(), json!(c.allow_other));
    metadata.insert("call_id".into(), json!(call_id));
    ThreadRequest::Question(QuestionRequest {
        id: String::new(),
        tool_call_id: None,
        parent_id: None,
        resolution: None,
        created_at: None,
        metadata: Some(metadata),
        r#type: Default::default(),
        questions: vec![Question {
            id: QUESTION_ID.into(),
            question: c.question.clone(),
            header: None,
            options: (!c.options.is_empty()).then(|| c.options.clone()),
            multi_select: Some(c.multi_select),
            allow_other: Some(c.allow_other),
            secret: None,
        }],
    })
}

/// What decides a merge from its approval card (the merge area's `MergeGate.decide`, R5.5): `approve` when the user
/// picked Approve. The task, or why not (`Conflict` `not_pending` or `agent_running`).
pub trait MergeDecider: Send + Sync {
    fn decide<'a>(&'a self, task: &'a str, approve: bool) -> BoxFuture<'a, Result<Task, Fail>>;
}

/// HE-128: what answers a quiz card (`quizCardOf`; the learning area's, registered when it's built): the message the
/// agent is sent for the user's answer, and what to record once it's sent (after the thread's other questions are
/// settled, so a card it opens again stays open).
pub trait QuizAnswerer: Send + Sync {
    fn answered(
        &self,
        task: &str,
        request: &QuestionRequest,
        choices: &[String],
        text: Option<&str>,
    ) -> (String, Box<dyn FnOnce() + Send>);
}

/// The questions' service.
pub struct Questions {
    db: Arc<Db>,
    threads: Arc<Threads>,
    readers: ThreadReaders,
    link: RwLock<Arc<dyn RunLink>>,
    decider: RwLock<Option<Arc<dyn MergeDecider>>>,
    quiz: RwLock<Option<Arc<dyn QuizAnswerer>>>,
}

fn thread_fail(e: ThreadError) -> Fail {
    match e {
        ThreadError::TaskNotFound(id) => Fail::Error(RpcError::not_found("task", id)),
        other => Fail::Defect(other.to_string()),
    }
}

impl Questions {
    pub fn new(db: Arc<Db>, threads: Arc<Threads>) -> Questions {
        Questions {
            readers: ThreadReaders::new(db.clone()),
            db,
            threads,
            link: RwLock::new(Arc::new(super::NoRuns)),
            decider: RwLock::new(None),
            quiz: RwLock::new(None),
        }
    }

    /// The runs area's side: answers are sent to agents with it from now on.
    pub fn register(&self, link: Arc<dyn RunLink>) {
        *self.link.write().unwrap_or_else(|e| e.into_inner()) = link;
    }

    /// R5.5: the merge area decides merges from now on. A merge approval card (`merge_approval` in its metadata) is the
    /// board's own question: its answer is the decision, not a message to the agent.
    pub fn on_merge_approval(&self, decider: Arc<dyn MergeDecider>) {
        *self.decider.write().unwrap_or_else(|e| e.into_inner()) = Some(decider);
    }

    /// HE-128: quiz cards are answered by the learning area from now on: the message it makes is sent, and what it
    /// records is recorded once the message is.
    pub fn on_quiz_answer(&self, answerer: Arc<dyn QuizAnswerer>) {
        *self.quiz.write().unwrap_or_else(|e| e.into_inner()) = Some(answerer);
    }

    /// Puts `card` in `task`'s thread for MCP call `call_id`, once for the call (a call cut short by a restart runs
    /// again).
    pub fn ask(&self, task: &str, call_id: &str, card: &QuestionCard) -> Result<(), Fail> {
        if self.readers.asked(task, call_id)? {
            return Ok(());
        }
        self.threads
            .open_request(task, question_request(card, call_id))
            .map_err(thread_fail)?;
        Ok(())
    }

    /// Settles `task`'s open questions without an answer: the user replied in the thread, a later one replaced them,
    /// their run ended.
    pub fn settle(&self, task: &str, how: Settled) -> Result<(), Fail> {
        for open in self.readers.open_questions(task)? {
            // Unless it's been answered since: the first settling wins.
            let _ = self.threads.resolve_request(
                task,
                &open.request.id,
                RequestResolution {
                    outcome: RequestResolutionOutcome::Cancel,
                    always: None,
                    message: Some(how.message().to_owned()),
                    permission_mode: None,
                    answers: None,
                },
            );
        }
        Ok(())
    }

    /// Answers the board question `request_id` of `task`'s thread from its card: the answer is sent to the agent as the
    /// user's message, which carries the conversation on, and the thread's other open questions are settled as
    /// replied. Only the first answer counts; one the message can't be sent for leaves the card open again. The task,
    /// as sending a message gives it.
    /// A quiz card (HE-128) is answered with what the learning area says, once it has registered its answerer.
    pub async fn answer(
        &self,
        task: &str,
        request_id: &str,
        given: &Answer,
    ) -> Result<Task, QuestionError> {
        if self
            .db
            .read(|c| huntaway_board::tasks::repo::get(c, task))?
            .is_none()
        {
            return Err(QuestionError::TaskNotFound(task.to_owned()));
        }
        let not_found = || QuestionError::NotFound {
            request_id: request_id.to_owned(),
        };
        let stored = self
            .db
            .read(|c| thread_store::request(c, task, request_id))
            .map_err(|e| Fail::Defect(e.to_string()))?
            .ok_or_else(not_found)?;
        // A board card (an agent's own questions are answered as its prompt, `Permissions`); a connection card is
        // settled from its own buttons.
        let ThreadRequest::Question(asked) = &stored.request else {
            return Err(not_found());
        };
        let meta = asked.metadata.as_ref();
        if meta.is_none_or(|m| !m.contains_key("call_id") || m.contains_key("connection")) {
            return Err(not_found());
        }
        let q = &asked.questions[0];
        if asked.resolution.is_some() {
            return Err(answered());
        }
        if let Some(n) = stored.write_no
            && self.readers.moved_on(task, n)?
        {
            return Err(QuestionError::Closed {
                moved_on: true,
                detail: "the conversation has moved on since this was asked: reply in the thread instead".into(),
            });
        }
        let (choices, text) = check_answer(q, given).map_err(QuestionError::Invalid)?;
        let mut all = choices.clone();
        all.extend(text.clone());
        // The compare and set: of two answers at once, only one is sent.
        match self.threads.resolve_request(
            task,
            request_id,
            RequestResolution {
                outcome: RequestResolutionOutcome::Answer,
                always: None,
                message: None,
                permission_mode: None,
                answers: Some([(QUESTION_ID.to_owned(), all)].into_iter().collect()),
            },
        ) {
            Ok(()) => {}
            Err(ThreadError::RequestNotOpen { .. }) => return Err(answered()),
            Err(e) => return Err(thread_fail(e).into()),
        }
        // The board's own question, whether to merge (R5.5): the answer is the board's to act on.
        let decider = if meta.and_then(|m| m.get("merge_approval")) == Some(&json!(true)) {
            self.decider
                .read()
                .unwrap_or_else(|e| e.into_inner())
                .clone()
        } else {
            None
        };
        // A quiz question (HE-128): the learning area says what the agent is told, and records the answer.
        let answerer = if huntaway_protocol::domain::learning::quiz_card_of(meta).is_some() {
            self.quiz.read().unwrap_or_else(|e| e.into_inner()).clone()
        } else {
            None
        };
        let (quiz_text, record) = match answerer {
            Some(a) => {
                let (t, r) = a.answered(task, asked, &choices, text.as_deref());
                (Some(t), Some(r))
            }
            None => (None, None),
        };
        let sent = match decider {
            Some(d) => d.decide(task, choices.iter().any(|c| c == APPROVE)).await,
            None => {
                let link = self.link.read().unwrap_or_else(|e| e.into_inner()).clone();
                let reply = quiz_text.unwrap_or_else(|| {
                    huntaway_prompts::texts::misc::question_reply(
                        &q.question,
                        &choices,
                        text.as_deref(),
                    )
                });
                link.send(task, &reply, false).await
            }
        };
        let sent = match sent {
            Ok(t) => t,
            Err(e) => {
                // Answerable again: its request open again, as it was.
                let _ = self
                    .threads
                    .open_request(task, ThreadRequest::Question(asked.clone()));
                return Err(QuestionError::Fail(e));
            }
        };
        // Any other question it was waiting on is settled by this reply.
        self.settle(task, Settled::Replied)?;
        if let Some(record) = record {
            record();
        }
        Ok(sent)
    }
}
