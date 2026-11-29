//! `threads.*` (apps/server/src/rpc/threads.ts): `threads.watch`, a task's thread as a stream (a snapshot, or the events
//! after `since`, then what happens), and `threads.page`, the items before a window's start; over
//! `huntaway_threads::threads::Threads`; and `threads.answerQuestion`, a board question's card answered, over
//! `huntaway_runs::permissions::questions::Questions`. The rest of the group (the connection cards, suggestions) comes
//! with the areas behind them.

use std::sync::Arc;

use huntaway_platform::db::{Db, Tx};
use huntaway_platform::events::Events;
use huntaway_protocol::errors::RpcError;
use huntaway_protocol::rpc::threads::{PagePayload, WatchPayload};
use huntaway_protocol::session::Scope;
use huntaway_threads::TaskChanged;
use huntaway_threads::threads::{Error, Threads};
use serde_json::Value;
use tokio::sync::mpsc;

use super::{Registry, Reply, Server, die, fail, success};
use crate::board::Board;

pub fn register(r: &mut Registry) {
    r.unary(
        "threads.watch",
        Some(Scope::Read),
        |call, p: WatchPayload| async move { watch(&call.server, p) },
    );
    // A board question's card answered (R4.2, `Questions.answer`): sent to the agent as the user's message.
    r.method::<huntaway_protocol::rpc::threads::AnswerQuestion, _, _>(|call, p| async move {
        let given = huntaway_runs::permissions::questions::Answer {
            choices: p.choices.unwrap_or_default(),
            text: p.text.flatten(),
        };
        let answered = call
            .server
            .questions
            .answer(&p.task_id, &p.request_id, &given)
            .await;
        super::answer(answered.map_err(|e| super::pens::board_fail(e.rpc())))
    });
    r.unary(
        "threads.page",
        Some(Scope::Read),
        |call, p: PagePayload| async move {
            match call.server.threads.page(&p.task_id, p.before, p.limit) {
                Ok(page) => success(page),
                Err(e) => refused(e),
            }
        },
    );
}

/// The server's threads, publishing a task its thread changed (its todo list) as the board's `task` event.
pub fn service(db: Arc<Db>, events: Arc<Events>) -> Arc<Threads> {
    let boot = events.boot.clone();
    let tasks = task_events(db.clone(), events);
    Arc::new(Threads::new(db, boot, tasks))
}

/// What publishes a task whose row a thread's write (or a run's line) changed.
pub fn task_events(db: Arc<Db>, events: Arc<Events>) -> Arc<dyn TaskChanged> {
    Arc::new(TaskEvents {
        board: Arc::new(Board::new(db, None)),
        events,
    })
}

/// A thread's error as the RPC answers it: a task that isn't there is `NotFound("task", id)`.
fn refused(e: Error) -> Reply {
    match e {
        Error::TaskNotFound(id) => fail(RpcError::not_found("task", id)),
        other => die(other.to_string()),
    }
}

fn watch(server: &Arc<Server>, p: WatchPayload) -> Reply {
    let mut watch = match server.threads.watch(&p.task_id, p.limit, p.since) {
        Ok(w) => w,
        Err(e) => return refused(e),
    };
    let first: Result<Vec<Value>, _> = watch.first.drain(..).map(serde_json::to_value).collect();
    let first = match first {
        Ok(f) => f,
        Err(e) => {
            return die(format!(
                "Failed to encode response for RPC \"threads.watch\": {e}"
            ));
        }
    };
    let (tx, rx) = mpsc::channel(1);
    tokio::spawn(async move {
        if !first.is_empty() && tx.send(first).await.is_err() {
            return;
        }
        loop {
            tokio::select! {
                message = watch.next() => {
                    let Some(message) = message else { return };
                    let value = serde_json::to_value(&message).expect("a thread message always encodes");
                    if tx.send(vec![value]).await.is_err() {
                        return;
                    }
                }
                _ = tx.closed() => return,
            }
        }
    });
    Reply::Stream(rx)
}

/// A task's row the threads wrote (its todo list), published as `{type: "task", task}` once the write commits.
struct TaskEvents {
    board: Arc<Board>,
    events: Arc<Events>,
}

impl TaskChanged for TaskEvents {
    fn changed(&self, tx: &mut Tx<'_>, task: &str) -> rusqlite::Result<()> {
        let (board, events, task) = (self.board.clone(), self.events.clone(), task.to_owned());
        // Read once it has committed: the board's reads are on connections of their own.
        tx.after_commit(move || match board.tasks_get(&task) {
            Ok(wire) => match serde_json::to_value(wire) {
                Ok(value) => events.emit("task", [("task".to_owned(), value)]),
                Err(e) => tracing::warn!(module = "threads", "task {task} doesn't encode: {e}"),
            },
            Err(e) => tracing::warn!(
                module = "threads",
                "reading task {task} to publish it: {e:?}"
            ),
        });
        Ok(())
    }
}
