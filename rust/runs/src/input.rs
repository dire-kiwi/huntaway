//! What the server writes to a live run's input, and when it closes it (apps/server/src/runs/RunInput.ts;
//! docs/plan/07-agents.md, Following; inventory 01, section 9, "Turns, steering, closing the input" and "Stop"). A
//! message sent while the agent works is a steer: kept as a row (`task_steers`) and written to the input at once (or
//! once the run starts), and it goes in the thread only when the agent echoes it. Every run but a compaction takes
//! input, so its agent never exits by itself: **the server closes the input, or the run never ends**. It does so when a
//! turn ends with nothing waiting; with messages waiting, it gives them [`STEER_GRACE`] to start the next turn. A stop
//! interrupts the turn and gives it [`STOP_GRACE`] to end before the process is stopped.
//!
//! The timers are tokio tasks, one of each kind per run (arming one again replaces it), each checking the run's row
//! when it fires, so they can be armed again from the row after a restart ([`RunInput::rearm`]). Time is
//! `tokio::time`, so a test's paused clock moves them.
//!
//! Background work (R3.7) is read and kept through [`Background`] (`BackgroundWork`): an agent with background tasks
//! going doesn't exit until they end, so its input stays open between turns (HA-187), a turn's end with only dev
//! servers left ends the run and leaves them running (HA-409, [`DETACH_AFTER`]), the tasks that end between turns get
//! [`BACKGROUND_GRACE`] (during one, [`FOLLOW_UP_GRACE`]) for the turn Claude Code takes on their outcome, and the
//! banner's Stop asks Claude Code to stop its shells (`stop_task`, [`BACKGROUND_STOP_GRACE`]).

use std::collections::HashMap;
use std::future::Future;
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use huntaway_agents::claude::launch::{interrupt_line, user_input};
use huntaway_agents::prompts::Prompts;
use huntaway_platform::changes::{Change, Changes, RunExitStatus};
use huntaway_platform::db::{Db, Tx};
use huntaway_store::rows::run as run_rows;
use huntaway_store::rows::task::{self as task_rows, MessageSource, from_agent};
use huntaway_threads::threads::{Threads, UserMessageMeta};
use tokio::sync::watch;
use tokio::task::AbortHandle;

use crate::background;
use crate::dev_servers;
use crate::dir::RunDir;
use crate::hooks::Background;
use crate::queue::plain_ahead;
use crate::shim::Shim;
use crate::{Run, RunColumns, RunKind, StopState};
use huntaway_store::datadir::run::{BackgroundEnded, BackgroundTask};

/// How long a stopped agent has to end its turn before its process is stopped.
pub const STOP_GRACE: Duration = Duration::from_secs(10);
/// How long an agent that ended its turn with messages still waiting has to start the next turn with them.
pub const STEER_GRACE: Duration = Duration::from_secs(30);
/// How long an agent that asks on its output has, between turns after a restart, to start the turn Claude Code takes
/// on its background tasks' outcome, while it says nothing: armed again while its output grows.
pub const BACKGROUND_GRACE: Duration = Duration::from_secs(120);
/// The same for background tasks that ended during a turn whose outcome Claude Code didn't give the agent in it.
pub const FOLLOW_UP_GRACE: Duration = Duration::from_secs(15);
/// How long Claude Code has to stop a background shell (`stop_task`) before the run is stopped instead.
pub const BACKGROUND_STOP_GRACE: Duration = Duration::from_secs(10);
/// How long after a turn ends with only dev servers left the board first looks whether they listen.
pub const DETACH_AFTER: Duration = Duration::from_millis(1500);
/// How often it looks again while one doesn't listen yet…
pub const DETACH_RETRY: Duration = Duration::from_secs(5);
/// …until this long after the turn's end, when it leaves the run be.
pub const DETACH_FOR: Duration = Duration::from_secs(120);
/// The request id prefix of a `stop_task` the board sends.
pub const BACKGROUND_STOP: &str = "bgstop-";

