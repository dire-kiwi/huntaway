//! Automations: a project's, which create its tasks and message them, and a profile's routines, which wake its
//! assistant; on a schedule, or by a webhook (docs/plan/10-automation.md).

mod act;
pub mod approvals;
pub mod delivery;
pub mod model;
pub mod routines;
pub mod schedule;
pub mod scheduler;
pub mod store;
#[cfg(test)]
mod tests;
pub mod webhooks;

use std::collections::{HashMap, HashSet};
use std::sync::Mutex;

use hmac::{Hmac, Mac};
use jiff::tz::TimeZone;
use rusqlite::Connection;
use serde_json::{Map, Value, json};
use sha2::Sha256;

use self::delivery::{Delivery, ID_HEADERS};
use self::model::Owner;
use self::store::{KEEP_RECENT, Ran, Stored};
use crate::app::{App, Inner};
use crate::contract::types::*;
use crate::error::{Error, Res, conflict, defect, invalid, not_found};
use crate::permissions::{self, repo::Scope};
use crate::platform::db::Tx;
use crate::platform::lock::held;
use crate::platform::text::{random_hex, uuid};
use crate::platform::time;
use crate::tasks::repo as tasks;
use crate::{profiles, projects};

type Ids = Mutex<HashSet<String>>;

#[derive(Default)]
pub struct State {
    /// The automations with a scheduled run at work, whose next waits for it.
    going: Ids,
    /// Those that are starting a thread of their own.
    starting: Ids,
    /// When the latest deliveries came, for each automation.
    recent: Mutex<HashMap<String, Vec<i64>>>,
}

/// One of a set that nobody else has while this lives.
struct Taken {
    app: App,
    of: fn(&State) -> &Ids,
    id: String,
}
impl Taken {
    fn take(app: &App, of: fn(&State) -> &Ids, id: &str) -> Option<Self> {
        held(of(&app.automations)).insert(id.to_owned()).then(|| Self { app: app.clone(), of, id: id.to_owned() })
    }
}
impl Drop for Taken {
    fn drop(&mut self) {
        held((self.of)(&self.app.automations)).remove(&self.id);
    }
}

pub fn zone(app: &Inner) -> TimeZone {
    app.config.time_zone.clone().unwrap_or_else(TimeZone::system)
}
fn changed(t: &Tx<'_>, a: &Stored) {
    t.emit(json!({"type": "automations_changed", "project_id": a.project_id, "profile_id": a.profile_id, "automation_id": a.id}));
}
fn told(app: &App, a: &Stored) -> Res<()> {
    app.tx(|t| {
        changed(t, a);
        Ok(())
    })
}

pub fn run_wire(c: &Connection, r: &Ran) -> Res<AutomationRun> {
    let mut shown = r.run.clone();
    if let Some(t) = r.task_id.as_ref().map_or(Ok(None), |id| tasks::get(c, id))? {
        if t.kind == TaskKind::Task && t.task_type == Some(TaskType::Routine) {
            shown.cost_usd = shown.cost_usd.or(Some(t.cost_usd));
        }
        shown.task = Some(AutomationRunTask { key: t.key, title: t.title, status: t.status, running: t.running });
    }
    if shown.cost_usd.is_none() {
        shown.cost_usd = store::share_so_far(c, &r.id)?;
    }
    Ok(shown)
}
pub fn wire(app: &Inner, c: &Connection, a: &Stored) -> Res<Automation> {
    let is_webhook = matches!(a.trigger, Trigger::Webhook { .. });
    Ok(Automation {
        id: a.id.clone(),
        profile_id: a.profile_id.clone(),
        project_id: a.project_id.clone(),
        name: a.name.clone(),
        enabled: a.enabled,
        trigger: a.trigger.clone(),
        action: a.action.clone(),
        active_hours: a.active_hours.clone(),
        precheck: a.precheck.clone(),
        budget_usd: a.budget_usd,
        next_run_at: a.next_run_at.clone(),
        last_run_at: a.last_run_at.clone(),
        created_at: a.created_at.clone(),
        updated_at: a.updated_at.clone(),
        cost_usd: store::spent(c, &a.id, None)?,
        cost_today_usd: routines::spent_today(app, c, &a.id, time::now_ms())?,
        hook_path: is_webhook.then(|| a.hook_path()),
        has_secret: is_webhook.then(|| a.is_signed()),
        last_run: store::runs(c, &a.id, 1)?.first().map(|r| run_wire(c, r)).transpose()?,
    })
}

