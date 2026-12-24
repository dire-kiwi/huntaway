//! What a run of an ACP agent's is started with.

use serde_json::{Map, Value, json};

use super::command_line;
use crate::agents::access::{
    BOARD_SERVER, BROWSER_SERVER, BROWSER_TOOLS, DESKTOP_READS, DESKTOP_SERVER, GH_READ_ONLY, GH_SERVER, GH_WRITES, RunTools, SPACES_ASKS_ITSELF, SPACES_READS,
    SPACES_SERVER, tool_prefix,
};
use crate::agents::claude::launch::{Launch, SETTINGS_SERVER, active, base_env, mcp_run, servers as board_servers};
use crate::contract::types::{PermissionMode, Task, TaskKind, TaskType};
use crate::error::{Res, unavailable};
use crate::mcp::{SERVERS, Served};
use crate::runs::dir::{McpRun, Spec};
use crate::runs::input::message_line;
use crate::runs::run::Kind;

/// MCP servers as ACP has them. It has none for one of another kind.
fn acp_servers(servers: &Map<String, Value>) -> Vec<Value> {
    let pairs = |all: &Value| all.as_object().into_iter().flatten().map(|(name, value)| json!({"name": name, "value": value})).collect::<Value>();
    let one = |(name, s): (&String, &Value)| {
        let http = matches!(s["type"].as_str(), Some("http" | "streamable-http"));
        let is_known = http || s["type"].is_null() || s["type"] == "stdio";
        if !is_known || !is_plain(&s[if http { "headers" } else { "env" }]) {
            return None;
        }
        if http {
            return Some(json!({"type": "http", "name": name, "url": s["url"].as_str()?, "headers": pairs(&s["headers"])}));
        }
        let args = if s["args"].is_null() { json!([]) } else { s["args"].clone() };
        Some(json!({"name": name, "command": s["command"].as_str()?, "args": args, "env": pairs(&s["env"])}))
    };
    servers.iter().filter_map(one).collect()
}
fn is_plain(all: &Value) -> bool {
    all.is_null() || all.as_object().is_some_and(|all| all.values().all(Value::is_string))
}

/// Which servers' tools may be used without asking: "all" of one's, or these. Only a server's own name says that it is
/// the one meant, so an agent's guess allows nothing.
fn approved(active: &Served, tools: &RunTools, kind: TaskKind, mode: PermissionMode) -> Map<String, Value> {
    let mut out = Map::new();
    if active.browser {
        out.insert(BROWSER_SERVER.into(), json!(BROWSER_TOOLS));
    }
    if active.settings {
        let names = SERVERS.get(SETTINGS_SERVER).map(|s| s.tools.iter().map(|t| t.name.as_str()).collect::<Vec<_>>());
        out.insert(SETTINGS_SERVER.into(), json!(names.unwrap_or_default()));
    }
    for p in active.plugins.iter().filter(|p| p.pre_approved && !p.tools.is_empty()) {
        out.insert(p.name.clone(), json!(p.tools));
    }
    if active.gh && !tools.mcp_servers.contains_key(GH_SERVER) {
        let reads_only = kind == TaskKind::Review || mode == PermissionMode::Plan;
        out.insert(GH_SERVER.into(), json!(if reads_only { GH_READ_ONLY.to_vec() } else { [&GH_READ_ONLY[..], &GH_WRITES].concat() }));
    }
    if active.desktop {
        out.insert(DESKTOP_SERVER.into(), json!(DESKTOP_READS));
    }
    if active.spaces {
        out.insert(SPACES_SERVER.into(), json!([SPACES_READS, SPACES_ASKS_ITSELF].concat()));
    }
    for name in tools.mcp_servers.keys().filter(|n| *n != BOARD_SERVER) {
        let prefix = tool_prefix(name);
        if tools.allowed.contains(&prefix) {
            out.insert(name.clone(), json!("all"));
            continue;
        }
        let allowed: Vec<&str> = tools.allowed.iter().filter_map(|t| t.strip_prefix(&prefix)?.strip_prefix("__")).collect();
        if !allowed.is_empty() {
            out.insert(name.clone(), json!(allowed));
        }
    }
    out
}

