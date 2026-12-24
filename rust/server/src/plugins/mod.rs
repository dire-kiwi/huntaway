//! The board's plugins (docs/plan/15-plugins.md): packages in TypeScript, which run in a process of their own on Node
//! (`apps/server/src/plugin-host.ts`). The two speak in lines of JSON: each asks the other under a number and is answered
//! under it, and a plugin's events come as they are.

use std::collections::{BTreeMap, HashMap};
use std::process::Stdio;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::body::Bytes;
use axum::extract::{Path, State as Given};
use axum::http::{HeaderMap, Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use rusqlite::Connection;
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWriteExt, BufReader};
use tokio::process::Command;
use tokio::sync::{mpsc, oneshot, watch};

use crate::app::{App, Inner};
use crate::contract::types::*;
use crate::error::{Error, Res, not_found};
use crate::mcp::{self, Caller, PluginServer, Told, Tool, ToolError, no};
use crate::platform::json;
use crate::platform::lock::held;
use crate::platform::text::secs;
use crate::projects::repo as projects;
use crate::rpc::session::{Headers, Kind, Session};
use crate::runs::queue::Outgoing;
use crate::runs::run::Run;
use crate::runs::{run, start as runs};
use crate::settings::host;
use crate::tasks::{refs, repo as tasks};
use crate::{info, profiles, warn};

/// How long whoever needs the plugins waits for them to have started.
const STARTING: Duration = secs(30);
/// Before the process is started again after it ended, and the most that grows to.
const AGAIN: Duration = secs(1);
const LONGEST: Duration = secs(60);

#[derive(Clone, Debug, Deserialize)]
struct Server {
    tools: Vec<Tool>,
    pre_approved: bool,
    most: usize,
}
#[derive(Clone, Debug, Deserialize)]
struct Plugin {
    info: PluginInfo,
    mcp: Option<Server>,
    /// The scope each of its calls needs.
    calls: BTreeMap<String, String>,
}
#[derive(Clone, Debug, Deserialize)]
struct Failed {
    reason: String,
    message: String,
}
type Plugins = Arc<Vec<Plugin>>;
type Answer = Result<Value, Failed>;

/// The process there is now: what is written to it, and who waits for its answers.
struct Process {
    lines: mpsc::UnboundedSender<Value>,
    waiting: HashMap<i64, oneshot::Sender<Answer>>,
}
pub struct State {
    /// None while they start.
    known: watch::Sender<Option<Plugins>>,
    process: Mutex<Option<Process>>,
    count: AtomicI64,
}
impl Default for State {
    fn default() -> Self {
        Self { known: watch::Sender::new(Some(Arc::default())), process: Mutex::default(), count: AtomicI64::new(0) }
    }
}
impl State {
    fn now(&self) -> Plugins {
        self.known.borrow().clone().unwrap_or_default()
    }
    fn of(&self, id: &str) -> Option<Plugin> {
        self.now().iter().find(|p| p.info.id == id).cloned()
    }
}

/// Waits for them to have started, but not for ever.
pub async fn ready(app: &Inner) {
    let mut known = app.plugins.known.subscribe();
    let _ = tokio::time::timeout(STARTING, known.wait_for(Option::is_some)).await;
}

async fn ask(app: &Inner, plugin: &str, what: &str, mut more: Value) -> Answer {
    let gone = || Failed { reason: "unavailable".into(), message: "the plugins aren't running".into() };
    let (tell, told) = oneshot::channel();
    let id = app.plugins.count.fetch_add(1, Ordering::Relaxed);
    more["id"] = id.into();
    more["plugin"] = plugin.into();
    more["do"] = what.into();
    {
        let mut process = held(&app.plugins.process);
        let process = process.as_mut().ok_or_else(gone)?;
        process.waiting.insert(id, tell);
        process.lines.send(more).map_err(|_| gone())?;
    }
    told.await.unwrap_or_else(|_| Err(gone()))
}

// What a plugin is told of the board.

