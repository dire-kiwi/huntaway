//! A project's automations and a profile's routines (apps/server/src/automations/Automations.ts, act.ts, receive.ts):
//! adding, changing and deleting them, what the board shows of them, running one (its guards and its action) and
//! taking a webhook delivery. The scheduler (`scheduler.rs`), the webhook route (`webhooks.rs`), the RPCs and the board
//! tools call in here; routines (`routines.rs`) are the profile's side.

use std::collections::HashSet;
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::atomic::{AtomicI64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use hmac::{Hmac, Mac};
use huntaway_board::{Areas, Fail};
use huntaway_platform::changes::Actor;
use huntaway_platform::db::Db;
use huntaway_protocol::contracts::{
    Action, ActionInput, ActiveHours, Automation, AutomationList, AutomationPatch, AutomationRun,
    AutomationRunTask, AutomationRuns, AutomationRunsLatestDelivery, ConflictReason, HostTimeZone,
    NewAutomation, NewTask, Task, TaskKind, TaskType, Trigger, TriggerInput,
};
use huntaway_protocol::errors::RpcError;
use huntaway_runs::queue::Outgoing;
use huntaway_store::rows::automation::{self as rows, AutomationRow, RunRow};
use huntaway_store::rows::task::MessageSource;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::sync::Notify;

use super::delivery::{
    Delivery, Out, Vars, delivery_id, event_label, event_of, failed_filter, names_history, render,
    signature_bytes, sorted_json, takes_ping, untrusted_note,
};
use super::host::RoutineHost;
use super::model::{
    self, DEDUPE_DAYS, KEEP_RECENT, MAX_PENDING, OwnerKind, check_action, check_active_hours,
    check_budget, check_name, check_precheck, check_secret, check_trigger, hook_path,
};
use super::precheck::{
    RunStopped, SINCE_USER_MESSAGE_ENV, failed, failed_with, run_precheck, skipped,
};
use super::schedule::{
    self, DAY, MINUTE, Zone, active_contains, active_text, format_local, iso_of, next_run,
    parse_time, time_zone_of,
};

/// Variables over the server's environment (None removes one).
pub type Env = Vec<(String, Option<String>)>;

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// The time now, swappable for tests (`Clock`, `TestClock`).
pub trait Clock: Send + Sync {
    fn now_ms(&self) -> i64;
}

/// The system's clock.
pub struct SystemClock;

impl Clock for SystemClock {
    fn now_ms(&self) -> i64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0)
    }
}

/// A clock tests set and move on.
#[derive(Default)]
pub struct TestClock(AtomicI64);

impl TestClock {
    pub fn at(t: i64) -> TestClock {
        TestClock(AtomicI64::new(t))
    }
    pub fn set(&self, t: i64) {
        self.0.store(t, Ordering::SeqCst)
    }
    pub fn advance(&self, ms: i64) {
        self.0.fetch_add(ms, Ordering::SeqCst);
    }
}

impl Clock for TestClock {
    fn now_ms(&self) -> i64 {
        self.0.load(Ordering::SeqCst)
    }
}

/// Why a message wasn't sent, as the runs area refused it: its reason (a `SendRefused`'s or a `Conflict`'s literal,
/// an `Invalid`'s text), its detail, and its tag.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct SendFail {
    pub reason: Option<String>,
    pub detail: Option<String>,
    pub tag: String,
}

impl SendFail {
    /// act.ts's `why`: the reason, else the detail, else what's gone, else the tag.
    pub fn why(&self) -> String {
        self.reason
            .clone()
            .or_else(|| self.detail.clone())
            .unwrap_or_else(|| match self.tag.as_str() {
                "ProjectNotFound" => "the project is gone".into(),
                "TaskNotFound" => "the task is gone".into(),
                t => t.to_owned(),
            })
    }

    /// A board error as act.ts's `why` reads it.
    pub fn of_fail(f: &Fail) -> SendFail {
        match f {
            Fail::Defect(d) => SendFail {
                tag: "Defect".into(),
                detail: Some(d.clone()),
                reason: None,
            },
            Fail::Error(e) => SendFail::of_rpc(e),
        }
    }

    pub fn of_rpc(e: &RpcError) -> SendFail {
        match e {
            RpcError::Invalid { reason, .. } => SendFail {
                reason: Some(reason.clone()),
                detail: None,
                tag: "Invalid".into(),
            },
            RpcError::Conflict { reason, detail } => SendFail {
                reason: Some(reason.as_str().to_owned()),
                detail: Some(detail.clone()),
                tag: "Conflict".into(),
            },
            RpcError::NotFound { what, .. } => SendFail {
                reason: None,
                detail: None,
                tag: match what.as_str() {
                    "project" => "ProjectNotFound".into(),
                    "task" => "TaskNotFound".into(),
                    other => format!("{other}NotFound"),
                },
            },
            other => SendFail {
                reason: None,
                detail: None,
                tag: other.tag().to_owned(),
            },
        }
    }
}

/// What sends a message to a task's agent (the runs area's `Runs.send`).
pub trait Messenger: Send + Sync {
    fn send<'a>(&'a self, task: &'a str, message: Outgoing) -> BoxFuture<'a, Result<(), SendFail>>;
}

/// `Runs.send`, as the automations use it.
pub struct RunsMessenger(pub Arc<huntaway_runs::service::Runs>);

impl Messenger for RunsMessenger {
    fn send<'a>(&'a self, task: &'a str, message: Outgoing) -> BoxFuture<'a, Result<(), SendFail>> {
        Box::pin(async move {
            match self.0.send(task, message).await {
                Ok(_) => Ok(()),
                Err(huntaway_runs::service::RunsError::Refused(r)) => Err(SendFail {
                    reason: Some(r.reason.as_str().to_owned()),
                    detail: Some(r.detail.clone()),
                    tag: "SendRefused".into(),
                }),
                Err(huntaway_runs::service::RunsError::Board(f)) => Err(SendFail::of_fail(&f)),
            }
        })
    }
}

/// What an automation belongs to: a project, or (a routine) a profile.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Owner {
    Project(String),
    Profile(String),
}

/// An automation as it's kept, with its trigger, action and active hours read.
#[derive(Debug, Clone, PartialEq)]
pub struct Stored {
    pub row: AutomationRow,
    pub trigger: Trigger,
    pub action: Action,
    pub active_hours: Option<ActiveHours>,
}

