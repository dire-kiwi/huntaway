//! The assistant's connection cards (HE-28; apps/server/src/assistant/Connections.ts and connectionText.ts):
//! `request_connection` puts one in the thread (`ask`) when what it asks for isn't there; it's settled once, from its
//! card (`check`, `skip`), by the board noticing the connection is made (`sweep`, every `SWEEP_EVERY` while any card is
//! open; it closes a card the conversation moved past without settling it), or by a message from the user
//! (`Questions::settle`, as for questions: a card is a board question). Settling it sends the agent its message to carry
//! on.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use huntaway_board::Fail;
use huntaway_protocol::contracts::{
    ConnectionState, Question, QuestionOption, QuestionRequest, RequestResolution,
    RequestResolutionOutcome, Task, ThreadMetadata, ThreadRequest,
};
use huntaway_protocol::errors::{ConflictReason, RpcError};
use huntaway_runs::permissions::questions::{Questions, Settled};
use huntaway_threads::model::StoredRequest;
use huntaway_threads::readers::ThreadReaders;
use huntaway_threads::threads::{Error as ThreadError, Threads};
use indexmap::IndexMap;
use serde_json::{Value, json};

use super::Assistant;
use super::google::Google;

/// What the assistant can ask to have connected.
pub const CONNECTION_KINDS: [&str; 1] = ["google"];

/// Each kind as the card and the agent's messages name it.
pub fn label(_kind: &str) -> &'static str {
    "Google"
}

/// How often the board looks again at the connections its open cards ask for.
pub const SWEEP_EVERY: Duration = Duration::from_secs(30);

/// The card's one question's id, and the options its resolution records (`answers.q`).
pub const QUESTION_ID: &str = "q";
pub const SKIP: &str = "Skip";
pub const CONNECTED: &str = "connected";
pub const SKIPPED: &str = "skipped";

/// What the agent is told when the connection is made.
pub fn connected_text(kind: &str, account: Option<&str>) -> String {
    format!(
        "{} is connected now{}. Carry on with what you were doing.",
        label(kind),
        account.map_or_else(String::new, |a| format!(" (as {a})"))
    )
}

/// What the agent is told when the user skips it.
pub fn skipped_text(kind: &str) -> String {
    format!(
        "The user skipped connecting {}. Carry on without it.",
        label(kind)
    )
}

/// The attention reason of a thread waiting on a connection card.
pub fn attention_of(kind: &str) -> String {
    format!("Connect {}", label(kind))
}

/// What `request_connection` tells the agent when it put a card up.
pub const ASKED: &str = "The user is shown a card asking them to connect it, with your reason. End your turn now, saying briefly what you need it for; you'll get a message when it's connected (carry on then) or when they skip it (carry on without it).";

/// What it tells the agent when it's there already.
pub fn already_connected(kind: &str, account: Option<&str>) -> String {
    format!(
        "{} is connected{}: no card was needed. If one of its tools failed, try it again; if it fails the same way, tell the user what it said.",
        label(kind),
        account.map_or_else(String::new, |a| format!(" as {a}"))
    )
}

/// What it tells a routine's run, which nobody is watching: no card, and the report says so.
pub fn unattended(kind: &str, problem: Option<&str>) -> String {
    let l = label(kind);
    format!(
        "{l} isn't connected{}, and nobody is there to connect it during a routine's run, so no card was put up. Carry on without it, and say in your report that {l} isn't connected and that the user can set it up in Settings → Assistant → {l}.",
        problem.map_or_else(String::new, |p| format!(" ({p})"))
    )
}

/// The card's request, as it is opened in the thread: a board question (`call_id`) with the connection in its
/// metadata.
pub fn connection_request(
    kind: &str,
    reason: &str,
    problem: Option<&str>,
    call_id: &str,
) -> ThreadRequest {
    let mut metadata = ThreadMetadata::new();
    metadata.insert("connection".into(), json!(kind));
    metadata.insert("reason".into(), json!(reason));
    metadata.insert("problem".into(), json!(problem));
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
            question: attention_of(kind),
            header: None,
            options: Some(vec![QuestionOption {
                label: SKIP.into(),
                description: None,
            }]),
            multi_select: Some(false),
            allow_other: Some(false),
            secret: None,
        }],
    })
}

/// The connection a card asks for, if the request is one.
pub fn connection_of(request: &ThreadRequest) -> Option<&'static str> {
    let ThreadRequest::Question(q) = request else {
        return None;
    };
    let kind = q.metadata.as_ref()?.get("connection")?.as_str()?;
    CONNECTION_KINDS.into_iter().find(|k| *k == kind)
}

fn resolution(
    outcome: RequestResolutionOutcome,
    message: &str,
    answers: Option<IndexMap<String, Vec<String>>>,
) -> RequestResolution {
    RequestResolution {
        outcome,
        always: None,
        message: Some(message.to_owned()),
        permission_mode: None,
        answers,
    }
}

