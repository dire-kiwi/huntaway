//! A task's thread (Threads.ts; docs/plan/07-agents.md, Threads): the board's writes and an agent's, each one
//! transaction that numbers its events after the thread's last and publishes them after the commit, in order, to the
//! thread's watchers (a hub per watched thread, made with the first watcher and dropped with the last); the reply
//! being written (previews, never stored); `watch` (a snapshot or the events after a seq, then what happens) and `page`.

use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use huntaway_platform::db::{Db, Tx};
use huntaway_protocol::contracts::{Agent, Todo, TodoStatus};
use huntaway_protocol::domain::learning::{holds_answer_key, keyless_input, keyless_result};
use huntaway_protocol::domain::thread_permission::to_thread_permission_mode;
use huntaway_protocol::thread::{
    AnyThreadEvent, Item, ItemPage, Notice, NoticeLevel, Preview, RequestResolution, SavedEvent,
    Thread, ThreadEvent, ThreadMessage, ThreadMetadata, ThreadPreview, ThreadRequest,
    ThreadSnapshot, ThreadStatus, UserMessage, utf16_len,
};
use huntaway_store::rows::task::TaskRow;
use huntaway_store::rows::{agent_config, profile, project, task as task_rows};
use indexmap::IndexMap;
use serde_json::Value;
use tokio::sync::mpsc;

use crate::model::{AgentWrite, Entry, ItemMeta, ItemMetas, WriteNo, legacy_id};
use crate::store::{self, ThreadState};
use crate::{NewEvent, TaskChanged, TaskNotFound};

/// Why a thread's read or write failed.
#[derive(Debug)]
pub enum Error {
    /// The task isn't there (`TaskNotFound`).
    TaskNotFound(String),
    /// The request is not open: there is none with its id, or it was answered or cancelled first (`RequestNotOpen`).
    RequestNotOpen { task_id: String, request_id: String },
    /// The database failed, or a row didn't read: a defect.
    Store(huntaway_store::Error),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::TaskNotFound(id) => write!(f, "no task {id}"),
            Error::RequestNotOpen {
                task_id,
                request_id,
            } => write!(f, "request {request_id} of task {task_id} is not open"),
            Error::Store(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for Error {}

impl From<rusqlite::Error> for Error {
    fn from(e: rusqlite::Error) -> Self {
        Error::Store(e.into())
    }
}

impl From<huntaway_store::Error> for Error {
    fn from(e: huntaway_store::Error) -> Self {
        Error::Store(e)
    }
}

impl From<TaskNotFound> for Error {
    fn from(e: TaskNotFound) -> Self {
        Error::TaskNotFound(e.id)
    }
}

pub type Result<T, E = Error> = std::result::Result<T, E>;

/// Who sent a user message, as the board knows it (`ItemMeta`'s user-message part), and whether it joined a running
/// turn.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct UserMessageMeta {
    pub auto: bool,
    pub from_agent: bool,
    pub user_text: Option<String>,
    pub start: bool,
    pub routine: bool,
    pub review_round: Option<f64>,
    /// Sent while a turn was running, so it joined that turn (the item's `steered`).
    pub steered: bool,
}

/// A thread's stored state, for a translator to rebuild its own from (docs/plan/07-agents.md, The two drivers).
#[derive(Debug, Clone, PartialEq)]
pub struct StoredThread {
    /// Every item in order, with its meta and the write that made it.
    pub entries: Vec<Entry>,
    pub requests: Vec<ThreadRequest>,
    pub seq: i64,
}

/// What a live watcher is sent: saved events as they commit, and the reply being written.
#[derive(Debug, Clone)]
#[allow(clippy::large_enum_variant)] // Nearly every message is a saved event: boxing it would cost each an allocation.
enum Live {
    Saved(SavedEvent),
    Preview(ThreadPreview),
}

struct Hub {
    watchers: Vec<(u64, mpsc::UnboundedSender<Live>)>,
}

#[derive(Default)]
struct Previews {
    /// How many previews this server has started: the `<n>` of the next one's id.
    started: u64,
    by_task: HashMap<String, Preview>,
}

/// What the writes' hooks share with the service: the hubs and the previews.
#[derive(Default)]
struct Shared {
    hubs: Mutex<HashMap<String, Hub>>,
    previews: Mutex<Previews>,
    next_watcher: AtomicU64,
}

impl Shared {
    fn publish(&self, task: &str, messages: Vec<Live>) {
        if messages.is_empty() {
            return;
        }
        let hubs = self.hubs.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(hub) = hubs.get(task) {
            for (_, w) in &hub.watchers {
                for m in &messages {
                    let _ = w.send(m.clone());
                }
            }
        }
    }

