//! Push (apps/server/src/push/Push.ts; docs/plan/06-server.md, As built in 6.8): devices' subscriptions, and watching
//! the board's events to push each device what it wants, by Web Push. The board's notifications are the web client's
//! (a task needs attention, is ready to review, for merge, done), with permission prompts, the assistant's replies
//! (`assistant_reply`) and its routines' reports (`routine_report`). The phone app's Expo push and answering a prompt
//! from a notification wait for the app, as in the TypeScript.
//!
//! One watcher task ([`Push::spawn`]) takes the board's tasks and pending prompts as a baseline (nothing about them
//! notifies), then every event in order; after it falls behind, again from a fresh baseline. Sends run in the
//! background, one device at a time; [`Push::idle`] is for tests. Times (a move's grace, a review's) are tokio's, so
//! tests run them on a paused clock.

pub mod crypto;
pub mod rules;
pub mod web_push;

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use huntaway_platform::db::Db;
use huntaway_platform::events::Events;
use huntaway_protocol::contracts::{PushDevice, PushEventsPatch, PushInfo, PushKind};
use huntaway_protocol::events::BoardEvent;
use huntaway_store::columns::now_timestamp;
use huntaway_store::rows::{permission, push as rows};
use serde_json::Value;
use tokio::sync::watch;

use rules::{PushEvent, Seen};
use web_push::{Message, Target, Undelivered, WebPush};

/// How long a task that's ready to review has to stay so before it notifies: a review starts a moment after the run
/// ends, and a run can carry on.
pub const REVIEW_GRACE: Duration = Duration::from_secs(5);
/// How long a move the user made keeps its notification away (the web client's `MOVE_MS`).
pub const MOVE_GRACE: Duration = Duration::from_secs(15);

/// Push's clock (the TypeScript's `Clock`, which its tests replace with `TestClock`): the time since it was made, and
/// sleeps. A manual one moves only when [`Push::advance`] moves it, so tests run the graces without waiting and without
/// pausing tokio's timers (which the push service's HTTP needs).
enum Clock {
    Real(std::time::Instant),
    Manual(watch::Sender<Duration>),
}

impl Clock {
    fn now(&self) -> Duration {
        match self {
            Clock::Real(base) => base.elapsed(),
            Clock::Manual(t) => *t.borrow(),
        }
    }

    async fn sleep(&self, d: Duration) {
        match self {
            Clock::Real(_) => tokio::time::sleep(d).await,
            Clock::Manual(t) => {
                let until = *t.borrow() + d;
                let mut rx = t.subscribe();
                let _ = rx.wait_for(|now| *now >= until).await;
            }
        }
    }
}

/// Why a call failed: the contract's errors, by the TypeScript's tags, or a defect.
#[derive(Debug, Clone, PartialEq)]
pub enum Fail {
    /// `Invalid { field, reason }`.
    Invalid(&'static str, String),
    SubscriptionNotFound(String),
    /// A test push its push service didn't take, and why.
    PushFailed(String),
    Defect(String),
}

impl From<huntaway_store::Error> for Fail {
    fn from(e: huntaway_store::Error) -> Self {
        Fail::Defect(format!("database: {e}"))
    }
}

impl From<rusqlite::Error> for Fail {
    fn from(e: rusqlite::Error) -> Self {
        Fail::Defect(format!("database: {e}"))
    }
}

/// A subscription as the board keeps it: what it shows, and the keys a push is encrypted with.
#[derive(Debug, Clone)]
pub struct Subscription {
    pub device: PushDevice,
    pub p256dh: String,
    pub auth: String,
}

fn subscription(r: rows::SubscriptionRow) -> Subscription {
    Subscription {
        device: PushDevice {
            id: r.id,
            endpoint: r.endpoint,
            kind: PushKind::parse(&r.kind).unwrap_or(PushKind::Web),
            device_id: r.device_id,
            name: r.name,
            events: rules::stored_events(&r.events),
            created_at: r.created_at,
            last_sent_at: r.last_sent_at,
            last_error: r.last_error,
        },
        p256dh: r.p256dh,
        auth: r.auth,
    }
}

/// A name as kept: trimmed, at most 100 characters.
fn name_of(name: Option<&str>) -> String {
    name.unwrap_or_default().trim().chars().take(100).collect()
}

/// What the watcher keeps between events: changed only by its one task.
#[derive(Default)]
struct Watching {
    /// Every task as last seen, to tell what changed: a task first seen notifies of nothing.
    known: HashMap<String, Seen>,
    /// The tasks whose "ready to review" waits out its grace, as last seen, whole: what it notifies with.
    reviewing: HashMap<String, Value>,
    /// By task, its prompts pushed (or pending when watching began), never pushed again.
    seen: HashMap<String, HashSet<String>>,
    /// The prompts pushed while watching that are still pending, by task: their devices aren't told the task needs
    /// attention too.
    prompted: HashMap<String, HashSet<String>>,
}

pub struct Push {
    db: Arc<Db>,
    events: Arc<Events>,
    web: WebPush,
    host: String,
    watching: Mutex<Watching>,
    /// The columns the user moved tasks to lately, and when.
    moves: Mutex<HashMap<String, (String, Duration)>>,
    clock: Clock,
    /// The number of the last event handled.
    handled: watch::Sender<i64>,
    /// Sends going.
    sending: watch::Sender<usize>,
}

impl Push {
    pub fn new(db: Arc<Db>, host_id: &str) -> Arc<Push> {
        Push::with_clock(db, host_id, Clock::Real(std::time::Instant::now()))
    }