/// A card's resolution once it's connected (as whom).
pub fn connected_resolution(account: Option<&str>) -> RequestResolution {
    let mut answers = IndexMap::new();
    answers.insert(QUESTION_ID.to_owned(), vec![CONNECTED.to_owned()]);
    if let Some(a) = account {
        answers.insert("account".to_owned(), vec![a.to_owned()]);
    }
    let message = account.map_or_else(|| "Connected".to_owned(), |a| format!("Connected as {a}"));
    resolution(RequestResolutionOutcome::Answer, &message, Some(answers))
}

pub fn skipped_resolution() -> RequestResolution {
    let mut answers = IndexMap::new();
    answers.insert(QUESTION_ID.to_owned(), vec![SKIPPED.to_owned()]);
    resolution(RequestResolutionOutcome::Answer, "Skipped", Some(answers))
}

/// A card the conversation moved past without settling it: closed by the board's sweep, unanswered.
pub fn moved_on_resolution() -> RequestResolution {
    resolution(
        RequestResolutionOutcome::Cancel,
        "Expired: the conversation moved on before it was settled",
        None,
    )
}

fn thread_fail(e: ThreadError) -> Fail {
    match e {
        ThreadError::TaskNotFound(id) => Fail::Error(RpcError::not_found("task", id)),
        other => Fail::Defect(other.to_string()),
    }
}

fn store_fail(e: impl std::fmt::Display) -> Fail {
    Fail::Defect(e.to_string())
}

fn closed(moved_on: bool, detail: &str) -> Fail {
    Fail::Error(RpcError::Conflict {
        reason: if moved_on {
            ConflictReason::MovedOn
        } else {
            ConflictReason::NotPending
        },
        detail: detail.to_owned(),
    })
}

pub struct Connections {
    pub assistant: Arc<Assistant>,
    pub google: Arc<Google>,
    pub threads: Arc<Threads>,
    pub readers: ThreadReaders,
    pub questions: Arc<Questions>,
    /// Whether a card may be open: the sweep reads the threads only then (true at start, for those from before).
    maybe_open: AtomicBool,
}

impl Connections {
    pub fn new(
        assistant: Arc<Assistant>,
        google: Arc<Google>,
        threads: Arc<Threads>,
        questions: Arc<Questions>,
    ) -> Arc<Connections> {
        Arc::new(Connections {
            readers: ThreadReaders::new(assistant.db.clone()),
            assistant,
            google,
            threads,
            questions,
            maybe_open: AtomicBool::new(true),
        })
    }

    /// Whether `kind` is connected for the profile's assistant here: for Google, its card's status with the refresh
    /// token tried.
    pub async fn state(&self, _kind: &str, profile: &str) -> ConnectionState {
        match self.google.status(profile, true).await {
            Err(e) => ConnectionState {
                connected: false,
                account: None,
                problem: Some(match e {
                    Fail::Error(RpcError::Conflict { detail, .. }) => detail,
                    _ => "this profile isn't on this host".into(),
                }),
            },
            Ok(s) => {
                let connected = s.connected && s.verified != Some(false);
                ConnectionState {
                    connected,
                    account: if connected { s.account } else { None },
                    problem: if connected {
                        None
                    } else {
                        s.problem.or(s.verify_error)
                    },
                }
            }
        }
    }

    /// Puts a card for `kind` in `task`'s thread for MCP call `call_id`, once for the call.
    pub fn ask(
        &self,
        task: &str,
        call_id: &str,
        kind: &str,
        reason: &str,
        problem: Option<&str>,
    ) -> Result<(), Fail> {
        if self.readers.asked(task, call_id).map_err(store_fail)? {
            return Ok(());
        }
        self.threads
            .open_request(task, connection_request(kind, reason, problem, call_id))
            .map_err(thread_fail)?;
        self.maybe_open.store(true, Ordering::SeqCst);
        Ok(())
    }

    /// The card, if it's still open and the conversation hasn't moved past it.
    fn still_open(&self, task: &str, stored: &StoredRequest) -> Result<(), Fail> {
        if stored.request.resolution().is_some() {
            return Err(closed(false, "this card has been settled already"));
        }
        if let Some(n) = stored.write_no
            && self.readers.moved_on(task, n).map_err(store_fail)?
        {
            return Err(closed(
                true,
                "the conversation has moved on since this was asked",
            ));
        }
        Ok(())
    }

    /// The card `request_id` of `task`'s thread, still open: its connection and its task.
    fn open_card(
        &self,
        task: &str,
        request_id: &str,
    ) -> Result<(Task, &'static str, StoredRequest), Fail> {
        let t = self
            .assistant
            .task(task)?
            .ok_or_else(|| Fail::Error(RpcError::not_found("task", task)))?;
        let stored = self
            .assistant
            .db
            .read(|c| huntaway_threads::store::request(c, task, request_id))
            .map_err(store_fail)?;
        let Some(stored) = stored else {
            return Err(Fail::Error(RpcError::not_found(
                "connection card",
                request_id,
            )));
        };
        let Some(kind) = connection_of(&stored.request) else {
            return Err(Fail::Error(RpcError::not_found(
                "connection card",
                request_id,
            )));
        };
        self.still_open(task, &stored)?;
        Ok((t, kind, stored))
    }