pub fn launch(task: &Task, l: Launch<'_>, command: Option<&str>) -> Res<Spec> {
    if l.kind == Kind::Compact {
        return Err(unavailable("agents", "an ACP agent's conversation can't be compacted"));
    }
    let review = task.kind == TaskKind::Review;
    let active = active(&l.tools, &l.served, !review && task.task_type == Some(TaskType::Assistant));
    let servers = board_servers(&l.mcp, &l.tools, &active, false, true);
    let (program, args) = command_line(command);
    let acp = json!({
        "cwd": l.cwd,
        "program": program,
        "args": args,
        "session_id": task.session_id,
        "model": l.model,
        "effort": l.effort,
        "mode": l.mode,
        "system_prompt": l.system_prompt,
        "input": true,
        "requests_on_output": true,
        "mcp_servers": acp_servers(&servers),
        "approved_mcp": approved(&active, &l.tools, task.kind, l.mode),
    });
    let base = McpRun { cwd: l.cwd.clone(), github_account: l.github_account, review, ..McpRun::default() };
    Ok(Spec {
        program: l.exe.to_owned(),
        args: vec!["acp-run".into(), l.dir.text("acp.json")],
        env: base_env(l.tmp.as_deref(), &task.id, l.config_dir.as_deref(), l.home, "GEMINI_HOME"),
        mcp_servers: Some(servers.into()),
        mcp_run: Some(mcp_run(base, &active, task)),
        cwd: l.cwd,
        config_dir: l.config_dir,
        prompt: format!("{}\n", message_line(&l.prompt_id, &l.prompt)),
        input: true,
        acp: Some(acp),
        ..Spec::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agents::claude::launch::BoardMcp;
    use crate::mcp::PluginServer;
    use crate::runs::dir::Dir;

    fn task(kind: TaskKind, task_type: Option<TaskType>) -> Task {
        Task { id: "t1".into(), kind, task_type, ..Task::default() }
    }
    fn made(task: &Task, mode: PermissionMode, served: Served, tools: RunTools, command: Option<&str>) -> Spec {
        let l = Launch {
            run: "r1",
            dir: Dir { run: "r1".into(), path: "/data/runs/r1".into() },
            kind: Kind::Prompt,
            cwd: "/w".into(),
            exe: "/bin/huntaway",
            home: "/home/me",
            config_dir: Some("~/.gemini-work".into()),
            tmp: Some("/tmp/t".into()),
            model: Some("gemini-3-pro".into()),
            effort: Some("high".into()),
            mode,
            tools,
            served,
            github_account: Some("me".into()),
            prompt: "Do it.".into(),
            prompt_id: "p1".into(),
            system_prompt: "You are.".into(),
            mcp: BoardMcp { url: "http://127.0.0.1:1/api/mcp/r1/".into(), secret: "s".into(), manifest: Value::Null },
        };
        launch(task, l, command).unwrap()
    }
    fn gh() -> Served {
        Served { gh: true, ..Served::default() }
    }
    fn plugin(name: &str, pre_approved: bool, tools: &[&str]) -> PluginServer {
        PluginServer { name: name.into(), pre_approved, tools: tools.iter().map(|t| (*t).to_owned()).collect() }
    }
    fn http(name: &str) -> Value {
        json!({"type": "http", "name": name, "url": format!("http://127.0.0.1:1/api/mcp/r1/{name}"), "headers": [{"name": "Authorization", "value": "Bearer s"}]})
    }

    #[test]
    fn a_run_is_our_own_program_with_the_agents_command() {
        let spec = made(&task(TaskKind::Task, None), PermissionMode::AcceptEdits, gh(), RunTools::default(), None);
        assert_eq!((spec.program.as_str(), &spec.args), ("/bin/huntaway", &vec!["acp-run".into(), "/data/runs/r1/acp.json".into()]));
        let env = [("TMPDIR", "/tmp/t"), ("HUNTAWAY_TASK_ID", "t1"), ("GEMINI_HOME", "/home/me/.gemini-work")];
        assert_eq!(spec.env, env.map(|(k, v)| (k.to_owned(), Some(v.to_owned()))));
        let all = [&GH_READ_ONLY[..], &GH_WRITES].concat();
        let want = json!({"cwd": "/w", "program": "agy", "args": ["acp"], "session_id": null, "model": "gemini-3-pro", "effort": "high", "mode": "acceptEdits",
            "system_prompt": "You are.", "input": true, "requests_on_output": true, "mcp_servers": [http("huntaway"), http("gh")],
            "approved_mcp": {"gh": all}});
        assert_eq!(spec.acp, Some(want));
        let custom = made(&task(TaskKind::Review, None), PermissionMode::Auto, gh(), RunTools::default(), Some(" my-agent  --acp --verbose "));
        let acp = custom.acp.unwrap();
        assert_eq!((&acp["program"], &acp["args"], &acp["approved_mcp"]), (&json!("my-agent"), &json!(["--acp", "--verbose"]), &json!({"gh": GH_READ_ONLY})));
        assert!(custom.mcp_run.unwrap().review);
    }

    #[test]
    fn servers_are_as_acp_has_them_and_allow_only_what_the_board_says() {
        let own = json!({"gh": {"command": "my-gh", "args": ["serve"], "env": {"TOKEN": "t"}}, "huntaway": {"type": "http", "url": "http://elsewhere"},
            "sentry": {"type": "streamable-http", "url": "https://mcp.sentry.dev"}, "old": {"type": "sse", "url": "http://sse"}, "odd": {"type": "stdio"}});
        let tools = |servers: Value, allowed: &[&str]| RunTools {
            mcp_servers: serde_json::from_value(servers).unwrap(),
            allowed: allowed.iter().map(|t| (*t).to_owned()).collect(),
            ..RunTools::default()
        };
        let work = task(TaskKind::Task, None);
        let served = Served { plugins: vec![plugin("docs", true, &["get_document"]), plugin("custom", false, &["anything"])], ..gh() };
        let acp = made(&work, PermissionMode::Default, served, tools(own, &["mcp__sentry__find"]), None).acp.unwrap();
        let names: Vec<&str> = acp["mcp_servers"].as_array().unwrap().iter().filter_map(|s| s["name"].as_str()).collect();
        assert_eq!(names, ["huntaway", "docs", "custom", "gh", "sentry"]);
        assert_eq!(acp["mcp_servers"][3], json!({"name": "gh", "command": "my-gh", "args": ["serve"], "env": [{"name": "TOKEN", "value": "t"}]}));
        assert_eq!(acp["approved_mcp"], json!({"docs": ["get_document"], "sentry": ["find"]}));

        let settings = || Served { settings: true, ..Served::default() };
        let of = |task_type| made(&task(TaskKind::Task, task_type), PermissionMode::Default, settings(), RunTools::default(), None);
        let (assistant, other) = (of(Some(TaskType::Assistant)), of(None));
        assert!(assistant.acp.unwrap()["approved_mcp"]["settings"].as_array().is_some_and(|t| t.len() > 10));
        assert_eq!(other.acp.unwrap()["approved_mcp"], json!({}));
        assert!(!other.mcp_run.unwrap().settings);
    }
}