    fn end_preview(&self, task: &str) {
        self.previews
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .by_task
            .remove(task);
    }
}

/// The time a write is made at: the board's clock (a test's own).
pub type Clock = Arc<dyn Fn() -> String + Send + Sync>;

/// A task's threads: their writes, watchers and pages.
pub struct Threads {
    db: Arc<Db>,
    /// This boot's id (`Events.boot`): previews' ids are `stream:<boot>:<n>`.
    boot: String,
    tasks: Arc<dyn TaskChanged>,
    clock: Clock,
    shared: Arc<Shared>,
}

/// The todo list a card shows (`Task.todos`) after `items`, if one of them changes it; None if none does.
pub fn todos_after<'a>(items: impl IntoIterator<Item = &'a Item>) -> Option<Vec<Todo>> {
    let mut todos: Option<Vec<Todo>> = None;
    for item in items {
        // A Claude call that is still streaming has none of its list yet, which would empty the card meanwhile; a
        // subagent's list is its own.
        if let Item::ToolCall(t) = item
            && t.kind.as_str() == "todo"
            && t.status.as_str() == "completed"
            && t.parent_id.is_none()
        {
            todos = Some(t.todos.clone().unwrap_or_default());
        }
    }
    let todos = todos?;
    // A list whose items are all done is none, as Claude Code has it, so a finished task's card does not keep it.
    Some(if todos.iter().all(|t| t.status == TodoStatus::Completed) {
        vec![]
    } else {
        todos
            .into_iter()
            .map(|t| Todo {
                text: t.text,
                status: t.status,
            })
            .collect()
    })
}

fn same_todos(a: &[Todo], b: &[Todo]) -> bool {
    a.len() == b.len()
        && a.iter()
            .zip(b)
            .all(|(x, y)| x.text == y.text && x.status == y.status)
}

/// A saved event as a watcher is sent it.
pub fn message_of(saved: SavedEvent) -> ThreadMessage {
    ThreadMessage::ThreadEvent(match saved {
        SavedEvent::ItemAdded(e) => ThreadEvent::ItemAdded(e),
        SavedEvent::ItemUpdated(e) => ThreadEvent::ItemUpdated(e),
        SavedEvent::RequestOpened(e) => ThreadEvent::RequestOpened(e),
        SavedEvent::RequestResolved(e) => ThreadEvent::RequestResolved(e),
    })
}

fn stored_message(e: AnyThreadEvent) -> ThreadMessage {
    match e {
        AnyThreadEvent::Known(e) => ThreadMessage::ThreadEvent(e),
        AnyThreadEvent::Unknown(e) => ThreadMessage::UnknownEvent(e),
    }
}

/// A store's enum as the protocol's, by its text.
fn as_wire<T: serde::de::DeserializeOwned>(value: &impl serde::Serialize) -> Option<T> {
    serde_json::to_value(value)
        .ok()
        .and_then(|v| serde_json::from_value(v).ok())
}

/// HE-128: the learning tools' calls without their answer keys, whichever agent made them, so no client is sent an open
/// question's answer in its thread. A call's later patches are known by its stored item.
fn keyless(c: &rusqlite::Connection, task: &str, written: Vec<NewEvent>) -> Result<Vec<NewEvent>> {
    let mut calls: HashMap<String, (String, Option<String>)> = HashMap::new();
    let mut out = Vec::with_capacity(written.len());
    for e in written {
        match e {
            NewEvent::ItemAdded {
                item: Item::ToolCall(mut t),
            } => {
                calls.insert(t.id.clone(), (t.name.clone(), t.server.clone()));
                if holds_answer_key(&t.name, t.server.as_deref()) {
                    t.input = keyless_input(&t.name, &t.input);
                    if let Some(r) = &mut t.result {
                        r.content = keyless_result(&t.name, &r.content);
                    }
                }
                out.push(NewEvent::added(Item::ToolCall(t)));
            }
            NewEvent::ItemUpdated { item_id, mut patch }
                if patch.contains_key("input") || patch.contains_key("result") =>
            {
                let mut call = calls.get(&item_id).cloned();
                if call.is_none() {
                    match store::item(c, task, &item_id)? {
                        Some(Entry {
                            item: Item::ToolCall(t),
                            ..
                        }) => call = Some((t.name, t.server)),
                        // It may be such a call: what might hold its key isn't sent.
                        Some(Entry { unread: true, .. }) => {
                            patch.shift_remove("input");
                            patch.shift_remove("result");
                        }
                        _ => {}
                    }
                }
                if let Some((name, server)) = call
                    && holds_answer_key(&name, server.as_deref())
                {
                    if let Some(input) = patch.get_mut("input") {
                        *input = keyless_input(&name, input);
                    }
                    if let Some(Value::Object(result)) = patch.get_mut("result")
                        && let Some(Value::String(content)) = result.get_mut("content")
                    {
                        *content = keyless_result(&name, content);
                    }
                }
                out.push(NewEvent::ItemUpdated { item_id, patch });
            }
            e => out.push(e),
        }
    }
    Ok(out)
}

