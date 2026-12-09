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
pub fn service(db: Arc<Db>, events: &Events) -> Arc<Threads> {
    let boot = events.boot.clone();
    Arc::new(Threads::new(db, boot, task_events()))
}

/// What publishes a task whose row a thread's write (or a run's line) changed.
pub fn task_events() -> Arc<dyn TaskChanged> {
    Arc::new(TaskEvents)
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

/// A task's row the threads wrote (its todo list), published as `{type: "task", task}` with the write's transaction.
struct TaskEvents;

impl TaskChanged for TaskEvents {
    fn changed(&self, tx: &mut Tx<'_>, task: &str) -> rusqlite::Result<()> {
        huntaway_runs::input::publish_in(tx, task)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Barrier};

    use huntaway_git::board::{Board as _, TaskColumns};
    use huntaway_platform::changes::Actor;
    use huntaway_platform::db::Db;
    use huntaway_platform::events::Events;
    use huntaway_store::rows::task;

    use super::{service, task_events};
    use crate::git_area::ServerBoard;

    const AT: &str = "2026-01-01T00:00:00.000Z";

    fn write_branch(db: &Db, branch: &str, after: impl Fn(&mut huntaway_platform::db::Tx<'_>)) {
        db.tx(|tx| -> huntaway_store::Result<()> {
            let mut row = task::get(tx, "t")?.unwrap();
            row.branch = Some(branch.to_owned());
            task::update(tx, &row)?;
            after(tx);
            Ok(())
        })
        .unwrap();
    }

    /// Two writers of one task at once, each publishing it in one of the ways the host does: the last event a board gets
    /// is always the row as it stands.
    #[test]
    fn two_writers_task_events_go_out_in_the_order_of_their_writes() {
        let dir = tempfile::tempdir().unwrap();
        let events = Arc::new(Events::new());
        let data = huntaway_store::datadir::DataDir::open(dir.path()).unwrap();
        let (db, _) = Db::open(&data, events.clone(), true, &mut |_| {}).unwrap();
        let db = Arc::new(db);
        db.tx(|tx| {
            tx.execute_batch(&format!(
                "INSERT INTO profiles (id, name, created_at) VALUES ('p', 'P', '{AT}');
                 INSERT INTO tasks (id, profile_id, title, last_activity_at, created_at, updated_at)
                 VALUES ('t', 'p', 'T', '{AT}', '{AT}', '{AT}');"
            ))
        })
        .unwrap();
        let areas = Arc::new(huntaway_board::Areas::new(
            db.clone(),
            data.clone(),
            dir.path().to_path_buf(),
            true,
        ));
        let board = ServerBoard::new(areas, service(db.clone(), &events));
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let changed = task_events();
        type Write<'a> = &'a (dyn Fn(&str) + Sync);
        let ways: [(&str, Write); 3] = [
            ("a thread's write", &|branch| {
                write_branch(&db, branch, |tx| changed.changed(tx, "t").unwrap())
            }),
            ("the git area's columns", &|branch| {
                let columns = TaskColumns {
                    branch: Some(Some(branch.to_owned())),
                    ..Default::default()
                };
                runtime
                    .block_on(board.change("t", columns, Actor::Board))
                    .unwrap();
            }),
            ("a message written to a run", &|branch| {
                write_branch(&db, branch, |_| {});
                huntaway_runs::input::publish(&db, "t");
            }),
        ];
        for (name, write) in ways {
            for round in 0..1000 {
                let mut watch = events.watch(None);
                let start = Barrier::new(2);
                std::thread::scope(|s| {
                    for who in ["a", "b"] {
                        let start = &start;
                        s.spawn(move || {
                            start.wait();
                            write(&format!("{who}{round}"));
                        });
                    }
                });
                let row = db.read(|c| task::get(c, "t")).unwrap().unwrap();
                let mut last = None;
                while let Ok(e) = watch.live.try_recv() {
                    last = Some(e.0["task"]["branch"].as_str().unwrap().to_owned());
                }
                assert_eq!(last, row.branch, "{name}, round {round}");
            }
        }
    }
}
