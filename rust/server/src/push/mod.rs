//! Web push to the devices that asked for it (docs/plan/11-host.md): what became of tasks, approvals and reports.

mod crypto;
mod rules;

use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use rusqlite::Connection;
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::Digest;
use tokio::time::Instant;

use self::crypto::{Vapid, b64, unb64};
use self::rules::{Event, Seen};
use crate::app::{App, Inner};
use crate::contract::types::*;
use crate::error::{Error, Res, external, invalid, not_found};
use crate::permissions::repo as prompts;
use crate::platform::lock::held;
use crate::platform::row::{Cols, Rows, json as text_of};
use crate::platform::text::{head, secs, uuid};
use crate::platform::time;
use crate::tasks::repo;
use crate::{info, warn};

const SUBJECT: &str = "https://github.com/dire-kiwi/huntaway";
const LIMIT: Duration = secs(30);
/// A task may be in review for a moment before its reviewers start.
const REVIEW_GRACE: Duration = secs(5);
/// What the user moved a task to themselves isn't news to them.
const MOVE_GRACE: Duration = secs(15);

#[derive(Default)]
pub struct State {
    key: OnceLock<Vapid>,
    moves: Mutex<HashMap<String, (Status, Instant)>>,
}

// The devices.

#[derive(Clone, Debug, Default, Deserialize)]
struct Row {
    id: String,
    endpoint: String,
    kind: String,
    p256dh: String,
    auth: String,
    name: String,
    device_id: Option<String>,
    events: Value,
    created_at: String,
    last_sent_at: Option<String>,
    last_error: Option<String>,
}
impl Row {
    fn is_web(&self) -> bool {
        self.kind != "expo"
    }
    fn events(&self) -> PushEvents {
        rules::kept(self.events.clone())
    }
    fn shown(self) -> PushDevice {
        PushDevice {
            events: self.events(),
            kind: if self.is_web() { PushKind::Web } else { PushKind::Expo },
            id: self.id,
            endpoint: self.endpoint,
            device_id: self.device_id,
            name: self.name,
            created_at: self.created_at,
            last_sent_at: self.last_sent_at,
            last_error: self.last_error,
        }
    }
}
fn list(c: &Connection) -> Res<Vec<Row>> {
    c.rows("SELECT * FROM push_subscriptions ORDER BY created_at, id", [])
}
fn need(c: &Connection, id: &str) -> Res<Row> {
    c.row("SELECT * FROM push_subscriptions WHERE id = ?", [id])?.ok_or_else(|| not_found("push subscription", id))
}
fn name_of(given: Option<&String>) -> String {
    head(given.map(|n| n.trim()).unwrap_or_default(), 100).to_owned()
}

fn vapid(app: &Inner) -> Res<&Vapid> {
    if let Some(key) = app.push.key.get() {
        return Ok(key);
    }
    let text: Option<String> = app.tx(|t| {
        t.run("INSERT INTO settings (key, value) VALUES ('vapid_key', ?) ON CONFLICT(key) DO NOTHING", [Vapid::new_text()])?;
        t.one("SELECT value FROM settings WHERE key = 'vapid_key'", [])
    })?;
    let key = Vapid::read(&text.unwrap_or_default()).ok_or_else(|| Error::Defect("the VAPID key isn't a P-256 key".into()))?;
    Ok(app.push.key.get_or_init(|| key))
}
pub fn info(app: &Inner) -> Res<PushInfo> {
    let subscriptions = app.read(|t| list(t))?.into_iter().map(Row::shown).collect();
    Ok(PushInfo { public_key: b64(&vapid(app)?.public), subscriptions })
}
pub fn subscribe(app: &Inner, given: &HubPushSubscribePayload) -> Res<PushDevice> {
    if let Some(why) = rules::endpoint_problem(&given.endpoint) {
        return Err(invalid("endpoint", why));
    }
    let keys = (unb64(&given.keys.p256dh), unb64(&given.keys.auth));
    let (Some(key), Some(auth)) = (keys.0.filter(|k| crypto::public_key(k).is_some()), keys.1.filter(|a| a.len() == 16)) else {
        return Err(invalid("keys", "keys must have the subscription's p256dh public key and 16-byte auth secret"));
    };
    let patch = given.events.clone();
    app.tx(|t| {
        let mut cols = Cols::new().set("p256dh", b64(&key)).set("auth", b64(&auth)).set("name", name_of(given.name.as_ref()));
        let old: Option<Row> = t.row("SELECT * FROM push_subscriptions WHERE endpoint = ?", [&given.endpoint])?;
        let id = match old {
            Some(old) if !old.is_web() => return Err(invalid("endpoint", "that endpoint is subscribed as another kind")),
            Some(old) => {
                if let Some(patch) = &patch {
                    cols = cols.set("events", text_of(&rules::merged(&old.events(), patch)));
                }
                t.update("push_subscriptions", &old.id, &cols.set("last_error", None::<String>))?;
                old.id
            }
            None => {
                let (id, events) = (uuid(), rules::merged(&rules::usual(), &patch.unwrap_or_default()));
                cols = cols.set("id", &id).set("endpoint", &given.endpoint).set("kind", "web").set("events", text_of(&events));
                t.insert("push_subscriptions", &cols.set("created_at", time::now()))?;
                id
            }
        };
        Ok(need(t, &id)?.shown())
    })
}
pub fn update(app: &Inner, given: &HubPushUpdatePayload) -> Res<PushDevice> {
    app.tx(|t| {
        let old = need(t, &given.id)?;
        let mut cols = Cols::new();
        if given.name.is_some() {
            cols = cols.set("name", name_of(given.name.as_ref()));
        }
        if let Some(patch) = &given.events {
            cols = cols.set("events", text_of(&rules::merged(&old.events(), patch)));
        }
        if given.name.is_some() || given.events.is_some() {
            t.update("push_subscriptions", &given.id, &cols)?;
        }
        Ok(need(t, &given.id)?.shown())
    })
}
pub fn unsubscribe(app: &Inner, id: &str) -> Res<()> {
    app.tx(|t| {
        need(t, id)?;
        t.run("DELETE FROM push_subscriptions WHERE id = ?", [id]).map(drop)
    })
}