fn notice_item(id: String, level: NoticeLevel, text: &str, at: &str) -> Notice {
    Notice {
        id,
        parent_id: None,
        created_at: Some(at.to_owned()),
        metadata: None,
        r#type: Default::default(),
        level,
        text: text.to_owned(),
        code: None,
        detail: None,
    }
}

impl Threads {
    pub fn new(db: Arc<Db>, boot: impl Into<String>, tasks: Arc<dyn TaskChanged>) -> Threads {
        Threads {
            db,
            boot: boot.into(),
            tasks,
            clock: Arc::new(store::now),
            shared: Arc::default(),
        }
    }

    /// With another clock (a test's).
    pub fn with_clock(mut self, clock: Clock) -> Threads {
        self.clock = clock;
        self
    }

    pub fn db(&self) -> &Arc<Db> {
        &self.db
    }

    fn now(&self) -> String {
        (self.clock)()
    }

    /// The task is there (a write to its thread checks no more than that).
    fn check(c: &rusqlite::Connection, task: &str) -> Result<()> {
        if huntaway_store::rows::thread::task_exists(c, task)? {
            Ok(())
        } else {
            Err(Error::TaskNotFound(task.to_owned()))
        }
    }

    // ---- writing ----

    /// After `saved` is applied, in its transaction: the card's todo list if they change it, and their publication once
    /// it commits (an item added to the main conversation ends the reply being previewed).
    fn after_append(
        &self,
        tx: &mut Tx<'_>,
        task: &str,
        saved: &[SavedEvent],
        at: &str,
    ) -> Result<()> {
        if saved.is_empty() {
            return Ok(());
        }
        let mut touched: Vec<Item> = Vec::new();
        for e in saved {
            match e {
                SavedEvent::ItemAdded(e) => touched.push(e.item.clone()),
                SavedEvent::ItemUpdated(e)
                    if e.patch.contains_key("todos") || e.patch.contains_key("status") =>
                {
                    if let Some(entry) = store::item(tx, task, &e.item_id)? {
                        touched.push(entry.item);
                    }
                }
                _ => {}
            }
        }
        if let Some(todos) = todos_after(&touched)
            && let Some(mut row) = task_rows::get(tx, task)?
        {
            let before: Vec<Todo> = row.todos.as_ref().and_then(as_wire).unwrap_or_default();
            if !same_todos(&before, &todos) {
                row.todos = as_wire(&todos);
                row.updated_at = at.to_owned();
                task_rows::update(tx, &row)?;
                self.tasks.changed(tx, task)?;
            }
        }
        let ends = saved
            .iter()
            .any(|e| matches!(e, SavedEvent::ItemAdded(e) if e.item.parent_id().is_none()));
        let shared = self.shared.clone();
        let task = task.to_owned();
        let messages: Vec<Live> = saved.iter().cloned().map(Live::Saved).collect();
        tx.after_commit(move || {
            if ends {
                shared.end_preview(&task);
            }
            shared.publish(&task, messages);
        });
        Ok(())
    }

    /// Writes `made` to the thread in the caller's transaction, and what follows from it.
    fn commit(
        &self,
        tx: &mut Tx<'_>,
        task: &str,
        made: AgentWrite,
        at: &str,
        write_no: Option<WriteNo>,
    ) -> Result<Vec<SavedEvent>> {
        let events = keyless(tx, task, made.events)?;
        let saved = store::append(tx, task, events, at, write_no, &made.metas)?;
        self.after_append(tx, task, &saved, at)?;
        Ok(saved)
    }

