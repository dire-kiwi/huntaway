//! How a Claude Code run is started (apps/server/src/agents/claude/launch.ts; inventory 01, section 5, "claude
//! launch"): the argument list in order, the environment, `mcp.json`, the hooks and the two prompt lines. Pure given its
//! input: what it needs of the board is gathered by the runs area (R3.4), which writes the result to the run's folder
//! ([`LaunchSpec::launch`] is what `RunDir::prepare` takes) and starts it under the shim.

use huntaway_prompts::texts::learning::{BUILDER_KEPT_FROM, LEARNING_BUILDER, learning_builder};
use huntaway_protocol::contracts::PermissionMode;
use huntaway_shared::approval_rules::{Rules, for_mode};
use huntaway_store::datadir::run::{Launch, McpRunSettings};
use serde::Deserialize;
use serde_json::{Map, Value, json};

use super::access::{
    BOARD_SERVER, BROWSER_SERVER, CHROME_SERVER, DESKTOP_SERVER, GH_SERVER, GH_WRITES,
    REVIEW_ALLOWED, REVIEW_DISALLOWED, RunTools, SPACES_SERVER, board_tools_allowed, claude_effort,
    desktop_allowed, desktop_disallowed, gh_allowed, spaces_allowed, spaces_disallowed,
    uses_server,
};
use crate::rules::{
    ClaudeHook, claude_disallowed, claude_hook, gh_hook, hook_settings, needs_prompt_tool,
};

/// What `--permission-prompt-tool` is for a run that is asked on its output (its `can_use_tool` control requests).
pub const PROMPT_TOOL: &str = "stdio";
/// The MCP version whose handshake the `initialize` line gives Claude Code up front.
pub const MCP_PROTOCOL: &str = "2025-11-25";
/// The request id of a run's `initialize` is this and the run's id.
pub const INIT_PREFIX: &str = "huntaway-init-";

/// Claude Code's per-server `timeout` (ms) for the board's server.
pub const BOARD_TIMEOUT_MS: u64 = 86_400_000;
pub const GH_TIMEOUT_MS: u64 = 900_000;
pub const DESKTOP_TIMEOUT_MS: u64 = 300_000;
pub const BROWSER_TIMEOUT_MS: u64 = 900_000;
pub const SPACES_TIMEOUT_MS: u64 = 3_600_000;

/// Claude's task list tool (HA-316): TodoWrite, the list in one call, which the thread shows.
pub const TODO_ENV: [(&str, &str); 2] = [
    ("CLAUDE_CODE_ENABLE_TODO_TOOLS", "1"),
    ("CLAUDE_CODE_ENABLE_TASKS", "0"),
];

/// The environment variable a run's agent carries its task in.
pub const TASK_ENV: &str = "HUNTAWAY_TASK_ID";

/// The board's HTTP MCP servers this server serves, besides the board's own.
#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServedServers {
    pub gh: bool,
    pub desktop: bool,
    #[serde(default)]
    pub spaces: bool,
    #[serde(default)]
    pub browser: bool,
    #[serde(default)]
    pub plugins: Vec<PluginServer>,
}

/// A plugin's MCP server, as a launch gives it to a run.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginServer {
    pub name: String,
    /// Its tools are called without asking.
    pub pre_approved: bool,
    /// Its registered tool names, for ACP's explicit `approved_mcp` allowlist (HE-147).
    #[serde(default)]
    pub tools: Vec<String>,
}

/// The plugins' servers a run gets: those its project neither turns off nor has a server of its own by the name of.
pub fn plugin_servers(tools: &RunTools, served: &ServedServers) -> Vec<PluginServer> {
    served
        .plugins
        .iter()
        .filter(|p| uses_server(tools, &p.name, true))
        .cloned()
        .collect()
}

/// The task a run is for, as the launch needs it.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct LaunchTask {
    pub id: String,
    /// `task` or `review`.
    pub kind: String,
    pub merging: bool,
    pub session_id: Option<String>,
    #[serde(default)]
    pub task_type: Option<String>,
}

/// HE-134: a learning subject's builder.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Builder {
    pub model: String,
    pub in_project: bool,
}

/// The board's MCP servers: their URLs start with `url`, with the run's secret; `manifest` is the board server's
/// handshake (`{initializeResult, toolsListResult}`), as given.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct BoardMcp {
    pub url: String,
    pub secret: String,
    pub manifest: Value,
}