// Sending.

/// A push, and whom it is for.
#[derive(Clone, Debug)]
struct Push {
    message: Value,
    urgent: bool,
    to: Vec<Row>,
}

struct Undelivered {
    gone: bool,
    why: String,
}
async fn deliver(app: &Inner, to: &Row, message: &Value, urgent: bool) -> Result<(), Undelivered> {
    let failed = |why: String| Undelivered { gone: false, why };
    let (Some(key), Some(auth)) = (unb64(&to.p256dh), unb64(&to.auth)) else { return Err(failed("the subscription's keys don't read".into())) };
    let body = crypto::encrypt(&crypto::new_secret(), rand::random(), &key, &auth, message.to_string().as_bytes()).map_err(failed)?;
    let vapid = vapid(app).map_err(|e| failed(e.text()))?;
    let authorization = vapid.authorization(&to.endpoint, SUBJECT, time::now_ms() / 1000).map_err(failed)?;
    let topic = hex::encode(sha2::Sha256::digest(message["tag"].as_str().unwrap_or_default()));
    let request = app.http.post(&to.endpoint).timeout(LIMIT).header("authorization", authorization);
    let request = request.header("content-type", "application/octet-stream").header("content-encoding", "aes128gcm").header("ttl", "86400");
    let request = request.header("urgency", if urgent { "high" } else { "normal" }).header("topic", &topic[..32]);
    let unreached = |e: reqwest::Error| {
        let why = if e.is_timeout() { "timed out".into() } else { e.without_url().to_string() };
        failed(format!("couldn't reach the push service: {why}"))
    };
    let answer = request.body(body).send().await.map_err(unreached)?;
    let status = answer.status();
    if status.is_success() {
        return Ok(());
    }
    let said = answer.text().await.unwrap_or_default();
    let said = Some(head(&said, 300).trim()).filter(|s| !s.is_empty()).map(|s| format!(": {s}")).unwrap_or_default();
    Err(Undelivered { gone: matches!(status.as_u16(), 404 | 410), why: format!("the push service answered {}{said}", status.as_u16()) })
}
/// Sends one, and keeps how that went: a device whose subscription is over is let go.
async fn send(app: &Inner, to: &Row, message: &Value, urgent: bool) -> Res<Result<(), String>> {
    let done = deliver(app, to, message, urgent).await;
    let at = [&to.id, &to.endpoint];
    app.tx(|t| match &done {
        Ok(()) => {
            let sql = "UPDATE push_subscriptions SET last_sent_at = ?3, last_error = NULL WHERE id = ?1 AND endpoint = ?2";
            t.run(sql, [at[0], at[1], &time::now()]).map(drop)
        }
        Err(e) if e.gone => {
            info!("push", "push subscription {} ({}) is gone; deleting it", to.id, to.name);
            t.run("DELETE FROM push_subscriptions WHERE id = ? AND endpoint = ?", at).map(drop)
        }
        Err(e) => {
            warn!("push", "push to {} ({}) failed: {}", to.id, to.name, e.why);
            t.run("UPDATE push_subscriptions SET last_error = ?3 WHERE id = ?1 AND endpoint = ?2", [at[0], at[1], &e.why]).map(drop)
        }
    })?;
    Ok(done.map_err(|e| e.why))
}
pub async fn test(app: &Inner, id: &str) -> Res<()> {
    let to = app.read(|t| need(t, id))?;
    if !to.is_web() {
        return Err(external("push", "pushing to the phone app isn't on this server yet"));
    }
    let message = json!({"title": "Huntaway", "body": "Push notifications work on this device.", "url": "/settings/notifications", "tag": "test"});
    send(app, &to, &message, true).await?.map_err(|why| external("push", why))
}