    /// A write that takes the next write number, in the caller's transaction: `make` turns it into the events.
    fn numbered(
        &self,
        tx: &mut Tx<'_>,
        task: &str,
        make: impl FnOnce(WriteNo, &str) -> AgentWrite,
    ) -> Result<(WriteNo, Vec<SavedEvent>)> {
        let write_no = store::next_write_no(tx)?;
        let at = self.now();
        let made = make(write_no, &at);
        let saved = self.commit(tx, task, made, &at, Some(write_no))?;
        Ok((write_no, saved))
    }

    /// A numbered write to a task that is there, in one transaction.
    fn numbered_write(
        &self,
        task: &str,
        make: impl FnOnce(WriteNo, &str) -> AgentWrite,
    ) -> Result<(WriteNo, Vec<SavedEvent>)> {
        self.db.tx(|tx| {
            Self::check(tx, task)?;
            self.numbered(tx, task, make)
        })
    }

    /// A board write: it returns its write number.
    fn board_write(&self, task: &str, make: impl FnOnce(WriteNo, &str) -> Item) -> Result<WriteNo> {
        self.numbered_write(task, |n, at| AgentWrite {
            events: vec![NewEvent::added(make(n, at))],
            metas: ItemMetas::new(),
        })
        .map(|(n, _)| n)
    }

    /// A message to the agent, written by the board (the user's, the board's own, another agent's). Its item is
    /// `legacy:<n>`.
    pub fn user_message(&self, task: &str, text: &str, meta: &UserMessageMeta) -> Result<WriteNo> {
        self.db.tx(|tx| self.user_message_in(tx, task, text, meta))
    }

    /// `user_message` in the caller's transaction (a run's registration writes it with the run).
    pub fn user_message_in(
        &self,
        tx: &mut Tx<'_>,
        task: &str,
        text: &str,
        meta: &UserMessageMeta,
    ) -> Result<WriteNo> {
        Self::check(tx, task)?;
        self.numbered(tx, task, |n, at| {
            let id = legacy_id(n);
            let item = UserMessage {
                id: id.clone(),
                parent_id: None,
                created_at: Some(at.to_owned()),
                metadata: meta
                    .auto
                    .then(|| ThreadMetadata::from([("auto".to_owned(), Value::Bool(true))])),
                r#type: Default::default(),
                text: text.to_owned(),
                steered: meta.steered.then_some(true),
            };
            let kept = ItemMeta {
                auto: meta.auto.then_some(true),
                from_agent: meta.from_agent.then_some(true),
                user_text: meta.user_text.clone(),
                start: meta.start.then_some(true),
                routine: meta.routine.then_some(true),
                review_round: meta.review_round,
                ..ItemMeta::default()
            };
            let mut metas = ItemMetas::new();
            if !kept.is_empty() {
                metas.insert(id, kept);
            }
            AgentWrite {
                events: vec![NewEvent::added(Item::UserMessage(item))],
                metas,
            }
        })
        .map(|(n, _)| n)
    }

    /// Something to tell the user that is not the agent talking. Its item is `legacy:<n>`.
    pub fn notice(
        &self,
        task: &str,
        level: NoticeLevel,
        text: &str,
        detail: Option<&str>,
    ) -> Result<WriteNo> {
        self.db
            .tx(|tx| self.notice_in(tx, task, level, text, detail))
    }

    /// `notice` in the caller's transaction.
    pub fn notice_in(
        &self,
        tx: &mut Tx<'_>,
        task: &str,
        level: NoticeLevel,
        text: &str,
        detail: Option<&str>,
    ) -> Result<WriteNo> {
        Self::check(tx, task)?;
        self.numbered(tx, task, |n, at| {
            let mut item = notice_item(legacy_id(n), level, text, at);
            item.detail = detail.map(str::to_owned);
            AgentWrite {
                events: vec![NewEvent::added(Item::Notice(item))],
                metas: ItemMetas::new(),
            }
        })
        .map(|(n, _)| n)
    }

    /// 6.5: a routine's report in the assistant's thread: a notice with code `routine_report`, `metadata` the report.
    /// Its item is `legacy:<n>`.
    pub fn report(
        &self,
        task: &str,
        level: NoticeLevel,
        text: &str,
        metadata: ThreadMetadata,
    ) -> Result<WriteNo> {
        self.board_write(task, |n, at| {
            let mut item = notice_item(legacy_id(n), level, text, at);
            item.code = Some("routine_report".into());
            item.metadata = Some(metadata);
            Item::Notice(item)
        })
    }