/// Messages written to runs' input (`write_steers`), and a turn's end closing one with no message waiting
/// (`turn_ended`): one at a time.
static WRITING: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// The kinds of timer a run has (`settled`'s names).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Timer {
    Stop,
    Steer,
    Grace,
    Shells,
    Detach,
}

/// One kind of timer per run: arming again replaces it.
#[derive(Default)]
struct Timers {
    next: u64,
    by: HashMap<(String, Timer), (u64, AbortHandle, watch::Receiver<bool>)>,
}

/// Publishes the task (`{type: "task", task}`) as the transaction leaves it, once it commits. Every task event is read
/// and emitted in a transaction, so that they go out in the order of what they say: read outside one, an older row could
/// be published after a newer one's event, and stay on the board.
pub fn publish_in(tx: &mut Tx<'_>, task: &str) -> rusqlite::Result<()> {
    match huntaway_board::tasks::repo::get(tx, task) {
        Ok(Some(t)) => match serde_json::to_value(&t) {
            Ok(v) => tx.emit("task", [("task".to_owned(), v)]),
            Err(e) => tracing::error!(module = "tasks", "task={task} encoding its event: {e}"),
        },
        Ok(None) => {}
        Err(e) => {
            tracing::error!(
                module = "tasks",
                "task={task} reading it for its event: {e:?}"
            )
        }
    }
    Ok(())
}

/// Publishes the task now, in a transaction of its own: not from inside one.
pub fn publish(db: &Db, task: &str) {
    if let Err(e) = db.tx(|tx| publish_in(tx, task)) {
        tracing::error!(module = "tasks", "task={task} publishing it: {e}");
    }
}

pub struct RunInput {
    db: Arc<Db>,
    dir: Arc<RunDir>,
    shim: Arc<Shim>,
    threads: Arc<Threads>,
    prompts: Arc<Prompts>,
    background: Arc<dyn Background>,
    changes: Arc<Changes<Change>>,
    timers: Mutex<Timers>,
    me: Weak<RunInput>,
}

impl RunInput {
    pub fn new(
        db: Arc<Db>,
        dir: Arc<RunDir>,
        shim: Arc<Shim>,
        threads: Arc<Threads>,
        prompts: Arc<Prompts>,
        background: Arc<dyn Background>,
        changes: Arc<Changes<Change>>,
    ) -> Arc<RunInput> {
        Arc::new_cyclic(|me| RunInput {
            db,
            dir,
            shim,
            threads,
            prompts,
            background,
            changes,
            timers: Mutex::default(),
            me: me.clone(),
        })
    }

    fn this(&self) -> Arc<RunInput> {
        self.me.upgrade().expect("RunInput is held by an Arc")
    }

    /// Runs `work` as the run's timer of `kind`, replacing one armed before (`FiberMap.run`).
    fn arm(&self, run: &str, kind: Timer, work: impl Future<Output = ()> + Send + 'static) {
        let (tx, rx) = watch::channel(false);
        let mut timers = self.timers.lock().unwrap_or_else(|e| e.into_inner());
        timers.next += 1;
        let generation = timers.next;
        let me = self.me.clone();
        let key = (run.to_owned(), kind);
        let gone = key.clone();
        let task = tokio::spawn(async move {
            work.await;
            let _ = tx.send(true);
            if let Some(me) = me.upgrade() {
                let mut timers = me.timers.lock().unwrap_or_else(|e| e.into_inner());
                if timers
                    .by
                    .get(&gone)
                    .is_some_and(|(g, _, _)| *g == generation)
                {
                    timers.by.remove(&gone);
                }
            }
        });
        if let Some((_, old, _)) = timers.by.insert(key, (generation, task.abort_handle(), rx)) {
            old.abort();
        }
    }

    /// Waits until the run's timer of `kind` has done what it does (tests, after moving the clock past it).
    pub async fn settled(&self, run: &str, kind: Timer) {
        let rx = self
            .timers
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .by
            .get(&(run.to_owned(), kind))
            .map(|(_, _, rx)| rx.clone());
        if let Some(mut rx) = rx {
            // An aborted timer drops its sender: that ends the wait too.
            let _ = rx.wait_for(|done| *done).await;
        }
    }