    /// For tests: a Push whose clock moves only with [`Push::advance`].
    pub fn with_test_clock(db: Arc<Db>, host_id: &str) -> Arc<Push> {
        Push::with_clock(db, host_id, Clock::Manual(watch::channel(Duration::ZERO).0))
    }

    /// For tests: moves a test clock on (a real one isn't moved).
    pub fn advance(&self, by: Duration) {
        if let Clock::Manual(t) = &self.clock {
            t.send_modify(|now| *now += by);
        }
    }

    fn with_clock(db: Arc<Db>, host_id: &str, clock: Clock) -> Arc<Push> {
        Arc::new(Push {
            clock,
            events: db.events().clone(),
            web: WebPush::new(db.clone()),
            db,
            host: host_id.to_string(),
            watching: Mutex::new(Watching::default()),
            moves: Mutex::new(HashMap::new()),
            handled: watch::channel(0).0,
            sending: watch::channel(0).0,
        })
    }

    fn watching(&self) -> std::sync::MutexGuard<'_, Watching> {
        self.watching.lock().unwrap_or_else(|e| e.into_inner())
    }

    // ---- sending ----

    /// Notes how a push to `sub` went (None: delivered), only while it still has the endpoint the push went to.
    fn noted(&self, sub: &Subscription, result: &Option<Undelivered>) {
        let d = &sub.device;
        let done = self.db.tx::<_, huntaway_store::Error>(|tx| match result {
            None => rows::sent(tx, &d.id, &d.endpoint, &now_timestamp()),
            Some(u) if u.gone => {
                if rows::gone(tx, &d.id, &d.endpoint)? {
                    tracing::info!(
                        module = "push",
                        "push subscription {} ({}) is gone; deleted it",
                        d.id,
                        d.name
                    );
                }
                Ok(())
            }
            Some(u) => {
                rows::failed(tx, &d.id, &d.endpoint, &u.error)?;
                tracing::warn!(
                    module = "push",
                    "push to {} ({}) failed: {}",
                    d.id,
                    d.name,
                    u.error
                );
                Ok(())
            }
        });
        if let Err(e) = done {
            tracing::warn!(module = "push", "noting a push failed: {e}");
        }
    }

    async fn send(
        &self,
        sub: &Subscription,
        message: &Message,
        urgent: bool,
    ) -> Option<Undelivered> {
        let target = Target {
            endpoint: sub.device.endpoint.clone(),
            p256dh: sub.p256dh.clone(),
            auth: sub.auth.clone(),
        };
        let result = self.web.deliver(&target, message, urgent).await;
        self.noted(sub, &result);
        result
    }

    /// Sends `message` to each of `subs`, one by one, whatever happens to the others; in the background.
    fn send_all(self: &Arc<Self>, subs: Vec<Subscription>, message: Message, urgent: bool) {
        if subs.is_empty() {
            return;
        }
        self.sending.send_modify(|n| *n += 1);
        let push = self.clone();
        tokio::spawn(async move {
            for sub in &subs {
                push.send(sub, &message, urgent).await;
            }
            push.sending.send_modify(|n| *n -= 1);
        });
    }

