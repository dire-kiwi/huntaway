//! The scheduler (apps/server/src/automations/Scheduler.ts): every five seconds it claims the schedules that are due
//! and the coalesced deliveries whose window has closed, each in one conditional transaction before anything runs, so
//! neither a restart nor a second pass can run one twice. No backfill: an interval missed while the server was down
//! runs once, late; a time of day or cron expression more than ten minutes late is recorded as missed; an `at` runs
//! however late, then turns itself off. Each automation's runs go on by themselves (a slow precheck holds up no
//! other's), and one that comes due again before its last run is over waits.

use std::collections::HashSet;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use huntaway_board::Fail;
use huntaway_protocol::contracts::Trigger;
use huntaway_store::rows::automation::{self as rows, RunRow};
use tokio::task::JoinHandle;

use super::delivery::Delivery;
use super::model::{DEDUPE_DAYS, KEEP_PAYLOADS, KEEP_RECENT, KEEP_RUNS, LATE_GRACE, TICK_MS};
use super::schedule::{DAY, MINUTE, align, format_local, iso_of, next_run, parse_time};
use super::service::{Automations, Stored};

/// A place in the in-flight set, given up when dropped.
struct Flight {
    set: Arc<Automations>,
    id: String,
}

impl Drop for Flight {
    fn drop(&mut self) {
        drop_flight(&self.set.in_flight, &self.id);
    }
}

fn take_flight(set: &Mutex<HashSet<String>>, id: &str) -> bool {
    set.lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(id.to_owned())
}

fn drop_flight(set: &Mutex<HashSet<String>>, id: &str) {
    set.lock().unwrap_or_else(|e| e.into_inner()).remove(id);
}

impl Automations {
    /// Claims one schedule if it's due: its run to start, or None. Its place in flight is kept only when it returns one.
    fn claim_one(&self, a: &Stored, archived: bool, now: i64) -> Result<Option<RunRow>, Fail> {
        let Some(due_at) = a.row.next_run_at.clone() else {
            return Ok(None);
        };
        let Some(due) = parse_time(&due_at) else {
            return Ok(None);
        };
        if due > now {
            return Ok(None);
        }
        let (run, next) = match &a.trigger {
            Trigger::Interval { every_minutes } => {
                // An interval keeps its rhythm, unless it's missed one: then it runs once, and goes on from now.
                let n = due + every_minutes * MINUTE;
                let from = if n > now {
                    n
                } else {
                    now + every_minutes * MINUTE
                };
                (
                    true,
                    align(&a.trigger, a.active_hours.as_ref(), from, &self.zone),
                )
            }
            Trigger::Daily { .. } | Trigger::Cron { .. } => (
                now - due <= LATE_GRACE,
                next_run(&a.trigger, a.active_hours.as_ref(), now, &self.zone),
            ),
            // Once, however late, and then it's off.
            Trigger::At { .. } => (true, None),
            Trigger::Webhook { .. } => (false, None),
        };
        if !take_flight(&self.in_flight, a.id()) {
            return Ok(None);
        }
        let at = iso_of(now);
        let once = matches!(a.trigger, Trigger::At { .. });
        let webhook = matches!(a.trigger, Trigger::Webhook { .. });
        let claimed = self.db.tx(|tx| -> Result<Option<Option<RunRow>>, Fail> {
            if !rows::claim(tx, a.id(), &due_at, next.map(iso_of).as_deref(), once)? {
                return Ok(None);
            }
            // An archived project's schedules go on without running (or filling its history) until it's unarchived.
            if webhook || archived {
                return Ok(Some(None));
            }
            let mut r = RunRow::new(
                &huntaway_board::new_id(),
                a.id(),
                "schedule",
                if run { "running" } else { "skipped" },
                &at,
            );
            r.due_at = Some(due_at.clone());
            if !run {
                r.detail = Some(format!(
                    "Missed: it was due at {}, when the server wasn't running (or the host was asleep). Runs more than 10 minutes late are skipped.",
                    format_local(&self.zone, due)
                ));
                r.finished_at = Some(at.clone());
            }
            rows::insert_run(tx, &r)?;
            Ok(Some(Some(r)))
        });
        let claimed = match claimed {
            Ok(c) => c,
            Err(e) => {
                drop_flight(&self.in_flight, a.id());
                return Err(e);
            }
        };
        match claimed {
            Some(Some(r)) if run => Ok(Some(r)),
            other => {
                drop_flight(&self.in_flight, a.id());
                if matches!(other, Some(Some(_))) {
                    self.changed(&a.row);
                }
                Ok(None)
            }
        }
    }

    /// Starts `runs` of `a` one after another in the background, its place in flight given up after.
    fn start(
        self: &Arc<Self>,
        a: Stored,
        runs: Vec<RunRow>,
        source: &'static str,
    ) -> JoinHandle<()> {
        let flight = Flight {
            set: self.clone(),
            id: a.row.id.clone(),
        };
        let this = self.clone();
        tokio::spawn(async move {
            let _flight = flight;
            for r in runs {
                let delivery = r.payload.as_deref().and_then(Delivery::from_json);
                this.run_action(&a, &r.id, source, delivery.as_ref(), r.count)
                    .await;
            }
        })
    }