impl Stored {
    /// A row read leniently: one whose trigger or action doesn't read (written by something else) is none.
    pub fn of(row: AutomationRow) -> Option<Stored> {
        let trigger = huntaway_protocol::json_text::from_str::<TriggerInput>(&row.trigger).ok()?;
        let action = huntaway_protocol::json_text::from_str::<ActionInput>(&row.action).ok()?;
        let active_hours = row
            .active_hours
            .as_deref()
            .and_then(|h| huntaway_protocol::json_text::from_str::<ActiveHours>(h).ok());
        Some(Stored {
            trigger: model::stored_trigger(trigger),
            action: model::stored_action(action),
            active_hours,
            row,
        })
    }

    pub fn id(&self) -> &str {
        &self.row.id
    }

    pub fn is_routine(&self) -> bool {
        self.row.project_id.is_none()
    }

    pub fn has_secret(&self) -> bool {
        self.row.secret.as_deref().is_some_and(|s| !s.is_empty())
    }
}

/// A delivery from outside: its body as sent, and its `X-Hub-Signature-256`.
#[derive(Debug, Clone)]
pub struct Raw {
    pub body: Vec<u8>,
    pub signature: Option<String>,
}

/// Why a delivery wasn't taken.
#[derive(Debug, Clone, PartialEq)]
pub enum ReceiveError {
    /// Too many coalesced runs of the automation are waiting (the delivery is recorded as skipped): a 429.
    TooManyWaiting(String),
    Fail(Fail),
}

impl From<Fail> for ReceiveError {
    fn from(f: Fail) -> Self {
        ReceiveError::Fail(f)
    }
}

/// What the automations are built over.
pub struct Parts {
    pub db: Arc<Db>,
    pub areas: Arc<Areas>,
    pub clock: Arc<dyn Clock>,
    pub zone: Zone,
    /// The agents' environment over the server's (None removes a variable): a precheck runs in it.
    pub agent_env: Vec<(String, Option<String>)>,
    pub home: PathBuf,
    pub host_id: String,
    pub host_name: String,
    /// The permission prompts: deleting an automation expires the requests to change it.
    pub permissions: Option<Arc<huntaway_runs::permissions::Permissions>>,
    pub threads: Arc<huntaway_threads::threads::Threads>,
}

/// The automations area.
pub struct Automations {
    pub db: Arc<Db>,
    pub areas: Arc<Areas>,
    pub clock: Arc<dyn Clock>,
    pub zone: Zone,
    pub agent_env: Vec<(String, Option<String>)>,
    pub home: PathBuf,
    pub host: RoutineHost,
    pub permissions: Option<Arc<huntaway_runs::permissions::Permissions>>,
    pub threads: Arc<huntaway_threads::threads::Threads>,
    pub readers: huntaway_threads::readers::ThreadReaders,
    pub run_repo: huntaway_runs::repo::RunRepo,
    messenger: OnceLock<Arc<dyn Messenger>>,
    /// Fresh-thread routines past the check that their last thread is over and not yet with a thread of their own.
    pub(crate) starting: Mutex<HashSet<String>>,
    /// The automations whose scheduled or coalesced run is under way: another of theirs waits for it.
    pub(crate) in_flight: Mutex<HashSet<String>>,
    /// Runs going on by themselves, and what `idle` waits on.
    background: AtomicUsize,
    settled: Notify,
    /// Deliveries taken in the last minute, by bucket: their times.
    pub(crate) recent: Mutex<std::collections::HashMap<String, Vec<i64>>>,
}

fn invalid<A>(field: &str, reason: &str) -> Result<A, Fail> {
    Err(Fail::Error(RpcError::invalid(field, reason)))
}

fn not_found<A>(what: &str, id: &str) -> Result<A, Fail> {
    Err(Fail::Error(RpcError::not_found(what, id)))
}

fn random_hex(n: usize) -> String {
    let mut b = vec![0u8; n];
    let _ = getrandom::fill(&mut b);
    super::delivery::hex_of(&b)
}

/// What made a run.
fn how_of(source: &str, ev: Option<&str>) -> String {
    match (source, ev) {
        ("schedule", _) => "on its schedule".into(),
        ("webhook", Some(e)) => format!("from a webhook delivery ({e})"),
        ("webhook", None) => "from a webhook delivery".into(),
        (_, Some(e)) => format!("from a test delivery ({e}) on the board"),
        _ => "by hand, from the board".into(),
    }
}

fn money(n: f64) -> String {
    format!("${n:.2}")
}

/// Releases a place in a set when dropped.
struct Place<'a> {
    set: &'a Mutex<HashSet<String>>,
    id: String,
}

impl Drop for Place<'_> {
    fn drop(&mut self) {
        self.set
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.id);
    }
}

/// Takes `id`'s place in `set`; None if it's there already.
fn take<'a>(set: &'a Mutex<HashSet<String>>, id: &str) -> Option<Place<'a>> {
    let mut all = set.lock().unwrap_or_else(|e| e.into_inner());
    all.insert(id.to_owned()).then(|| Place {
        set,
        id: id.to_owned(),
    })
}

impl Automations {
    pub fn new(p: Parts) -> Arc<Automations> {
        let host = RoutineHost::new(p.db.clone(), p.host_id.clone(), p.host_name.clone());
        Arc::new(Automations {
            readers: huntaway_threads::readers::ThreadReaders::new(p.db.clone()),
            run_repo: huntaway_runs::repo::RunRepo::new(p.db.clone()),
            db: p.db,
            areas: p.areas,
            clock: p.clock,
            zone: p.zone,
            agent_env: p.agent_env,
            home: p.home,
            host,
            permissions: p.permissions,
            threads: p.threads,
            messenger: OnceLock::new(),
            starting: Mutex::new(HashSet::new()),
            in_flight: Mutex::new(HashSet::new()),
            background: AtomicUsize::new(0),
            settled: Notify::new(),
            recent: Mutex::new(Default::default()),
        })
    }

    /// The runs area's sending, once it's built.
    pub fn set_messenger(&self, m: Arc<dyn Messenger>) {
        let _ = self.messenger.set(m);
    }

    pub(crate) async fn send(&self, task: &str, message: Outgoing) -> Result<(), SendFail> {
        match self.messenger.get() {
            Some(m) => m.send(task, message).await,
            None => Err(SendFail {
                reason: Some("no_agents".into()),
                detail: Some("this host runs no agents".into()),
                tag: "SendRefused".into(),
            }),
        }
    }