/// What a Claude run's launch is made from (`ClaudeLaunchInput`); it reads from the TypeScript's JSON of it.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClaudeLaunchInput {
    pub run: String,
    /// The run's folder: `system-prompt.md` and `mcp.json` are named by their paths in it.
    pub run_dir: String,
    /// `prompt`, `compact` or `review`: a compaction reads its prompt and nothing more.
    pub kind: String,
    pub task: LaunchTask,
    pub cwd: String,
    pub program: String,
    /// This server's launcher, which the hooks run; None for none (no hooks).
    pub exe: Option<String>,
    pub home: String,
    pub config_dir: Option<String>,
    pub api_env: Vec<(String, String)>,
    pub telemetry_env: Vec<(String, String)>,
    pub tmp: Option<String>,
    pub resume_at: Option<String>,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub permission_mode: PermissionMode,
    #[serde(default)]
    pub output_style: Option<String>,
    #[serde(default)]
    pub code_mode: Option<bool>,
    #[serde(default)]
    pub session_code_mode: Option<bool>,
    /// HE-145: the `claude_chrome` experiment is on, so the run starts with Claude in Chrome (`--chrome`): Claude Code's
    /// own tools for the user's Chrome, through its extension. Not a review's or a compaction's, nor a run's whose
    /// project turns the `claude-in-chrome` server off or has one of its own by that name.
    #[serde(default)]
    pub chrome: Option<bool>,
    #[serde(default)]
    pub builder: Option<Builder>,
    pub rules: Option<Rules>,
    pub tools: RunTools,
    pub served: ServedServers,
    pub github_account: Option<String>,
    pub add_dirs: Vec<String>,
    pub attachment_dirs: Vec<String>,
    pub prompt: String,
    pub prompt_id: String,
    pub system_prompt: String,
    pub mcp: BoardMcp,
}

/// What to run for a Claude Code run, and what goes in its folder (`LaunchSpec`).
#[derive(Debug, Clone, PartialEq)]
pub struct LaunchSpec {
    pub program: String,
    pub args: Vec<String>,
    /// Added to the agent's environment, in order.
    pub env: Vec<(String, String)>,
    pub cwd: String,
    /// Recorded in `spec.json`; None for the agent's default.
    pub config_dir: Option<String>,
    /// The bytes fed to the agent first.
    pub prompt: String,
    /// The agent reads more input after its prompt until the server closes it.
    pub input: bool,
    /// The uuid of the prompt message whose echo the run's first turn waits for.
    pub prompt_id: Option<String>,
    pub system_prompt: Option<String>,
    /// `mcp.json`'s servers, in the order they were added.
    pub mcp_servers: Option<Map<String, Value>>,
    pub mcp_run: Option<McpRunSettings>,
    /// A Codex run's `codex.json` (`codex::spec::CodexSpec`), which also marks the run as Codex's; None for Claude's.
    pub codex: Option<Value>,
    /// An ACP agent's run's `acp.json` (`acp::spec::AcpSpec`), which also marks the run as an ACP agent's.
    pub acp: Option<Value>,
}

impl LaunchSpec {
    /// What the run's folder is prepared with.
    pub fn launch(&self) -> Launch {
        Launch {
            prompt: self.prompt.clone(),
            input: self.input,
            prompt_id: self.prompt_id.clone(),
            mcp_run: self.mcp_run.clone(),
            mcp_servers: self.mcp_servers.clone(),
            system_prompt: self.system_prompt.clone(),
            codex: self.codex.clone(),
            acp: self.acp.clone(),
            args: self.args.clone(),
            config_dir: self.config_dir.clone(),
            cwd: self.cwd.clone(),
        }
    }
}

/// `mcp-run.json` as the TypeScript writes it: the last three only when true.
pub fn mcp_run_json(s: &McpRunSettings) -> Value {
    let mut o = Map::new();
    o.insert("cwd".into(), s.cwd.clone().into());
    o.insert("github_account".into(), s.github_account.clone().into());
    o.insert("review".into(), s.review.into());
    o.insert("in_process".into(), s.in_process.into());
    o.insert("desktop".into(), s.desktop.into());
    for (key, on) in [
        ("spaces", s.spaces),
        ("browser", s.browser),
        ("learning", s.learning),
    ] {
        if on {
            o.insert(key.into(), true.into());
        }
    }
    Value::Object(o)
}