    /// The schedules due at `now`, claimed. One whose last run is still under way stays due.
    fn claim_due(&self, now: i64) -> Result<Vec<(Stored, RunRow)>, Fail> {
        let mut out: Vec<(Stored, RunRow)> = Vec::new();
        let scheduled = self.db.read(rows::scheduled)?;
        for (row, archived) in scheduled {
            let Some(a) = Stored::of(row) else { continue };
            match self.claim_one(&a, archived, now) {
                Ok(Some(r)) => out.push((a, r)),
                Ok(None) => {}
                Err(e) => {
                    // An error part way gives up the places of those claimed before it.
                    for (a, _) in &out {
                        drop_flight(&self.in_flight, a.id());
                    }
                    return Err(e);
                }
            }
        }
        Ok(out)
    }

    /// The coalesced runs whose window has closed, by automation. One whose automation's last run is under way waits.
    fn claim_batches(&self, now: i64) -> Result<Vec<(Stored, Vec<RunRow>)>, Fail> {
        let at = iso_of(now);
        let mut out: Vec<(Stored, Vec<RunRow>)> = Vec::new();
        for r in self.db.read(|c| rows::pending_due(c, &at))? {
            let a = self.get_row(&r.automation_id)?;
            let existing = out.iter().position(|(x, _)| x.row.id == r.automation_id);
            let runs = a
                .as_ref()
                .is_some_and(|a| a.row.enabled && matches!(a.trigger, Trigger::Webhook { .. }));
            let mut took = false;
            if runs && existing.is_none() {
                took = take_flight(&self.in_flight, &r.automation_id);
                if !took {
                    continue;
                }
            }
            let claimed = self.db.tx(|tx| {
                rows::claim_pending(
                    tx,
                    &r.id,
                    if runs { "running" } else { "skipped" },
                    (!runs).then_some(
                        "Skipped: the automation was turned off (or isn't a webhook any more) before it ran",
                    ),
                    &at,
                )
            });
            let claimed = match claimed {
                Ok(c) => c,
                Err(e) => {
                    if took {
                        drop_flight(&self.in_flight, &r.automation_id);
                    }
                    return Err(e.into());
                }
            };
            // The run as claimed, not as read above: a delivery coalesced into it meanwhile is in its count and payload.
            match (a, claimed, existing) {
                (Some(_), Some(c), Some(i)) if runs => out[i].1.push(c),
                (Some(a), Some(c), None) if runs && took => out.push((a, vec![c])),
                (a, _, _) => {
                    if took {
                        drop_flight(&self.in_flight, &r.automation_id);
                    }
                    if let Some(a) = a {
                        self.changed(&a.row);
                    }
                }
            }
        }
        Ok(out)
    }

    /// Claims what's due at `now` and starts each automation's runs on their own: the tasks running them.
    pub fn start_due(self: &Arc<Self>, now: i64) -> Vec<JoinHandle<()>> {
        let mut started = Vec::new();
        match self.claim_due(now) {
            Ok(due) => {
                for (a, r) in due {
                    started.push(self.start(a, vec![r], "schedule"));
                }
            }
            Err(e) => tracing::error!(
                module = "automations",
                "checking automations' schedules: {e:?}"
            ),
        }
        match self.claim_batches(now) {
            Ok(batches) => {
                for (a, runs) in batches {
                    started.push(self.start(a, runs, "webhook"));
                }
            }
            Err(e) => tracing::error!(
                module = "automations",
                "checking automations' coalesced deliveries: {e:?}"
            ),
        }
        started
    }

    /// `start_due`, then waits for what it started (tests).
    pub async fn tick(self: &Arc<Self>, now: i64) {
        for h in self.start_due(now) {
            let _ = h.await;
        }
    }

    /// Runs left `running` by a server that stopped are marked as interrupted, and aren't run again. How many.
    pub fn mark_interrupted(&self) -> Result<usize, Fail> {
        let at = self.now_iso();
        Ok(self.db.tx(|tx| rows::mark_interrupted(tx, &at))?)
    }

    /// Old runs, payloads and routine threads go.
    pub async fn prune(&self, now: i64) {
        let cutoff = iso_of(now - DEDUPE_DAYS * DAY);
        let costs = iso_of(now - 2 * DAY);
        if let Err(e) = self
            .db
            .tx(|tx| rows::prune(tx, &cutoff, &costs, KEEP_RUNS, KEEP_RECENT, KEEP_PAYLOADS))
        {
            tracing::error!(module = "automations", "pruning automation runs: {e:?}");
        }
        self.prune_threads(now).await;
    }

    /// The scheduler's loops, as long as the server runs (`Scheduler.loop`): runs left over from before a restart are
    /// marked interrupted, then a pass every five seconds (passes don't wait for the runs they start), and the old runs
    /// and routine threads pruned at start and every hour.
    pub fn spawn_loops(self: &Arc<Self>) -> Vec<JoinHandle<()>> {
        match self.mark_interrupted() {
            Ok(n) if n > 0 => tracing::warn!(
                module = "automations",
                "{n} automation run(s) were interrupted by the restart; they aren't run again"
            ),
            Ok(_) => {}
            Err(e) => tracing::error!(module = "automations", "marking interrupted runs: {e:?}"),
        }
        let this = self.clone();
        let pass = tokio::spawn(async move {
            let mut every = tokio::time::interval(Duration::from_millis(TICK_MS));
            every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                every.tick().await;
                let _ = this.start_due(this.now());
            }
        });
        let this = self.clone();
        let prune = tokio::spawn(async move {
            let mut every = tokio::time::interval(Duration::from_secs(3600));
            every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                every.tick().await;
                this.prune(this.now()).await;
            }
        });
        vec![pass, prune]
    }
}