    pub fn now(&self) -> i64 {
        self.clock.now_ms()
    }

    pub fn now_iso(&self) -> String {
        iso_of(self.now())
    }

    /// The host's time zone now.
    pub fn time_zone(&self) -> HostTimeZone {
        time_zone_of(&self.zone, self.now())
    }

    /// An automation (or its runs) changed: `automations_changed`.
    pub fn changed(&self, a: &AutomationRow) {
        self.db.events().emit(
            "automations_changed",
            [
                ("project_id".to_owned(), json!(a.project_id)),
                ("profile_id".to_owned(), json!(a.profile_id)),
                ("automation_id".to_owned(), json!(a.id)),
            ],
        );
    }

    pub fn get_row(&self, id: &str) -> Result<Option<Stored>, Fail> {
        Ok(self.db.read(|c| rows::get(c, id))?.and_then(Stored::of))
    }

    /// It as it's kept (with its token and secret).
    pub fn stored(&self, id: &str) -> Result<Stored, Fail> {
        self.get_row(id)?
            .map_or_else(|| not_found("automation", id), Ok)
    }

    /// A project's automations, as kept.
    pub fn list_stored(&self, project: &str) -> Result<Vec<Stored>, Fail> {
        Ok(self
            .db
            .read(|c| rows::list(c, project))?
            .into_iter()
            .filter_map(Stored::of)
            .collect())
    }

    /// A profile's routines, as kept.
    pub fn routines_stored(&self, profile: &str) -> Result<Vec<Stored>, Fail> {
        Ok(self
            .db
            .read(|c| rows::list_routines(c, profile))?
            .into_iter()
            .filter_map(Stored::of)
            .collect())
    }

    pub fn task(&self, id: &str) -> Result<Option<Task>, Fail> {
        self.db.read(|c| huntaway_board::tasks::repo::get(c, id))
    }

    /// A run as the board shows it, with its task and its cost so far.
    pub fn run_wire(&self, r: &RunRow) -> Result<AutomationRun, Fail> {
        let mut cost = r.cost_usd;
        let mut task = None;
        if let Some(t) = r
            .task_id
            .as_deref()
            .map(|t| self.task(t))
            .transpose()?
            .flatten()
        {
            task = Some(AutomationRunTask {
                key: t.key.clone(),
                title: t.title.clone(),
                status: t.status,
                running: t.running,
            });
            if cost.is_none() && t.kind == TaskKind::Task && t.task_type == Some(TaskType::Routine)
            {
                cost = Some(t.cost_usd);
            }
        }
        if cost.is_none() {
            cost = self.db.read(|c| rows::share_so_far(c, &r.id))?;
        }
        fn parse<T: serde::de::DeserializeOwned>(v: &str) -> Result<T, serde_json::Error> {
            serde_json::from_value(Value::String(v.to_owned()))
        }
        Ok(AutomationRun {
            id: r.id.clone(),
            automation_id: r.automation_id.clone(),
            source: parse(&r.source).map_err(|e| Fail::Defect(e.to_string()))?,
            status: parse(&r.status).map_err(|e| Fail::Defect(e.to_string()))?,
            detail: r.detail.clone(),
            outcome: r.outcome.as_deref().and_then(|o| parse(o).ok()),
            cost_usd: cost,
            task_id: r.task_id.clone(),
            delivery_id: r.delivery_id.clone(),
            event: r.event.clone(),
            count: r.count,
            batch_id: r.batch_id.clone(),
            due_at: r.due_at.clone(),
            created_at: r.created_at.clone(),
            finished_at: r.finished_at.clone(),
            task,
        })
    }

    /// What an automation's runs today (in the host's zone) have cost, those still working as far as they've got.
    pub fn spent_today(&self, automation: &str, now: i64) -> Result<f64, Fail> {
        let since = iso_of(schedule::day_start(&self.zone, now));
        Ok(self.db.read(|c| rows::spent(c, automation, Some(&since)))?)
    }

    /// It as the board shows it: its costs, its webhook's path and whether it has a secret, and its latest run.
    pub fn wire(&self, a: &Stored) -> Result<Automation, Fail> {
        let last = self
            .db
            .read(|c| rows::runs(c, a.id(), 1))?
            .into_iter()
            .next();
        let webhook = matches!(a.trigger, Trigger::Webhook { .. });
        Ok(Automation {
            id: a.row.id.clone(),
            profile_id: a.row.profile_id.clone(),
            project_id: a.row.project_id.clone(),
            name: a.row.name.clone(),
            enabled: a.row.enabled,
            trigger: a.trigger.clone(),
            action: a.action.clone(),
            active_hours: a.active_hours.clone(),
            precheck: a.row.precheck.clone(),
            budget_usd: a.row.budget_usd,
            next_run_at: a.row.next_run_at.clone(),
            last_run_at: a.row.last_run_at.clone(),
            created_at: a.row.created_at.clone(),
            updated_at: a.row.updated_at.clone(),
            cost_usd: self.db.read(|c| rows::spent(c, a.id(), None))?,
            cost_today_usd: self.spent_today(a.id(), self.now())?,
            hook_path: webhook.then(|| hook_path(&a.row.id, &a.row.token)),
            has_secret: webhook.then(|| a.has_secret()),
            last_run: last.map(|r| self.run_wire(&r)).transpose()?,
        })
    }

    /// It as the board tools show it (the TypeScript's object, in its key order, not the wire's).
    pub fn tool_json(&self, a: &Stored) -> Result<serde_json::Map<String, Value>, Fail> {
        let w = self.wire(a)?;
        let mut o = serde_json::Map::new();
        let mut put = |k: &str, v: Value| {
            o.insert(k.to_owned(), v);
        };
        put("id", json!(w.id));
        put("profile_id", json!(w.profile_id));
        put("project_id", json!(w.project_id));
        put("name", json!(w.name));
        put("enabled", json!(w.enabled));
        put(
            "trigger",
            serde_json::to_value(&w.trigger).unwrap_or(Value::Null),
        );
        put(
            "action",
            serde_json::to_value(&w.action).unwrap_or(Value::Null),
        );
        put("next_run_at", json!(w.next_run_at));
        put("last_run_at", json!(w.last_run_at));
        put(
            "active_hours",
            serde_json::to_value(&w.active_hours).unwrap_or(Value::Null),
        );
        put("precheck", json!(w.precheck));
        put("budget_usd", json!(w.budget_usd));
        put("created_at", json!(w.created_at));
        put("updated_at", json!(w.updated_at));
        put("cost_usd", json!(w.cost_usd));
        put("cost_today_usd", json!(w.cost_today_usd));
        if let Some(h) = &w.hook_path {
            put("hook_path", json!(h));
            put("has_secret", json!(w.has_secret));
        }
        put(
            "last_run",
            serde_json::to_value(&w.last_run).unwrap_or(Value::Null),
        );
        Ok(o)
    }