    /// Whether the run has a timer of `kind` armed.
    pub fn armed(&self, run: &str, kind: Timer) -> bool {
        self.timers
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .by
            .contains_key(&(run.to_owned(), kind))
    }

    fn row(&self, run: &str) -> Option<Run> {
        self.db.read(|c| run_rows::get(c, run)).ok().flatten()
    }

    fn steers(&self, task: &str, run: Option<&str>) -> Vec<task_rows::SteerRow> {
        self.db
            .read(|c| task_rows::steers_of(c, task, run))
            .unwrap_or_default()
    }

    pub fn close_input(&self, run: &str) {
        if let Err(e) = self.dir.folder(run).close_input() {
            tracing::error!(module = "runs", "run={run} closing the agent's input: {e}");
        }
    }

    /// End the run now: its input closed and its process stopped (SIGTERM, then SIGKILL). False when there was no
    /// process to signal.
    pub fn close_and_kill(&self, run: &str) -> bool {
        // What it has going stops with it, which the agent never hears of: its next prompt says so.
        self.background.keep_killed(run);
        self.close_input(run);
        self.shim.kill(run)
    }

    /// Whether the agent asks for permission (and calls the board's tools) on its output, so needs its input.
    fn asks_on_output(&self, run: &Run) -> bool {
        run.kind != RunKind::Compact && self.dir.folder(&run.id).accepts_input()
    }

    fn stopping(&self, run: &str) -> bool {
        self.row(run).is_some_and(|r| r.stop != StopState::None)
    }

    /// Write the task's steers not written yet to their runs' input, in the order sent; the first that can't be
    /// written stops the rest, to keep the order. The task is published if any was. Whether any was.
    pub fn write_steers(&self, task: &str) -> bool {
        // One writer at a time: a send and a run's start each write what isn't written yet, and two at once both read
        // a steer as unwritten and wrote it twice (the agent took the message in twice, `runs.test.ts` under
        // HUNTAWAY_IMPL=rust, now and then).
        let _one = WRITING.lock().unwrap_or_else(|e| e.into_inner());
        let mut wrote = false;
        for steer in self.steers(task, None) {
            if steer.written {
                continue;
            }
            // `/plan` says how; and what the keys in it name.
            let text = self
                .prompts
                .steer(task, &steer.text)
                .unwrap_or_else(|_| steer.text.clone());
            let sent = match self
                .dir
                .folder(&steer.run_id)
                .append_input(&user_input(&steer.id, &text))
            {
                Ok(sent) => sent,
                Err(e) => {
                    tracing::warn!(
                        module = "runs",
                        "run={} writing a message to the agent: {e}",
                        steer.run_id
                    );
                    false
                }
            };
            // Keep the order: the rest wait with it.
            if !sent {
                break;
            }
            if let Err(e) = self.db.tx(|tx| task_rows::steer_written(tx, &steer.id)) {
                tracing::error!(module = "runs", "task={task} marking a steer written: {e}");
            }
            wrote = true;
        }
        if wrote {
            publish(&self.db, task);
        }
        wrote
    }