/// The user moves a task: they aren't told what they did.
pub fn note_move(app: &Inner, id: &str, status: Status) {
    let mut moves = held(&app.push.moves);
    moves.retain(|_, (_, at)| at.elapsed() < MOVE_GRACE);
    moves.insert(id.to_owned(), (status, Instant::now()));
}

// What the board says, and who is told of it.

#[derive(Default)]
struct Watching {
    known: HashMap<String, Seen>,
    /// The approvals each task has open that were seen, and those that were pushed.
    open: HashMap<String, HashSet<String>>,
    pushed: HashMap<String, HashSet<String>>,
    /// Tasks that may be ready to review, and when to tell.
    reviewing: HashMap<String, (Instant, Task)>,
}
impl Watching {
    fn start(app: &Inner) -> Res<Self> {
        app.read(|t| {
            let mut me = Self::default();
            for id in t.list::<String>("SELECT id FROM tasks", [])? {
                if let Some(task) = repo::get(t, &id)? {
                    me.known.insert(id, Seen::of(&task));
                }
            }
            for p in prompts::pending(t, None, None)? {
                me.open.entry(p.task_id).or_default().insert(p.id);
            }
            Ok(me)
        })
    }
    fn to(app: &Inner, is_for: impl Fn(&PushEvents) -> bool) -> Res<Vec<Row>> {
        Ok(app.read(|t| list(t))?.into_iter().filter(|s| s.is_web() && is_for(&s.events())).collect())
    }
    fn message(app: &Inner, task: &str, (title, body): (String, String), e: Event, more: &str) -> Value {
        let tag = format!("{}:{task}{more}", app.identity.host_id);
        json!({"title": title, "body": body, "url": format!("/t/{task}"), "tag": tag, "task_id": task, "event": e.name()})
    }
    fn of_task(app: &Inner, t: &Task, e: Event, more: &str) -> Value {
        Self::message(app, &t.id, (format!("{} {}", t.key, t.title), rules::text(e, t)), e, more)
    }