    /// A project's automations, or a profile's routines, with the host's time zone.
    pub fn list(&self, owner: &Owner) -> Result<AutomationList, Fail> {
        let found = match owner {
            Owner::Project(id) => {
                if self
                    .db
                    .read(|c| huntaway_store::rows::project::get(c, id))?
                    .is_none()
                {
                    return not_found("project", id);
                }
                self.list_stored(id)?
            }
            Owner::Profile(id) => {
                if self
                    .db
                    .read(|c| huntaway_store::rows::profile::get(c, id))?
                    .is_none()
                {
                    return not_found("profile", id);
                }
                self.routines_stored(id)?
            }
        };
        Ok(AutomationList {
            automations: found
                .iter()
                .map(|a| self.wire(a))
                .collect::<Result<_, _>>()?,
            time_zone: self.time_zone(),
        })
    }

    pub fn get(&self, id: &str) -> Result<Automation, Fail> {
        self.wire(&self.stored(id)?)
    }

    /// A message's task: one of the project's own tasks, never another project's.
    pub fn target_task(&self, project: &str, id: &str) -> Result<Task, RpcError> {
        let t = self
            .task(id)
            .map_err(|_| RpcError::invalid("action", "task not found"))?;
        match t {
            None => Err(RpcError::invalid("action", "task not found")),
            Some(t) if t.kind == TaskKind::Task && t.project_id.as_deref() == Some(project) => {
                Ok(t)
            }
            Some(_) => Err(RpcError::invalid(
                "action",
                "an automation can only send messages to tasks in its own project",
            )),
        }
    }

    /// The configs a project's tasks may use: its own if it has any, else its profile's, that exist.
    pub fn project_configs(&self, project: &str) -> Result<Option<Vec<String>>, Fail> {
        self.db.read(|c| {
            let Some(facts) = huntaway_board::tasks::repo::project(c, project)? else {
                return Ok(None);
            };
            let ids = huntaway_board::tasks::repo::configs(c, &facts.profile_id, Some(&facts))?;
            Ok(Some(ids))
        })
    }

    /// An action as it's stored, checked against its owner (the project's tasks and configs).
    pub fn action_of(&self, owner: &Owner, input: &ActionInput) -> Result<Action, Fail> {
        let kind = match owner {
            Owner::Project(_) => OwnerKind::Project,
            Owner::Profile(_) => OwnerKind::Routine,
        };
        let checked = check_action(kind, input)?;
        let Owner::Project(project) = owner else {
            return Ok(checked);
        };
        match checked {
            Action::MessageAssistant { .. } => Ok(checked),
            Action::SendToTask { task_id, message } => {
                let t = self.target_task(project, &task_id)?;
                Ok(Action::SendToTask {
                    task_id: t.id,
                    message,
                })
            }
            Action::CreateTask {
                title,
                description,
                task_type,
                labels,
                claude_config_id,
                model,
                effort,
                status,
                start,
            } => {
                let Some(configs) = self.project_configs(project)? else {
                    return invalid("action", "the project is gone");
                };
                if let Some(given) = &claude_config_id
                    && !configs.contains(given)
                {
                    return invalid(
                        "action",
                        "claude_config_id must be one of the project's (or profile's) Claude configs",
                    );
                }
                Ok(Action::CreateTask {
                    title,
                    description,
                    task_type,
                    labels,
                    claude_config_id: claude_config_id.or_else(|| configs.first().cloned()),
                    model,
                    effort,
                    status,
                    start,
                })
            }
        }
    }

    /// When a schedule that's on and has just been set (or turned on) first runs: an `at` that's passed can't be, nor
    /// one whose times never fall in its active hours.
    fn first_run(
        &self,
        trigger: &Trigger,
        active: Option<&ActiveHours>,
        at: i64,
    ) -> Result<Option<String>, Fail> {
        let next = next_run(trigger, active, at, &self.zone);
        match (next, trigger) {
            (None, Trigger::At { .. }) => {
                invalid("trigger", "its time (at) has passed: give it one to come")
            }
            (None, Trigger::Webhook { .. }) => Ok(None),
            (None, _) => invalid(
                "active_hours",
                "its schedule never falls in its active hours, so it would never run",
            ),
            (Some(n), _) => Ok(Some(iso_of(n))),
        }
    }

    /// Adds one, checked: its action only makes tasks in its project, with its configs, and only messages its tasks; a
    /// routine only messages its profile's assistant (`Conflict` when that assistant runs on another host).
    pub fn create(&self, owner: &Owner, input: &NewAutomation) -> Result<Stored, Fail> {
        let t = self.now();
        let profile = match owner {
            Owner::Project(id) => match self
                .db
                .read(|c| huntaway_store::rows::project::get(c, id))?
            {
                None => return not_found("project", id),
                Some(p) => p.profile_id,
            },
            Owner::Profile(id) => {
                if self
                    .db
                    .read(|c| huntaway_store::rows::profile::get(c, id))?
                    .is_none()
                {
                    return not_found("profile", id);
                }
                if let Some(why) = self.host.elsewhere(id)? {
                    return Err(Fail::Error(RpcError::Conflict {
                        reason: ConflictReason::InUse,
                        detail: why,
                    }));
                }
                id.clone()
            }
        };
        let name = check_name(Some(&input.name))?;
        let trigger = check_trigger(&input.trigger, t, &self.zone)?;
        let action = self.action_of(owner, &input.action)?;
        let enabled = input.enabled.unwrap_or(true);
        let secret = check_secret(input.secret.as_ref().and_then(|s| s.as_deref()))?;
        let active = check_active_hours(input.active_hours.as_ref().and_then(|h| h.as_ref()))?;
        let precheck = check_precheck(input.precheck.as_ref().and_then(|p| p.as_deref()))?;
        let budget = check_budget(input.budget_usd.flatten())?;
        let next = if enabled {
            self.first_run(&trigger, active.as_ref(), t)?
        } else {
            None
        };
        let at = iso_of(t);
        let row = AutomationRow {
            id: huntaway_board::new_id(),
            profile_id: profile,
            project_id: match owner {
                Owner::Project(id) => Some(id.clone()),
                Owner::Profile(_) => None,
            },
            name,
            enabled,
            trigger: sorted_json(&serde_json::to_value(&trigger).unwrap_or(Value::Null)),
            action: sorted_json(&serde_json::to_value(&action).unwrap_or(Value::Null)),
            token: random_hex(32),
            secret,
            next_run_at: next,
            last_run_at: None,
            // As the active hours' schema writes them (start, end, weekdays).
            active_hours: active.as_ref().map(|h| {
                huntaway_runs::permissions::js::stringify(
                    &serde_json::to_value(h).unwrap_or(Value::Null),
                )
            }),
            precheck,
            budget_usd: budget,
            created_at: at.clone(),
            updated_at: at,
        };
        self.db.tx(|tx| rows::insert(tx, &row))?;
        self.changed(&row);
        Ok(Stored {
            trigger,
            action,
            active_hours: active,
            row,
        })
    }

