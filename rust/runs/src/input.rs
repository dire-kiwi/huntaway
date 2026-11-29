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
//! Background work (R3.7) is read through [`Background`]: with none ported, no run has background tasks, so a turn's
//! end closes the input (or waits for its steers) and the background stops (`stopBackground`, `backgroundChanged`,
//! `tookIn`, `onStopResponse`, the dev servers' detach) aren't here.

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

use crate::dir::RunDir;
use crate::hooks::Background;
use crate::queue::plain_ahead;
use crate::shim::Shim;
use crate::{Run, RunColumns, RunKind, StopState};

/// How long a stopped agent has to end its turn before its process is stopped.
pub const STOP_GRACE: Duration = Duration::from_secs(10);
/// How long an agent that ended its turn with messages still waiting has to start the next turn with them.
pub const STEER_GRACE: Duration = Duration::from_secs(30);
/// How long an agent that asks on its output has, between turns after a restart, to start the turn Claude Code takes
/// on its background tasks' outcome, while it says nothing: armed again while its output grows.
pub const BACKGROUND_GRACE: Duration = Duration::from_secs(120);

/// The kinds of timer a run has (`settled`'s names).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Timer {
    Stop,
    Steer,
    Grace,
}

/// One kind of timer per run: arming again replaces it.
#[derive(Default)]
struct Timers {
    next: u64,
    by: HashMap<(String, Timer), (u64, AbortHandle, watch::Receiver<bool>)>,
}

/// Publishes the task (`{type: "task", task}`) after the transaction commits.
pub fn publish_in(tx: &mut Tx<'_>, task: &str) -> rusqlite::Result<()> {
    if let Ok(Some(t)) = huntaway_board::tasks::repo::get(tx, task)
        && let Ok(v) = serde_json::to_value(&t)
    {
        tx.emit("task", [("task".to_owned(), v)]);
    }
    Ok(())
}

/// Publishes the task now.
pub fn publish(db: &Db, task: &str) {
    if let Ok(Some(t)) = db.read(|c| huntaway_board::tasks::repo::get(c, task))
        && let Ok(v) = serde_json::to_value(&t)
    {
        db.events().emit("task", [("task".to_owned(), v)]);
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
        // An agent with background tasks going doesn't exit until they end (R3.7): a stopped turn's run is ended.
        if !self.background.tasks(&run.id).is_empty() {
            if self.stopping(&run.id) {
                self.close_and_kill(&run.id);
            }
            return;
        }
        self.close_input(&run.id);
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