/// A stream-json user message, as the agent's input takes it.
pub fn user_input(id: &str, text: &str) -> String {
    json!({"type": "user", "uuid": id, "message": {"role": "user", "content": text}}).to_string()
}

/// The `control_request` that asks the agent to end its turn now, for the stop `stop_id` (`stop-<uuid>`).
pub fn interrupt_line(stop_id: &str) -> String {
    json!({"type": "control_request", "request_id": stop_id, "request": {"subtype": "interrupt"}})
        .to_string()
}

/// A `control_response` line answering one of the agent's requests.
pub fn control_response(response: &Value) -> String {
    json!({"type": "control_response", "response": response}).to_string()
}

/// The `initialize` control request that starts the input of a run that calls the board's tools on its output.
pub fn initialize_line(run: &str, manifest: &Value) -> String {
    json!({
        "type": "control_request",
        "request_id": format!("{INIT_PREFIX}{run}"),
        "request": {
            "subtype": "initialize",
            "sdkMcpServers": [BOARD_SERVER],
            "sdkMcpServerConfigs": { BOARD_SERVER: { "timeout": BOARD_TIMEOUT_MS, "disableAutoBackground": true } },
            "sdkMcpServerManifests": { BOARD_SERVER: manifest },
        },
    })
    .to_string()
}

