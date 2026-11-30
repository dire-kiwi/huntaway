//! The plugins this host runs (apps/server/src/plugins; docs/plan/15-plugins.md; HE-141, R7.13). A plugin is TypeScript
//! on Effect, so the Rust host runs them in a Node process of their own, the plugin host (apps/plugin-host), which it
//! starts as it starts and talks to over the child's stdin and stdout ([`peer`]). The plugin host keeps each plugin as
//! the TS server does: its folder and database (`<data>/plugins/<id>/plugin.db`, its migrations in its own
//! `migrations` table, its secrets in `huntaway_secrets`), its `make`, its pages, calls, tools and routes. This side
//! holds what it can decide alone (which plugin has what, a call's scope, a route's auth, a page's slots), defines each
//! plugin's MCP server with [`McpServers::define`] (so a call goes through the dispatcher as gh's do), and answers the
//! plugin host's questions with the board's services ([`services`]).
//!
//! A plugin that failed to start is listed with its error and has none of its parts, as on the TS server. With no plugin
//! host (no Node, its packages not installed, or it stopped), the host runs no plugins and says why in its log.

pub mod peer;
pub mod services;

#[cfg(test)]
mod tests;

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use futures_util::future::BoxFuture;
use huntaway_board::Fail;
use huntaway_platform::db::Db;
use huntaway_prompts::tools::ToolMeta;
use huntaway_protocol::contracts::{PluginInfo, PluginPage, PluginPageRequest, PluginSlot};
use huntaway_protocol::errors::{PluginFailedReason, RpcError};
use huntaway_protocol::session::Session;
use serde::Deserialize;
use serde_json::{Map, Value, json};
use tokio::io::{AsyncBufReadExt, BufReader};

pub use peer::{Answer, Failure, Peer};
pub use services::{BoardLinks, IMPORTABLE, Services, board_url_of};

use crate::servers::{DefinedServer, McpServers, RegisteredTool, ToolDef};
use crate::tool::{ToolError, own_thread};

/// The largest MCP request a plugin's server takes unless it says otherwise.
pub const PLUGIN_BODY_LIMIT: usize = 32 * 1024 * 1024;

/// How to start the plugin host.
#[derive(Debug, Clone)]
pub struct HostCommand {
    /// Node (`HUNTAWAY_NODE`, else `node` on the PATH).
    pub node: PathBuf,
    /// Its program, apps/plugin-host/src/main.ts.
    pub program: PathBuf,
    /// `--demo`, or `--plugins <module>#<export>`.
    pub args: Vec<String>,
    /// Where it runs: the checkout.
    pub cwd: PathBuf,
}

impl HostCommand {
    /// The plugin host of `checkout` (`HUNTAWAY_PLUGIN_HOST` names another program), with the example `notes` plugin
    /// on a demo board.
    pub fn of_checkout(checkout: &Path, demo: bool) -> HostCommand {
        let program = std::env::var_os("HUNTAWAY_PLUGIN_HOST")
            .map(PathBuf::from)
            .unwrap_or_else(|| checkout.join("apps/plugin-host/src/main.ts"));
        HostCommand {
            node: std::env::var_os("HUNTAWAY_NODE")
                .map(PathBuf::from)
                .unwrap_or_else(|| "node".into()),
            program,
            args: if demo { vec!["--demo".into()] } else { vec![] },
            cwd: checkout.to_path_buf(),
        }
    }

    /// Whether the program is there with its packages installed (`pnpm install`).
    pub fn installed(&self) -> bool {
        self.program.is_file()
            && self
                .program
                .parent()
                .and_then(Path::parent)
                .is_some_and(|dir| dir.join("node_modules/effect").exists())
    }
}

/// What the server tells the plugin host of itself.
#[derive(Debug, Clone)]
pub struct HostFacts {
    /// The data folder.
    pub root: PathBuf,
    pub host_id: String,
    pub host_name: String,
}

/// A plugin's MCP server as the plugin host describes it.
#[derive(Debug, Clone, Deserialize)]
pub struct McpPart {
    /// As `tools/list` shows them, with `readOnlyHint`.
    pub tools: Vec<Map<String, Value>>,
    /// The tools that decide which runs they're offered to.
    pub offers: Vec<String>,
    pub pre_approved: bool,
    pub max_request_bytes: usize,
}

/// One of a plugin's HTTP routes, under `/plugins/<id>`.
#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct RouteDef {
    /// `*`, `GET`, `POST`…
    pub method: String,
    /// `/count`, `/uploads/:token`.
    pub path: String,
    /// `board` (the board token as a bearer token) or `public`.
    pub auth: String,
}