fn stored(c: &Connection, owner: Owner<'_>) -> Res<Vec<Stored>> {
    match owner {
        Owner::Project(id) => store::of_project(c, id),
        Owner::Profile(id) => store::routines(c, id),
    }
}
/// The profile whose automation it is.
fn profile_of(c: &Connection, owner: Owner<'_>) -> Res<String> {
    match owner {
        Owner::Project(id) => projects::repo::get(c, id)?.map(|p| p.profile_id).ok_or_else(|| not_found("project", id)),
        Owner::Profile(id) => profiles::get(c, id)?.map(|p| p.id).ok_or_else(|| not_found("profile", id)),
    }
}
pub fn list(app: &App, owner: Owner<'_>) -> Res<AutomationList> {
    app.read(|t| {
        profile_of(t, owner)?;
        let automations = stored(t, owner)?.iter().map(|a| wire(app, t, a)).collect::<Res<_>>()?;
        Ok(AutomationList { automations, time_zone: schedule::time_zone(&zone(app), time::now_ms()) })
    })
}
pub fn get(app: &App, id: &str) -> Res<Automation> {
    app.read(|t| wire(app, t, &store::need(t, id)?))
}
pub fn runs(app: &App, id: &str) -> Res<AutomationRuns> {
    app.read(|t| {
        let a = store::need(t, id)?;
        let runs = store::runs(t, &a.id, KEEP_RECENT)?.iter().map(|r| run_wire(t, r)).collect::<Res<_>>()?;
        let latest_delivery = latest_delivery(t, id)?.map(|d| AutomationRunsLatestDelivery { event: d.event(), body: d.body });
        Ok(AutomationRuns { runs, latest_delivery })
    })
}
fn latest_delivery(c: &Connection, id: &str) -> Res<Option<Delivery>> {
    Ok(store::latest_payload(c, id)?.and_then(|p| serde_json::from_str(&p).ok()))
}

pub fn target_task(c: &Connection, project: &str, id: &str) -> Res<Task> {
    let t = tasks::get(c, id)?.ok_or_else(|| invalid("action", "task not found"))?;
    if t.kind == TaskKind::Task && t.project_id.as_deref() == Some(project) {
        return Ok(t);
    }
    Err(invalid("action", "an automation can only send messages to tasks in its own project"))
}
/// What an automation is to do, as it is kept: with its project's first agent unless it names one of its others.
pub fn checked_action(c: &Connection, owner: Owner<'_>, input: &ActionInput) -> Res<Action> {
    let mut action = model::action(owner, input)?;
    let Owner::Project(project) = owner else { return Ok(action) };
    match &mut action {
        Action::MessageAssistant { .. } => {}
        Action::SendToTask { task_id, .. } => *task_id = target_task(c, project, task_id)?.id,
        Action::CreateTask { claude_config_id, .. } => {
            let project = projects::repo::get(c, project)?.ok_or_else(|| invalid("action", "the project is gone"))?;
            let configs = tasks::configs(c, &project.profile_id, Some(&project.id))?;
            if claude_config_id.as_ref().is_some_and(|id| !configs.contains(id)) {
                return Err(invalid("action", "claude_config_id must be one of the project's (or profile's) Claude configs"));
            }
            *claude_config_id = claude_config_id.take().or_else(|| configs.first().cloned());
        }
    }
    Ok(action)
}