    /// Changes what's given; a schedule starts over from now when it's turned on or changed.
    pub fn update(&self, id: &str, patch: &AutomationPatch) -> Result<Stored, Fail> {
        let t = self.now();
        let a = self.stored(id)?;
        let owner = match &a.row.project_id {
            None => Owner::Profile(a.row.profile_id.clone()),
            Some(p) => Owner::Project(p.clone()),
        };
        if let Owner::Project(p) = &owner
            && self
                .db
                .read(|c| huntaway_store::rows::project::get(c, p))?
                .is_none()
        {
            return not_found("project", p);
        }
        let name = match &patch.name {
            None => a.row.name.clone(),
            Some(n) => check_name(Some(n))?,
        };
        let trigger = match &patch.trigger {
            None => a.trigger.clone(),
            Some(tr) => check_trigger(tr, t, &self.zone)?,
        };
        let action = match &patch.action {
            None => a.action.clone(),
            Some(x) => self.action_of(&owner, x)?,
        };
        let enabled = patch.enabled.unwrap_or(a.row.enabled);
        let secret = match &patch.secret {
            None => a.row.secret.clone(),
            Some(s) => check_secret(s.as_deref())?,
        };
        let token = if patch.rotate_token == Some(true) {
            random_hex(32)
        } else {
            a.row.token.clone()
        };
        let active = match &patch.active_hours {
            None => a.active_hours.clone(),
            Some(h) => check_active_hours(h.as_ref())?,
        };
        let precheck = match &patch.precheck {
            None => a.row.precheck.clone(),
            Some(p) => check_precheck(p.as_deref())?,
        };
        let budget = match patch.budget_usd {
            None => a.row.budget_usd,
            Some(b) => check_budget(b)?,
        };
        let same = |x: &Value, y: &Value| sorted_json(x) == sorted_json(y);
        let tj = |v: &Trigger| serde_json::to_value(v).unwrap_or(Value::Null);
        let hj = |v: &Option<ActiveHours>| serde_json::to_value(v).unwrap_or(Value::Null);
        let next = if !enabled {
            None
        } else if enabled != a.row.enabled
            || !same(&tj(&trigger), &tj(&a.trigger))
            || !same(&hj(&active), &hj(&a.active_hours))
        {
            self.first_run(&trigger, active.as_ref(), t)?
        } else {
            a.row.next_run_at.clone()
        };
        let row = AutomationRow {
            name,
            enabled,
            trigger: sorted_json(&tj(&trigger)),
            action: sorted_json(&serde_json::to_value(&action).unwrap_or(Value::Null)),
            secret,
            token,
            next_run_at: next,
            active_hours: active
                .as_ref()
                .map(|h| sorted_json(&serde_json::to_value(h).unwrap_or(Value::Null))),
            precheck,
            budget_usd: budget,
            updated_at: self.now_iso(),
            ..a.row.clone()
        };
        self.db.tx(|tx| rows::update(tx, &row))?;
        let after = self.stored(id)?;
        self.changed(&after.row);
        Ok(after)
    }

    /// Deletes it with its runs; agents asking to change it are told it's gone.
    pub fn delete(&self, id: &str) -> Result<Stored, Fail> {
        let a = self.stored(id)?;
        self.db.tx(|tx| rows::delete(tx, a.id()))?;
        if let Some(p) = &self.permissions
            && let Err(e) = p.expire_for(&huntaway_runs::permissions::ExpireScope::Automation(
                a.row.id.clone(),
            ))
        {
            tracing::error!(
                module = "automations",
                "automation {}: expiring its requests: {e:?}",
                a.id()
            );
        }
        self.changed(&a.row);
        Ok(a)
    }

    /// Whether `signature` (`sha256=<hex>`) is the HMAC-SHA256 of `body` with `secret`, as GitHub signs.
    pub fn signed(&self, secret: &str, body: &[u8], signature: Option<&str>) -> bool {
        let Some(tag) = signature_bytes(signature) else {
            return false;
        };
        let Ok(mut mac) = Hmac::<Sha256>::new_from_slice(secret.as_bytes()) else {
            return false;
        };
        mac.update(body);
        mac.verify_slice(&tag).is_ok()
    }

    fn latest_delivery(&self, id: &str) -> Result<Option<Delivery>, Fail> {
        Ok(self
            .db
            .read(|c| rows::latest_payload(c, id))?
            .and_then(|p| Delivery::from_json(&p)))
    }

    /// Its latest runs and deliveries, newest first, and the latest delivery's body and event.
    pub fn runs(&self, id: &str) -> Result<AutomationRuns, Fail> {
        let a = self.stored(id)?;
        let shown = self
            .db
            .read(|c| rows::runs(c, a.id(), KEEP_RECENT))?
            .iter()
            .map(|r| self.run_wire(r))
            .collect::<Result<_, _>>()?;
        let d = self.latest_delivery(a.id())?;
        Ok(AutomationRuns {
            runs: shown,
            latest_delivery: d.map(|d| AutomationRunsLatestDelivery {
                event: event_of(&d),
                body: d.body,
            }),
        })
    }