/// A plugin as the plugin host started it.
#[derive(Debug, Clone, Deserialize)]
pub struct Started {
    /// `plugins.list`'s entry.
    pub info: PluginInfo,
    /// Whether it has pages.
    pub pages: bool,
    pub mcp: Option<McpPart>,
    /// Its calls' scopes, by name.
    #[serde(default)]
    pub calls: Map<String, Value>,
    #[serde(default)]
    pub routes: Vec<RouteDef>,
}

impl Started {
    fn running(&self) -> bool {
        self.info.error.is_none()
    }
}

/// A route a request matched: the plugin host runs this route and no other ([`Plugins::route`]).
#[derive(Debug, Clone, PartialEq)]
pub struct Matched {
    pub plugin: String,
    /// Its place in the plugin's routes.
    pub index: usize,
    pub route: RouteDef,
}

/// A route's answer.
#[derive(Debug, Clone)]
pub struct RouteReply {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

/// A route's answer as the plugin host sends it: its body as base64.
#[derive(Deserialize)]
struct RouteAnswer {
    status: u16,
    headers: Vec<(String, String)>,
    body: String,
}

/// The plugins this host runs: see the module.
pub struct Plugins {
    peer: Option<Arc<Peer>>,
    started: Vec<Started>,
    _child: Mutex<Option<tokio::process::Child>>,
}

/// A plugin's failure as the wire has it (`PluginFailed`), or, when it died, a defect.
fn failed(plugin: &str, f: Failure) -> Fail {
    if f.defect {
        return Fail::Defect(f.message);
    }
    Fail::Error(RpcError::PluginFailed {
        plugin: plugin.to_owned(),
        reason: PluginFailedReason::parse(&f.reason).unwrap_or(PluginFailedReason::Failed),
        message: f.message,
    })
}

/// A session as a plugin sees it (`pluginSession`).
fn session_json(s: &Session) -> Value {
    json!({
        "kind": s.kind,
        "device_id": s.device_id,
        "scopes": s.scopes.iter().map(|s| s.as_str()).collect::<Vec<_>>(),
    })
}

/// Whether `path` (`/plugins/notes/count`) is `pattern`'s (`/plugins/notes/count`, `:name` one segment, `*` the rest).
fn path_matches(pattern: &str, path: &str) -> bool {
    let mut want = pattern.split('/');
    let mut got = path.split('/');
    loop {
        match (want.next(), got.next()) {
            (None, None) => return true,
            (Some("*"), _) => return true,
            (Some(w), Some(g)) if w.starts_with(':') => {
                if g.is_empty() {
                    return false;
                }
            }
            (Some(w), Some(g)) if w == g => {}
            _ => return false,
        }
    }
}

impl Plugins {
    /// None: a host that runs no plugins.
    pub fn none() -> Arc<Plugins> {
        Arc::new(Plugins {
            peer: None,
            started: vec![],
            _child: Mutex::new(None),
        })
    }