fn profile_json(id: &str, name: &str) -> Value {
    json!({"id": id, "name": name})
}
fn project_json(p: &Project) -> Value {
    json!({"id": p.id, "key": p.key, "name": p.name, "profile_id": p.profile_id, "repo_path": p.repo_path})
}
fn task_json(t: &Task) -> Value {
    json!({"id": t.id, "key": t.key, "title": t.title, "kind": t.kind, "status": t.status, "profile_id": t.profile_id, "project_id": t.project_id})
}
fn run_json(c: &Connection, run: &Run, task: &Task) -> Res<Value> {
    let project = task.project_id.as_deref().map(|p| projects::get(c, p)).transpose()?.flatten();
    let name = profiles::get(c, &task.profile_id)?.map(|p| p.name).unwrap_or_default();
    Ok(json!({
        "run_id": run.id,
        "task": task_json(task),
        "project": project.as_ref().map(project_json),
        "profile": profile_json(&task.profile_id, &name),
        "review": task.kind == TaskKind::Review,
    }))
}
fn run_of(app: &Inner, id: &str) -> Res<Option<Value>> {
    app.read(|t| {
        let Some(run) = run::get(t, id)? else { return Ok(None) };
        let Some(task) = tasks::get(t, &run.task_id)? else { return Ok(None) };
        run_json(t, &run, &task).map(Some)
    })
}

/// What the process asks of the board.
fn asked(app: &Inner, line: &Value) -> Res<Value> {
    let word = |name: &str| line[name].as_str().unwrap_or_default();
    let id = word("id");
    app.read(|t| {
        Ok(match word("host") {
            "address" => json!({"public_url": host::get(t)?.public_url, "port": app.port()}),
            "profiles" => profiles::all(t)?.iter().map(|p| profile_json(&p.id, &p.name)).collect(),
            "profile" => profiles::get(t, id)?.map(|p| profile_json(&p.id, &p.name)).into(),
            "project" => projects::get(t, id)?.as_ref().map(project_json).into(),
            "task" => match refs::resolve(t, id) {
                Ok(task) => task_json(&task),
                Err(Error::NotFound { .. }) => Value::Null,
                Err(e) => return Err(e),
            },
            other => return Err(not_found("board service", other)),
        })
    })
}
async fn send(app: &App, line: &Value) -> Result<(), Failed> {
    let word = |name: &str| line[name].as_str().unwrap_or_default();
    let given = Outgoing { text: word("text").into(), source: "board", ..Outgoing::default() };
    let failed = |reason: &str, message: String| Failed { reason: reason.into(), message };
    match runs::send(app, word("id"), given).await {
        Ok(_) => Ok(()),
        Err(Error::NotFound { id, .. }) => Err(failed("not_found", format!("task {id} is gone"))),
        Err(e @ Error::Unavailable { .. }) => Err(failed("unavailable", e.text())),
        Err(e @ Error::Conflict { .. }) => Err(failed("conflict", e.text())),
        Err(e) => Err(failed("failed", e.text())),
    }
}
async fn answered(app: App, line: Value) {
    let done = match line["host"].as_str() {
        Some("sendToTask") => send(&app, &line).await.map(|()| Value::Null),
        _ => asked(&app, &line).map_err(|e| Failed { reason: "failed".into(), message: e.text() }),
    };
    let said = match done {
        Ok(value) => json!({"answer": line["ask"], "ok": value}),
        Err(e) => json!({"answer": line["ask"], "error": {"reason": e.reason, "message": e.message}}),
    };
    if let Some(process) = held(&app.plugins.process).as_ref() {
        let _ = process.lines.send(said);
    }
}

fn heard(app: &App, mut line: Value) {
    if !line["ask"].is_null() {
        tokio::spawn(answered(app.clone(), line));
    } else if !line["emit"].is_null() {
        let event = line["emit"].take();
        if let Err(e) = app.tx(|t| {
            t.emit(event);
            Ok(())
        }) {
            warn!("plugins", "a plugin's event wasn't told: {e}");
        }
    } else if !line["ready"].is_null() {
        match serde_json::from_value::<Vec<Plugin>>(line["ready"].take()) {
            Ok(all) => {
                info!("plugins", "{} started", all.iter().map(|p| p.info.id.as_str()).collect::<Vec<_>>().join(", "));
                app.plugins.known.send_replace(Some(Arc::new(all)));
            }
            Err(e) => warn!("plugins", "their process said of them what can't be read: {e}"),
        }
    } else if let Some(waits) = line["id"].as_i64().and_then(|id| held(&app.plugins.process).as_mut()?.waiting.remove(&id)) {
        let failed = || Failed { reason: "failed".into(), message: "it failed".into() };
        let done = if line["error"].is_null() { Ok(line["ok"].take()) } else { Err(serde_json::from_value(line["error"].take()).unwrap_or_else(|_| failed())) };
        let _ = waits.send(done);
    }
}
async fn told(from: impl AsyncRead + Unpin) {
    let mut lines = BufReader::new(from).lines();
    while let Ok(Some(line)) = lines.next_line().await {
        eprintln!("{line}");
    }
}