    /// Runs it now, on or off (a webhook's: a test delivery, through its filters only). The run once it's over.
    pub async fn run_now(
        self: &Arc<Self>,
        id: &str,
        payload: Option<Value>,
        event: Option<String>,
    ) -> Result<AutomationRun, Fail> {
        let a = self.stored(id)?;
        if matches!(a.trigger, Trigger::Webhook { .. }) {
            let given = match payload.filter(|p| !p.is_null()) {
                Some(p) => Delivery::test(p),
                None => self
                    .latest_delivery(a.id())?
                    .unwrap_or_else(|| Delivery::test(json!({}))),
            };
            let mut headers = given.headers.clone();
            let e = huntaway_prompts::js::trim(event.as_deref().unwrap_or("")).to_owned();
            if !e.is_empty() {
                headers.insert("x-github-event".into(), Value::String(e));
            }
            // The same delivery id would be a duplicate of the real one.
            for h in ["x-github-delivery", "x-delivery-id", "idempotency-key"] {
                headers.shift_remove(h);
            }
            let delivery = Delivery { headers, ..given };
            let run = match self.receive(&a, &delivery, None).await {
                Ok(r) => r,
                Err(ReceiveError::Fail(f)) => return Err(f),
                Err(ReceiveError::TooManyWaiting(r)) => return Err(Fail::Defect(r)),
            };
            return self.run_wire(&run);
        }
        let run = RunRow::new(
            &huntaway_board::new_id(),
            a.id(),
            "manual",
            "running",
            &self.now_iso(),
        );
        self.db.tx(|tx| rows::insert_run(tx, &run))?;
        let ended = self
            .spawn_action(a, run.id.clone(), "manual".into(), None, 1)
            .await
            .ok()
            .flatten();
        self.run_wire(&ended.unwrap_or(run))
    }

    /// `run_action` in the background, so a request given up on can't cut it short.
    pub fn spawn_action(
        self: &Arc<Self>,
        a: Stored,
        run: String,
        source: String,
        delivery: Option<Delivery>,
        count: i64,
    ) -> tokio::task::JoinHandle<Option<RunRow>> {
        let this = self.clone();
        self.background.fetch_add(1, Ordering::SeqCst);
        tokio::spawn(async move {
            let out = this
                .run_action(&a, &run, &source, delivery.as_ref(), count)
                .await;
            this.background.fetch_sub(1, Ordering::SeqCst);
            this.settled.notify_waiters();
            out
        })
    }

    /// Waits until the runs going on by themselves are over (tests).
    pub async fn idle(&self) {
        loop {
            let settled = self.settled.notified();
            if self.background.load(Ordering::SeqCst) == 0 {
                return;
            }
            settled.await;
        }
    }

    /// A webhook delivery to `a` (`raw`: from outside, with its body and signature header; None: the board's test). One
    /// from outside that runs is answered once its run is recorded (`running`) and goes on by itself.
    pub async fn receive(
        self: &Arc<Self>,
        a: &Stored,
        delivery: &Delivery,
        raw: Option<&Raw>,
    ) -> Result<RunRow, ReceiveError> {
        let now = self.now();
        let at = iso_of(now);
        let source = if raw.is_none() { "manual" } else { "webhook" };
        let Trigger::Webhook {
            filters,
            coalesce_seconds,
            coalesce_key,
        } = &a.trigger
        else {
            return Err(Fail::Defect("not a webhook".into()).into());
        };
        let mut run = RunRow::new(&huntaway_board::new_id(), a.id(), source, "running", &at);
        run.delivery_id = delivery_id(delivery);
        run.event = event_label(delivery);
        let record = |run: &mut RunRow, status: &str, detail: String| -> Result<RunRow, Fail> {
            run.status = status.to_owned();
            run.detail = Some(detail);
            run.finished_at = (!matches!(status, "running" | "pending")).then(|| at.clone());
            self.db.tx(|tx| rows::insert_run(tx, run))?;
            self.changed(&a.row);
            Ok(run.clone())
        };
        let secret = a.row.secret.as_deref().filter(|s| !s.is_empty());
        if let Some(raw) = raw {
            if let Some(secret) = secret
                && !self.signed(secret, &raw.body, raw.signature.as_deref())
            {
                let why = if raw.signature.is_some() {
                    "its X-Hub-Signature-256 doesn't match the secret"
                } else {
                    "it isn't signed (no X-Hub-Signature-256)"
                };
                return Ok(record(&mut run, "rejected", format!("Rejected: {why}"))?);
            }
            // A signed delivery is known by its body, which the signature covers, and not by its id header.
            if secret.is_some() {
                run.delivery_id = Some(format!(
                    "body-sha256:{}",
                    super::delivery::hex_of(&Sha256::digest(&raw.body))
                ));
            }
            if !a.row.enabled {
                return Ok(record(
                    &mut run,
                    "skipped",
                    "Skipped: the automation is off".into(),
                )?);
            }
        }
        if event_of(delivery).as_deref() == Some("ping") && !filters.iter().any(takes_ping) {
            return Ok(record(
                &mut run,
                "filtered",
                "Ignored: GitHub's ping, sent when a webhook is added (a filter on event equal to ping takes it)".into(),
            )?);
        }
        let vars = Vars {
            automation: a.row.name.clone(),
            source: source.into(),
            delivery: Some(delivery),
            count: 1,
            now,
            zone: &self.zone,
            precheck: None,
            google: None,
            history: None,
        };
        if let Some(why) = failed_filter(filters, &vars) {
            return Ok(record(&mut run, "filtered", why)?);
        }
        let payload = delivery.to_json();
        let coalesce = raw.is_some() && *coalesce_seconds > 0;
        enum Recorded {
            Done,
            TooMany,
            Run,
        }
        let since = iso_of(now - DEDUPE_DAYS * DAY);
        let key = coalesce.then(|| render(coalesce_key, &vars, Out::Title).0);
        let recorded = self.db.tx(|tx| -> Result<Recorded, Fail> {
            if raw.is_some()
                && let Some(d) = &run.delivery_id
                && let Some(seen) = rows::seen_delivery(tx, a.id(), d, &since)?
            {
                let why = if d.starts_with("body-sha256:") {
                    "Dropped: this delivery came before (it's known by its signed body)"
                } else {
                    "Dropped: this delivery came before"
                };
                run.status = "duplicate".into();
                run.detail = Some(why.into());
                run.batch_id = Some(seen);
                run.finished_at = Some(at.clone());
                rows::insert_run(tx, &run)?;
                return Ok(Recorded::Done);
            }
            if let Some(key) = &key {
                run.batch_key = Some(key.clone());
                if let Some(batch) = rows::pending_batch(tx, a.id(), key)? {
                    // The batch runs with the latest delivery's values.
                    rows::join_batch(
                        tx,
                        &batch,
                        &payload,
                        run.delivery_id.as_deref(),
                        run.event.as_deref(),
                    )?;
                    run.status = "coalesced".into();
                    run.batch_id = Some(batch);
                    run.finished_at = Some(at.clone());
                    rows::insert_run(tx, &run)?;
                    return Ok(Recorded::Done);
                }
                if rows::pending_count(tx, a.id())? >= MAX_PENDING {
                    run.status = "skipped".into();
                    run.detail = Some(format!(
                        "Turned away: {MAX_PENDING} coalesced runs are waiting already"
                    ));
                    run.finished_at = Some(at.clone());
                    rows::insert_run(tx, &run)?;
                    return Ok(Recorded::TooMany);
                }
                run.status = "pending".into();
                run.payload = Some(payload.clone());
                run.due_at = Some(iso_of(now + coalesce_seconds * 1000));
                rows::insert_run(tx, &run)?;
                return Ok(Recorded::Done);
            }
            run.payload = Some(payload.clone());
            rows::insert_run(tx, &run)?;
            Ok(Recorded::Run)
        })?;
        self.changed(&a.row);
        match recorded {
            Recorded::TooMany => Err(ReceiveError::TooManyWaiting(format!(
                "{MAX_PENDING} coalesced runs are waiting already"
            ))),
            Recorded::Done => Ok(run),
            Recorded::Run => {
                let handle = self.spawn_action(
                    a.clone(),
                    run.id.clone(),
                    source.into(),
                    Some(delivery.clone()),
                    1,
                );
                // The board's test delivery waits for how it went.
                if raw.is_none() {
                    return Ok(handle.await.ok().flatten().unwrap_or(run));
                }
                Ok(run)
            }
        }
    }