    /// The browsers' subscriptions that `keep` (the phone app's wait for Expo push).
    fn subscribers(&self, keep: impl Fn(&Subscription) -> bool) -> Result<Vec<Subscription>, Fail> {
        let all = self.db.read(rows::list)?;
        Ok(all
            .into_iter()
            .map(subscription)
            .filter(|s| s.device.kind == PushKind::Web && keep(s))
            .collect())
    }

    // ---- what notifies ----

    fn moved(&self, id: &str, e: PushEvent) -> bool {
        let moves = self.moves.lock().unwrap_or_else(|e| e.into_inner());
        moves.get(id).is_some_and(|(status, at)| {
            Some(status.as_str()) == rules::event_status(e) && self.clock.now() - *at < MOVE_GRACE
        })
    }

    /// Pushes event `e` of task `t` to the devices that want it.
    fn notify(self: &Arc<Self>, t: &Value, e: PushEvent) -> Result<(), Fail> {
        let id = t["id"].as_str().unwrap_or_default().to_string();
        // Waiting on a prompt the devices that want it were pushed already.
        let waiting = e == PushEvent::Attention
            && self
                .watching()
                .prompted
                .get(&id)
                .is_some_and(|p| !p.is_empty());
        let kind = t["kind"].as_str().unwrap_or_default();
        let task_type = t["task_type"].as_str();
        let subs = self.subscribers(|s| {
            rules::wants(&s.device.events, e)
                && !(waiting && rules::wants_prompt(&s.device.events, kind, task_type))
        })?;
        let (title, body) = rules::notification_text(e, t);
        self.send_all(
            subs,
            Message {
                title,
                body,
                url: format!("/t/{id}"),
                tag: format!("{}:{id}", self.host),
                task_id: Some(id.clone()),
                event: Some(e.as_str().into()),
                request_id: None,
            },
            e == PushEvent::Attention,
        );
        Ok(())
    }

    /// Pushes prompt `row` of task `t` to the devices that want the task's prompts.
    fn notify_prompt(self: &Arc<Self>, t: &Value, row: &permission::PromptRow) -> Result<(), Fail> {
        let kind = t["kind"].as_str().unwrap_or_default();
        let task_type = t["task_type"].as_str();
        let subs = self.subscribers(|s| rules::wants_prompt(&s.device.events, kind, task_type))?;
        let input =
            huntaway_protocol::json_text::from_str::<Value>(&row.input).unwrap_or(Value::Null);
        let id = t["id"].as_str().unwrap_or_default();
        self.send_all(
            subs,
            Message {
                title: format!(
                    "{} {}",
                    t["key"].as_str().unwrap_or_default(),
                    t["title"].as_str().unwrap_or_default()
                ),
                body: rules::prompt_text(&row.kind, &row.tool_name, &input),
                url: format!("/t/{id}"),
                // Each prompt its own, so two at once each show.
                tag: format!("{}:{id}:{}", self.host, row.id),
                task_id: Some(id.into()),
                event: Some("prompt".into()),
                request_id: Some(row.id.clone()),
            },
            true,
        );
        Ok(())
    }

    /// A task needing attention: its prompts raised since it was last seen are pushed, and those settled let go.
    fn prompts_of(self: &Arc<Self>, t: &Value) -> Result<(), Fail> {
        let id = t["id"].as_str().unwrap_or_default().to_string();
        let pending = self.db.read(|c| permission::pending(c, Some(&id), None))?;
        let ids: HashSet<String> = pending.iter().map(|p| p.id.clone()).collect();
        let fresh: Vec<&permission::PromptRow> = {
            let mut w = self.watching();
            let before = w.seen.get(&id).cloned().unwrap_or_default();
            let fresh: Vec<_> = pending.iter().filter(|p| !before.contains(&p.id)).collect();
            if ids.is_empty() {
                w.seen.remove(&id);
            } else {
                w.seen.insert(id.clone(), ids.clone());
            }
            let mut now: HashSet<String> = w
                .prompted
                .get(&id)
                .map(|p| p.iter().filter(|r| ids.contains(*r)).cloned().collect())
                .unwrap_or_default();
            now.extend(fresh.iter().map(|p| p.id.clone()));
            if now.is_empty() {
                w.prompted.remove(&id);
            } else {
                w.prompted.insert(id.clone(), now);
            }
            fresh
        };
        for row in fresh {
            self.notify_prompt(t, row)?;
        }
        Ok(())
    }