/// The names of the tools a manifest lists.
fn tool_names(manifest: &Value) -> Vec<String> {
    manifest
        .pointer("/toolsListResult/tools")
        .and_then(Value::as_array)
        .map(|tools| {
            tools
                .iter()
                .filter_map(|t| t.get("name").and_then(Value::as_str).map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

fn gh_tool(t: &str) -> String {
    format!("mcp__{GH_SERVER}__{t}")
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

/// The run's `mcpServers` entries for the board's servers: HTTP, with the run's secret (a Codex run's too).
pub fn board_servers(
    mcp: &BoardMcp,
    tools: &RunTools,
    servers: &ServedServers,
    in_process: bool,
) -> Map<String, Value> {
    let headers = json!({ "Authorization": format!("Bearer {}", mcp.secret) });
    let url = |name: &str| format!("{}{name}", mcp.url);
    let mut out = Map::new();
    let mut http = |name: &str, timeout: Option<u64>| {
        let mut o = Map::new();
        o.insert("type".into(), "http".into());
        o.insert("url".into(), url(name).into());
        o.insert("headers".into(), headers.clone());
        if let Some(t) = timeout {
            o.insert("timeout".into(), t.into());
        }
        out.insert(name.into(), Value::Object(o));
    };
    if !in_process {
        http(BOARD_SERVER, Some(BOARD_TIMEOUT_MS));
    }
    if servers.gh {
        http(GH_SERVER, Some(GH_TIMEOUT_MS));
    }
    if servers.desktop {
        http(DESKTOP_SERVER, Some(DESKTOP_TIMEOUT_MS));
    }
    if servers.spaces {
        http(SPACES_SERVER, Some(SPACES_TIMEOUT_MS));
    }
    if servers.browser {
        http(BROWSER_SERVER, Some(BROWSER_TIMEOUT_MS));
    }
    for p in &servers.plugins {
        http(&p.name, None);
    }
    for (name, server) in &tools.mcp_servers {
        if name != BOARD_SERVER {
            out.insert(name.clone(), server.clone());
        }
    }
    out
}

/// `mcp-run.json`, with `spaces` and `browser` only for a run that has the server, and `learning` only for a learning
/// thread's.
pub fn mcp_run(
    settings: McpRunSettings,
    servers: &ServedServers,
    task_type: Option<&str>,
) -> McpRunSettings {
    McpRunSettings {
        spaces: servers.spaces,
        browser: servers.browser,
        learning: task_type == Some("learning") && !settings.review,
        ..settings
    }
}

/// HE-134: `--agents`' definition of a learning subject's builder.
pub fn builder_agents(model: &str, in_project: bool) -> String {
    let b = learning_builder(model, in_project);
    let kept: Vec<String> = BUILDER_KEPT_FROM
        .iter()
        .map(|t| format!("mcp__{BOARD_SERVER}__{t}"))
        .collect();
    let mut agents = Map::new();
    agents.insert(
        LEARNING_BUILDER.into(),
        json!({
            "description": b.description,
            "prompt": b.prompt,
            "model": b.model,
            "skills": LEARNING_SKILLS,
            "disallowedTools": kept,
        }),
    );
    Value::Object(agents).to_string()
}

/// The built-in skills every learning thread has (`BuiltinSkills.ts`).
pub const LEARNING_SKILLS: [&str; 2] = ["learning-guide", "learning-quiz"];

fn strings<'a>(items: impl IntoIterator<Item = &'a &'a str>) -> impl Iterator<Item = String> {
    items.into_iter().map(|s| (*s).to_owned())
}

/// What to run for a Claude Code run, and what goes in its folder.
pub fn claude_launch(input: &ClaudeLaunchInput) -> LaunchSpec {
    let task = &input.task;
    let tools = &input.tools;
    let review = task.kind == "review";
    // Every run but a `/compact` takes messages while it works; the prompt is its first.
    let takes_input = input.kind != "compact";
    // The board's tools are an in-process MCP server, which a compaction, taking no input, can't have.
    let in_process = takes_input;
    let mut prompt = if takes_input {
        format!("{}\n", user_input(&input.prompt_id, &input.prompt))
    } else {
        input.prompt.clone()
    };
    if in_process {
        prompt = format!(
            "{}\n{prompt}",
            initialize_line(&input.run, &input.mcp.manifest)
        );
    }
    let servers = ServedServers {
        gh: uses_server(tools, GH_SERVER, input.served.gh),
        desktop: uses_server(tools, DESKTOP_SERVER, input.served.desktop),
        spaces: uses_server(tools, SPACES_SERVER, input.served.spaces),
        browser: uses_server(tools, BROWSER_SERVER, input.served.browser),
        plugins: plugin_servers(tools, &input.served),
    };
    let mut args: Vec<String> = strings(&[
        "-p",
        "--output-format",
        "stream-json",
        "--verbose",
        "--include-partial-messages",
    ])
    .collect();
    if takes_input {
        args.extend(strings(&[
            "--input-format",
            "stream-json",
            "--replay-user-messages",
        ]));
    }
    args.push("--append-system-prompt-file".into());
    args.push(format!("{}/system-prompt.md", input.run_dir));
    let mode = input.permission_mode;
    args.push("--permission-mode".into());
    args.push(mode.as_str().into());
    let rules = input.rules.as_ref().map(|r| for_mode(r, mode.as_str()));
    let asks = takes_input
        && (mode != PermissionMode::BypassPermissions
            || rules.as_ref().is_some_and(needs_prompt_tool));
    if asks {
        args.push("--permission-prompt-tool".into());
        args.push(PROMPT_TOOL.into());
    }
    let mut hooks: Vec<ClaudeHook> = vec![];
    if let Some(exe) = &input.exe {
        if servers.gh {
            hooks.push(gh_hook(exe));
        }
        if let Some(h) = rules.as_ref().and_then(|r| claude_hook(exe, r)) {
            hooks.push(h);
        }
    }
    let output_style = input.output_style.as_deref();
    let code_mode = if task.session_id.is_none() {
        input.code_mode == Some(true)
    } else {
        input.session_code_mode == Some(true)
    };
    if !hooks.is_empty() || output_style.is_some() || code_mode {
        args.push("--settings".into());
        args.push(hook_settings(&hooks, output_style, code_mode));
    }
    args.push("--allowedTools".into());
    args.extend(board_tools_allowed(mode, &tool_names(&input.mcp.manifest)));
    if servers.desktop {
        args.extend(desktop_allowed());
    }
    if servers.spaces {
        args.extend(spaces_allowed());
    }
    if servers.browser {
        args.push(format!("mcp__{BROWSER_SERVER}"));
    }
    for p in &servers.plugins {
        if p.pre_approved {
            args.push(format!("mcp__{}", p.name));
        }
    }
    let own_gh = tools.mcp_servers.contains_key(GH_SERVER);
    if !own_gh {
        args.extend(
            gh_allowed(task.merging, task.kind == "task")
                .into_iter()
                .map(gh_tool),
        );
    }
    args.extend(tools.allowed.iter().cloned());
    let mut disallowed: Vec<String> = tools.disallowed.clone();
    if let Some(r) = &rules {
        disallowed.extend(claude_disallowed(r));
    }
    if servers.desktop {
        disallowed.extend(
            desktop_disallowed(review)
                .iter()
                .map(|t| format!("mcp__{DESKTOP_SERVER}__{t}")),
        );
    }
    if servers.spaces {
        disallowed.extend(
            spaces_disallowed(review)
                .iter()
                .map(|t| format!("mcp__{SPACES_SERVER}__{t}")),
        );
    }
    if review {
        args.extend(strings(&REVIEW_ALLOWED));
        disallowed.extend(strings(&REVIEW_DISALLOWED));
        if !own_gh {
            disallowed.extend(GH_WRITES.iter().map(|t| gh_tool(t)));
        }
    }
    if !disallowed.is_empty() {
        args.push("--disallowedTools".into());
        args.push(disallowed.join(" "));
    }
    if let Some(session) = &task.session_id {
        args.push("--resume".into());
        args.push(session.clone());
        if let Some(at) = &input.resume_at {
            args.push("--resume-session-at".into());
            args.push(at.clone());
        }
    }
    if let Some(model) = &input.model {
        args.push("--model".into());
        args.push(model.clone());
    }
    if let Some(effort) = &input.effort {
        args.push("--effort".into());
        args.push(claude_effort(effort).into());
    }
    // HE-145: Claude in Chrome, whose tools act in the user's own browser: not a reviewer's, and a compaction calls
    // none. Off, nothing is said, so Claude Code's own setting for it stands.
    if takes_input && !review && uses_server(tools, CHROME_SERVER, input.chrome == Some(true)) {
        args.push("--chrome".into());
    }
    if let Some(b) = &input.builder {
        args.push("--agents".into());
        args.push(builder_agents(&b.model, b.in_project));
    }
    let add_dirs = input
        .add_dirs
        .iter()
        .chain(tools.skills_dir.iter())
        .chain(input.attachment_dirs.iter())
        .chain(input.tmp.iter());
    for d in add_dirs {
        args.push("--add-dir".into());
        args.push(d.clone());
    }
    args.push("--mcp-config".into());
    args.push(format!("{}/mcp.json", input.run_dir));

    let config_dir = input.config_dir.as_deref().filter(|d| !d.trim().is_empty());
    let mut env: Vec<(String, String)> = vec![("MCP_TOOL_TIMEOUT".into(), "86400000".into())];
    env.extend(
        TODO_ENV
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned())),
    );
    if let Some(tmp) = &input.tmp {
        env.push(("TMPDIR".into(), tmp.clone()));
    }
    env.push((TASK_ENV.into(), task.id.clone()));
    env.extend(input.api_env.iter().cloned());
    env.extend(input.telemetry_env.iter().cloned());
    if let Some(dir) = config_dir {
        env.push(("CLAUDE_CONFIG_DIR".into(), expand(dir, &input.home)));
    }
    let settings = McpRunSettings {
        cwd: input.cwd.clone(),
        github_account: input.github_account.clone(),
        review,
        in_process,
        desktop: servers.desktop,
        ..McpRunSettings::default()
    };
    LaunchSpec {
        program: input.program.clone(),
        args,
        env,
        cwd: input.cwd.clone(),
        config_dir: input.config_dir.clone(),
        prompt,
        input: takes_input,
        prompt_id: takes_input.then(|| input.prompt_id.clone()),
        system_prompt: Some(input.system_prompt.clone()),
        mcp_servers: Some(board_servers(&input.mcp, tools, &servers, in_process)),
        mcp_run: Some(mcp_run(settings, &servers, task.task_type.as_deref())),
        codex: None,
        acp: None,
    }
}

/// The effort a run records (`runs.effort`): as the agent is given it, and "" for the agent's own default.
pub fn recorded_effort(effort: Option<&str>) -> String {
    effort.map_or_else(String::new, |e| claude_effort(e).trim().to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_initialize_line_names_the_boards_in_process_server() {
        let manifest = json!({"initializeResult": {"protocolVersion": "2025-11-25"}, "toolsListResult": {"tools": []}});
        assert_eq!(
            initialize_line("r1", &manifest),
            r#"{"type":"control_request","request_id":"huntaway-init-r1","request":{"subtype":"initialize","sdkMcpServers":["huntaway"],"sdkMcpServerConfigs":{"huntaway":{"timeout":86400000,"disableAutoBackground":true}},"sdkMcpServerManifests":{"huntaway":{"initializeResult":{"protocolVersion":"2025-11-25"},"toolsListResult":{"tools":[]}}}}}"#
        );
    }

    #[test]
    fn keeps_the_effort_its_agent_was_given() {
        let got: Vec<String> = [Some("minimal"), Some("ultra"), Some("high"), None]
            .into_iter()
            .map(recorded_effort)
            .collect();
        assert_eq!(got, ["low", "max", "high", ""]);
    }
}
