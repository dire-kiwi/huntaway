//! How an ACP agent's run is started (apps/server/src/agents/acp/launch.ts; docs/plan/07-agents.md, ACP agents):
//! `huntaway acp-run <run dir>/acp.json` under ia-shim, as a Codex run is `codex-run codex.json`, with the spec the
//! adapter reads (`acp.json`: the agent's command line, the session, the model, the mode, the board's instructions and
//! the MCP servers it gives the agent in `session/new`) and the prompt as the first stream-json user message of its
//! input. Pure given its input.

use huntaway_protocol::contracts::PermissionMode;
use huntaway_store::datadir::run::McpRunSettings;
use serde::Deserialize;
use serde_json::{Map, Value};

use super::spec::{
    AcpMcpServer, AcpSpec, AllTools, ApprovedMcp, ApprovedTools, NameValue, command_line,
};
use crate::LaunchRefused;
use crate::claude::access::{
    BOARD_SERVER, BROWSER_SERVER, BROWSER_TOOLS, DESKTOP_READS, DESKTOP_SERVER, GH_READ_ONLY,
    GH_SERVER, GH_WRITES, RunTools, SPACES_ASKS_ITSELF, SPACES_READS, SPACES_SERVER, tool_prefix,
    uses_server,
};
use crate::claude::launch::{
    BoardMcp, LaunchSpec, ServedServers, TASK_ENV, board_servers, mcp_run, plugin_servers,
    user_input,
};
use crate::json::js_trim;

/// The task an ACP run is for, as the launch needs it.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct AcpTask {
    pub id: String,
    /// `task` or `review`.
    pub kind: String,
    pub session_id: Option<String>,
    #[serde(default)]
    pub task_type: Option<String>,
}

/// What an ACP run's launch is made from (`AcpLaunchInput`); it reads from the TypeScript's JSON of it.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpLaunchInput {
    pub run: String,
    /// The run's folder: `acp.json` is named by its path in it.
    pub run_dir: String,
    /// `prompt`, `compact` or `review`: ACP has no compaction, so a `compact` run is refused.
    pub kind: String,
    pub task: AcpTask,
    pub cwd: String,
    /// This server's launcher, which runs the adapter (`huntaway acp-run`); None if it has none.
    pub exe: Option<String>,
    /// The home folder, for a config folder given with `~`.
    pub home: String,
    /// The config folder, the agent's home (`GEMINI_HOME`); None for the agent's own.
    pub config_dir: Option<String>,
    /// The config's command line (`AgentConfig.command`); None for the default, `agy acp`.
    pub command: Option<String>,
    pub tmp: Option<String>,
    /// The model to select, or None for the agent's own.
    pub model: Option<String>,
    pub effort: Option<String>,
    pub permission_mode: PermissionMode,
    pub tools: RunTools,
    pub served: ServedServers,
    pub github_account: Option<String>,
    /// What it is told (the text for agents other than Claude Code): put before a new session's first prompt.
    pub system_prompt: String,
    /// What it is sent first.
    pub prompt: String,
    /// The uuid of the prompt's stream-json message.
    pub prompt_id: String,
    pub mcp: BoardMcp,
}

fn pairs(record: Option<&Value>) -> Option<Vec<NameValue>> {
    match record {
        None => Some(vec![]),
        Some(Value::Object(o)) => o
            .iter()
            .map(|(name, v)| {
                Some(NameValue {
                    name: name.clone(),
                    value: v.as_str()?.to_owned(),
                })
            })
            .collect(),
        Some(_) => None,
    }
}

fn strings(v: Option<&Value>) -> Option<Vec<String>> {
    match v {
        None => Some(vec![]),
        Some(Value::Array(a)) => a.iter().map(|s| s.as_str().map(str::to_owned)).collect(),
        Some(_) => None,
    }
}

/// An `mcp.json` entry as ACP's: over HTTP (`http`, `streamable-http`), or a command (stdio, the default type).
fn entry(name: &str, v: &Value) -> Option<AcpMcpServer> {
    let o = v.as_object()?;
    let http = || -> Option<AcpMcpServer> {
        let t = o.get("type")?.as_str()?;
        (t == "http" || t == "streamable-http").then_some(())?;
        Some(AcpMcpServer::http(
            name,
            o.get("url")?.as_str()?,
            pairs(o.get("headers"))?,
        ))
    };
    http().or_else(|| {
        match o.get("type") {
            None => {}
            Some(Value::String(t)) if t == "stdio" => {}
            Some(_) => return None,
        }
        Some(AcpMcpServer::Stdio {
            name: name.into(),
            command: o.get("command")?.as_str()?.to_owned(),
            args: strings(o.get("args"))?,
            env: pairs(o.get("env"))?,
        })
    })
}

/// `mcp.json`'s servers as ACP's `session/new` takes them; one of another type (`sse`) or shape is left out.
pub fn acp_servers(servers: &Map<String, Value>) -> Vec<AcpMcpServer> {
    servers
        .iter()
        .filter_map(|(name, e)| entry(name, e))
        .collect()
}

fn names<'a>(tools: impl IntoIterator<Item = &'a &'a str>) -> ApprovedTools {
    ApprovedTools::Tools(tools.into_iter().map(|t| (*t).to_owned()).collect())
}

/// The gh server's tools an ACP run may call without asking: all of them (HE-155), as an ACP agent has no classifier to
/// review its writes as Claude's auto mode does, so each one would ask the user. A reviewer, and a run that only plans,
/// has the read-only ones: the gh server doesn't check who calls.
fn gh_approved(review: bool, mode: PermissionMode) -> ApprovedTools {
    if review || mode == PermissionMode::Plan {
        names(&GH_READ_ONLY)
    } else {
        names(GH_READ_ONLY.iter().chain(&GH_WRITES))
    }
}