fn first_run(trigger: &Trigger, active: Option<&ActiveHours>, now: i64, zone: &TimeZone) -> Res<Option<String>> {
    match (schedule::next_run(trigger, active, now, zone), trigger) {
        (Some(next), _) => Ok(Some(time::iso(next))),
        (None, Trigger::Webhook { .. }) => Ok(None),
        (None, Trigger::At { .. }) => Err(invalid("trigger", "its time (at) has passed: give it one to come")),
        (None, _) => Err(invalid("active_hours", "its schedule never falls in its active hours, so it would never run")),
    }
}

pub fn create(app: &App, owner: Owner<'_>, input: &NewAutomation) -> Res<Stored> {
    let (now, zone) = (time::now_ms(), zone(app));
    app.tx(|t| {
        let profile_id = profile_of(t, owner)?;
        if let Owner::Profile(id) = owner
            && let Some(why) = routines::elsewhere(app, t, id)?
        {
            return Err(conflict(ConflictReason::InUse, why));
        }
        let trigger = model::trigger(&input.trigger, now, &zone)?;
        let (enabled, active_hours) = (input.enabled.unwrap_or(true), model::active_hours(input.active_hours.as_ref())?);
        let at = time::iso(now);
        let a = Stored {
            id: uuid(),
            profile_id,
            project_id: if let Owner::Project(id) = owner { Some(id.to_owned()) } else { None },
            name: model::name(&input.name)?,
            enabled,
            action: checked_action(t, owner, &input.action)?,
            token: random_hex(32),
            secret: model::secret(input.secret.as_ref())?,
            next_run_at: if enabled { first_run(&trigger, active_hours.as_ref(), now, &zone)? } else { None },
            last_run_at: None,
            active_hours,
            precheck: model::precheck(input.precheck.as_ref())?,
            budget_usd: model::budget(input.budget_usd)?,
            created_at: at.clone(),
            updated_at: at,
            trigger,
        };
        store::save(t, &a)?;
        changed(t, &a);
        Ok(a)
    })
}

pub fn owner_of(a: &Stored) -> Owner<'_> {
    a.project_id.as_deref().map_or(Owner::Profile(&a.profile_id), Owner::Project)
}
pub fn update(app: &App, id: &str, patch: &AutomationPatch) -> Res<Stored> {
    let (now, zone) = (time::now_ms(), zone(app));
    app.tx(|t| {
        let was = store::need(t, id)?;
        let mut a = was.clone();
        let owner = owner_of(&was);
        if let Some(name) = &patch.name {
            a.name = model::name(name)?;
        }
        if let Some(trigger) = &patch.trigger {
            a.trigger = model::trigger(trigger, now, &zone)?;
        }
        if let Some(action) = &patch.action {
            a.action = checked_action(t, owner, action)?;
        }
        if let Some(secret) = &patch.secret {
            a.secret = model::secret(secret.as_ref())?;
        }
        if patch.rotate_token == Some(true) {
            a.token = random_hex(32);
        }
        if let Some(active) = &patch.active_hours {
            a.active_hours = model::active_hours(active.as_ref())?;
        }
        if let Some(precheck) = &patch.precheck {
            a.precheck = model::precheck(precheck.as_ref())?;
        }
        if let Some(budget) = patch.budget_usd {
            a.budget_usd = model::budget(budget)?;
        }
        a.enabled = patch.enabled.unwrap_or(a.enabled);
        if !a.enabled {
            a.next_run_at = None;
        } else if !was.enabled || a.trigger != was.trigger || a.active_hours != was.active_hours {
            a.next_run_at = first_run(&a.trigger, a.active_hours.as_ref(), now, &zone)?;
        }
        a.updated_at = time::iso(now);
        store::save(t, &a)?;
        changed(t, &a);
        Ok(a)
    })
}
pub fn delete(app: &App, id: &str) -> Res<Stored> {
    let gone = app.tx(|t| {
        let a = store::need(t, id)?;
        store::delete(t, id)?;
        changed(t, &a);
        Ok(a)
    })?;
    permissions::expire(app, Scope::Automation(id))?;
    Ok(gone)
}