    /// Starts the plugin host with `command`, its questions answered by `services`, asks it to start the plugins, and
    /// defines their MCP servers on `servers`. A plugin host that can't start leaves a host with no plugins.
    pub async fn start(
        command: &HostCommand,
        facts: &HostFacts,
        services: Arc<Services>,
        servers: &Arc<McpServers>,
    ) -> Arc<Plugins> {
        if !command.installed() {
            tracing::warn!(
                module = "plugins",
                "no plugin host at {} (run pnpm install): this host runs no plugins",
                command.program.display()
            );
            return Plugins::none();
        }
        let mut child = match tokio::process::Command::new(&command.node)
            .arg("--disable-warning=ExperimentalWarning")
            .arg(&command.program)
            .args(&command.args)
            .current_dir(&command.cwd)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true)
            .spawn()
        {
            Ok(c) => c,
            Err(e) => {
                tracing::warn!(
                    module = "plugins",
                    "the plugin host ({}) didn't start: {e}; this host runs no plugins",
                    command.node.display()
                );
                return Plugins::none();
            }
        };
        let (Some(stdin), Some(stdout), Some(stderr)) =
            (child.stdin.take(), child.stdout.take(), child.stderr.take())
        else {
            return Plugins::none();
        };
        tokio::spawn(async move {
            let mut lines = BufReader::new(stderr).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                tracing::info!(module = "plugins", "{line}");
            }
        });
        let peer = Peer::over(BufReader::new(stdout), stdin, services.clone());
        let mut plugins = Plugins::over(peer, facts, &services.db, servers).await;
        plugins._child = Mutex::new(Some(child));
        Arc::new(plugins)
    }

    /// Over a plugin host already on the line (a test's): asks it to start the plugins and defines their servers.
    pub async fn over(
        peer: Arc<Peer>,
        facts: &HostFacts,
        db: &Arc<Db>,
        servers: &Arc<McpServers>,
    ) -> Plugins {
        let asked = peer
            .ask(
                "start",
                json!({
                    "root": facts.root.display().to_string(),
                    "host_id": facts.host_id,
                    "host_name": facts.host_name,
                }),
            )
            .await;
        let started: Vec<Started> = match asked
            .map_err(|f| f.message)
            .and_then(|v| serde_json::from_value(v).map_err(|e| e.to_string()))
        {
            Ok(s) => s,
            Err(e) => {
                tracing::error!(
                    module = "plugins",
                    "the plugin host didn't start the plugins: {e}"
                );
                vec![]
            }
        };
        for s in started.iter().filter(|s| s.running()) {
            if let Some(mcp) = &s.mcp {
                define_server(servers, &peer, db, &s.info.id, mcp);
            }
        }
        Plugins {
            peer: Some(peer),
            started,
            _child: Mutex::new(None),
        }
    }

    /// `plugins.list`: every plugin, in the order it was installed, with why one isn't running.
    pub fn list(&self) -> Vec<PluginInfo> {
        self.started.iter().map(|s| s.info.clone()).collect()
    }

    fn running(&self, id: &str) -> Option<(&Started, &Arc<Peer>)> {
        let s = self
            .started
            .iter()
            .find(|s| s.info.id == id && s.running())?;
        Some((s, self.peer.as_ref()?))
    }

    /// One of a plugin's pages for a session (`plugins.page`).
    pub async fn page(
        &self,
        request: &PluginPageRequest,
        session: &Session,
    ) -> Result<PluginPage, Fail> {
        let slotted = self.running(&request.plugin).filter(|(s, _)| {
            s.pages
                && match request.slot {
                    PluginSlot::Page => true,
                    PluginSlot::Settings => s.info.settings.is_some(),
                    PluginSlot::Task => s.info.task,
                }
        });
        let Some((_, peer)) = slotted else {
            let slot = serde_json::to_value(request.slot).unwrap_or(Value::Null);
            return Err(Fail::Error(RpcError::not_found(
                "plugin page",
                format!("{}/{}", request.plugin, slot.as_str().unwrap_or("")),
            )));
        };
        let answer = peer
            .ask(
                "page",
                json!({
                    "plugin": request.plugin,
                    "slot": request.slot,
                    "path": request.path,
                    "query": request.query,
                    "task_id": request.task_id,
                    "session": session_json(session),
                }),
            )
            .await
            .map_err(|f| failed(&request.plugin, f))?;
        serde_json::from_value(answer)
            .map_err(|e| failed(&request.plugin, Failure::failed(e.to_string())))
    }

    /// One of a plugin's calls for a session (`plugins.call`), refused when the session lacks the method's scope.
    pub async fn call(
        &self,
        plugin: &str,
        method: &str,
        payload: Value,
        session: &Session,
    ) -> Result<Value, Fail> {
        let found = self
            .running(plugin)
            .and_then(|(s, peer)| Some((s.calls.get(method)?.as_str()?.to_owned(), peer)));
        let Some((scope, peer)) = found else {
            return Err(Fail::Error(RpcError::not_found(
                "plugin call",
                format!("{plugin}.{method}"),
            )));
        };
        if !session.scopes.iter().any(|s| s.as_str() == scope) {
            return Err(Fail::Error(RpcError::forbidden(&scope)));
        }
        peer.ask(
            "call",
            json!({ "plugin": plugin, "method": method, "payload": payload, "session": session_json(session) }),
        )
        .await
        .map_err(|f| failed(plugin, f))
    }

    /// The route a request is for (`/plugins/<id><path>`), if a running plugin has one.
    pub fn route_for(&self, method: &str, path: &str) -> Option<Matched> {
        self.started.iter().filter(|s| s.running()).find_map(|s| {
            let prefix = format!("/plugins/{}", s.info.id);
            s.routes
                .iter()
                .enumerate()
                .find(|(_, r)| {
                    (r.method == "*" || r.method.eq_ignore_ascii_case(method))
                        && path_matches(&format!("{prefix}{}", r.path), path)
                })
                .map(|(index, r)| Matched {
                    plugin: s.info.id.clone(),
                    index,
                    route: r.clone(),
                })
        })
    }

    /// A request to the route `matched`, answered by its plugin: `path` with its query, `body` its bytes. The plugin
    /// host runs that route alone (one whose pattern the URL doesn't match is a 404, never another route), and the URL
    /// it's given is on `127.0.0.1`, never the client's `Host` (a header like the others).
    pub async fn route(
        &self,
        matched: &Matched,
        method: &str,
        path: &str,
        headers: Vec<(String, String)>,
        body: &[u8],
    ) -> Result<RouteReply, Failure> {
        use base64::Engine as _;
        let Some(peer) = &self.peer else {
            return Err(Failure::new("unavailable", "this host runs no plugins"));
        };
        let answer = peer
            .ask(
                "route",
                json!({
                    "plugin": matched.plugin,
                    "route": matched.index,
                    "url": format!("http://127.0.0.1{path}"),
                    "method": method,
                    "headers": headers,
                    "body": base64::engine::general_purpose::STANDARD.encode(body),
                }),
            )
            .await?;
        let a: RouteAnswer =
            serde_json::from_value(answer).map_err(|e| Failure::failed(e.to_string()))?;
        Ok(RouteReply {
            status: a.status,
            headers: a.headers,
            body: base64::engine::general_purpose::STANDARD
                .decode(a.body)
                .map_err(|e| Failure::failed(e.to_string()))?,
        })
    }
}