    /// Settles the card (the compare and set: of two at once, one wins) and tells the agent `text`.
    async fn settle(
        &self,
        task: &str,
        stored: &StoredRequest,
        resolution: RequestResolution,
        text: &str,
    ) -> Result<Task, Fail> {
        let id = stored.request.id().to_owned();
        self.threads
            .resolve_request(task, &id, resolution)
            .map_err(|e| match e {
                ThreadError::RequestNotOpen { .. } => {
                    closed(false, "this card has been settled already")
                }
                e => thread_fail(e),
            })?;
        let sent = match self.assistant.sender() {
            Ok(s) => s.board(task, text).await,
            Err(e) => Err(e),
        };
        let sent = match sent {
            Ok(t) => t,
            Err(e) => {
                // Open again, as it was, when the message can't be sent.
                let _ = self.threads.open_request(task, stored.request.clone());
                return Err(e);
            }
        };
        // Anything else it was waiting on is settled by this message.
        self.questions.settle(task, Settled::Replied)?;
        Ok(sent)
    }

    /// The card's Check again: what the connection's state is now, and if it's connected, the card settles and the
    /// agent is told to carry on. Only the first settling counts.
    pub async fn check(&self, task: &str, request_id: &str) -> Result<ConnectionState, Fail> {
        let (t, kind, stored) = self.open_card(task, request_id)?;
        let now = self.state(kind, &t.profile_id).await;
        if now.connected {
            self.settle(
                task,
                &stored,
                connected_resolution(now.account.as_deref()),
                &connected_text(kind, now.account.as_deref()),
            )
            .await?;
        }
        Ok(now)
    }

    /// The card's Skip: it settles, and the agent is told to carry on without it.
    pub async fn skip(&self, task: &str, request_id: &str) -> Result<Task, Fail> {
        let (_, kind, stored) = self.open_card(task, request_id)?;
        self.settle(task, &stored, skipped_resolution(), &skipped_text(kind))
            .await
    }

    /// Settles the open cards whose connection is made now; how many.
    pub async fn sweep(&self) -> Result<usize, Fail> {
        if !self.maybe_open.swap(false, Ordering::SeqCst) {
            return Ok(0);
        }
        let open = self
            .assistant
            .db
            .read(huntaway_threads::store::open_connections)
            .map_err(store_fail)?;
        if !open.is_empty() {
            self.maybe_open.store(true, Ordering::SeqCst);
        }
        let mut settled = 0;
        // Each profile's state is read once a pass.
        let mut seen: Vec<(String, ConnectionState)> = vec![];
        for (task_id, stored) in open {
            let Some(kind) = connection_of(&stored.request) else {
                continue;
            };
            let Some(t) = self.assistant.task(&task_id)? else {
                continue;
            };
            // Moved past without being settled: closed unanswered, before any state is read.
            if let Some(n) = stored.write_no
                && self.readers.moved_on(&task_id, n).map_err(store_fail)?
            {
                let _ = self.threads.resolve_request(
                    &task_id,
                    stored.request.id(),
                    moved_on_resolution(),
                );
                continue;
            }
            let key = format!("{kind}\u{0}{}", t.profile_id);
            let now = match seen.iter().find(|(k, _)| *k == key) {
                Some((_, s)) => s.clone(),
                None => {
                    let s = self.state(kind, &t.profile_id).await;
                    seen.push((key, s.clone()));
                    s
                }
            };
            if !now.connected {
                continue;
            }
            if self.still_open(&task_id, &stored).is_err() {
                continue;
            }
            if self
                .settle(
                    &task_id,
                    &stored,
                    connected_resolution(now.account.as_deref()),
                    &connected_text(kind, now.account.as_deref()),
                )
                .await
                .is_ok()
            {
                settled += 1;
            }
        }
        Ok(settled)
    }

    /// The board's own look at the open cards' connections: at start, then every `SWEEP_EVERY`.
    pub fn spawn_watcher(self: &Arc<Self>) -> tokio::task::JoinHandle<()> {
        let me = self.clone();
        tokio::spawn(async move {
            loop {
                if let Err(e) = me.sweep().await {
                    tracing::warn!(module = "assistant", "checking connections failed: {e:?}");
                }
                tokio::time::sleep(SWEEP_EVERY).await;
            }
        })
    }
}

/// What `request_connection` answers (its result's fields in the tool's order).
pub fn tool_result(
    connected: bool,
    ok: bool,
    account: Option<Option<&str>>,
    problem: Option<Option<&str>>,
    note: &str,
) -> Value {
    let mut o = serde_json::Map::new();
    o.insert("ok".into(), json!(ok));
    o.insert("connected".into(), json!(connected));
    if let Some(a) = account {
        o.insert("account".into(), json!(a));
    }
    if let Some(p) = problem {
        o.insert("problem".into(), json!(p));
    }
    o.insert("note".into(), json!(note));
    Value::Object(o)
}
