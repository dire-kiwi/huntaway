//! How a Codex run is started (apps/server/src/agents/codex/launch.ts; inventory 01, section 5 "Codex"): `huntaway-rs
//! codex-run <run dir>/codex.json` under ia-shim, with the spec the adapter reads (`codex.json`), the `mcp.json` it
//! converts, and the prompt as the first stream-json user message of its input. Pure given its input: the runs area's
//! `LaunchFacts` gathers it (the model and effort Codex takes, the reviewer's sandbox, the rules).

use huntaway_protocol::contracts::PermissionMode;
use huntaway_shared::approval_rules::{Rules, for_mode};
use huntaway_store::datadir::run::McpRunSettings;
use serde::Deserialize;
use serde_json::{Map, Value, json};

use super::items::tool_prefix;
use super::requests::board_tools;
use super::servers::codex_policy;
use super::spec::{CodexSpec, policy};
use crate::LaunchRefused;
use crate::claude::access::{
    BROWSER_SERVER, DESKTOP_SERVER, GH_SERVER, GH_WRITES, RunTools, SPACES_SERVER,
    desktop_disallowed, spaces_disallowed, uses_server,
};
use crate::claude::launch::{
    BoardMcp, LaunchSpec, ServedServers, TASK_ENV, board_servers, mcp_run, plugin_servers,
    user_input,
};

/// A reviewer's sandbox: it can't change the work, but can build and test it ([`CodexSpec::filesystem`]).
pub const REVIEW_SANDBOX_NOTE: &str = "\n\nYour sandbox can't change the work: its files are read-only. You can write to the temp directories (/tmp), package caches and the working directory's git-ignored directories, such as build output, so you can build it and run its tests to check what you find. If a build needs to write anywhere else in the working directory, point it at /tmp instead (e.g. `CARGO_TARGET_DIR`).";

/// The task a Codex run is for, as the launch needs it.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct CodexTask {
    pub id: String,
    /// `task` or `review`.
    pub kind: String,
    pub session_id: Option<String>,
    #[serde(default)]
    pub task_type: Option<String>,
}

/// What a Codex run's launch is made from (`CodexLaunchInput`); it reads from the TypeScript's JSON of it.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CodexLaunchInput {
    pub run: String,
    /// The run's folder: `codex.json` is named by its path in it.
    pub run_dir: String,
    /// `prompt`, `compact` or `review`.
    pub kind: String,
    pub task: CodexTask,
    pub cwd: String,
    /// This server's launcher, which runs the adapter (`<exe> codex-run`); None if it has none.
    pub exe: Option<String>,
    /// The `codex` the adapter starts (`--codex-bin`).
    pub codex_bin: String,
    pub home: String,
    /// The config folder its conversation is kept in (`CODEX_HOME`), None for Codex's default.
    pub config_dir: Option<String>,
    pub tmp: Option<String>,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub permission_mode: PermissionMode,
    pub rules: Option<Rules>,
    pub tools: RunTools,
    pub served: ServedServers,
    pub github_account: Option<String>,
    /// Its developer instructions (`Prompts.system` with `codex: true`).
    pub system_prompt: String,
    /// What it is sent first (for a compaction, nothing: it compacts).
    pub prompt: String,
    pub prompt_id: String,
    /// The repository's git directory, which a worktree's commits write.
    pub git_dir: Option<String>,
    /// Package managers' caches, made if missing.
    pub cache_dirs: Vec<String>,
    /// HE-105: folders it works in besides its own; none by default.
    #[serde(default)]
    pub work_dirs: Option<Vec<String>>,
    /// The task's own documents folder, when it writes there and works elsewhere.
    pub documents_dir: Option<String>,
    /// A reviewer's read-only sandbox's paths; None for any other run.
    pub review_filesystem: Option<Map<String, Value>>,
    /// Whether the session has the board's tools as dynamic tools.
    pub session_board_tools: bool,
    /// A rewind's turn to revert the thread to before.
    pub revert_before_turn: Option<String>,
    /// Telemetry's config overrides (`-c key=value`), if any.
    pub config_overrides: Vec<String>,
    pub mcp: BoardMcp,
}