/// Runs the process until it ends.
async fn run_once(app: &App, file: &str) -> std::io::Result<()> {
    let given = json!({
        "root": app.dir.text(),
        "database": app.dir.database(),
        "host_id": app.identity.host_id,
        "host_name": app.identity.host_name,
        "demo": app.config.demo,
    });
    let mut command = Command::new(&app.config.node_bin);
    command.args(["--disable-warning=ExperimentalWarning", file]).arg(given.to_string());
    let mut child = command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true).spawn()?;
    let (Some(mut input), Some(output), Some(errors)) = (child.stdin.take(), child.stdout.take(), child.stderr.take()) else {
        return Err(std::io::Error::other("it has no input or output"));
    };
    let (lines, mut to_write) = mpsc::unbounded_channel::<Value>();
    *held(&app.plugins.process) = Some(Process { lines, waiting: HashMap::new() });
    let writing = async {
        while let Some(line) = to_write.recv().await {
            input.write_all(format!("{line}\n").as_bytes()).await?;
        }
        std::io::Result::Ok(())
    };
    let reading = async {
        let mut lines = BufReader::new(output).lines();
        while let Some(line) = lines.next_line().await? {
            match json::from_str(&line) {
                Ok(line) => heard(app, line),
                Err(_) => eprintln!("{line}"),
            }
        }
        std::io::Result::Ok(())
    };
    let ended = tokio::select! {
        done = reading => done,
        done = writing => done,
        () = async { told(errors).await; std::future::pending().await } => Ok(()),
    };
    *held(&app.plugins.process) = None;
    ended
}
async fn running(app: App, file: String) -> Res<()> {
    let mut wait = AGAIN;
    loop {
        let started = tokio::time::Instant::now();
        let ended = run_once(&app, &file).await;
        // Whoever waits for them to start gets on without them.
        app.plugins.known.send_if_modified(|k| k.is_none() && k.replace(Arc::default()).is_none());
        if let Err(e) = &ended
            && e.kind() == std::io::ErrorKind::NotFound
        {
            warn!("plugins", "{} isn't there, so the plugins (documents among them) aren't either", app.config.node_bin);
            return Ok(());
        }
        wait = if started.elapsed() > LONGEST { AGAIN } else { (wait * 2).min(LONGEST) };
        warn!("plugins", "their process ended{}; starting it again in {} s", ended.err().map(|e| format!(": {e}")).unwrap_or_default(), wait.as_secs());
        tokio::time::sleep(wait).await;
    }
}
pub fn start(app: &App) {
    let Some(file) = app.config.plugin_host.clone() else { return };
    app.plugins.known.send_replace(None);
    crate::app::spawn("plugins", running(app.clone(), file));
}

// Their MCP servers.

pub fn servers(app: &Inner) -> Vec<PluginServer> {
    let of = |p: &Plugin| {
        let server = p.mcp.as_ref()?;
        Some(PluginServer { name: p.info.id.clone(), pre_approved: server.pre_approved, tools: server.tools.iter().map(|t| t.name.clone()).collect() })
    };
    app.plugins.now().iter().filter_map(of).collect()
}
pub fn serves(app: &Inner, server: &str) -> bool {
    app.plugins.of(server).is_some_and(|p| p.mcp.is_some())
}
pub fn most(app: &Inner, server: &str) -> usize {
    app.plugins.of(server).and_then(|p| p.mcp).map_or(0, |m| m.most)
}
pub fn tool(app: &Inner, server: &str, name: &str) -> Option<Tool> {
    app.plugins.of(server)?.mcp?.tools.into_iter().find(|t| t.name == name)
}
/// What a run's client asks of a plugin's server, besides calling a tool.
pub async fn answer(app: &Inner, run: &str, server: &str, request: (&Value, &str, &Value)) -> Value {
    let what = match request.1 {
        "initialize" => "instructions",
        "tools/list" => "offers",
        _ => return mcp::plugins_answer(app, server, request, None, &[]),
    };
    let said = match run_of(app, run) {
        Ok(Some(run)) => ask(app, server, what, json!({"run": run})).await.unwrap_or_else(|e| {
            warn!("plugins", "{server} didn't say its {what}: {}", e.message);
            Value::Null
        }),
        _ => Value::Null,
    };
    let tools = app.plugins.of(server).and_then(|p| p.mcp).map(|m| m.tools).unwrap_or_default();
    let is_offered = |t: &Tool| said.as_array().is_some_and(|names| names.iter().any(|n| *n == t.name));
    let tools: Vec<Tool> = tools.into_iter().filter(is_offered).collect();
    mcp::plugins_answer(app, server, request, said.as_str().map(str::to_owned), &tools)
}
pub async fn run_tool(app: &App, server: &str, name: &str, args: Value, caller: &Caller) -> Told<Value> {
    let (run, task) = caller.local(name)?;
    let run = app.read(|t| run_json(t, run, task)).map_err(ToolError::from)?;
    ask(app, server, "tool", json!({"run": run, "tool": name, "args": args, "call_id": caller.call})).await.map_err(|e| no(e.message))
}

