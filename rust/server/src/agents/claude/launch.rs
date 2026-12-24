//! How Claude Code is started for a run (docs/plan/06-agents.md).

use serde_json::{Map, Value, json};

use crate::agents::access::*;
use crate::agents::rules;
use crate::agents::rules::Rules;
use crate::agents::tools::LEARNING_SKILLS;
use crate::contract::types::{PermissionMode, Task, TaskKind, TaskType};
use crate::mcp::{PluginServer, Served};
use crate::prompts::learning::{BUILDER_KEPT_FROM, LEARNING_BUILDER, learning_builder};
use crate::prompts::settings_agent::{SETTINGS_AGENT, SETTINGS_AGENT_KEPT_FROM, settings_agent_def};
use crate::runs::dir::{Dir, McpRun, Spec};
use crate::runs::input::message_line;
use crate::runs::output::INIT_PREFIX;
use crate::runs::run::Kind;

const PROMPT_TOOL: &str = "stdio";
pub const BOARD_TIMEOUT_MS: i64 = 86_400_000;
const GH_TIMEOUT_MS: i64 = 900_000;
const DESKTOP_TIMEOUT_MS: i64 = 300_000;
const BROWSER_TIMEOUT_MS: i64 = 900_000;
const SPACES_TIMEOUT_MS: i64 = 3_600_000;
pub const SETTINGS_SERVER: &str = "settings";

/// Where a run's agent reaches the board's tools, and with what secret.
#[derive(Clone, Debug, Default)]
pub struct BoardMcp {
    pub url: String,
    pub secret: String,
    pub manifest: Value,
}

/// What every CLI's launch is made from.
#[derive(Debug)]
pub struct Launch<'a> {
    pub run: &'a str,
    pub dir: Dir,
    pub kind: Kind,
    pub cwd: String,
    pub exe: &'a str,
    pub home: &'a str,
    pub config_dir: Option<String>,
    pub tmp: Option<String>,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub mode: PermissionMode,
    pub tools: RunTools,
    pub served: Served,
    pub github_account: Option<String>,
    pub prompt: String,
    pub prompt_id: String,
    pub system_prompt: String,
    pub mcp: BoardMcp,
}

/// What Claude Code's takes besides.
#[derive(Debug, Default)]
pub struct Claude {
    pub program: String,
    pub api_env: Vec<(String, Option<String>)>,
    pub telemetry_env: Vec<(String, Option<String>)>,
    pub resume_at: Option<String>,
    pub output_style: Option<String>,
    pub code_mode: bool,
    pub chrome: bool,
    /// The subagents it is given (`--agents`).
    pub agents: Option<Value>,
    pub rules: Option<Rules>,
    pub add_dirs: Vec<String>,
}

/// The servers of the board's that a run is given.
pub fn active(tools: &RunTools, served: &Served, settings: bool) -> Served {
    Served {
        gh: tools.uses(GH_SERVER, served.gh),
        desktop: tools.uses(DESKTOP_SERVER, served.desktop),
        spaces: tools.uses(SPACES_SERVER, served.spaces),
        browser: tools.uses(BROWSER_SERVER, served.browser),
        settings: settings && served.settings,
        plugins: served.plugins.iter().filter(|p| tools.uses(&p.name, true)).cloned().collect(),
    }
}

/// The environment that says whose agent it is and where its files go.
pub fn base_env(tmp: Option<&str>, task: &str, config_dir: Option<&str>, home: &str, config_env: &str) -> Vec<(String, Option<String>)> {
    let set = |name: &str, value: String| (name.to_owned(), Some(value));
    let mut env: Vec<_> = tmp.map(|t| set("TMPDIR", t.to_owned())).into_iter().collect();
    env.push(set("HUNTAWAY_TASK_ID", task.to_owned()));
    if let Some(dir) = config_dir.filter(|d| !d.trim().is_empty()) {
        env.push(set(config_env, crate::platform::config::expand(dir, home)));
    }
    env
}