    /// The agent took in (echoed) message `id`: if it is one of the task's steers, it goes, the user message is added
    /// to the thread, and the run is in a turn again; the user's message (not another agent's) answers the question
    /// the agent asked and undoes its `finish_work`. In the caller's transaction. Whether it was a steer.
    pub fn steered(&self, tx: &mut Tx<'_>, run: &Run, id: &str) -> Result<bool, String> {
        let Some(steer) = task_rows::take_steer(tx, &run.task_id, id).map_err(|e| e.to_string())?
        else {
            // Anything else is the prompt, or a message replayed after a restart.
            return Ok(false);
        };
        let row = run_rows::get(tx, &run.id).map_err(|e| e.to_string())?;
        let new_turn = row.as_ref().is_some_and(|r| r.between_turns);
        let stop = row
            .as_ref()
            .is_some_and(|r| r.stop == StopState::Interrupted)
            .then_some(StopState::None);
        let by_agent = from_agent(steer.source, &steer.text);
        let write_no = self
            .threads
            .user_message_in(
                tx,
                &run.task_id,
                &steer.text,
                &UserMessageMeta {
                    steered: true,
                    from_agent: by_agent,
                    routine: steer.source == MessageSource::Routine,
                    ..UserMessageMeta::default()
                },
            )
            .map_err(|e| e.to_string())?;
        run_rows::update(
            tx,
            &run.id,
            &RunColumns {
                between_turns: Some(false),
                stop,
                attention: (!by_agent).then_some(None),
                finished: (!by_agent).then_some(false),
                write_no: new_turn.then_some(Some(write_no)),
                hops: Some(steer.hops),
                ..RunColumns::default()
            },
        )
        .map_err(|e| e.to_string())?;
        if let Some(a) = &steer.automation_run_id {
            run_rows::charge_automation_runs(tx, &run.id, std::slice::from_ref(a))
                .map_err(|e| e.to_string())?;
        }
        publish_in(tx, &run.task_id).map_err(|e| e.to_string())?;
        Ok(true)
    }

    /// HE-113: how many of `queued` wait for `run`'s turn to end, when they go to it as its next turn.
    pub fn queued_for_turn_end<S: AsRef<str>>(&self, run: &Run, queued: &[S]) -> usize {
        if !run.is_live()
            || run.kind == RunKind::Compact
            || queued.is_empty()
            || !self.dir.folder(&run.id).accepts_input()
        {
            return 0;
        }
        plain_ahead(queued)
    }

    /// HE-113: what was queued while the agent worked goes to it now that its turn is over, as steers of its run, in
    /// order: the messages ahead of the first `/compact` or `/plan` (which stays queued with what follows it); blank
    /// ones are dropped. Not into a run that is stopped or failed its turn. Whether any went.
    fn steer_queued(&self, run: &Run) -> bool {
        let at = huntaway_board::now();
        let moved = self.db.tx(|tx| -> Result<bool, huntaway_store::Error> {
            let Some(row) = run_rows::get(tx, &run.id)? else {
                return Ok(false);
            };
            // A turn that failed (out of usage, say) leaves it for the run's end.
            if row.stop != StopState::None || row.result_error.is_some() {
                return Ok(false);
            }
            let queued = task_rows::queued(tx, &run.task_id)?;
            let texts: Vec<&str> = queued.iter().map(|q| q.text.as_str()).collect();
            let n = self.queued_for_turn_end(&row, &texts);
            let messages: Vec<&task_rows::QueueRow> = queued[..n]
                .iter()
                .filter(|q| !huntaway_prompts::js::trim(&q.text).is_empty())
                .collect();
            if messages.is_empty() {
                return Ok(false);
            }
            let all = task_rows::take_queued(tx, &run.task_id)?;
            for q in messages {
                task_rows::add_steer(
                    tx,
                    &run.task_id,
                    &huntaway_board::new_id(),
                    &run.id,
                    &q.text,
                    q.source,
                    q.automation_run_id.as_deref(),
                    q.hops,
                    &at,
                )?;
            }
            for q in &all[n..] {
                task_rows::enqueue_row(tx, &run.task_id, q, &at)?;
            }
            Ok(true)
        });
        match moved {
            Ok(true) => {
                // Shown as sent once written; as waiting to be, if it couldn't be.
                if !self.write_steers(&run.task_id) {
                    publish(&self.db, &run.task_id);
                }
                true
            }
            Ok(false) => false,
            Err(e) => {
                tracing::error!(
                    module = "runs",
                    "run={} sending what was queued: {e}",
                    run.id
                );
                false
            }
        }
    }

    /// Close the input unless the messages `waiting` start the agent's next turn within `STEER_GRACE`.
    fn close_unless_taken_in(&self, run: &Run, waiting: Vec<String>) {
        let me = self.this();
        let run = run.clone();
        self.arm(&run.id.clone(), Timer::Steer, async move {
            tokio::time::sleep(STEER_GRACE).await;
            let left = me.steers(&run.task_id, Some(&run.id));
            if left.iter().any(|s| waiting.contains(&s.id)) {
                tracing::warn!(
                    module = "runs",
                    "run={} the agent didn't take in the messages sent to it; ending its run",
                    run.id
                );
                me.close_input(&run.id);
            }
        });
    }