// Their pages, calls and routes.

pub async fn list(app: &Inner) -> Vec<PluginInfo> {
    ready(app).await;
    app.plugins.now().iter().map(|p| p.info.clone()).collect()
}
fn session_json(s: &Session) -> Value {
    let kind = match s.kind {
        Kind::Device => "device",
        Kind::Link => "link",
        Kind::Board | Kind::Nobody => "board",
    };
    json!({"kind": kind, "device_id": s.device_id, "scopes": s.scopes})
}
fn failed(plugin: &str, e: &Failed) -> Error {
    Error::Tagged(json!({"_tag": "PluginFailed", "plugin": plugin, "reason": e.reason, "message": e.message}))
}
pub async fn page(app: &Inner, given: &PluginPageRequest, session: &Session) -> Res<Value> {
    ready(app).await;
    let has = |info: &PluginInfo| match given.slot {
        PluginPageRequestSlot::Page => true,
        PluginPageRequestSlot::Settings => info.settings.is_some(),
        PluginPageRequestSlot::Task => info.task,
    };
    if !app.plugins.of(&given.plugin).is_some_and(|p| p.info.error.is_none() && has(&p.info)) {
        return Err(not_found("plugin page", &format!("{}/{}", given.plugin, given.slot)));
    }
    let mut request = serde_json::to_value(given).unwrap_or_default();
    request["session"] = session_json(session);
    ask(app, &given.plugin, "page", request).await.map_err(|e| failed(&given.plugin, &e))
}
pub async fn call(app: &Inner, given: PluginsCallPayload, session: &Session) -> Res<Value> {
    ready(app).await;
    let PluginsCallPayload { plugin, method, payload } = given;
    let scope = app.plugins.of(&plugin).and_then(|mut p| p.calls.remove(&method));
    let scope = scope.ok_or_else(|| not_found("plugin call", &format!("{plugin}.{method}")))?;
    if !session.may(&scope) {
        return Err(Error::Forbidden { scope });
    }
    let request = json!({"method": method, "payload": payload, "session": session_json(session)});
    ask(app, &plugin, "call", request).await.map_err(|e| failed(&plugin, &e))
}

/// `/plugins/<plugin>/…`: a plugin's own HTTP.
pub async fn route(Given(app): Given<App>, Path((plugin, _)): Path<(String, String)>, method: Method, uri: Uri, headers: HeaderMap, body: Bytes) -> Response {
    #[derive(Deserialize)]
    struct Answered {
        status: u16,
        headers: Vec<(String, String)>,
        body: String,
    }
    ready(&app).await;
    let given = Headers::of_http(&headers);
    let is_boards = given.bearer().is_some_and(|token| crate::platform::text::same_secret(token, &app.identity.token));
    // What is about the connection, not about what is asked.
    let kept = |name: &str| !matches!(name, "connection" | "content-length" | "transfer-encoding" | "host" | "authorization" | "upgrade");
    let headers: BTreeMap<&str, &str> = headers.iter().filter_map(|(k, v)| Some((k.as_str(), v.to_str().ok()?))).filter(|(k, _)| kept(k)).collect();
    let request = json!({"method": method.as_str(), "url": uri.to_string(), "headers": headers, "body": STANDARD.encode(&body), "board": is_boards});
    let done = ask(&app, &plugin, "route", request).await;
    let answer = done.and_then(|v| serde_json::from_value::<Answered>(v).map_err(|e| Failed { reason: "failed".into(), message: e.to_string() }));
    match answer {
        Ok(a) => {
            let mut response = STANDARD.decode(a.body).unwrap_or_default().into_response();
            *response.status_mut() = StatusCode::from_u16(a.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
            response.headers_mut().clear();
            for (name, value) in a.headers {
                if let (Ok(name), Ok(value)) = (axum::http::HeaderName::try_from(name), value.parse()) {
                    response.headers_mut().append(name, value);
                }
            }
            response
        }
        Err(e) => {
            let status = if e.reason == "unavailable" { StatusCode::SERVICE_UNAVAILABLE } else { StatusCode::INTERNAL_SERVER_ERROR };
            crate::http::json(status, &json!({"error": e.message}))
        }
    }
}

#[cfg(test)]
mod tests;