    // ---- running one (act.ts) ----

    /// Where a precheck runs, and its environment.
    fn precheck_place(&self, a: &Stored, now: i64) -> Result<(String, Env), RunStopped> {
        let cant = |e: &str| failed(format!("couldn't run its precheck: {e}"));
        if let Some(project) = &a.row.project_id {
            let p = self
                .db
                .read(|c| huntaway_store::rows::project::get(c, project))
                .ok()
                .flatten()
                .ok_or_else(|| cant("the project is gone"))?;
            let home = self.home.display().to_string();
            return Ok((
                huntaway_board::projects::expand_tilde(&p.repo_path, &home),
                self.agent_env.clone(),
            ));
        }
        let assistant = self
            .host
            .assistant(&a.row.profile_id)
            .map_err(|e| cant(&e))?;
        let dir = self.host.workspace(&assistant).map_err(|e| cant(&e))?;
        let mut env = self.agent_env.clone();
        if let Some(wrote) = self.user_last_wrote(&assistant.id) {
            env.push((
                SINCE_USER_MESSAGE_ENV.into(),
                Some(((now - wrote).max(0) / MINUTE).to_string()),
            ));
        }
        Ok((dir, env))
    }

    /// What a run checks before it does anything; what its precheck printed, if it has one.
    async fn guards(
        &self,
        a: &Stored,
        source: &str,
        now: i64,
    ) -> Result<Option<String>, RunStopped> {
        if a.is_routine()
            && let Some(why) = self
                .host
                .elsewhere(&a.row.profile_id)
                .map_err(|e| failed(format!("{e:?}")))?
        {
            return Err(failed(why));
        }
        let by_hand = source == "manual";
        if !by_hand
            && !matches!(a.trigger, Trigger::At { .. })
            && let Some(hours) = &a.active_hours
            && !active_contains(hours, now, &self.zone)
        {
            return Err(skipped(format!(
                "Skipped: outside its active hours ({})",
                active_text(hours)
            )));
        }
        if !by_hand && let Some(budget) = a.row.budget_usd {
            let spent = self
                .spent_today(a.id(), now)
                .map_err(|e| failed(format!("{e:?}")))?;
            if spent >= budget {
                return Err(skipped(format!(
                    "Skipped: over budget (its runs today cost {}, and its budget is {} a day)",
                    money(spent),
                    money(budget)
                )));
            }
        }
        if !by_hand
            && let Some(t) = self
                .still_running(a)
                .map_err(|e| failed(format!("{e:?}")))?
        {
            return Err(skipped(format!(
                "Skipped: its last run (A-{}) is still going",
                t.number
            )));
        }
        let Some(command) = &a.row.precheck else {
            return Ok(None);
        };
        let (dir, env) = self.precheck_place(a, now)?;
        run_precheck(&env, command, &dir).await.map(Some)
    }

