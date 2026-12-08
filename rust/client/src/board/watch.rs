//! One host's board as a subscription (packages/client/src/board/watch.ts, `watchBoard`): `board.watch` folded with
//! [`apply_board_event`], kept in an [`Observable`].
//!
//! A subscription that drops waits for the connection and subscribes again with the last `{ boot, seq }`, so the host
//! replays what it missed or sends a fresh snapshot; after `resync` it subscribes without `since`. While it is offline
//! the board stays as it was. The session's state follows: live on `hello` (after `host.info`), offline when the stream
//! drops, unauthorized (and stopped) when the host turns the token down, needs an update (and stopped) when it speaks
//! another protocol. A subscription that ends before anything after `hello` waits 1 s before the next, twice as long
//! each time up to 30 s (HE-104).

use std::sync::Arc;
use std::time::Duration;

use futures::StreamExt;
use huntaway_protocol::domain::Task;
use huntaway_protocol::host::{HostInfo, PROTOCOL};
use serde_json::{Value, json};

use super::host::{HostBoard, apply_board_event};
use crate::observable::Observable;
use crate::session::{Session, SessionState};
use crate::wire::CallError;

pub const FIRST_BACKOFF: Duration = Duration::from_secs(1);
pub const MOST_BACKOFF: Duration = Duration::from_secs(30);

/// Called for a task event that arrives live (never for what a snapshot or a replay brings), with the task as it was
/// and as the event left it: for notifications (`onLiveTaskChange`).
pub type LiveTaskChange = std::rc::Rc<dyn Fn(Option<&Arc<Task>>, &Arc<Task>)>;

/// Why a subscription ended.
enum Ending {
    Done,
    Unauthorized,
    NeedsUpdate(i64),
    Error(String),
}

fn ending(e: CallError) -> Ending {
    if e.is_tagged("Unauthorized") {
        Ending::Unauthorized
    } else {
        Ending::Error(e.to_string())
    }
}

/// Watches `host`'s board on `session` into `out` (`None` until its first snapshot; what it had, to continue from),
/// until dropped.
pub async fn watch_board(
    session: Session,
    host: String,
    out: Observable<Option<HostBoard>>,
    on_live: Option<LiveTaskChange>,
) {
    let rt = session.runtime().clone();
    let mut board = out.get().unwrap_or_else(|| HostBoard::empty(&host));
    let mut loaded = out.with(Option::is_some);
    let mut fresh = false;
    let mut backoff = FIRST_BACKOFF;
    loop {
        // Whether the subscription got going: anything came after `hello`, or `hello` answered a resume with nothing
        // owed (same boot and seq: no snapshot or replay follows).
        let mut going = false;
        let resume = (loaded && !fresh).then(|| (board.boot.clone(), board.seq));
        let payload = match &resume {
            Some((boot, seq)) => json!({"since": {"boot": boot, "seq": seq}}),
            None => json!({}),
        };
        fresh = false;
        // The number `hello` continues from: events after it are live, those up to it a replay.
        let mut live_from = i64::MAX;
        let mut stream = session.stream("board.watch", payload);
        let end = loop {
            let message = match stream.next().await {
                None => break Ending::Done,
                Some(Err(e)) => break ending(e),
                Some(Ok(m)) => m,
            };
            let kind = message.get("type").and_then(Value::as_str).unwrap_or("");
            let seq = message.get("seq").and_then(Value::as_i64).unwrap_or(0);
            if kind != "hello"
                || resume.as_ref().is_some_and(|(boot, s)| {
                    message.get("boot").and_then(Value::as_str) == Some(boot) && seq == *s
                })
            {
                going = true;
            }
            if kind == "hello" {
                live_from = seq;
                // What the host says of itself, on every connection: its name and capabilities may have changed.
                match session.call_connecting("host.info", Value::Null).await {
                    Err(e) => break ending(e),
                    Ok(info) => match serde_json::from_value::<HostInfo>(info) {
                        Err(e) => break Ending::Error(format!("host.info: {e}")),
                        Ok(info) if info.protocol != PROTOCOL => {
                            break Ending::NeedsUpdate(info.protocol);
                        }
                        Ok(info) => session.view().set(crate::session::SessionView {
                            state: SessionState::Live,
                            info: Some(info),
                        }),
                    },
                }
            }
            if kind == "resync" {
                fresh = true;
            }
            if kind == "snapshot" {
                loaded = true;
            }
            match apply_board_event(&board, &message) {
                Err(e) => break Ending::Error(e),
                Ok(None) => {
                    if kind == "snapshot" {
                        out.set(Some(board.clone()));
                    }
                }
                Ok(Some(next)) => {
                    let prev = std::mem::replace(&mut board, next);
                    if loaded {
                        out.set(Some(board.clone()));
                    }
                    if kind == "task"
                        && loaded
                        && seq > live_from
                        && let Some(hook) = &on_live
                        && let Some(id) = message.pointer("/task/id").and_then(Value::as_str)
                        && let Some(now) = board.tasks.get(id)
                    {
                        let was = prev.tasks.get(id);
                        if !was.is_some_and(|w| Arc::ptr_eq(w, now)) {
                            hook(was, now);
                        }
                    }
                }
            }
        };
        drop(stream);
        match end {
            Ending::Done => {}
            Ending::Unauthorized => return session.set_state(SessionState::Unauthorized),
            Ending::NeedsUpdate(protocol) => {
                return session.set_state(SessionState::NeedsUpdate { protocol });
            }
            Ending::Error(e) => session.set_offline(e),
        }
        // Subscribe again once connected; not at once when this one never got going, and each time longer, so a host
        // that keeps ending the stream (or a snapshot this end can't read) is not asked for its board in a loop.
        session.wait_connected().await;
        if going {
            backoff = FIRST_BACKOFF;
        } else {
            rt.sleep(backoff).await;
            backoff = (backoff * 2).min(MOST_BACKOFF);
        }
    }
}

