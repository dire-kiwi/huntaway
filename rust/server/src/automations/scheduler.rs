//! Starts what is due, a few seconds after its time.

use std::collections::HashMap;
use std::time::Duration;

use tokio::task::JoinHandle;

use super::act::act;
use super::schedule::{HOUR, MINUTE, align, format_local, next_run};
use super::store::{self, Ran, Stored};
use super::{Taken, changed, new_run, routines, zone};
use crate::app::App;
use crate::contract::types::{AutomationRunStatus as Status, RunSource, Trigger};
use crate::error::Res;
use crate::platform::json;
use crate::platform::time;
use crate::{error, projects, warn};

const TICK: Duration = Duration::from_secs(5);
/// How late a time of day may be started, when the computer was asleep, say.
const LATE_GRACE: i64 = 10 * MINUTE;

/// Takes a due run of one, unless it was taken, or it is only noted as missed.
fn claim(app: &App, a: &Stored, now: i64) -> Res<Option<Ran>> {
    let zone = zone(app);
    let Some(due) = a.next_run_at.as_deref().and_then(time::parse).filter(|due| *due <= now) else { return Ok(None) };
    let active = a.active_hours.as_ref();
    let (on_time, next) = match &a.trigger {
        Trigger::Interval { every_minutes } => {
            let every = every_minutes * MINUTE;
            (true, align(&a.trigger, active, if due + every > now { due + every } else { now + every }, &zone))
        }
        Trigger::Daily { .. } | Trigger::Cron { .. } => (now - due <= LATE_GRACE, next_run(&a.trigger, active, now, &zone)),
        Trigger::At { .. } => (true, None),
        Trigger::Webhook { .. } => (false, None),
    };
    app.tx(|t| {
        if !store::claim(t, a, next.map(time::iso).as_deref())? || matches!(a.trigger, Trigger::Webhook { .. }) {
            return Ok(None);
        }
        if a.project_id.as_ref().map_or(Ok(None), |p| projects::repo::get(t, p))?.is_some_and(|p| p.archived_at.is_some()) {
            return Ok(None);
        }
        let mut run = new_run(a, RunSource::Schedule, now);
        run.due_at.clone_from(&a.next_run_at);
        if !on_time {
            run.status = Status::Skipped;
            run.finished_at = Some(run.created_at.clone());
            run.detail = Some(format!(
                "Missed: it was due at {}, when the server wasn't running (or the host was asleep). Runs more than 10 minutes late are skipped.",
                format_local(&zone, due)
            ));
        }
        store::insert_run(t, &run)?;
        changed(t, a);
        Ok(on_time.then_some(run))
    })
}

/// The runs of deliveries that waited for more, whose time is up: those of one automation run one after the other.
fn claim_batches(app: &App, now: i64) -> Res<Vec<(Stored, Taken, Vec<Ran>)>> {
    let at = time::iso(now);
    let (mut out, mut place) = (Vec::<(Stored, Taken, Vec<Ran>)>::new(), HashMap::new());
    for due in app.read(|t| store::pending_due(t, &at))? {
        let id = &due.automation_id;
        let Some(a) = app.read(|t| store::get(t, id))? else { continue };
        let runs = a.enabled && matches!(a.trigger, Trigger::Webhook { .. });
        if runs && !place.contains_key(id) {
            let Some(taken) = Taken::take(app, |s| &s.going, id) else { continue };
            place.insert(id.clone(), out.len());
            out.push((a.clone(), taken, vec![]));
        }
        let off = (!runs).then_some("Skipped: the automation was turned off (or isn't a webhook any more) before it ran");
        let claimed = app.tx(|t| {
            changed(t, &a);
            store::claim_pending(t, &due.id, off, &at)
        })?;
        if let (true, Some(at), Some(run)) = (runs, place.get(id), claimed) {
            out[*at].2.push(run);
        }
    }
    Ok(out)
}

fn start(app: &App, a: Stored, taken: Taken, runs: Vec<Ran>, now: i64) -> JoinHandle<()> {
    let app = app.clone();
    tokio::spawn(async move {
        let _taken = taken;
        for run in runs {
            let delivery = run.payload.as_deref().and_then(|p| json::from_str(p).ok());
            if let Err(e) = act(&app, &a, &run, delivery.as_ref(), now).await {
                error!("automations", "automation {}: running it: {e}", a.id);
            }
        }
    })
}

/// Starts all that is due. What goes wrong with one doesn't keep the others.
pub fn start_due(app: &App, now: i64) -> Vec<JoinHandle<()>> {
    let mut started = vec![];
    let due = app.read(|t| store::due(t, &time::iso(now))).unwrap_or_else(|e| {
        error!("automations", "checking automations' schedules: {e}");
        vec![]
    });
    for a in due {
        // Its last run is still at work: it is taken once that is done.
        let Some(taken) = Taken::take(app, |s| &s.going, &a.id) else { continue };
        match claim(app, &a, now) {
            Ok(Some(run)) => started.push(start(app, a, taken, vec![run], now)),
            Ok(None) => {}
            Err(e) => error!("automations", "automation {}: taking its due run: {e}", a.id),
        }
    }
    match claim_batches(app, now) {
        Ok(batches) => started.extend(batches.into_iter().map(|(a, taken, runs)| start(app, a, taken, runs, now))),
        Err(e) => error!("automations", "checking automations' coalesced deliveries: {e}"),
    }
    started
}

pub fn mark_interrupted(app: &App) -> Res<usize> {
    app.tx(|t| store::mark_interrupted(t, &time::now()))
}
pub async fn prune(app: &App, now: i64) -> Res<()> {
    app.tx(|t| store::prune(t, now))?;
    routines::prune_threads(app, now).await
}

pub async fn running(app: App) -> Res<()> {
    let interrupted = mark_interrupted(&app)?;
    if interrupted > 0 {
        warn!("automations", "{interrupted} automation run(s) were interrupted by the restart; they aren't run again");
    }
    let (mut tick, mut pruned) = (tokio::time::interval(TICK), 0);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tick.tick().await;
        let now = time::now_ms();
        start_due(&app, now);
        if now - pruned >= HOUR {
            pruned = now;
            if let Err(e) = prune(&app, now).await {
                error!("automations", "pruning automation runs: {e}");
            }
        }
    }
}
