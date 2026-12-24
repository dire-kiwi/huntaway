//! `board.watch`: everything on the board, and then each change of it (docs/plan/05-protocol.md). A client that says so
//! is told less of the tasks it doesn't show (`compact`), and only a task's changed fields (`deltas`).

use std::collections::{HashMap, HashSet};

use serde_json::{Map, Value, json};
use tokio::sync::mpsc;

use crate::app::App;
use crate::contract::types::{BoardWatchPayload, Task};
use crate::error::Res;
use crate::platform::db::Tx;
use crate::platform::events::{Event, Since};
use crate::rpc::{Answer, stream};
use crate::{profiles, projects, settings, tasks};

type Object = Map<String, Value>;

/// The fields that a compact task always has.
const CORE: &[&str] = &["id", "profile_id", "kind", "number", "key", "position", "title", "status", "cost_usd", "last_activity_at", "created_at", "updated_at"];

fn is_default(key: &str, value: &Value) -> bool {
    match value {
        Value::Null | Value::Bool(false) => true,
        Value::Array(a) => a.is_empty(),
        Value::String(s) => (key == "description" && s.is_empty()) || (key == "worktree_state" && s == "none"),
        _ => false,
    }
}

/// A task without the fields that are as they are for most.
fn compact(mut task: Object) -> Object {
    task.retain(|k, v| CORE.contains(&k.as_str()) || !is_default(k, v));
    task
}

/// The fields of a task that changed.
fn diff(before: &Object, after: &Object) -> Object {
    let mut patch: Object = after.iter().filter(|(k, v)| *k != "id" && before.get(*k) != Some(*v)).map(|(k, v)| (k.clone(), v.clone())).collect();
    for key in before.keys().filter(|k| !after.contains_key(*k)) {
        // One that isn't told any more is as it is for most.
        patch.insert(key.clone(), if key == "detail_omitted" { Value::Bool(false) } else { Value::Null });
    }
    patch
}

fn is_running(v: &Value) -> bool {
    v["state"] == "running"
}

/// What a compact client needs of the tasks: not those of archived projects, nor reviews that are over.
fn slim(tasks: Vec<Object>, archived: &HashSet<String>) -> Vec<Object> {
    let text = |t: &Object, k: &str| t.get(k).and_then(Value::as_str).unwrap_or_default().to_owned();
    let mut out = vec![];
    for mut t in tasks {
        if archived.contains(&text(&t, "project_id")) || (text(&t, "kind") == "review" && t.get("running") != Some(&Value::Bool(true))) {
            continue;
        }
        let review = t.get("review").is_some_and(|r| !r.is_null());
        let summaries = t.get("summaries").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
        let running = t.get("review").is_some_and(is_running) || summaries.iter().any(is_running);
        if text(&t, "status") == "done" && !running && (review || !summaries.is_empty()) {
            t.insert("review".into(), Value::Null);
            t.insert("summaries".into(), json!([]));
            t.insert("detail_omitted".into(), json!(true));
        }
        out.push(t);
    }
    out
}

fn object(task: &Task) -> Res<Object> {
    match serde_json::to_value(task)? {
        Value::Object(o) => Ok(o),
        _ => Ok(Object::new()),
    }
}

struct Snapshot {
    rest: Object,
    tasks: Vec<Object>,
    archived: HashSet<String>,
}

fn snapshot(app: &App, t: &Tx<'_>, seq: i64) -> Res<Snapshot> {
    let profiles = profiles::all(t)?;
    let (mut active, mut archived) = (vec![], vec![]);
    for profile in &profiles {
        for p in projects::repo::of_profile(t, &profile.id)? {
            if p.archived_at.is_some() { archived.push(p) } else { active.push(p) }
        }
    }
    let ids = archived.iter().map(|p| p.id.clone()).collect();
    let rest = json!({
        "type": "snapshot",
        "seq": seq,
        "profiles": profiles,
        "configs": profiles::configs::wired(app, t)?,
        "projects": active,
        "archived_projects": archived,
        "pens": tasks::pens::all(t)?,
        "settings": settings::host::get(t)?,
        "usage": profiles::usage::snapshot(app, &profiles::configs::rows(t)?),
        "approvals": crate::permissions::approvals(t)?,
    });
    let Value::Object(rest) = rest else { unreachable!("it is an object") };
    Ok(Snapshot { rest, tasks: tasks::repo::all(t)?.iter().map(object).collect::<Res<_>>()?, archived: ids })
}

/// One client's view of the board: what it was told so far, for what to tell it next.
#[derive(Default)]
struct View {
    compact: bool,
    deltas: bool,
    seen: HashMap<String, Object>,
    archived: HashSet<String>,
}