    /// A task as it is now: notifies of what changed since it was last seen.
    fn observe(self: &Arc<Self>, t: &Value) -> Result<(), Fail> {
        let id = t["id"].as_str().unwrap_or_default().to_string();
        let seen = Seen::of(t);
        // Its prompts end with its run, if the board missed hearing so.
        if !seen.running {
            self.watching().prompted.remove(&id);
        }
        if seen.kind == "task" && seen.status == "needs_attention" {
            self.prompts_of(t)?;
        }
        let prev = {
            let mut w = self.watching();
            if w.reviewing.contains_key(&id) {
                w.reviewing.insert(id.clone(), t.clone());
            }
            w.known.insert(id.clone(), seen.clone())
        };
        let Some(prev) = prev else { return Ok(()) };
        let Some(e) = rules::task_event(&prev, &seen) else {
            return Ok(());
        };
        if self.moved(&id, e) {
            return Ok(());
        }
        if e != PushEvent::Review {
            return self.notify(t, e);
        }
        // Ready to review only once it has stayed so for a few seconds.
        let first = {
            let mut w = self.watching();
            if w.reviewing.contains_key(&id) {
                false
            } else {
                w.reviewing.insert(id.clone(), t.clone());
                true
            }
        };
        if first {
            let push = self.clone();
            tokio::spawn(async move {
                push.clock.sleep(REVIEW_GRACE).await;
                let (still, task) = {
                    let mut w = push.watching();
                    let still = w.known.get(&id).is_some_and(rules::ready_to_check);
                    (still, w.reviewing.remove(&id))
                };
                if !still {
                    return;
                }
                let task = match task {
                    Some(t) => Some(t),
                    None => push.whole(&id),
                };
                if let Some(task) = task
                    && let Err(e) = push.notify(&task, PushEvent::Review)
                {
                    tracing::warn!(
                        module = "push",
                        "push: a review's notification failed: {e:?}"
                    );
                }
            });
        }
        Ok(())
    }

    /// Task `id` now, whole (its wire JSON), for a notification.
    fn whole(&self, id: &str) -> Option<Value> {
        if let Some(t) = self.watching().reviewing.get(id) {
            return Some(t.clone());
        }
        self.db
            .read(|c| {
                Ok::<_, huntaway_board::Fail>(
                    huntaway_board::tasks::repo::get(c, id)?
                        .and_then(|t| serde_json::to_value(t).ok()),
                )
            })
            .ok()
            .flatten()
    }

    /// The assistant (task `id`) finished a reply: "Replied", not what it said, which is read in the thread.
    fn replied(self: &Arc<Self>, id: &str) -> Result<(), Fail> {
        let subs = self.subscribers(|s| rules::wants(&s.device.events, PushEvent::Reply))?;
        if subs.is_empty() {
            return Ok(());
        }
        let Some(t) = self.whole(id) else {
            return Ok(());
        };
        if t["task_type"].as_str() != Some("assistant") {
            return Ok(());
        }
        let (title, body) = rules::notification_text(PushEvent::Reply, &t);
        // Its own tag, so a reply doesn't take the place of an attention notification.
        self.send_all(
            subs,
            Message {
                title,
                body,
                url: format!("/t/{id}"),
                tag: format!("{}:{id}:reply", self.host),
                task_id: Some(id.into()),
                event: Some("reply".into()),
                request_id: None,
            },
            false,
        );
        Ok(())
    }

    /// A routine's report: its routine, and its first line (or why it failed), opening the routine's thread.
    fn reported(self: &Arc<Self>, ev: &serde_json::Map<String, Value>) -> Result<(), Fail> {
        let s = |k: &str| ev.get(k).and_then(Value::as_str).unwrap_or_default();
        let Some((title, body)) = rules::report_text(s("automation"), s("outcome"), s("text"))
        else {
            return Ok(());
        };
        let subs = self.subscribers(|sub| rules::wants(&sub.device.events, PushEvent::Report))?;
        let task = s("task_id");
        self.send_all(
            subs,
            Message {
                title,
                body,
                url: format!("/t/{task}"),
                tag: format!("{}:{task}:report:{}", self.host, s("id")),
                task_id: Some(task.into()),
                event: Some("report".into()),
                request_id: None,
            },
            false,
        );
        Ok(())
    }