    /// A card of the board's in the thread (HE-61): an info notice with code `code`, `text` what a client that doesn't
    /// know the code shows, `metadata` what the card is. Its item is `legacy:<n>`, its id returned.
    pub fn card(
        &self,
        task: &str,
        code: &str,
        text: &str,
        metadata: ThreadMetadata,
    ) -> Result<String> {
        let n = self.board_write(task, |n, at| {
            let mut item = notice_item(legacy_id(n), NoticeLevel::Info, text, at);
            item.code = Some(code.to_owned());
            item.metadata = Some(metadata);
            Item::Notice(item)
        })?;
        Ok(legacy_id(n))
    }

    /// 6.5: changes an item's fields (`item.updated`: one set to null is removed); nothing if the thread has no such
    /// item, or its row doesn't read.
    pub fn update_item(&self, task: &str, id: &str, patch: IndexMap<String, Value>) -> Result<()> {
        self.db.tx(|tx| {
            Self::check(tx, task)?;
            if store::item(tx, task, id)?.is_none_or(|e| e.unread) {
                return Ok(());
            }
            let at = self.now();
            self.commit(
                tx,
                task,
                AgentWrite {
                    events: vec![NewEvent::updated(id, patch)],
                    metas: ItemMetas::new(),
                },
                &at,
                None,
            )?;
            Ok(())
        })
    }

    /// Opens a request, or opens one with the same id again in place (without its resolution). Its id is the
    /// request's own, or `legacy:<n>` (its write's) when it is empty; its time the write's when it has none.
    pub fn open_request(&self, task: &str, mut request: ThreadRequest) -> Result<WriteNo> {
        self.board_write_events(task, move |n, at| {
            request.set_resolution(None);
            set_request_defaults(&mut request, n, at);
            vec![NewEvent::opened(request)]
        })
    }

    fn board_write_events(
        &self,
        task: &str,
        make: impl FnOnce(WriteNo, &str) -> Vec<NewEvent>,
    ) -> Result<WriteNo> {
        self.numbered_write(task, |n, at| AgentWrite {
            events: make(n, at),
            metas: ItemMetas::new(),
        })
        .map(|(n, _)| n)
    }

    /// Answers or cancels an open request. The first answer wins: one that is not open (any more) fails.
    pub fn resolve_request(
        &self,
        task: &str,
        id: &str,
        resolution: RequestResolution,
    ) -> Result<()> {
        self.db.tx(|tx| {
            Self::check(tx, task)?;
            // The compare and set: in the transaction, so of two answers the first one wins.
            let found = store::request(tx, task, id)?;
            if found
                .as_ref()
                .is_none_or(|f| f.request.resolution().is_some())
            {
                return Err(Error::RequestNotOpen {
                    task_id: task.to_owned(),
                    request_id: id.to_owned(),
                });
            }
            let at = self.now();
            self.commit(
                tx,
                task,
                AgentWrite {
                    events: vec![NewEvent::RequestResolved {
                        request_id: id.to_owned(),
                        resolution,
                    }],
                    metas: ItemMetas::new(),
                },
                &at,
                None,
            )?;
            Ok(())
        })
    }

    /// An agent's output, as a driver's translator made it: events whose ids are the agent's own.
    pub fn append_from_agent(
        &self,
        task: &str,
        events: Vec<NewEvent>,
        metas: ItemMetas,
    ) -> Result<Vec<SavedEvent>> {
        self.db.tx(|tx| {
            Self::check(tx, task)?;
            let at = self.now();
            self.commit(tx, task, AgentWrite { events, metas }, &at, None)
        })
    }

    /// `append_from_agent` in the caller's transaction (a permission prompt's request rewritten with its row, R4.2).
    pub fn append_in(
        &self,
        tx: &mut Tx<'_>,
        task: &str,
        events: Vec<NewEvent>,
    ) -> Result<Vec<SavedEvent>> {
        Self::check(tx, task)?;
        let at = self.now();
        self.commit(
            tx,
            task,
            AgentWrite {
                events,
                metas: ItemMetas::new(),
            },
            &at,
            None,
        )
    }

