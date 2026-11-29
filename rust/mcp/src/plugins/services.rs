//! The board's services as a plugin sees them (`PluginHost`, apps/server/src/plugins/host.ts; docs/plan/15-plugins.md,
//! The board's services), answered here for the plugin host: plain values in, plain values out, its failures as
//! `PluginError`s ([`Failure`]). What needs more of the server than the database and the bus (its address, sending to a
//! task) is the composition root's, through [`BoardLinks`].
//!
//! Also here: what a plugin is told of a run ([`run_context`], [`caller_context`]), and the board's tables each plugin
//! may copy in its migrations ([`IMPORTABLE`]), read as SQLite gives them.

use std::sync::Arc;

use base64::Engine as _;
use futures_util::future::BoxFuture;
use huntaway_board::tasks::repo as task_repo;
use huntaway_platform::db::Db;
use huntaway_platform::events::Events;
use huntaway_protocol::contracts::Task;
use huntaway_store::rows::{profile, project, run};
use rusqlite::types::ValueRef;
use serde::Deserialize;
use serde_json::{Map, Value, json};

use super::peer::{Answer, Failure};
use crate::board::reach::{RefError, Within, resolve_task};
use crate::tool::Caller;

/// The board's tables each plugin may copy in its migrations (`PluginImport`, apps/server/src/plugins/start.ts
/// `IMPORTABLE`): what the board had built in that the plugin now does.
pub const IMPORTABLE: &[(&str, &[&str])] = &[(
    "docs",
    &[
        "docs",
        "doc_versions",
        "doc_pages",
        "doc_labels",
        "doc_images",
        "doc_version_images",
        "doc_comments",
        "docs_site_clients",
        "docs_site_connections",
        "docs_site_published",
    ],
)];

/// The tables `plugin` may copy.
pub fn importable(plugin: &str) -> &'static [&'static str] {
    IMPORTABLE
        .iter()
        .find(|(id, _)| *id == plugin)
        .map(|(_, t)| *t)
        .unwrap_or(&[])
}

/// What the plugins need of the server that the database and the bus can't give.
pub trait BoardLinks: Send + Sync + 'static {
    /// The board's address for links people open (`boardUrl`): its Public URL setting, else
    /// `http://127.0.0.1:<the port it listens on>`; no trailing `/` ([`board_url_of`]).
    fn board_url(&self) -> String;
    /// A message to a task's agent, as the board sends one (`sendToTask`): `not_found` when the task is gone,
    /// `unavailable` when the host runs no agents, `conflict` when the board won't send it now.
    fn send_to_task(&self, task: String, text: String) -> BoxFuture<'static, Result<(), Failure>>;
}

/// `boardUrlOf`: the Public URL setting (trimmed), else this machine's address on `port`; no trailing `/`.
pub fn board_url_of(public_url: Option<&str>, port: u16) -> String {
    let set = public_url.map(str::trim).unwrap_or("");
    let url = if set.is_empty() {
        format!("http://127.0.0.1:{port}")
    } else {
        set.to_owned()
    };
    url.trim_end_matches('/').to_owned()
}

/// A task as a plugin sees it (`asTask`).
pub fn as_task(t: &Task) -> Value {
    let v = serde_json::to_value(t).unwrap_or(Value::Null);
    json!({
        "id": v["id"],
        "key": v["key"],
        "title": v["title"],
        "kind": v["kind"],
        "status": v["status"],
        "profile_id": v["profile_id"],
        "project_id": v["project_id"],
    })
}

fn as_project(p: &project::ProjectRow) -> Value {
    json!({ "id": p.id, "key": p.key, "name": p.name, "profile_id": p.profile_id, "repo_path": p.repo_path })
}

fn as_profile(p: &profile::ProfileRow) -> Value {
    json!({ "id": p.id, "name": p.name })
}

fn defect(e: impl std::fmt::Display) -> Failure {
    Failure::failed(format!("database: {e}"))
}

impl From<rusqlite::Error> for Failure {
    fn from(e: rusqlite::Error) -> Failure {
        defect(e)
    }
}

/// The run context of `task` (its project, a profile named `profile`), for run `run_id`.
fn context(
    c: &rusqlite::Connection,
    run_id: &str,
    task: &Task,
    profile: Value,
) -> Result<Value, Failure> {
    let project = match &task.project_id {
        Some(id) => project::get(c, id).map_err(defect)?.map(|p| as_project(&p)),
        None => None,
    };
    let review = serde_json::to_value(task.kind).ok() == Some(json!("review"));
    Ok(json!({
        "run_id": run_id,
        "task": as_task(task),
        "project": project.unwrap_or(Value::Null),
        "profile": profile,
        "review": review,
    }))
}

/// What a plugin is told of the run `run_id` (`contextOfRun`): None when the run, its task or its profile is gone.
pub fn run_context(db: &Db, run_id: &str) -> Option<Value> {
    db.read(|c| {
        let Some(run) = run::get(c, run_id).map_err(defect)? else {
            return Ok(None);
        };
        let Some(task) =
            task_repo::get(c, &run.task_id).map_err(|e| Failure::failed(format!("{e:?}")))?
        else {
            return Ok(None);
        };
        let Some(p) = profile::get(c, &task.profile_id).map_err(defect)? else {
            return Ok(None);
        };
        context(c, run_id, &task, as_profile(&p)).map(Some)
    })
    .unwrap_or_else(|e: Failure| {
        tracing::error!(module = "plugins", "a run's context: {}", e.message);
        None
    })
}