    fn tell(&self, app: &Inner, t: &Task, e: Event) -> Res<Push> {
        // Who was told of the approval it waits for isn't told that it waits.
        let is_told = e == Event::Attention && self.pushed.contains_key(&t.id);
        let to = Self::to(app, |s| e.is_wanted(s) && !(is_told && rules::wants_prompts(s, t)))?;
        Ok(Push { message: Self::of_task(app, t, e, ""), urgent: e == Event::Attention, to })
    }
    fn prompts(&mut self, app: &Inner, t: &Task) -> Res<Vec<Push>> {
        let open = app.read(|c| prompts::pending(c, Some(&t.id), None))?;
        let ids: HashSet<String> = open.iter().map(|p| p.id.clone()).collect();
        let before = if ids.is_empty() { self.open.remove(&t.id) } else { self.open.insert(t.id.clone(), ids.clone()) }.unwrap_or_default();
        let fresh: Vec<_> = open.into_iter().filter(|p| !before.contains(&p.id)).collect();
        let mut pushed = self.pushed.remove(&t.id).unwrap_or_default();
        pushed.retain(|id| ids.contains(id));
        pushed.extend(fresh.iter().map(|p| p.id.clone()));
        if !pushed.is_empty() {
            self.pushed.insert(t.id.clone(), pushed);
        }
        let push = |p: prompts::Row| {
            let mut message = Self::of_task(app, t, Event::Prompt, &format!(":{}", p.id));
            message["body"] = rules::prompt_text(&p.kind, &p.tool_name, &p.input()).into();
            message["request_id"] = p.id.into();
            Ok(Push { message, urgent: true, to: Self::to(app, |s| rules::wants_prompts(s, t))? })
        };
        fresh.into_iter().map(push).collect()
    }
    fn task(&mut self, app: &Inner, t: Task) -> Res<Vec<Push>> {
        if !t.running {
            self.pushed.remove(&t.id);
        }
        let mut out = vec![];
        if t.kind == TaskKind::Task && t.status == Status::NeedsAttention {
            out = self.prompts(app, &t)?;
        }
        let before = self.known.insert(t.id.clone(), Seen::of(&t));
        if let Some(waits) = self.reviewing.get_mut(&t.id) {
            waits.1 = t.clone();
        }
        let Some(e) = before.and_then(|b| rules::event(&b, &t)) else { return Ok(out) };
        let own = held(&app.push.moves).get(&t.id).is_some_and(|(status, at)| Some(*status) == e.status() && at.elapsed() < MOVE_GRACE);
        if own {
            return Ok(out);
        }
        if e == Event::Review {
            self.reviewing.entry(t.id.clone()).or_insert((Instant::now() + REVIEW_GRACE, t));
        } else {
            out.push(self.tell(app, &t, e)?);
        }
        Ok(out)
    }
    /// When the next task that may be ready to review is to be told of.
    fn due(&self) -> Option<Instant> {
        self.reviewing.values().map(|(at, _)| *at).min()
    }
    fn reviews(&mut self, app: &Inner) -> Res<Vec<Push>> {
        let now = Instant::now();
        let due: Vec<String> = self.reviewing.iter().filter(|(_, (at, _))| *at <= now).map(|(id, _)| id.clone()).collect();
        let ready: Vec<Task> = due.iter().filter_map(|id| self.reviewing.remove(id)).map(|(_, t)| t).filter(|t| Seen::of(t).is_ready_to_check()).collect();
        ready.iter().map(|t| self.tell(app, t, Event::Review)).collect()
    }
    fn event(&mut self, app: &Inner, e: &Value) -> Res<Vec<Push>> {
        let word = |name: &str| e[name].as_str().unwrap_or_default();
        match word("type") {
            "task" => return self.task(app, serde_json::from_value(e["task"].clone()).map_err(|e| Error::Defect(e.to_string()))?),
            "task_deleted" => {
                let id = word("id");
                self.known.remove(id);
                self.open.remove(id);
                self.pushed.remove(id);
                self.reviewing.remove(id);
            }
            "assistant_reply" => {
                let task = app.read(|t| repo::get(t, word("task_id")))?.filter(|t| t.task_type == Some(TaskType::Assistant));
                if let Some(t) = task {
                    return Ok(vec![Push { message: Self::of_task(app, &t, Event::Reply, ":reply"), urgent: false, to: Self::to(app, |s| s.replies)? }]);
                }
            }
            "routine_report" => {
                if let Some(said) = rules::report_text(word("automation"), word("outcome"), word("text")) {
                    let message = Self::message(app, word("task_id"), said, Event::Report, &format!(":report:{}", word("id")));
                    return Ok(vec![Push { message, urgent: false, to: Self::to(app, |s| s.reports)? }]);
                }
            }
            _ => {}
        }
        Ok(vec![])
    }
}

/// Follows what the board says, for what is worth telling the devices.
pub async fn watching(app: App) -> Res<()> {
    let send_all = |pushes: Res<Vec<Push>>| {
        let pushes = pushes.unwrap_or_else(|e| {
            warn!("push", "handling an event failed: {e}");
            vec![]
        });
        for push in pushes.into_iter().filter(|p| !p.to.is_empty()) {
            let app = app.clone();
            crate::app::spawn("push", async move {
                for to in &push.to {
                    let _ = send(&app, to, &push.message, push.urgent).await?;
                }
                Ok(())
            });
        }
    };
    loop {
        let mut live = app.events.watch(None).live;
        let mut me = Watching::start(&app)?;
        loop {
            let due = me.due();
            tokio::select! {
                event = live.recv() => match event {
                    Some(event) => send_all(me.event(&app, &event)),
                    None => break,
                },
                () = tokio::time::sleep_until(due.unwrap_or_else(Instant::now)), if due.is_some() => send_all(me.reviews(&app)),
            }
        }
    }
}

#[cfg(test)]
mod tests;