    /// `append_from_agent` for a run's line handler, in the line's transaction (a Codex line's items, R6.1).
    pub fn append_from_run(
        &self,
        tx: &mut Tx<'_>,
        task: &str,
        events: Vec<NewEvent>,
        metas: ItemMetas,
    ) -> Result<Vec<SavedEvent>> {
        Self::check(tx, task)?;
        let at = self.now();
        self.commit(tx, task, AgentWrite { events, metas }, &at, None)
    }

    /// An agent's output that needs a write number (`legacy:<n>:<block>` ids for a Claude message's blocks, a turn's
    /// result): `make` is given the next one, taken in the same transaction, and its items and requests get it.
    pub fn write_from_agent(
        &self,
        task: &str,
        make: impl FnOnce(WriteNo) -> AgentWrite,
    ) -> Result<(WriteNo, Vec<SavedEvent>)> {
        self.numbered_write(task, |n, _| make(n))
    }

    /// `write_from_agent` for a run's line handler, in the line's transaction, which has read the run's row (a run goes
    /// with its task, so the task is there): no check and no transaction of its own.
    pub fn write_from_run(
        &self,
        tx: &mut Tx<'_>,
        task: &str,
        make: impl FnOnce(WriteNo) -> AgentWrite,
    ) -> Result<(WriteNo, Vec<SavedEvent>)> {
        self.numbered(tx, task, |n, _| make(n))
    }

    // ---- the reply being written ----

    /// Streamed text for the reply being written. Never stored; the snapshot carries what has streamed so far.
    pub fn preview(&self, task: &str, text: &str) -> Result<()> {
        if text.is_empty() {
            return Ok(());
        }
        let (item_id, offset) = {
            let mut previews = self
                .shared
                .previews
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if !previews.by_task.contains_key(task) {
                previews.started += 1;
            }
            let started = previews.started;
            let boot = &self.boot;
            let current = previews
                .by_task
                .entry(task.to_owned())
                .or_insert_with(|| Preview {
                    item_id: format!("stream:{boot}:{started}"),
                    text: String::new(),
                });
            let offset = utf16_len(&current.text) as i64;
            current.text.push_str(text);
            (current.item_id.clone(), offset)
        };
        let seq = self.db.read(|c| store::seq(c, task))?;
        self.shared.publish(
            task,
            vec![Live::Preview(ThreadPreview {
                r#type: Default::default(),
                thread_id: task.to_owned(),
                seq,
                item_id,
                offset,
                text: text.to_owned(),
            })],
        );
        Ok(())
    }

    /// The reply being written ended (or another starts): the next text streams into a new preview.
    pub fn end_preview(&self, task: &str) {
        self.shared.end_preview(task);
    }

    // ---- reading ----

    /// The thread's own state, which is its task's: none of it is kept with the items.
    fn thread_of(c: &rusqlite::Connection, task: &TaskRow, open_requests: usize) -> Result<Thread> {
        Ok(Thread {
            id: task.id.clone(),
            harness: agent_of(c, task)?,
            status: if !task.running {
                ThreadStatus::Idle
            } else if open_requests > 0 {
                ThreadStatus::Waiting
            } else {
                ThreadStatus::Running
            },
            title: Some(task.title.clone()),
            model: task.model.clone(),
            effort: task.effort.as_ref().and_then(as_wire),
            permission_mode: task
                .permission_mode
                .as_ref()
                .and_then(as_wire)
                .map(to_thread_permission_mode),
            cwd: task.worktree_path.clone(),
            session_id: task.session_id.clone(),
            created_at: task.created_at.clone(),
            updated_at: Some(task.updated_at.clone()),
        })
    }

    /// What a watcher is sent first, read in one transaction, and the seq the live messages go on from.
    fn head(
        &self,
        task: &str,
        limit: i64,
        since: Option<i64>,
    ) -> Result<(Vec<ThreadMessage>, i64)> {
        self.db.tx(|tx| {
            let Some(row) = task_rows::get(tx, task)? else {
                return Err(Error::TaskNotFound(task.to_owned()));
            };
            if let Some(since) = since {
                let seq = store::seq(tx, task)?;
                if since <= seq
                    && let Some(replay) = store::events_after(tx, task, since)?
                {
                    return Ok((replay.into_iter().map(stored_message).collect(), seq));
                }
            }
            let state: ThreadState = store::window(tx, task, Some(limit))?;
            let open = state
                .requests
                .iter()
                .filter(|r| r.resolution().is_none())
                .count();
            let thread = Self::thread_of(tx, &row, open)?;
            let preview = self
                .shared
                .previews
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .by_task
                .get(task)
                .cloned();
            let seq = state.seq;
            let snapshot = ThreadSnapshot {
                r#type: Default::default(),
                thread,
                items: state.items,
                requests: state.requests,
                seq: state.seq,
                start: state.start,
                context: state.context,
                preview,
            };
            Ok((vec![ThreadMessage::ThreadSnapshot(snapshot)], seq))
        })
    }