    fn handle(self: &Arc<Self>, ev: &BoardEvent) {
        let result = match ev.kind() {
            "task" => self.observe(&ev.0["task"]),
            "task_deleted" => {
                let id = ev.0.get("id").and_then(Value::as_str).unwrap_or_default();
                let mut w = self.watching();
                w.known.remove(id);
                w.seen.remove(id);
                w.reviewing.remove(id);
                w.prompted.remove(id);
                Ok(())
            }
            "assistant_reply" => self.replied(
                ev.0.get("task_id")
                    .and_then(Value::as_str)
                    .unwrap_or_default(),
            ),
            "routine_report" => self.reported(&ev.0),
            _ => Ok(()),
        };
        if let Err(e) = result {
            tracing::warn!(module = "push", "push: handling an event failed: {e:?}");
        }
        self.handled.send_replace(ev.seq());
    }

    /// The tasks as their rows have them (`TaskRepo.states`: every one but the routine threads), and the pending
    /// prompts.
    fn baseline(&self) -> Result<(), Fail> {
        let (tasks, pending) = self.db.read(|c| {
            let mut s = c.prepare(
                "SELECT t.id, t.kind, t.status, t.running, \
                 CASE WHEN json_valid(t.review) AND json_type(t.review) = 'object' THEN COALESCE(json_extract(t.review, '$.state'), '') END, \
                 t.attention_reason FROM tasks t WHERE (t.project_id IS NOT NULL OR t.task_type IS NOT 'routine')",
            )?;
            let tasks = s
                .query_map([], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        Seen {
                            kind: r.get(1)?,
                            status: r.get(2)?,
                            running: r.get::<_, i64>(3)? != 0,
                            review: r.get(4)?,
                            attention_reason: r.get(5)?,
                        },
                    ))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            let pending = permission::pending(c, None, None)?;
            Ok::<_, huntaway_store::Error>((tasks, pending))
        })?;
        let mut w = self.watching();
        w.known = tasks.into_iter().collect();
        for p in pending {
            w.seen.entry(p.task_id).or_default().insert(p.id);
        }
        w.prompted.clear();
        Ok(())
    }

    /// Subscribes, then takes the board as it is as the baseline.
    fn start_watch(&self) -> huntaway_platform::events::Watch {
        let w = self.events.watch(None);
        if let Err(e) = self.baseline() {
            tracing::warn!(module = "push", "push: reading the board failed: {e:?}");
        }
        self.handled.send_replace(w.seq);
        w
    }

    /// The watcher: Push's loop over the board's events, for as long as the server runs. It has subscribed when this
    /// returns, so no event after it is missed.
    pub fn spawn(self: &Arc<Self>) -> tokio::task::JoinHandle<()> {
        let push = self.clone();
        let mut first = Some(self.start_watch());
        tokio::spawn(async move {
            loop {
                let mut w = first.take().unwrap_or_else(|| push.start_watch());
                while let Some(ev) = w.live.recv().await {
                    push.handle(&ev);
                }
            }
        })
    }

    /// For tests: waits until every event emitted so far has been handled and the pushes it started have ended.
    pub async fn idle(&self) {
        let seq = self.events.seq();
        let mut handled = self.handled.subscribe();
        let _ = handled.wait_for(|n| *n >= seq).await;
        let mut sending = self.sending.subscribe();
        let _ = sending.wait_for(|n| *n == 0).await;
    }

    // ---- the devices ----

    fn found(&self, id: &str) -> Result<Subscription, Fail> {
        self.db
            .read(|c| rows::get(c, id))?
            .map(subscription)
            .ok_or_else(|| Fail::SubscriptionNotFound(id.into()))
    }

    /// The board's key to subscribe with, and the devices that have.
    pub fn info(&self) -> Result<PushInfo, Fail> {
        Ok(PushInfo {
            public_key: self.web.public_key().map_err(Fail::Defect)?,
            subscriptions: self
                .db
                .read(rows::list)?
                .into_iter()
                .map(|r| subscription(r).device)
                .collect(),
        })
    }

    /// Adds a browser's subscription, or updates the one with its endpoint (its events only where given, over what it
    /// had).
    pub fn subscribe(
        &self,
        endpoint: &str,
        p256dh: &str,
        auth: &str,
        name: Option<&str>,
        events: Option<&PushEventsPatch>,
    ) -> Result<PushDevice, Fail> {
        if let Some(problem) = rules::endpoint_problem(endpoint) {
            return Err(Fail::Invalid("endpoint", problem.into()));
        }
        let Some((p256dh, auth)) = self.web.check_keys(p256dh, auth) else {
            return Err(Fail::Invalid(
                "keys",
                "keys must have the subscription's p256dh public key and 16-byte auth secret"
                    .into(),
            ));
        };
        let name = name_of(name);
        let new_id = uuid::Uuid::new_v4().to_string();
        let at = now_timestamp();
        let id = self.db.tx::<_, Fail>(|tx| {
            let Some(old) = rows::by_endpoint(tx, endpoint)?.map(subscription) else {
                let chosen = rules::merged_events(
                    &rules::DEFAULT_EVENTS,
                    events.unwrap_or(&PushEventsPatch {
                        attention: None,
                        review: None,
                        merge: None,
                        done: None,
                        prompts: None,
                        replies: None,
                        reports: None,
                    }),
                );
                rows::insert(
                    tx,
                    &rows::SubscriptionRow {
                        id: new_id.clone(),
                        endpoint: endpoint.into(),
                        kind: "web".into(),
                        p256dh: p256dh.clone(),
                        auth: auth.clone(),
                        name: name.clone(),
                        device_id: None,
                        events: serde_json::to_string(&chosen).expect("events write"),
                        created_at: at.clone(),
                        last_sent_at: None,
                        last_error: None,
                    },
                )?;
                return Ok(new_id.clone());
            };
            // The same browser subscribing again: its events over what it had.
            if old.device.kind != PushKind::Web {
                return Err(Fail::Invalid(
                    "endpoint",
                    "that endpoint is subscribed as another kind".into(),
                ));
            }
            let merged = events.map(|e| {
                serde_json::to_string(&rules::merged_events(&old.device.events, e))
                    .expect("events write")
            });
            rows::resubscribe(tx, &old.device.id, &p256dh, &auth, &name, merged.as_deref())?;
            Ok(old.device.id)
        })?;
        self.found(&id).map(|s| s.device).map_err(|e| match e {
            Fail::SubscriptionNotFound(id) => Fail::Defect(format!("subscription {id} is gone")),
            other => other,
        })
    }

    /// A device's name, or some of its events.
    pub fn update(
        &self,
        id: &str,
        name: Option<&str>,
        events: Option<&PushEventsPatch>,
    ) -> Result<PushDevice, Fail> {
        self.db.tx::<_, Fail>(|tx| {
            let sub = rows::get(tx, id)?
                .map(subscription)
                .ok_or_else(|| Fail::SubscriptionNotFound(id.into()))?;
            if name.is_some() {
                rows::set_name(tx, id, &name_of(name))?;
            }
            if let Some(e) = events {
                let merged = rules::merged_events(&sub.device.events, e);
                rows::set_events(
                    tx,
                    id,
                    &serde_json::to_string(&merged).expect("events write"),
                )?;
            }
            Ok(())
        })?;
        Ok(self.found(id)?.device)
    }

    pub fn unsubscribe(&self, id: &str) -> Result<(), Fail> {
        if self
            .db
            .tx::<_, huntaway_store::Error>(|tx| rows::delete(tx, id))?
        {
            Ok(())
        } else {
            Err(Fail::SubscriptionNotFound(id.into()))
        }
    }

    /// Pushes a test notification to a device, failing with why its push service didn't take it.
    pub async fn test(&self, id: &str) -> Result<(), Fail> {
        let sub = self.found(id)?;
        if sub.device.kind != PushKind::Web {
            return Err(Fail::PushFailed(
                "pushing to the phone app isn't on this server yet".into(),
            ));
        }
        let message = Message {
            title: "Huntaway".into(),
            body: "Push notifications work on this device.".into(),
            url: "/settings/notifications".into(),
            tag: "test".into(),
            task_id: None,
            event: None,
            request_id: None,
        };
        match self.send(&sub, &message, true).await {
            None => Ok(()),
            Some(u) => Err(Fail::PushFailed(u.error)),
        }
    }

    /// The user moved task `id` to `status` themselves (through the board's RPC): for a while, that doesn't notify
    /// them.
    pub fn note_move(&self, id: &str, status: &str) {
        let mut moves = self.moves.lock().unwrap_or_else(|e| e.into_inner());
        let now = self.clock.now();
        moves.retain(|_, (_, at)| now - *at < MOVE_GRACE);
        moves.insert(id.into(), (status.into(), now));
    }
}