/// A run that starts now.
fn new_run(a: &Stored, source: RunSource, now: i64) -> Ran {
    let run = AutomationRun {
        id: uuid(),
        automation_id: a.id.clone(),
        source,
        status: AutomationRunStatus::Running,
        count: 1,
        created_at: time::iso(now),
        ..AutomationRun::default()
    };
    Ran { run, ..Ran::default() }
}
/// Runs what one does, whether or not whoever asked goes on waiting for it.
fn start(app: &App, a: &Stored, run: &Ran, delivery: Option<Delivery>) -> tokio::task::JoinHandle<Res<Ran>> {
    let (app, a, run) = (app.clone(), a.clone(), run.clone());
    tokio::spawn(async move { act::act(&app, &a, &run, delivery.as_ref(), time::now_ms()).await })
}

/// Runs one by hand; a webhook's as a test delivery of this body, or the latest one's.
pub async fn run_now(app: &App, id: &str, payload: Option<Value>, event: Option<&str>) -> Res<AutomationRun> {
    let a = app.read(|t| store::need(t, id))?;
    let ran = if matches!(a.trigger, Trigger::Webhook { .. }) {
        let mut test = match payload.filter(|p| !p.is_null()) {
            Some(body) => Delivery { body, ..Delivery::default() },
            None => app.read(|t| latest_delivery(t, id))?.unwrap_or_else(|| Delivery { body: Map::new().into(), ..Delivery::default() }),
        };
        if let Some(event) = event.map(str::trim).filter(|e| !e.is_empty()) {
            test.headers.insert("x-github-event".into(), event.into());
        }
        test.headers.retain(|name, _| !ID_HEADERS.contains(&name.as_str()));
        receive(app, &a, test, None, time::now_ms()).await?.map_err(defect)?
    } else {
        let run = new_run(&a, RunSource::Manual, time::now_ms());
        app.tx(|t| store::insert_run(t, &run))?;
        start(app, &a, &run, None).await.map_err(|e| defect(e.to_string()))??
    };
    app.read(|t| run_wire(t, &ran))
}

/// A delivery as it came: its body, and its signature.
#[derive(Clone, Copy)]
pub struct Raw<'a> {
    pub body: &'a [u8],
    pub signature: Option<&'a str>,
}
fn signed(secret: &str, raw: Raw<'_>) -> bool {
    let given = raw.signature.and_then(|s| s.trim().strip_prefix("sha256=")).and_then(|s| hex::decode(s).ok());
    let mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes()).ok();
    given.zip(mac).is_some_and(|(given, mac)| mac.chain_update(raw.body).verify_slice(&given).is_ok())
}