    /// The agent ended a turn (after its end is recorded, or failed to be). Unless messages are waiting, which start
    /// its next turn, its input is closed so that it exits and the run ends; with messages waiting, they get
    /// `STEER_GRACE`.
    pub fn turn_ended(&self, run: &Run) {
        self.steer_queued(run);
        let waiting = self.steers(&run.task_id, Some(&run.id));
        if !waiting.is_empty() {
            self.close_unless_taken_in(run, waiting.into_iter().map(|s| s.id).collect());
            return;
        }
        // An agent with background tasks going doesn't exit until they end: its input stays open, so what's sent to it
        // meanwhile starts a turn at once (HA-187). A stopped turn's run is ended instead: the stop was for all of it.
        if !self.background.tasks(&run.id).is_empty() {
            self.background.set_ended(&run.id, None);
            if self.stopping(&run.id) {
                self.close_and_kill(&run.id);
            } else {
                // Only dev servers it doesn't wait on: the run ends, and leaves them running (HA-409).
                self.detach_later(run);
            }
            return;
        }
        // Background tasks ended during the turn: Claude Code takes another on those it didn't give the agent the
        // outcome of, which may ask for permission on its input.
        if let Some(ended) = self.background.ended(&run.id) {
            self.background.set_ended(&run.id, None);
            if !background::not_taken_in(&ended).is_empty()
                && self.asks_on_output(run)
                && !self.stopping(&run.id)
            {
                self.close_unless_turn_starts(run, FOLLOW_UP_GRACE);
                return;
            }
        }
        // A message sent as the turn ended, since the look above, is either seen here (its row is added before it is
        // written), and gets its grace, or finds the input closed and is queued again at the run's end. Written between
        // the look and the close, the agent would take it in and start a turn with no input to answer its tool calls on
        // (as the TS server's RunInput.turnEnded).
        let sent = {
            let _one = WRITING.lock().unwrap_or_else(|e| e.into_inner());
            let now = self.steers(&run.task_id, Some(&run.id));
            if now.is_empty() {
                self.close_input(&run.id);
            }
            now
        };
        if !sent.is_empty() {
            self.close_unless_taken_in(run, sent.into_iter().map(|s| s.id).collect());
        }
    }

    /// Whether the run is between turns with only dev servers left that it doesn't wait on, and nothing sent to it.
    fn only_servers(&self, id: &str) -> Option<Run> {
        let row = self.row(id)?;
        if !row.is_live()
            || !row.between_turns
            || row.stop != StopState::None
            || row.kind == RunKind::Compact
        {
            return None;
        }
        // A message sent meanwhile starts its next turn, whose end looks again.
        if !self.steers(&row.task_id, Some(id)).is_empty() {
            return None;
        }
        background::detachable(&self.background.tasks(id), &self.background.waited(id))
            .then_some(row)
    }