#[cfg(test)]
mod tests {
    // The cases of packages/client/test/watch.test.ts (HE-104).
    use super::*;
    use crate::runtime::{TaskGuard, spawn};
    use crate::session::{Endpoint, SessionOptions};
    use crate::testing::{FakeHost, TestRuntime};
    use std::rc::Rc;

    fn start(
        rt: &Rc<TestRuntime>,
        a: &FakeHost,
    ) -> (Session, Observable<Option<HostBoard>>, TaskGuard) {
        let session = Session::new(
            rt.clone(),
            Rc::new(a.clone()),
            Endpoint::Url("ws://host-a/api/rpc".into()),
            SessionOptions::new(Some("t".into())),
        );
        let out = Observable::new(None);
        let guard = spawn(
            &**rt,
            watch_board(session.clone(), a.id.clone(), out.clone(), None),
        );
        rt.run();
        (session, out, guard)
    }

    #[test]
    fn subscribes_again_later_and_later_while_the_snapshot_cant_be_read() {
        let rt = TestRuntime::new();
        let a = FakeHost::new(&rt, "host-a");
        a.set_unreadable(true);
        let (_s, out, _g) = start(&rt, &a);
        assert_eq!(a.subscriptions().len(), 1);
        for wait in [1000, 2000, 4000, 8000, 16000, 30000, 30000] {
            let before = a.subscriptions().len();
            rt.advance(wait - 500);
            assert_eq!(a.subscriptions().len(), before, "not before {wait} ms");
            rt.advance(500);
            assert_eq!(a.subscriptions().len(), before + 1, "after {wait} ms");
        }
        assert!(out.with(Option::is_none));
        // Readable again: the next one loads it, and a drop after that subscribes again at once.
        a.set_unreadable(false);
        rt.advance(30000);
        assert_eq!(a.subscriptions().len(), 9);
        assert!(out.with(Option::is_some));
        a.drop_connection();
        rt.run();
        a.reconnect();
        // The connection comes back after the session's own reconnect delay (0.5 s), and it subscribes at once.
        rt.advance(500);
        assert_eq!(a.subscriptions().len(), 10);
    }

    #[test]
    fn a_quiet_boards_resume_subscribes_again_at_once_each_time_it_drops() {
        let rt = TestRuntime::new();
        let a = FakeHost::new(&rt, "host-a");
        let (_s, _out, _g) = start(&rt, &a);
        assert_eq!(a.subscriptions().len(), 1);
        for n in 2..=8 {
            a.drop_connection();
            rt.run();
            a.reconnect();
            rt.advance(500);
            assert_eq!(a.subscriptions().len(), n);
            assert_eq!(
                a.subscriptions().last().cloned().flatten(),
                Some(("boot-1".to_owned(), a.snapshot_seq()))
            );
        }
    }
}