/// What a plugin is told of the run a call came from (`contextOf`): its task, the task's project, and its profile by
/// the caller's name. None for a caller that isn't an agent of this host.
pub fn caller_context(db: &Db, caller: &Caller) -> Result<Option<Value>, Failure> {
    let Some((run, task)) = caller.local() else {
        return Ok(None);
    };
    db.read(|c| {
        let Some(t) = task_repo::get(c, &task.id).map_err(|e| Failure::failed(format!("{e:?}")))?
        else {
            return Ok(None);
        };
        let profile = json!({ "id": t.profile_id, "name": caller.profile.name });
        context(c, &run.id, &t, profile).map(Some)
    })
}

/// A value of the board's database as JSON, a BLOB as `{ "$blob": <base64> }` (the plugin host makes it bytes again).
fn cell(v: ValueRef<'_>) -> Value {
    match v {
        ValueRef::Null => Value::Null,
        ValueRef::Integer(i) => Value::from(i),
        ValueRef::Real(f) => serde_json::Number::from_f64(f).map_or(Value::Null, Value::Number),
        ValueRef::Text(t) => Value::String(String::from_utf8_lossy(t).into_owned()),
        ValueRef::Blob(b) => {
            json!({ "$blob": base64::engine::general_purpose::STANDARD.encode(b) })
        }
    }
}

/// Every row of the board's `table`, its columns in order.
pub fn table_rows(db: &Db, table: &str) -> Result<Vec<Value>, Failure> {
    db.read(|c| {
        let mut stmt = c.prepare(&format!("SELECT * FROM \"{}\"", table.replace('"', "\"\"")))?;
        let names: Vec<String> = stmt.column_names().map(|s| s.to_string()).collect();
        let rows = stmt.query_map([], |r| {
            let mut row = Map::new();
            for (i, name) in names.iter().enumerate() {
                row.insert(name.clone(), cell(r.get_ref(i)?));
            }
            Ok(Value::Object(row))
        })?;
        rows.collect::<Result<Vec<_>, rusqlite::Error>>()
    })
    .map_err(|e: rusqlite::Error| defect(e))
}

/// The board's services, answering the plugin host.
pub struct Services {
    pub db: Arc<Db>,
    pub events: Arc<Events>,
    pub links: Arc<dyn BoardLinks>,
}

#[derive(Deserialize)]
struct Id {
    id: String,
}

#[derive(Deserialize)]
struct Ref {
    r#ref: String,
}

#[derive(Deserialize)]
struct SendTo {
    task: String,
    text: String,
}

#[derive(Deserialize)]
struct Emit {
    plugin: String,
    topic: String,
    #[serde(default)]
    profile_id: Option<String>,
    #[serde(default)]
    data: Value,
    #[serde(default)]
    reload: bool,
}

#[derive(Deserialize)]
struct Table {
    plugin: String,
    #[serde(default)]
    table: String,
}

fn params<T: serde::de::DeserializeOwned>(v: Value) -> Result<T, Failure> {
    serde_json::from_value(v).map_err(|e| Failure::new("invalid", e.to_string()))
}

impl Services {
    fn now(&self, method: &str, p: Value) -> Result<Value, Failure> {
        match method {
            "boardUrl" => Ok(Value::String(self.links.board_url())),
            "profiles" => self
                .db
                .read(profile::list)
                .map(|all| Value::Array(all.iter().map(as_profile).collect()))
                .map_err(defect),
            "profile" => {
                let Id { id } = params(p)?;
                self.db
                    .read(|c| profile::get(c, &id))
                    .map(|p| p.as_ref().map_or(Value::Null, as_profile))
                    .map_err(defect)
            }
            "project" => {
                let Id { id } = params(p)?;
                self.db
                    .read(|c| project::get(c, &id))
                    .map(|p| p.as_ref().map_or(Value::Null, as_project))
                    .map_err(defect)
            }
            "task" => {
                let Ref { r#ref } = params(p)?;
                match self
                    .db
                    .read(|c| Ok::<_, rusqlite::Error>(resolve_task(c, &r#ref, &Within::default())))
                    .map_err(defect)?
                {
                    Ok(t) => Ok(as_task(&t)),
                    Err(RefError::NotFound | RefError::Ambiguous(_)) => Ok(Value::Null),
                    Err(RefError::Defect(d)) => Err(Failure::failed(d)),
                }
            }
            "emit" => {
                let e: Emit = params(p)?;
                self.events.emit(
                    "plugin",
                    [
                        ("plugin".to_owned(), Value::String(e.plugin)),
                        ("topic".to_owned(), Value::String(e.topic)),
                        (
                            "profile_id".to_owned(),
                            e.profile_id.map_or(Value::Null, Value::String),
                        ),
                        ("data".to_owned(), e.data),
                        ("reload".to_owned(), Value::Bool(e.reload)),
                    ],
                );
                Ok(Value::Null)
            }
            "importable" => {
                let Table { plugin, .. } = params(p)?;
                Ok(json!(importable(&plugin)))
            }
            "importRows" => {
                let Table { plugin, table } = params(p)?;
                if !importable(&plugin).contains(&table.as_str()) {
                    return Err(Failure::not_found(format!(
                        "the board has no table {table} for plugin {plugin} to copy"
                    )));
                }
                table_rows(&self.db, &table).map(Value::Array)
            }
            _ => Err(Failure::not_found(format!(
                "the board has no service {method}"
            ))),
        }
    }
}

impl Answer for Services {
    fn answer(&self, method: String, p: Value) -> BoxFuture<'static, Result<Value, Failure>> {
        if method == "sendToTask" {
            let links = self.links.clone();
            return Box::pin(async move {
                let SendTo { task, text } = params(p)?;
                links.send_to_task(task, text).await.map(|()| Value::Null)
            });
        }
        // Reads of the database are quick and local: answered at once.
        let out = self.now(&method, p);
        Box::pin(async move { out })
    }
}