/// The MCP servers a run's agent connects to, by their names.
///
/// Claude Code's assistant has the settings server by its subagent; `settings` gives it to the agent itself.
pub fn servers(mcp: &BoardMcp, tools: &RunTools, active: &Served, in_process: bool, settings: bool) -> Map<String, Value> {
    let headers = json!({"Authorization": format!("Bearer {}", mcp.secret)});
    let http = |name: &str, timeout: i64| json!({"type": "http", "url": format!("{}{name}", mcp.url), "headers": headers, "timeout": timeout});
    let mut out = Map::new();
    let own = [
        (!in_process, BOARD_SERVER, BOARD_TIMEOUT_MS),
        (active.gh, GH_SERVER, GH_TIMEOUT_MS),
        (active.desktop, DESKTOP_SERVER, DESKTOP_TIMEOUT_MS),
        (active.spaces, SPACES_SERVER, SPACES_TIMEOUT_MS),
        (active.browser, BROWSER_SERVER, BROWSER_TIMEOUT_MS),
        (settings && active.settings, SETTINGS_SERVER, BOARD_TIMEOUT_MS),
    ];
    for (_, name, timeout) in own.into_iter().filter(|(on, ..)| *on) {
        out.insert(name.to_owned(), http(name, timeout));
    }
    for PluginServer { name, .. } in &active.plugins {
        out.insert(name.clone(), json!({"type": "http", "url": format!("{}{name}", mcp.url), "headers": headers}));
    }
    for (name, server) in tools.mcp_servers.iter().filter(|(name, _)| *name != BOARD_SERVER) {
        out.insert(name.clone(), server.clone());
    }
    out
}
pub fn mcp_run(base: McpRun, active: &Served, task: &Task) -> McpRun {
    let own = !base.review;
    McpRun {
        desktop: active.desktop,
        spaces: active.spaces,
        browser: active.browser,
        settings: active.settings,
        learning: own && task.task_type == Some(TaskType::Learning),
        assistant: own && matches!(task.task_type, Some(TaskType::Assistant | TaskType::Routine)),
        ..base
    }
}

/// The subagent that builds a learning subject's material, on a model of its own.
pub fn builder(model: &str, in_project: bool) -> Value {
    let told = learning_builder(&model.to_owned(), in_project);
    json!({LEARNING_BUILDER: {
        "description": told.description,
        "prompt": told.prompt,
        "model": told.model,
        "skills": LEARNING_SKILLS,
        "disallowedTools": BUILDER_KEPT_FROM.map(|t| tool_of(BOARD_SERVER, t)),
    }})
}

/// The assistant's subagent that has the settings server.
fn settings_agent(mcp: &BoardMcp) -> Value {
    let told = settings_agent_def();
    let server = json!({
        "type": "http",
        "url": format!("{}{SETTINGS_SERVER}", mcp.url),
        "headers": {"Authorization": format!("Bearer {}", mcp.secret)},
        "timeout": BOARD_TIMEOUT_MS,
    });
    json!({SETTINGS_AGENT: {
        "description": told.description,
        "prompt": told.prompt,
        "disallowedTools": SETTINGS_AGENT_KEPT_FROM.map(|t| tool_of(BOARD_SERVER, t)),
        "mcpServers": [{SETTINGS_SERVER: server}],
    }})
}

/// The line that gives Claude Code the board's own tools, over its input and output.
fn initialize_line(run: &str, manifest: &Value) -> String {
    let request = json!({
        "subtype": "initialize",
        "sdkMcpServers": [BOARD_SERVER],
        "sdkMcpServerConfigs": {BOARD_SERVER: {"timeout": BOARD_TIMEOUT_MS, "disableAutoBackground": true}},
        "sdkMcpServerManifests": {BOARD_SERVER: manifest},
    });
    json!({"type": "control_request", "request_id": format!("{INIT_PREFIX}{run}"), "request": request}).to_string()
}