    /// A snapshot (a window of the last `limit` items, the open requests, `seq` and the reply so far), or with a
    /// `since` the day's log reaches, the events after it; then saved events and previews as they happen. It
    /// subscribes before it reads, and drops what it has already sent. A task with no thread yet is an empty snapshot.
    pub fn watch(&self, task: &str, limit: i64, since: Option<i64>) -> Result<Watch> {
        // Subscribed before the read: what commits after it comes live, and what the read has already is dropped.
        let (tx, live) = mpsc::unbounded_channel();
        let id = self.shared.next_watcher.fetch_add(1, Ordering::Relaxed);
        self.shared
            .hubs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .entry(task.to_owned())
            .or_insert_with(|| Hub { watchers: vec![] })
            .watchers
            .push((id, tx));
        let guard = Subscription {
            shared: self.shared.clone(),
            task: task.to_owned(),
            id,
        };
        let (first, seq) = self.head(task, limit, since)?;
        Ok(Watch {
            first,
            seq,
            live,
            pending: BTreeMap::new(),
            _guard: guard,
        })
    }

    /// The items before index `before` (a window's `start`), at most `limit` of them, with what they need.
    pub fn page(&self, task: &str, before: i64, limit: i64) -> Result<ItemPage> {
        self.db.tx(|tx| {
            Self::check(tx, task)?;
            Ok(store::page(tx, task, before, limit)?)
        })
    }

    /// The thread as stored, read in one transaction: the hook a translator rebuilds its state from.
    pub fn stored(&self, task: &str) -> Result<StoredThread> {
        self.db.tx(|tx| {
            Self::check(tx, task)?;
            Self::stored_in(tx, task)
        })
    }

    /// [`Threads::stored`] in the caller's transaction (a run's line), without the check.
    pub fn stored_in(c: &rusqlite::Connection, task: &str) -> Result<StoredThread> {
        Ok(StoredThread {
            entries: store::entries(c, task)?,
            requests: store::requests(c, task)?,
            seq: store::seq(c, task)?,
        })
    }

    /// Removes every thread's events older than the log's day: the hourly sweep.
    pub fn prune(&self) -> Result<usize> {
        let now = self.now();
        Ok(self.db.tx(|tx| store::prune(tx, &store::keep_from(&now)))?)
    }

    /// Every thread's log pruned to its last day: now, then every hour, for as long as the task runs.
    pub fn spawn_pruner(self: &Arc<Self>) -> tokio::task::JoinHandle<()> {
        let threads = self.clone();
        tokio::spawn(async move {
            let mut every = tokio::time::interval(std::time::Duration::from_secs(3600));
            loop {
                every.tick().await;
                if let Err(e) = threads.prune() {
                    tracing::warn!(module = "threads", "pruning the threads' logs: {e}");
                }
            }
        })
    }

    /// How many watch the thread now: its live hub goes with the last of them.
    pub fn watchers(&self, task: &str) -> usize {
        self.shared
            .hubs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(task)
            .map_or(0, |h| h.watchers.len())
    }
}

/// A request's id when it has none (`legacy:<n>`), and its time.
fn set_request_defaults(request: &mut ThreadRequest, n: WriteNo, at: &str) {
    macro_rules! fill {
        ($r:expr) => {{
            if $r.id.is_empty() {
                $r.id = legacy_id(n);
            }
            if $r.created_at.is_none() {
                $r.created_at = Some(at.to_owned());
            }
        }};
    }
    match request {
        ThreadRequest::Permission(r) => fill!(r),
        ThreadRequest::Question(r) => fill!(r),
        ThreadRequest::Plan(r) => fill!(r),
    }
}

/// The agent a config runs; none for no config, or one that is gone.
fn agent(c: &rusqlite::Connection, id: Option<&str>) -> Result<Option<Agent>> {
    let Some(id) = id else { return Ok(None) };
    Ok(agent_config::get(c, id)?.and_then(|r| as_wire(&r.agent)))
}