    /// The task the action made or messaged; or why it couldn't.
    async fn act_on(
        &self,
        a: &Stored,
        run: &str,
        vars: &Vars<'_>,
        ev: Option<&str>,
    ) -> Result<String, RunStopped> {
        let how = how_of(&vars.source, ev);
        let Some(project_id) = &a.row.project_id else {
            let Action::MessageAssistant { message, mode } = &a.action else {
                return Err(failed("a routine can only message the assistant"));
            };
            return self.message(a, run, vars, &how, message, *mode).await;
        };
        let project = self
            .db
            .read(|c| huntaway_store::rows::project::get(c, project_id))
            .ok()
            .flatten()
            .ok_or_else(|| failed("the project is gone"))?;
        if project.archived_at.is_some() {
            return Err(failed("the project is archived"));
        }
        match &a.action {
            Action::MessageAssistant { .. } => {
                Err(failed("message_assistant is for a profile's routines"))
            }
            Action::CreateTask {
                title,
                description,
                task_type,
                labels,
                claude_config_id,
                model,
                effort,
                status,
                start,
            } => {
                let (rendered, title_untrusted) = render(title, vars, Out::Title);
                let title = if rendered.is_empty() {
                    format!("{} ({})", a.row.name, format_local(&self.zone, vars.now))
                } else {
                    rendered
                };
                let (body, body_untrusted) = render(description, vars, Out::Text);
                let mut text = if title_untrusted || body_untrusted {
                    untrusted_note(vars, title_untrusted)
                } else {
                    String::new()
                };
                if !huntaway_prompts::js::trim(&body).is_empty() {
                    text.push_str(huntaway_prompts::js::trim_end(&body));
                    text.push_str("\n\n");
                }
                text.push_str(&format!(
                    "*Created by the automation \"{}\" {how}.*",
                    a.row.name
                ));
                let input: NewTask = serde_json::from_value(json!({
                    "project_id": project.id,
                    "title": title,
                    "description": text,
                    "status": status,
                    "task_type": task_type,
                    "labels": labels.clone().unwrap_or_default(),
                    "claude_config_id": claude_config_id,
                    "model": model,
                    "effort": effort.as_deref().and_then(huntaway_protocol::contracts::Effort::parse),
                }))
                .map_err(|e| failed(e.to_string()))?;
                let t = self
                    .areas
                    .tasks_create(
                        &input,
                        &Actor::Automation {
                            automation_id: a.row.id.clone(),
                        },
                    )
                    .await
                    .map_err(|e| failed(SendFail::of_fail(&e).why()))?;
                // Its first run is the automation run's, for its budget (and the task's later work isn't).
                if *start {
                    let mut m = Outgoing::new("", MessageSource::Automation);
                    m.automation_run_id = Some(run.to_owned());
                    if let Err(e) = self.send(&t.id, m).await {
                        return Err(failed_with(
                            format!(
                                "created the task, but couldn't start its agent: {}",
                                e.why()
                            ),
                            Some(t.id),
                        ));
                    }
                }
                Ok(t.id)
            }
            Action::SendToTask { task_id, message } => {
                let t = self
                    .target_task(&project.id, task_id)
                    .map_err(|e| match e {
                        RpcError::Invalid { reason, .. } => failed(reason),
                        other => failed(format!("{other:?}")),
                    })?;
                let (body, untrusted) = render(message, vars, Out::Text);
                let note = if untrusted {
                    untrusted_note(vars, false)
                } else {
                    String::new()
                };
                let mut m = Outgoing::new(
                    format!(
                        "From the automation \"{}\", {how}:\n\n{note}{}",
                        a.row.name,
                        huntaway_prompts::js::trim(&body)
                    ),
                    MessageSource::Automation,
                );
                m.automation_run_id = Some(run.to_owned());
                if let Err(e) = self.send(&t.id, m).await {
                    return Err(failed_with(e.why(), Some(t.id)));
                }
                Ok(t.id)
            }
        }
    }

    /// The automation's runs before `run`, for `{{last_run}}` and `{{quiet_runs}}`.
    fn history(&self, a: &Stored, run: &str) -> super::delivery::History {
        let ahead: Vec<RunRow> = self
            .db
            .read(|c| rows::runs(c, a.id(), 50))
            .unwrap_or_default()
            .into_iter()
            .filter(|r| r.id != run && r.status == "ok")
            .collect();
        let mut quiet_runs = 0;
        for r in &ahead {
            match r.outcome.as_deref() {
                None => continue,
                Some("quiet") => quiet_runs += 1,
                Some(_) => break,
            }
        }
        super::delivery::History {
            last_run: ahead.first().and_then(|r| parse_time(&r.created_at)),
            quiet_runs,
        }
    }

    async fn body(
        &self,
        a: &Stored,
        run: &str,
        source: &str,
        delivery: Option<&Delivery>,
        count: i64,
        now: i64,
    ) -> Result<String, RunStopped> {
        let precheck = self.guards(a, source, now).await?;
        let google = match &a.action {
            Action::MessageAssistant { message, .. }
                if a.is_routine() && message.contains("{{google}}") =>
            {
                self.host.google(&a.row.profile_id)
            }
            _ => None,
        };
        let template = match &a.action {
            Action::CreateTask {
                title, description, ..
            } => format!("{title}\n{description}"),
            Action::SendToTask { message, .. } | Action::MessageAssistant { message, .. } => {
                message.clone()
            }
        };
        let history = names_history(&template).then(|| self.history(a, run));
        let vars = Vars {
            automation: a.row.name.clone(),
            source: source.into(),
            delivery,
            count,
            now,
            zone: &self.zone,
            precheck,
            google,
            history,
        };
        let ev = delivery.and_then(event_label);
        self.act_on(a, run, &vars, ev.as_deref()).await
    }

    /// Does what the automation does for run `run`, once it has passed its guards, and records how it went (and when it
    /// last ran). The run as it ended.
    pub async fn run_action(
        &self,
        a: &Stored,
        run: &str,
        source: &str,
        delivery: Option<&Delivery>,
        count: i64,
    ) -> Option<RunRow> {
        let now = self.now();
        let waits = source != "manual"
            && matches!(
                a.action,
                Action::MessageAssistant {
                    mode: huntaway_protocol::contracts::AssistantMode::Fresh,
                    ..
                }
            );
        let result = if waits {
            match take(&self.starting, a.id()) {
                Some(_place) => self.body(a, run, source, delivery, count, now).await,
                None => Err(skipped("Skipped: its last run is still starting")),
            }
        } else {
            self.body(a, run, source, delivery, count, now).await
        };
        let at = self.now_iso();
        let wrote = self.db.tx(|tx| -> Result<(), Fail> {
            match &result {
                Ok(task) => rows::finish_run(tx, run, "ok", Some(task), None, &at)?,
                Err(s) if s.skipped => {
                    rows::finish_run(tx, run, "skipped", None, Some(&s.detail), &at)?
                }
                Err(s) => {
                    rows::finish_run(tx, run, "failed", s.task.as_deref(), Some(&s.detail), &at)?
                }
            }
            rows::set_last_run(tx, a.id(), &at)?;
            Ok(())
        });
        if let Err(s) = &result
            && !s.skipped
        {
            tracing::warn!(
                module = "automations",
                "automation {}: automation \"{}\" failed: {}",
                a.id(),
                a.row.name,
                s.detail
            );
        }
        if let Err(e) = wrote {
            tracing::error!(
                module = "automations",
                "automation {}: recording its run: {e:?}",
                a.id()
            );
        }
        self.changed(&a.row);
        self.db.read(|c| rows::get_run(c, run)).ok().flatten()
    }
}

/// Whether two strings are the same, in time that doesn't depend on where they differ.
pub fn same_secret(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}