pub fn launch(task: &Task, l: Launch<'_>, c: Claude) -> Spec {
    let tools = &l.tools;
    let review = task.kind == TaskKind::Review;
    let takes_input = l.kind != Kind::Compact;
    let prompt =
        if takes_input { format!("{}\n{}\n", initialize_line(l.run, &l.mcp.manifest), message_line(&l.prompt_id, &l.prompt)) } else { l.prompt.clone() };
    let active = active(tools, &l.served, takes_input && !review && task.task_type == Some(TaskType::Assistant));

    let mut args: Vec<String> = vec![];
    let mut add = |given: &[&str]| args.extend(given.iter().map(|a| (*a).to_owned()));
    add(&["-p", "--output-format", "stream-json", "--verbose", "--include-partial-messages"]);
    if takes_input {
        add(&["--input-format", "stream-json", "--replay-user-messages"]);
    }
    add(&["--append-system-prompt-file", &l.dir.text("system-prompt.md"), "--permission-mode", l.mode.as_str()]);
    let applied = c.rules.as_ref().map(|r| rules::for_mode(&r.rules, l.mode));
    let applied = applied.as_deref();
    if takes_input && (l.mode != PermissionMode::BypassPermissions || applied.is_some_and(rules::needs_prompts)) {
        add(&["--permission-prompt-tool", PROMPT_TOOL]);
    }
    let mut hooks = vec![];
    if active.gh {
        hooks.push(rules::gh_hook(l.exe));
    }
    hooks.extend(applied.and_then(|r| rules::claude_hook(l.exe, r)));
    if !hooks.is_empty() || c.output_style.is_some() || c.code_mode {
        add(&["--settings", &rules::hook_settings(&hooks, c.output_style.as_deref(), c.code_mode).to_string()]);
    }

    let own_gh = tools.mcp_servers.contains_key(GH_SERVER);
    let listed = l.mcp.manifest["toolsListResult"]["tools"].as_array();
    let named: Vec<String> = listed.into_iter().flatten().filter_map(|t| t["name"].as_str().map(str::to_owned)).collect();
    let mut allowed = board_allowed(l.mode, &named);
    let mut disallowed = tools.disallowed.clone();
    disallowed.extend(applied.map(rules::claude_disallowed).unwrap_or_default());
    if active.desktop {
        allowed.extend(desktop_allowed());
        disallowed.extend(DESKTOP_WRITES.iter().filter(|_| review).map(|t| tool_of(DESKTOP_SERVER, t)));
    }
    if active.spaces {
        allowed.extend(spaces_allowed());
        disallowed.extend(SPACES_WRITES.iter().filter(|_| review).map(|t| tool_of(SPACES_SERVER, t)));
    }
    if active.browser {
        allowed.push(tool_prefix(BROWSER_SERVER));
    }
    // The assistant's settings tools: a risky change asks with the board's own approval card.
    if active.settings {
        allowed.push(tool_prefix(SETTINGS_SERVER));
    }
    allowed.extend(active.plugins.iter().filter(|p| p.pre_approved).map(|p| tool_prefix(&p.name)));
    if !own_gh {
        allowed.extend(gh_allowed(task));
    }
    allowed.extend(tools.allowed.iter().cloned());
    if review {
        allowed.extend(REVIEW_ALLOWED.map(str::to_owned));
        disallowed.extend(REVIEW_DISALLOWED.map(str::to_owned));
        disallowed.extend(GH_WRITES.iter().filter(|_| !own_gh).map(|t| tool_of(GH_SERVER, t)));
    }
    args.push("--allowedTools".into());
    args.extend(allowed);
    if !disallowed.is_empty() {
        args.extend(["--disallowedTools".into(), disallowed.join(" ")]);
    }
    let mut pair = |flag: &str, value: Option<&str>| args.extend(value.into_iter().flat_map(|v| [flag.to_owned(), v.to_owned()]));
    pair("--resume", task.session_id.as_deref());
    pair("--resume-session-at", c.resume_at.as_deref().filter(|_| task.session_id.is_some()));
    pair("--model", l.model.as_deref());
    pair("--effort", l.effort.as_deref().map(claude_effort));
    if takes_input && !review && tools.uses(CHROME_SERVER, c.chrome) {
        args.push("--chrome".into());
    }
    let mut pair = |flag: &str, value: Option<&str>| args.extend(value.into_iter().flat_map(|v| [flag.to_owned(), v.to_owned()]));
    let agents = c.agents.or_else(|| active.settings.then(|| settings_agent(&l.mcp)));
    pair("--agents", agents.map(|a| a.to_string()).as_deref());
    for dir in c.add_dirs.iter().chain(&tools.skills_dir).chain(&l.tmp) {
        pair("--add-dir", Some(dir));
    }
    pair("--mcp-config", Some(&l.dir.text("mcp.json")));

    let set = |(name, value): (&str, &str)| (name.to_owned(), Some(value.to_owned()));
    // The todo list it writes in one call, rather than its file of tasks.
    let mut env: Vec<_> =
        [("MCP_TOOL_TIMEOUT", "86400000"), ("CLAUDE_CODE_ENABLE_TODO_TOOLS", "1"), ("CLAUDE_CODE_ENABLE_TASKS", "0")].into_iter().map(set).collect();
    env.extend(c.api_env);
    env.extend(c.telemetry_env);
    env.extend(base_env(l.tmp.as_deref(), &task.id, l.config_dir.as_deref(), l.home, "CLAUDE_CONFIG_DIR"));
    let base = McpRun { cwd: l.cwd.clone(), github_account: l.github_account, review, in_process: takes_input, ..McpRun::default() };
    Spec {
        program: c.program,
        args,
        env,
        mcp_servers: Some(servers(&l.mcp, tools, &active, takes_input, false).into()),
        mcp_run: Some(mcp_run(base, &active, task)),
        cwd: l.cwd,
        config_dir: l.config_dir,
        prompt,
        input: takes_input,
        prompt_id: takes_input.then_some(l.prompt_id),
        system_prompt: Some(l.system_prompt),
        ..Spec::default()
    }
}