    /// The agent's turn ended with only shells left that look like dev servers it doesn't wait on, of a task that goes
    /// to review, on a host that finds them again (Linux): once `DETACH_AFTER` has passed and each of them listens on a
    /// port (looked at again every `DETACH_RETRY`, up to `DETACH_FOR` after), its agent is killed outright, leaving
    /// them running, and its run ends as a turn's end without them would (HA-409).
    fn detach_later(&self, run: &Run) {
        if !dev_servers::SUPPORTED || run.kind == RunKind::Compact {
            return;
        }
        let Ok(Some(task)) = self
            .db
            .read(|c| huntaway_board::tasks::repo::get(c, &run.task_id))
        else {
            return;
        };
        if task.kind != huntaway_protocol::contracts::TaskKind::Task
            || crate::finish::lasting_of(&task).is_some()
        {
            return;
        }
        // `onlyIfMissing`: one armed already goes on.
        if self.only_servers(&run.id).is_none() || self.armed(&run.id, Timer::Detach) {
            return;
        }
        let me = self.this();
        let id = run.id.clone();
        self.arm(&run.id, Timer::Detach, async move {
            tokio::time::sleep(DETACH_AFTER).await;
            let until = tokio::time::Instant::now() + DETACH_FOR;
            loop {
                if me.only_servers(&id).is_none() {
                    return;
                }
                let (_, agent) = me.dir.folder(&id).pids();
                if let Some(agent) = agent {
                    let listen =
                        tokio::task::spawn_blocking(move || dev_servers::shells_listen(agent))
                            .await
                            .unwrap_or(false);
                    if listen {
                        break;
                    }
                }
                if tokio::time::Instant::now() >= until {
                    return;
                }
                tokio::time::sleep(DETACH_RETRY).await;
            }
            let left = me.background.tasks(&id);
            me.background.set_detached(&id, &left);
            if me.shim.kill_agent_only(&id) {
                let ids: Vec<&str> = left.iter().filter_map(|t| t.id.as_deref()).collect();
                tracing::info!(
                    module = "runs",
                    "run={id} its turn ended with only servers left in the background; ending it, and leaving {} running",
                    ids.join(", ")
                );
            } else {
                me.background.set_detached(&id, &[]);
            }
        });
    }

    /// Claude Code listed the agent's background tasks (`background_tasks_changed`): kept, shown, and with none left
    /// between turns, the input closed as at the end of a turn without them (after `BACKGROUND_GRACE` for the turn
    /// Claude Code takes on their outcome, for an agent that asks on its output). Those that end during a turn are
    /// kept, for `FOLLOW_UP_GRACE` at its end.
    pub fn background_changed(&self, run: &Run, given: &[serde_json::Value]) {
        let before = self.background.tasks(&run.id);
        let after = background::listed(&before, given, &huntaway_board::now());
        self.background.set_tasks(&run.id, &after);
        self.background.sync(&run.id);
        let asks = self.asks_on_output(run);
        let Some(row) = self.row(&run.id).filter(Run::is_live) else {
            return;
        };
        let ids: Vec<Option<String>> = after.iter().map(|t| t.id.clone()).collect();
        if !row.between_turns {
            if !asks {
                return;
            }
            // Those no longer going; one without an id, if fewer are.
            let mut gone: Vec<Option<String>> = before
                .iter()
                .filter(|t| t.id.is_some() && !ids.contains(&t.id))
                .map(|t| t.id.clone())
                .collect();
            if before.iter().any(|t| t.id.is_none()) && ids.len() < before.len() {
                gone.push(None);
            }
            if gone.is_empty() {
                return;
            }
            let mut ended = self.background.ended(&run.id).unwrap_or(BackgroundEnded {
                ended: vec![],
                taken: vec![],
            });
            ended.ended.extend(gone);
            self.background.set_ended(&run.id, Some(&ended));
            return;
        }
        if !ids.is_empty() {
            return;
        }
        // Those the board stopped (the banner's Stop) get no turn: Claude Code takes none on a task it was told to stop.
        let stopped: Vec<Option<String>> = self
            .background
            .killed(&run.id)
            .into_iter()
            .map(|t| t.id)
            .collect();
        let unasked = before
            .iter()
            .any(|t| t.id.is_none() || !stopped.contains(&t.id));
        if asks && unasked && !self.stopping(&run.id) {
            self.close_unless_turn_starts(&row, BACKGROUND_GRACE);
        } else {
            self.turn_ended(&row);
        }
    }

    /// Claude Code gave the agent the outcome of its background task `id` (its `<task-notification>`).
    pub fn took_in(&self, run: &Run, id: &str) {
        if !self.asks_on_output(run) {
            return;
        }
        let mut ended = self.background.ended(&run.id).unwrap_or(BackgroundEnded {
            ended: vec![],
            taken: vec![],
        });
        if !ended.taken.iter().any(|t| t == id) {
            ended.taken.push(id.to_owned());
            self.background.set_ended(&run.id, Some(&ended));
        }
    }