impl View {
    fn tell(&mut self, event: &Event) -> Option<Value> {
        let text = |v: &Value| v.as_str().unwrap_or_default().to_owned();
        match event["type"].as_str().unwrap_or_default() {
            "task" => {
                let task = &event["task"];
                if self.compact && self.archived.contains(&text(&task["project_id"])) {
                    return None;
                }
                if self.deltas
                    && let Some(task) = task.as_object()
                {
                    let id = text(&event["task"]["id"]);
                    if let Some(before) = self.seen.insert(id.clone(), task.clone()) {
                        return Some(json!({"type": "task_patch", "id": id, "patch": diff(&before, task), "seq": event["seq"]}));
                    }
                }
            }
            "task_deleted" => {
                self.seen.remove(&text(&event["id"]));
            }
            "project_deleted" => {
                let id = text(&event["id"]);
                self.archived.remove(&id);
                self.seen.retain(|_, t| t.get("project_id").and_then(Value::as_str) != Some(&id));
            }
            "project" if self.compact => {
                let id = text(&event["project"]["id"]);
                if !event["project"]["archived_at"].is_null() {
                    self.archived.insert(id);
                } else if self.archived.remove(&id) {
                    // Its tasks were never told.
                    return Some(json!({"type": "resync", "seq": event["seq"]}));
                }
            }
            _ => {}
        }
        Some((**event).clone())
    }
}

pub fn watch(app: &App, asked: BoardWatchPayload) -> Answer {
    let app = app.clone();
    stream(async move |out| {
        if let Err(e) = tell(&app, asked, &out).await {
            let _ = out.send(Err(e)).await;
        }
    })
}

async fn tell(app: &App, asked: BoardWatchPayload, out: &mpsc::Sender<Res<Value>>) -> Res<()> {
    let mut view = View { compact: asked.compact == Some(true), deltas: asked.deltas == Some(true), ..View::default() };
    let events_only = asked.events_only == Some(true);
    let since = asked.since.filter(|_| !events_only).map(|s| Since { boot: s.boot, seq: s.seq });
    let mut watching = app.events.watch(since.as_ref());
    let mut first = vec![json!({"type": "hello", "host_id": app.identity.host_id, "boot": app.events.boot, "seq": watching.seq})];
    let replay = watching.replay.take();
    if let Some(replay) = &replay {
        if view.compact {
            view.archived = app.read(|t| Ok(projects::repo::all(t)?.into_iter().filter(|p| p.archived_at.is_some()).map(|p| p.id).collect()))?;
            // One that was unarchived meanwhile was archived when this client left.
            let back = replay.iter().filter(|e| e["type"] == "project" && e["project"]["archived_at"].is_null());
            view.archived.extend(back.filter_map(|e| e["project"]["id"].as_str().map(str::to_owned)));
        }
    } else if !events_only {
        let mut now = app.read(|t| snapshot(app, t, watching.seq))?;
        view.archived = now.archived;
        if view.compact {
            now.tasks = slim(now.tasks, &view.archived);
        }
        if view.deltas {
            view.seen = now.tasks.iter().filter_map(|t| Some((t.get("id")?.as_str()?.to_owned(), t.clone()))).collect();
        }
        if view.compact {
            now.tasks = now.tasks.into_iter().map(compact).collect();
            now.rest.insert("compact".into(), json!(true));
        }
        now.rest.insert("tasks".into(), json!(now.tasks));
        first.push(Value::Object(now.rest));
    }
    for message in first {
        if out.send(Ok(message)).await.is_err() {
            return Ok(());
        }
    }
    let mut missed = replay.unwrap_or_default().into_iter();
    loop {
        let event = match missed.next() {
            Some(event) => event,
            // The end of the events is one that was too slow to take them.
            None => watching.live.recv().await.unwrap_or_else(|| app.events.resync()),
        };
        let over = event["type"] == "resync";
        let Some(message) = view.tell(&event) else { continue };
        let over = over || message["type"] == "resync";
        if out.send(Ok(message)).await.is_err() || over {
            return Ok(());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(v: Value) -> Event {
        std::sync::Arc::new(v)
    }

    #[test]
    fn a_patch_has_only_what_changed() {
        let mut view = View { deltas: true, ..View::default() };
        let told = |title: &str, more: Value| {
            let mut task = json!({"id": "a", "title": title, "status": "todo"});
            task.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
            event(json!({"type": "task", "task": task, "seq": 1}))
        };
        assert_eq!(view.tell(&told("one", json!({"detail_omitted": true}))).unwrap()["type"], "task");
        let patch = view.tell(&told("two", json!({"lead_id": "b"}))).unwrap();
        assert_eq!(patch, json!({"type": "task_patch", "id": "a", "seq": 1, "patch": {"title": "two", "lead_id": "b", "detail_omitted": false}}));
    }

    #[test]
    fn a_compact_task_leaves_out_what_most_have() {
        let task = serde_json::to_value(Task::default()).unwrap();
        let slim = compact(task.as_object().unwrap().clone());
        assert_eq!(slim.keys().map(String::as_str).collect::<HashSet<_>>(), CORE.iter().copied().collect());
    }

    #[test]
    fn a_project_that_is_back_starts_over() {
        let mut view = View { compact: true, archived: HashSet::from(["p".to_owned()]), ..View::default() };
        assert_eq!(view.tell(&event(json!({"type": "task", "task": {"id": "a", "project_id": "p"}, "seq": 1}))), None);
        let back = view.tell(&event(json!({"type": "project", "project": {"id": "p", "archived_at": null}, "seq": 2}))).unwrap();
        assert_eq!(back, json!({"type": "resync", "seq": 2}));
    }
}