/// The effort a run is recorded with.
pub fn recorded_effort(effort: Option<&str>) -> String {
    effort.map(|e| claude_effort(e).trim().to_owned()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contract::types::{ApprovalRule, RuleDecision};

    fn spec(task: &Task, kind: Kind, mode: PermissionMode, claude: Claude) -> Spec {
        let manifest = json!({"toolsListResult": {"tools": [{"name": "wait"}, {"name": "get_task"}]}});
        let l = Launch {
            run: "r1",
            dir: Dir { run: "r1".into(), path: "/data/runs/r1".into() },
            kind,
            cwd: "/repo".into(),
            exe: "/bin/huntaway",
            home: "/home/me",
            config_dir: Some("~/.claude-work".into()),
            tmp: Some("/tmp/t".into()),
            model: Some("opus".into()),
            effort: Some("ultra".into()),
            mode,
            tools: RunTools { allowed: vec!["mcp__mine".into()], skills_dir: Some("/skills".into()), ..RunTools::default() },
            served: Served { gh: true, ..Served::default() },
            github_account: None,
            prompt: "Do it".into(),
            prompt_id: "u1".into(),
            system_prompt: "You are".into(),
            mcp: BoardMcp { url: "http://127.0.0.1:1/api/mcp/r1/".into(), secret: "s".into(), manifest },
        };
        launch(task, l, claude)
    }
    fn after<'a>(spec: &'a Spec, flag: &str) -> Option<&'a str> {
        let at = spec.args.iter().position(|a| a == flag)?;
        spec.args.get(at + 1).map(String::as_str)
    }

    #[test]
    fn a_tasks_run_takes_input_and_the_boards_tools() {
        let task = Task { id: "t".into(), session_id: Some("s1".into()), ..Task::default() };
        let s = spec(&task, Kind::Prompt, PermissionMode::Default, Claude { program: "claude".into(), ..Claude::default() });
        let lines: Vec<Value> = s.prompt.lines().map(|l| serde_json::from_str(l).unwrap()).collect();
        assert_eq!(lines[0]["request_id"], "huntaway-init-r1");
        assert_eq!(lines[1]["message"]["content"], "Do it");
        assert_eq!((after(&s, "--resume"), after(&s, "--effort"), after(&s, "--permission-prompt-tool")), (Some("s1"), Some("max"), Some("stdio")));
        assert_eq!(after(&s, "--allowedTools"), Some("mcp__huntaway"));
        assert!(s.args.contains(&"mcp__gh__pr_view".to_owned()) && s.args.contains(&"mcp__mine".to_owned()));
        assert!(after(&s, "--settings").unwrap().contains("gh-hook"));
        assert_eq!(s.mcp_servers.as_ref().unwrap()["gh"]["headers"]["Authorization"], "Bearer s");
        assert!(s.mcp_servers.unwrap().get("huntaway").is_none());
        assert_eq!(s.env.last().unwrap(), &("CLAUDE_CONFIG_DIR".to_owned(), Some("/home/me/.claude-work".to_owned())));
        assert_eq!(s.prompt_id.as_deref(), Some("u1"));
        let dirs: Vec<_> = s.args.windows(2).filter(|w| w[0] == "--add-dir").map(|w| w[1].as_str()).collect();
        assert_eq!(dirs, ["/skills", "/tmp/t"]);
    }

    #[test]
    fn a_compaction_takes_none_and_a_review_changes_nothing() {
        let task = Task { id: "t".into(), session_id: Some("s1".into()), ..Task::default() };
        let s = spec(&task, Kind::Compact, PermissionMode::Default, Claude::default());
        assert_eq!((s.prompt.as_str(), s.input, s.prompt_id), ("Do it", false, None));
        assert!(s.mcp_servers.unwrap().get("huntaway").is_some());
        let review = Task { kind: TaskKind::Review, ..task };
        let s = spec(&review, Kind::Review, PermissionMode::Default, Claude::default());
        let refused = after(&s, "--disallowedTools").unwrap();
        assert!(refused.starts_with("Edit Write NotebookEdit") && refused.contains("mcp__gh__pr_merge"));
        assert!(s.mcp_run.unwrap().review);
    }

    #[test]
    fn a_run_that_may_do_everything_still_asks_where_a_rule_says_so() {
        let task = Task::default();
        let with = |decision| {
            let rules = Rules { rules: vec![ApprovalRule { tool: "Bash".into(), decision }], ..rules::defaults() };
            spec(&task, Kind::Prompt, PermissionMode::BypassPermissions, Claude { rules: Some(rules), ..Claude::default() })
        };
        assert!(after(&with(RuleDecision::Ask), "--permission-prompt-tool").is_some());
        assert!(after(&with(RuleDecision::Never), "--permission-prompt-tool").is_none());
        assert_eq!(after(&with(RuleDecision::Never), "--disallowedTools"), Some("Bash"));
        let named = spec(&task, Kind::Prompt, PermissionMode::Auto, Claude::default());
        assert_eq!(after(&named, "--allowedTools"), Some("mcp__huntaway__get_task"));
    }
}