    /// The banner's Stop: stop the agent's background shells (or just `id`) with `stop_task` control requests, leaving
    /// the agent be; the run is stopped instead if they can't be asked, or haven't stopped within
    /// `BACKGROUND_STOP_GRACE`. The ids asked, or why it can't (`BackgroundRefused`).
    pub fn stop_background(&self, run: &Run, id: Option<&str>) -> Result<Vec<String>, String> {
        let shells: Vec<BackgroundTask> = self
            .background
            .tasks(&run.id)
            .into_iter()
            .filter(|t| {
                background::kind_of(t) == huntaway_protocol::contracts::BackgroundItemKind::Shell
                    && id.is_none_or(|id| t.id.as_deref() == Some(id))
            })
            .collect();
        if shells.is_empty() {
            return Err(match id {
                None => "the agent has no background shells going".into(),
                Some(id) => format!("the agent has no background shell {id}"),
            });
        }
        // For the agent's next prompt if the run ends before it hears of it.
        self.background.add_killed(&run.id, &shells);
        let mut asked = vec![];
        for t in &shells {
            let Some(tid) = &t.id else { continue };
            let line = serde_json::json!({
                "type": "control_request",
                "request_id": format!("{BACKGROUND_STOP}{}", huntaway_board::new_id()),
                "request": {"subtype": "stop_task", "task_id": tid},
            });
            if self
                .dir
                .folder(&run.id)
                .append_input(&line.to_string())
                .unwrap_or(false)
            {
                asked.push(tid.clone());
            }
        }
        // It can't be asked (no input, or tasks without ids): only the run's stop ends them.
        if asked.len() < shells.len() {
            tracing::warn!(
                module = "runs",
                "run={} stopping the run to end its background shells",
                run.id
            );
            self.stop(run, false);
            return Ok(asked);
        }
        let me = self.this();
        let rid = run.id.clone();
        let waiting = asked.clone();
        self.arm(&run.id, Timer::Shells, async move {
            tokio::time::sleep(BACKGROUND_STOP_GRACE).await;
            let left = me
                .background
                .tasks(&rid)
                .into_iter()
                .any(|t| t.id.as_ref().is_some_and(|i| waiting.contains(i)));
            let Some(now) = me.row(&rid).filter(Run::is_live) else {
                return;
            };
            if !left {
                return;
            }
            tracing::warn!(
                module = "runs",
                "run={rid} the agent didn't stop its background tasks; stopping the run"
            );
            me.stop(&now, false);
        });
        Ok(asked)
    }

    /// A `control_response` to a `stop_task`: a refusal stops the run. Whether it was one.
    pub fn on_stop_response(&self, run: &Run, request_id: Option<&str>, ok: bool) -> bool {
        if !request_id.is_some_and(|r| r.starts_with(BACKGROUND_STOP)) {
            return false;
        }
        if !ok {
            tracing::warn!(
                module = "runs",
                "run={} the agent refused to stop a background task; stopping the run",
                run.id
            );
            self.stop(run, false);
        }
        true
    }

    /// The input is left open for a turn Claude Code may take; if none has started after `grace`, and the agent wrote
    /// nothing since, its turn is over as it would have been; if it wrote something, it gets another `grace`.
    fn close_unless_turn_starts(&self, run: &Run, grace: Duration) {
        let at = self.row(&run.id).map(|r| r.out_offset).unwrap_or(i64::MAX);
        let me = self.this();
        let id = run.id.clone();
        self.arm(&id.clone(), Timer::Grace, async move {
            tokio::time::sleep(grace).await;
            let Some(now) = me.row(&id) else { return };
            if !now.is_live() || !now.between_turns || !me.background.tasks(&id).is_empty() {
                return;
            }
            if now.out_offset > at {
                me.close_unless_turn_starts(&now, grace);
                return;
            }
            tracing::warn!(
                module = "runs",
                "run={id} the agent took no turn on its background tasks' outcome; ending its run"
            );
            me.turn_ended(&now);
        });
    }