/// A plugin's MCP server (`defineServer`): what it says of itself and offers each run, with its tools.
struct PluginServer {
    plugin: String,
    peer: Arc<Peer>,
    db: Arc<Db>,
    offers: HashSet<String>,
    pre_approved: bool,
    max_request_bytes: usize,
}

impl DefinedServer for PluginServer {
    fn title(&self) -> &str {
        &self.plugin
    }

    fn instructions(&self, run: &str) -> BoxFuture<'static, Option<String>> {
        let (peer, db, plugin, run) = (
            self.peer.clone(),
            self.db.clone(),
            self.plugin.clone(),
            run.to_owned(),
        );
        Box::pin(async move {
            let context = services::run_context(&db, &run).unwrap_or(Value::Null);
            match peer
                .ask("instructions", json!({ "plugin": plugin, "run": context }))
                .await
            {
                Ok(Value::String(s)) => Some(s),
                Ok(_) => None,
                Err(f) => {
                    tracing::error!(module = "plugins", "{plugin}'s instructions: {}", f.message);
                    None
                }
            }
        })
    }

    fn offers(&self, run: &str, tool: &str) -> BoxFuture<'static, bool> {
        if !self.offers.contains(tool) {
            return Box::pin(async { true });
        }
        let (peer, db, plugin, run, tool) = (
            self.peer.clone(),
            self.db.clone(),
            self.plugin.clone(),
            run.to_owned(),
            tool.to_owned(),
        );
        Box::pin(async move {
            let Some(context) = services::run_context(&db, &run) else {
                return false;
            };
            matches!(
                peer.ask(
                    "offer",
                    json!({ "plugin": plugin, "tool": tool, "run": context })
                )
                .await,
                Ok(Value::Bool(true))
            )
        })
    }

    fn pre_approved(&self) -> bool {
        self.pre_approved
    }

    fn max_request_bytes(&self) -> usize {
        self.max_request_bytes
    }
}

/// What the dispatcher knows of a plugin's tool: only whether it reads (`readOnlyHint`).
fn meta_of(listed: &Map<String, Value>) -> ToolMeta {
    ToolMeta {
        rerunnable: false,
        for_reviewers: false,
        reviewers_only: false,
        learning_only: false,
        for_planning: false,
        approval_kind: None,
        read_only: listed["annotations"]["readOnlyHint"] == Value::Bool(true),
    }
}

/// Defines `plugin`'s server on `servers` and adds its tools, each run by the plugin host for an agent on this host.
fn define_server(
    servers: &Arc<McpServers>,
    peer: &Arc<Peer>,
    db: &Arc<Db>,
    plugin: &str,
    mcp: &McpPart,
) {
    servers.define(
        plugin,
        Arc::new(PluginServer {
            plugin: plugin.to_owned(),
            peer: peer.clone(),
            db: db.clone(),
            offers: mcp.offers.iter().cloned().collect(),
            pre_approved: mcp.pre_approved,
            max_request_bytes: mcp.max_request_bytes,
        }),
    );
    let tools = mcp
        .tools
        .iter()
        .map(|listed| {
            let def = ToolDef::new(Value::Object(listed.clone()), meta_of(listed), None);
            let name = def.name().to_owned();
            let (peer, db, plugin) = (peer.clone(), db.clone(), plugin.to_owned());
            RegisteredTool::new(def, move |args, caller| {
                let (peer, db, plugin, name) =
                    (peer.clone(), db.clone(), plugin.clone(), name.clone());
                async move {
                    own_thread(&caller, &name)?;
                    let Some(mut call) = services::caller_context(&db, &caller)
                        .map_err(|f| ToolError::other(f.message))?
                    else {
                        return Err(ToolError::other(crate::tool::only_on_its_host(&name)));
                    };
                    call["call_id"] = Value::String(caller.call_id.clone());
                    peer.ask(
                        "tool",
                        json!({ "plugin": plugin, "tool": name, "args": args, "call": call }),
                    )
                    .await
                    .map_err(|f| {
                        if f.defect {
                            ToolError::defect(f.message)
                        } else {
                            ToolError::other(f.message)
                        }
                    })
                }
            })
        })
        .collect();
    servers.add(plugin, tools);
}