pub const MAX_PENDING: i64 = 20;
/// Takes a delivery in, or a test one, which has nothing raw. Answers why not when too many wait already.
async fn receive(app: &App, a: &Stored, d: Delivery, raw: Option<Raw<'_>>, now: i64) -> Res<Result<Ran, String>> {
    let Trigger::Webhook { filters, coalesce_seconds, coalesce_key } = &a.trigger else { return Err(defect("not a webhook")) };
    let (zone, at) = (zone(app), time::iso(now));
    let mut run = new_run(a, if raw.is_some() { RunSource::Webhook } else { RunSource::Manual }, now);
    (run.delivery_id, run.event) = (d.id(), d.label());
    let vars = delivery::Vars {
        automation: &a.name,
        source: run.source.as_str(),
        delivery: Some(&d),
        count: 1,
        now,
        zone: &zone,
        precheck: None,
        google: None,
        history: None,
    };
    let refused = 'refused: {
        use AutomationRunStatus::{Filtered, Rejected, Skipped};
        if let Some(raw) = raw {
            if let Some(secret) = a.secret.as_ref().filter(|_| a.is_signed()) {
                if !signed(secret, raw) {
                    let why =
                        if raw.signature.is_some() { "its X-Hub-Signature-256 doesn't match the secret" } else { "it isn't signed (no X-Hub-Signature-256)" };
                    break 'refused Some((Rejected, format!("Rejected: {why}")));
                }
                // A header of its own could be changed: what is signed is what it is known by.
                run.delivery_id = Some(format!("{BY_BODY}{}", crate::platform::text::hash(raw.body)));
            }
            if !a.enabled {
                break 'refused Some((Skipped, "Skipped: the automation is off".into()));
            }
        }
        if d.event().as_deref() == Some("ping") && !filters.iter().any(delivery::takes_ping) {
            let why = "Ignored: GitHub's ping, sent when a webhook is added (a filter on event equal to ping takes it)";
            break 'refused Some((Filtered, why.into()));
        }
        delivery::failed_filter(filters, &vars).map(|why| (Filtered, why))
    };
    let payload = serde_json::to_string(&d)?;
    let (run, starts, too_many) = app.tx(|t| {
        let mut too_many = false;
        let ends = |run: &mut Ran, status, detail: Option<String>| (run.status, run.detail, run.finished_at) = (status, detail, Some(at.clone()));
        if let Some((status, why)) = refused {
            ends(&mut run, status, Some(why));
        } else if let Some(seen) =
            raw.and(run.delivery_id.as_ref()).map_or(Ok(None), |id| store::seen_delivery(t, &a.id, id, &time::iso(now - store::KNOWN)))?
        {
            let by_body = run.delivery_id.as_ref().is_some_and(|id| id.starts_with(BY_BODY));
            let how = if by_body { " (it's known by its signed body)" } else { "" };
            ends(&mut run, AutomationRunStatus::Duplicate, Some(format!("Dropped: this delivery came before{how}")));
            run.batch_id = Some(seen);
        } else if raw.is_some() && *coalesce_seconds > 0 {
            let key = delivery::render(coalesce_key, &vars, delivery::Place::Title).0;
            let batch = store::pending_batch(t, &a.id, &key)?;
            run.batch_key = Some(key);
            if let Some(batch) = batch {
                run.payload = Some(payload);
                store::join_batch(t, &batch, &run)?;
                run.payload = None;
                run.batch_id = Some(batch);
                ends(&mut run, AutomationRunStatus::Coalesced, None);
            } else if store::pending_count(t, &a.id)? >= MAX_PENDING {
                too_many = true;
                ends(&mut run, AutomationRunStatus::Skipped, Some(format!("Turned away: {MAX_PENDING} coalesced runs are waiting already")));
            } else {
                run.status = AutomationRunStatus::Pending;
                run.payload = Some(payload);
                run.due_at = Some(time::iso(now + coalesce_seconds * 1000));
            }
        } else {
            run.payload = Some(payload);
        }
        store::insert_run(t, &run)?;
        changed(t, a);
        let starts = run.status == AutomationRunStatus::Running;
        Ok((run, starts, too_many))
    })?;
    if too_many {
        return Ok(Err(format!("{MAX_PENDING} coalesced runs are waiting already")));
    }
    if !starts {
        return Ok(Ok(run));
    }
    let going = start(app, a, &run, Some(d));
    // A test shows what came of it; a webhook is answered at once.
    Ok(Ok(if raw.is_none() { going.await.map_err(|e| defect(e.to_string()))?? } else { run }))
}
const BY_BODY: &str = "body-sha256:";

/// The owner a call names.
pub fn owner<'a>(project: Option<&'a String>, profile: Option<&'a String>) -> Res<Owner<'a>> {
    let none = || invalid("project_id", "give project_id (a project's automations) or profile_id (a profile's routines)");
    project.map(|p| Owner::Project(p)).or(profile.map(|p| Owner::Profile(p))).ok_or_else(none)
}

/// Why something isn't there, as a run's detail says it.
fn why(e: &Error) -> String {
    match e {
        Error::NotFound { what, .. } => format!("the {what} is gone"),
        other => other.text(),
    }
}