    /// Stop the run's process if the turn the stop `stop_id` interrupts hasn't ended within `STOP_GRACE`.
    fn stop_unless_interrupted(&self, run: &str, stop_id: &str) {
        let me = self.this();
        let id = run.to_owned();
        let stop_id = stop_id.to_owned();
        self.arm(run, Timer::Stop, async move {
            tokio::time::sleep(STOP_GRACE).await;
            let Some(row) = me.row(&id) else { return };
            if !row.is_live()
                || row.stop != StopState::Requested
                || row.stop_id.as_deref().unwrap_or("") != stop_id
            {
                return;
            }
            tracing::warn!(
                module = "runs",
                "run={id} the agent didn't end its turn when stopped; stopping its process"
            );
            me.close_and_kill(&id);
        });
    }

    /// Ask the agent to end its turn for the stop `stop_id`, and stop its process if it hasn't within `STOP_GRACE`.
    /// False when it takes no input.
    pub fn interrupt(&self, run: &str, stop_id: &str) -> bool {
        let sent = match self.dir.folder(run).append_input(&interrupt_line(stop_id)) {
            Ok(sent) => sent,
            Err(e) => {
                tracing::warn!(
                    module = "runs",
                    "run={run} couldn't interrupt the agent: {e}"
                );
                false
            }
        };
        if sent {
            self.stop_unless_interrupted(run, stop_id);
        }
        sent
    }

    /// Stop the run (its launch over): its row marked stopped, then the turn interrupted with `STOP_GRACE`, or, with
    /// `kill`, or when it takes no input, its input closed and its process stopped; one that never started ends here
    /// (`RunExited`).
    pub fn stop(&self, run: &Run, kill: bool) {
        // `requested` until the turn it interrupts ends, then `interrupted`. A later stop gets its own id.
        let stop_id = format!("stop-{}", huntaway_board::new_id());
        if let Err(e) = self.db.tx(|tx| {
            run_rows::update(
                tx,
                &run.id,
                &RunColumns {
                    stop: Some(StopState::Requested),
                    stop_id: Some(Some(stop_id.clone())),
                    ..RunColumns::default()
                },
            )
        }) {
            tracing::error!(module = "runs", "run={} marking it stopped: {e}", run.id);
        }
        let mut now = kill;
        // Between turns, an agent kept going by its background tasks has no turn to interrupt.
        if !now && !self.background.tasks(&run.id).is_empty() {
            now = self.row(&run.id).is_some_and(|r| r.between_turns)
                && self.steers(&run.task_id, Some(&run.id)).is_empty();
        }
        if !now && self.interrupt(&run.id, &stop_id) {
            return;
        }
        let signalled = self.close_and_kill(&run.id);
        // Never got as far as starting the agent: it ends here.
        if !signalled && !self.dir.folder(&run.id).started() {
            self.changes.offer(Change::RunExited {
                run: run.id.clone(),
                task: run.task_id.clone(),
                exit: RunExitStatus {
                    code: None,
                    signal: None,
                    error: Some("it was stopped before its agent started".into()),
                },
                error_tail: String::new(),
            });
        }
    }

    /// After a restart (`Runs.reattach`): the stop's grace and the end of a turn that had ended, armed again from the
    /// run's row.
    pub fn rearm(&self, run: &Run) {
        if !self.dir.folder(&run.id).accepts_input() {
            return;
        }
        if run.stop == StopState::Requested {
            self.stop_unless_interrupted(&run.id, run.stop_id.as_deref().unwrap_or(""));
        }
        // Its turn ended, maybe before the end was seen to: the messages it has been sent start the next one, written
        // now if they weren't, or else its input is closed so it exits.
        if !run.between_turns {
            return;
        }
        self.write_steers(&run.task_id);
        if !self.steers(&run.task_id, Some(&run.id)).is_empty() {
            self.turn_ended(run);
            return;
        }
        // Its background tasks may have ended just before, and the turn on their outcome may yet ask on its input.
        if run.stop == StopState::None
            && self.background.tasks(&run.id).is_empty()
            && self.asks_on_output(run)
        {
            self.close_unless_turn_starts(run, BACKGROUND_GRACE);
            return;
        }
        self.turn_ended(run);
    }
}