/// What a Codex launch makes: the launch spec (with `codex.json`), and whether it gives a new session the board's tools.
#[derive(Debug, Clone, PartialEq)]
pub struct CodexLaunch {
    pub spec: LaunchSpec,
    pub codex: CodexSpec,
    /// `runs.board_tools`: this run gives the new session the board's tools as dynamic tools.
    pub board_tools: bool,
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

fn strings(items: &[&str]) -> Value {
    json!(items)
}

/// What to run for a Codex run, and what goes in its folder.
pub fn codex_launch(input: &CodexLaunchInput) -> Result<CodexLaunch, LaunchRefused> {
    let task = &input.task;
    let tools = &input.tools;
    let Some(exe) = &input.exe else {
        return Err(LaunchRefused(
            "this server wasn't started by its launcher (bin/huntaway), so it can't run Codex"
                .into(),
        ));
    };
    let review = task.kind == "review";
    // Every run but a `/compact` takes messages while it works; the prompt is its first.
    let takes_input = input.kind != "compact";
    let prompt = if takes_input {
        format!("{}\n", user_input(&input.prompt_id, &input.prompt))
    } else {
        input.prompt.clone()
    };
    let mode = input.permission_mode.as_str();
    // The user's approval rules may have Codex ask more, or keep it from running.
    let rules = input.rules.as_ref().map(|r| for_mode(r, mode));
    let (approval_policy, approvals_reviewer, sandbox) =
        codex_policy(rules.as_ref(), policy(mode, review)).map_err(LaunchRefused)?;
    let servers = ServedServers {
        gh: uses_server(tools, GH_SERVER, input.served.gh),
        desktop: uses_server(tools, DESKTOP_SERVER, input.served.desktop),
        spaces: uses_server(tools, SPACES_SERVER, input.served.spaces),
        browser: uses_server(tools, BROWSER_SERVER, input.served.browser),
        plugins: plugin_servers(tools, &input.served),
    };
    let own_gh = tools.mcp_servers.contains_key(GH_SERVER);
    // Reviewers read and report.
    let mut disabled = Map::new();
    if review && !own_gh {
        disabled.insert(GH_SERVER.into(), strings(&GH_WRITES));
    }
    let desktop_off = desktop_disallowed(review);
    if servers.desktop && !desktop_off.is_empty() {
        disabled.insert(DESKTOP_SERVER.into(), strings(desktop_off));
    }
    let spaces_off = spaces_disallowed(review);
    if servers.spaces && !spaces_off.is_empty() {
        disabled.insert(SPACES_SERVER.into(), strings(spaces_off));
    }
    // In their read-only sandbox, reviewers can still build and run the tests to check what they find.
    let filesystem = match &input.review_filesystem {
        Some(fs) if review && sandbox == "read-only" => fs.clone(),
        _ => Map::new(),
    };
    let instructions = if filesystem.is_empty() {
        input.system_prompt.clone()
    } else {
        format!("{}{REVIEW_SANDBOX_NOTE}", input.system_prompt)
    };
    let mut writable: Vec<String> = vec![];
    writable.extend(input.git_dir.iter().cloned());
    writable.extend(input.work_dirs.iter().flatten().cloned());
    writable.extend(input.cache_dirs.iter().cloned());
    writable.extend(input.documents_dir.iter().cloned());
    writable.extend(input.tmp.iter().cloned());
    // The board's tools are dynamic tools of a session that started with them (given to a new one); a session from
    // before has them on the board's MCP server, since Codex can't give a session it resumes new dynamic tools.
    let fresh = task.session_id.is_none();
    let dynamic = if fresh {
        takes_input
    } else {
        input.session_board_tools
    };
    let given = (fresh && takes_input).then(|| board_tools(&input.mcp.manifest));
    let mut approved: Vec<String> = tools
        .mcp_servers
        .keys()
        .filter(|n| tools.allowed.contains(&tool_prefix(n)))
        .cloned()
        .collect();
    approved.extend(
        servers
            .plugins
            .iter()
            .filter(|p| p.pre_approved)
            .map(|p| p.name.clone()),
    );
    // HE-62: the task's own browser, a sandboxed web page.
    if servers.browser {
        approved.push(BROWSER_SERVER.into());
    }
    let codex = CodexSpec {
        cwd: input.cwd.clone(),
        thread_id: task.session_id.clone(),
        model: input.model.clone(),
        effort: input.effort.clone(),
        approval_policy,
        approvals_reviewer: approvals_reviewer.clone(),
        sandbox,
        plan: input.permission_mode == PermissionMode::Plan,
        compact: input.kind == "compact",
        developer_instructions: instructions,
        input: takes_input,
        writable_roots: writable,
        filesystem,
        skills_dir: tools
            .skills_dir
            .as_ref()
            .map(|d| format!("{d}/.claude/skills")),
        approved_mcp_servers: approved,
        disabled_mcp_tools: disabled,
        // Codex's reviewer reviews the board's waits on its MCP server; a dynamic tool's call is the board's to ask.
        review_waits: approvals_reviewer == "auto_review" && !dynamic,
        requests_on_output: takes_input,
        board_tools: given.clone(),
        revert_before_turn: input.revert_before_turn.clone(),
        approval_rules: rules,
        config_overrides: (!input.config_overrides.is_empty())
            .then(|| input.config_overrides.clone()),
    };
    // The board's server is left in `mcp.json` but for a session that has its tools as dynamic tools.
    let in_process = dynamic && given.is_none();
    let config_dir = input
        .config_dir
        .as_deref()
        .filter(|d| !crate::json::js_trim(d).is_empty());
    let mut env: Vec<(String, String)> = vec![];
    if let Some(tmp) = &input.tmp {
        env.push(("TMPDIR".into(), tmp.clone()));
    }
    env.push((TASK_ENV.into(), task.id.clone()));
    env.push(("HUNTAWAY_CODEX_BIN".into(), input.codex_bin.clone()));
    if let Some(dir) = config_dir {
        env.push(("CODEX_HOME".into(), expand(dir, &input.home)));
    }
    let settings = McpRunSettings {
        cwd: input.cwd.clone(),
        github_account: input.github_account.clone(),
        review,
        in_process,
        desktop: servers.desktop,
        ..McpRunSettings::default()
    };
    let codex_json = serde_json::to_value(&codex).unwrap_or(Value::Null);
    let spec = LaunchSpec {
        program: exe.clone(),
        args: vec!["codex-run".into(), format!("{}/codex.json", input.run_dir)],
        env,
        cwd: input.cwd.clone(),
        config_dir: input.config_dir.clone(),
        prompt,
        input: takes_input,
        prompt_id: None,
        system_prompt: None,
        mcp_servers: Some(board_servers(&input.mcp, tools, &servers, in_process)),
        mcp_run: Some(mcp_run(settings, &servers, task.task_type.as_deref())),
        codex: Some(codex_json),
        acp: None,
    };
    Ok(CodexLaunch {
        spec,
        codex,
        board_tools: given.is_some(),
    })
}