/// The MCP servers and tools an ACP run may call without asking (HE-147), matching Claude Code's `--allowedTools` and
/// Codex's server approvals but for gh's ([`gh_approved`]). `huntaway` is omitted here because `codex::requests` already
/// allows genuine board tools and prompts for anything else. Built-in servers (`browser`, `gh`, `desktop`, `spaces`) and
/// pre-approved plugins (`docs`) list their explicit tool names rather than `"all"`, so a global MCP server sharing a
/// prefix (`browser-use`, `docs-admin`) can't match them by single-underscore splitting.
fn approved_mcp(
    servers: &ServedServers,
    tools: &RunTools,
    review: bool,
    mode: PermissionMode,
) -> ApprovedMcp {
    let mut out = ApprovedMcp::new();
    if servers.browser {
        out.insert(BROWSER_SERVER.into(), names(&BROWSER_TOOLS));
    }
    for p in &servers.plugins {
        if p.pre_approved && !p.tools.is_empty() {
            out.insert(p.name.clone(), ApprovedTools::Tools(p.tools.clone()));
        }
    }
    if servers.gh && !tools.mcp_servers.contains_key(GH_SERVER) {
        out.insert(GH_SERVER.into(), gh_approved(review, mode));
    }
    if servers.desktop {
        out.insert(DESKTOP_SERVER.into(), names(&DESKTOP_READS));
    }
    if servers.spaces {
        out.insert(
            SPACES_SERVER.into(),
            names(SPACES_READS.iter().chain(&SPACES_ASKS_ITSELF)),
        );
    }
    for name in tools.mcp_servers.keys().filter(|n| *n != BOARD_SERVER) {
        let prefix = tool_prefix(name);
        if tools.allowed.contains(&prefix) {
            out.insert(name.clone(), ApprovedTools::All(AllTools::All));
            continue;
        }
        let own = format!("{prefix}__");
        let allowed: Vec<String> = tools
            .allowed
            .iter()
            .filter_map(|t| t.strip_prefix(&own).map(str::to_owned))
            .collect();
        if !allowed.is_empty() {
            out.insert(name.clone(), ApprovedTools::Tools(allowed));
        }
    }
    out
}

/// `~` expanded against `home`.
fn expand(path: &str, home: &str) -> String {
    if path == "~" {
        home.to_owned()
    } else if let Some(rest) = path.strip_prefix("~/") {
        format!("{home}/{rest}")
    } else {
        path.to_owned()
    }
}

fn mode_name(mode: PermissionMode) -> String {
    serde_json::to_value(mode)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_default()
}

/// What to run for an ACP agent's run, and what goes in its folder: the launch spec, its `acp` the `acp.json` value.
pub fn acp_launch(input: &AcpLaunchInput) -> Result<LaunchSpec, LaunchRefused> {
    let Some(exe) = &input.exe else {
        return Err(LaunchRefused(
            "this server wasn't started by its launcher (bin/huntaway), so it can't run an ACP agent".into(),
        ));
    };
    if input.kind == "compact" {
        return Err(LaunchRefused(
            "an ACP agent's conversation can't be compacted".into(),
        ));
    }
    let (task, tools) = (&input.task, &input.tools);
    let review = task.kind == "review";
    let servers = ServedServers {
        gh: uses_server(tools, GH_SERVER, input.served.gh),
        desktop: uses_server(tools, DESKTOP_SERVER, input.served.desktop),
        spaces: uses_server(tools, SPACES_SERVER, input.served.spaces),
        browser: uses_server(tools, BROWSER_SERVER, input.served.browser),
        plugins: plugin_servers(tools, &input.served),
    };
    // The board's own server is one of them, over HTTP: an ACP agent has no dynamic tools.
    let mcp_servers = board_servers(&input.mcp, tools, &servers, false);
    let (program, args) = command_line(input.command.as_deref());
    let acp = AcpSpec {
        cwd: input.cwd.clone(),
        program,
        args,
        session_id: task.session_id.clone(),
        model: input.model.clone(),
        effort: input.effort.clone(),
        mode: mode_name(input.permission_mode),
        system_prompt: input.system_prompt.clone(),
        input: true,
        requests_on_output: true,
        mcp_servers: acp_servers(&mcp_servers),
        approved_mcp: Some(approved_mcp(&servers, tools, review, input.permission_mode)),
    };
    let config_dir = input
        .config_dir
        .as_deref()
        .filter(|d| !js_trim(d).is_empty());
    let mut env = vec![];
    if let Some(tmp) = &input.tmp {
        env.push(("TMPDIR".to_owned(), tmp.clone()));
    }
    env.push((TASK_ENV.to_owned(), task.id.clone()));
    if let Some(dir) = config_dir {
        env.push(("GEMINI_HOME".to_owned(), expand(dir, &input.home)));
    }
    let settings = McpRunSettings {
        cwd: input.cwd.clone(),
        github_account: input.github_account.clone(),
        review,
        in_process: false,
        desktop: servers.desktop,
        spaces: false,
        browser: false,
        learning: false,
    };
    Ok(LaunchSpec {
        program: exe.clone(),
        args: vec!["acp-run".into(), format!("{}/acp.json", input.run_dir)],
        env,
        cwd: input.cwd.clone(),
        config_dir: input.config_dir.clone(),
        prompt: format!("{}\n", user_input(&input.prompt_id, &input.prompt)),
        input: true,
        prompt_id: None,
        system_prompt: None,
        mcp_servers: Some(mcp_servers),
        mcp_run: Some(mcp_run(settings, &servers, task.task_type.as_deref())),
        codex: None,
        acp: Some(acp.to_value()),
    })
}