/// The agent the task's thread runs (the old `task_is_codex`): its config's, else its project's or profile's first.
fn agent_of(c: &rusqlite::Connection, task: &TaskRow) -> Result<Agent> {
    if let Some(config) = &task.claude_config_id {
        if let Some(own) = agent(c, Some(config))? {
            return Ok(own);
        }
    } else if task.session_id.is_some() {
        // A thread is given a config when it starts, so one with a session and none started in Claude's default.
        return Ok(Agent::Claude);
    }
    let own = match &task.project_id {
        Some(p) => project::get(c, p)?
            .and_then(|p| p.claude_config_ids)
            .unwrap_or_default(),
        None => vec![],
    };
    let ids = if own.is_empty() {
        profile::get(c, &task.profile_id)?
            .map(|p| p.claude_config_ids)
            .unwrap_or_default()
    } else {
        own
    };
    for id in &ids {
        if agent_config::get(c, id)?.is_some() {
            return Ok(agent(c, Some(id))?.unwrap_or(Agent::Claude));
        }
    }
    Ok(Agent::Claude)
}

/// A watcher's place in its thread's hub, given up when it goes: the hub goes with its last watcher.
struct Subscription {
    shared: Arc<Shared>,
    task: String,
    id: u64,
}

impl Drop for Subscription {
    fn drop(&mut self) {
        let mut hubs = self.shared.hubs.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(hub) = hubs.get_mut(&self.task) {
            hub.watchers.retain(|(id, _)| *id != self.id);
            if hub.watchers.is_empty() {
                hubs.remove(&self.task);
            }
        }
    }
}

/// `threads.watch`: what is sent first, then [`Watch::next`] as it happens.
pub struct Watch {
    /// The snapshot, or the events after `since`.
    pub first: Vec<ThreadMessage>,
    /// The seq the live messages go on from.
    seq: i64,
    live: mpsc::UnboundedReceiver<Live>,
    /// Saved events that came before one numbered lower (two writes' publications can cross after their commits):
    /// held until the gap fills, so a watcher gets the thread's events in order, each once.
    pending: BTreeMap<i64, SavedEvent>,
    _guard: Subscription,
}

impl Watch {
    /// The next live message: a saved event after the last one sent, in order, or a preview. None once the service is
    /// gone.
    pub async fn next(&mut self) -> Option<ThreadMessage> {
        loop {
            if let Some(e) = self.pending.remove(&(self.seq + 1)) {
                self.seq += 1;
                return Some(message_of(e));
            }
            match self.live.recv().await? {
                Live::Preview(p) => return Some(ThreadMessage::ThreadPreview(p)),
                Live::Saved(e) => {
                    let seq = e.seq();
                    if seq <= self.seq {
                        continue;
                    }
                    if seq == self.seq + 1 {
                        self.seq = seq;
                        return Some(message_of(e));
                    }
                    self.pending.insert(seq, e);
                }
            }
        }
    }
}

trait Seq {
    fn seq(&self) -> i64;
}

impl Seq for SavedEvent {
    fn seq(&self) -> i64 {
        match self {
            SavedEvent::ItemAdded(e) => e.seq,
            SavedEvent::ItemUpdated(e) => e.seq,
            SavedEvent::RequestOpened(e) => e.seq,
            SavedEvent::RequestResolved(e) => e.seq,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn added(seq: i64) -> SavedEvent {
        let item: Item = serde_json::from_value(serde_json::json!({
            "id": format!("n{seq}"), "type": "notice", "level": "info", "text": "x"
        }))
        .unwrap();
        NewEvent::added(item).saved("t", seq)
    }

    #[tokio::test]
    async fn a_watcher_gets_the_events_in_order_when_two_writes_publish_out_of_order() {
        // Two writes' publications can cross after their commits (their hooks run once the writer is let go): the
        // watcher holds the later one until the earlier comes, and drops what it has already.
        let shared = Arc::new(Shared::default());
        let (tx, live) = mpsc::unbounded_channel();
        let mut watch = Watch {
            first: vec![],
            seq: 1,
            live,
            pending: BTreeMap::new(),
            _guard: Subscription {
                shared,
                task: "t".into(),
                id: 0,
            },
        };
        for seq in [3, 1, 2, 4] {
            tx.send(Live::Saved(added(seq))).unwrap();
        }
        drop(tx);
        let mut seqs = vec![];
        while let Some(ThreadMessage::ThreadEvent(e)) = watch.next().await {
            seqs.push(e.seq());
        }
        assert_eq!(seqs, [2, 3, 4]);
    }
}
