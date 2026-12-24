//! How Codex is started for a run: by a program of ours, which reads `codex.json` and speaks with Codex's app-server.

use std::collections::BTreeMap;

use super::requests::board_tools;
use super::servers;
use super::spec::{Policy, Spec as Codex};
use crate::agents::access::*;
use crate::agents::claude::launch::{Launch, SETTINGS_SERVER, active, base_env, mcp_run, servers as board_servers};
use crate::agents::rules::{self, Rules};
use crate::contract::types::{PermissionMode, Task, TaskKind, TaskType};
use crate::error::{Res, defect, unavailable};
use crate::runs::dir::{McpRun, Spec};
use crate::runs::input::message_line;
use crate::runs::run::Kind;

const REVIEW_NOTE: &str = "\n\nYour sandbox can't change the work: its files are read-only. You can write to the temp directories (/tmp), \
    package caches and the working directory's git-ignored directories, such as build output, so you can build it and run its tests to \
    check what you find. If a build needs to write anywhere else in the working directory, point it at /tmp instead (e.g. `CARGO_TARGET_DIR`).";

/// What a Codex run is started with, besides what every CLI's is.
#[derive(Debug, Default)]
pub struct Extra {
    pub program: String,
    pub rules: Option<Rules>,
    pub git_dir: Option<String>,
    pub cache_dirs: Vec<String>,
    pub work_dirs: Vec<String>,
    pub documents_dir: Option<String>,
    pub review_filesystem: BTreeMap<String, String>,
    /// Whether the conversation was started with the board's tools as its own.
    pub session_board_tools: bool,
    pub revert_before_turn: Option<String>,
    pub config_overrides: Vec<String>,
}

/// The effort a model takes: the one that was asked for, or its own when it hasn't that one.
pub fn effort(asked: Option<String>, model: Option<&str>, models: &[crate::contract::types::AgentModel]) -> Option<String> {
    let of = match model {
        Some(model) => models.iter().find(|m| m.id == model),
        None => models.iter().find(|m| m.is_default).or_else(|| models.first()),
    };
    match (asked, of) {
        (Some(asked), Some(m)) if !m.efforts.is_empty() && !m.efforts.contains(&asked) => m.default_effort.clone(),
        (asked, _) => asked,
    }
}

/// What a reviewer may write to, and what it may only read.
pub fn review_filesystem(write: Vec<String>, work: Vec<String>) -> BTreeMap<String, String> {
    let all = write.into_iter().map(|p| (p, "write")).chain(work.into_iter().map(|p| (p, "read")));
    all.map(|(p, access)| (p, access.to_owned())).collect()
}

/// The run's start, and whether its conversation has the board's tools as its own.
pub fn launch(task: &Task, l: Launch<'_>, c: Extra) -> Res<(Spec, bool)> {
    let review = task.kind == TaskKind::Review;
    let takes_input = l.kind != Kind::Compact;
    let rules = c.rules.map(|r| Rules { rules: rules::for_mode(&r.rules, l.mode), ..r });
    let policy = servers::policy(rules.as_ref(), Policy::of(l.mode, review)).map_err(|why| unavailable("agents", why))?;
    let active = active(&l.tools, &l.served, takes_input && !review && task.task_type == Some(TaskType::Assistant));

    let mut disabled = BTreeMap::new();
    if review {
        let own_gh = l.tools.mcp_servers.contains_key(GH_SERVER);
        let writes = [(!own_gh, GH_SERVER, &GH_WRITES[..]), (active.desktop, DESKTOP_SERVER, &DESKTOP_WRITES), (active.spaces, SPACES_SERVER, &SPACES_WRITES)];
        disabled.extend(writes.into_iter().filter(|w| w.0).map(|(_, server, tools)| (server.to_owned(), tools.iter().map(|t| (*t).to_owned()).collect())));
    }
    let filesystem = if review && policy.sandbox == "read-only" { c.review_filesystem } else { BTreeMap::new() };
    let note = if filesystem.is_empty() { "" } else { REVIEW_NOTE };

    let fresh = task.session_id.is_none();
    let dynamic = if fresh { takes_input } else { c.session_board_tools };
    let given = (fresh && takes_input).then(|| board_tools(&l.mcp.manifest));
    let has_board_tools = given.is_some();
    let in_process = dynamic && !has_board_tools;

    let users = l.tools.mcp_servers.keys().filter(|n| l.tools.allowed.contains(&tool_prefix(n))).cloned();
    let plugins = active.plugins.iter().filter(|p| p.pre_approved).map(|p| p.name.clone());
    // A risky change of the assistant's to the settings asks with the board's own approval card.
    let boards = [(active.browser, BROWSER_SERVER), (active.settings, SETTINGS_SERVER)].into_iter().filter(|b| b.0).map(|b| b.1.to_owned());
    let spec = Codex {
        cwd: l.cwd.clone(),
        thread_id: task.session_id.clone(),
        model: l.model,
        effort: l.effort,
        approval_policy: policy.approval.into(),
        approvals_reviewer: policy.reviewer.into(),
        sandbox: policy.sandbox.into(),
        plan: l.mode == PermissionMode::Plan,
        compact: !takes_input,
        developer_instructions: format!("{}{note}", l.system_prompt),
        input: takes_input,
        writable_roots: c.git_dir.into_iter().chain(c.work_dirs).chain(c.cache_dirs).chain(c.documents_dir).chain(l.tmp.clone()).collect(),
        filesystem,
        skills_dir: l.tools.skills_dir.as_ref().map(|d| format!("{d}/.claude/skills")),
        approved_mcp_servers: users.chain(plugins).chain(boards).collect(),
        disabled_mcp_tools: disabled,
        review_waits: policy.reviewer == "auto_review" && !dynamic,
        requests_on_output: takes_input,
        board_tools: given,
        revert_before_turn: c.revert_before_turn,
        approval_rules: rules,
        config_overrides: c.config_overrides,
    };
    let mut env = base_env(l.tmp.as_deref(), &task.id, l.config_dir.as_deref(), l.home, "CODEX_HOME");
    env.push(("HUNTAWAY_CODEX_BIN".into(), Some(c.program)));
    let base = McpRun { cwd: l.cwd.clone(), github_account: l.github_account, review, in_process, ..McpRun::default() };
    let made = Spec {
        program: l.exe.to_owned(),
        args: vec!["codex-run".into(), l.dir.text("codex.json")],
        env,
        mcp_servers: Some(board_servers(&l.mcp, &l.tools, &active, in_process, true).into()),
        mcp_run: Some(mcp_run(base, &active, task)),
        cwd: l.cwd,
        config_dir: l.config_dir,
        prompt: if takes_input { format!("{}\n", message_line(&l.prompt_id, &l.prompt)) } else { l.prompt },
        input: takes_input,
        codex: Some(serde_json::to_value(spec).map_err(|e| defect(e.to_string()))?),
        ..Spec::default()
    };
    Ok((made, has_board_tools))
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;
    use crate::agents::claude::launch::BoardMcp;
    use crate::contract::types::{ApprovalRule, RuleDecision};
    use crate::mcp::{PluginServer, Served};
    use crate::runs::dir::Dir;

    struct Asked {
        kind: Kind,
        mode: PermissionMode,
        served: Served,
    }
    fn asked() -> Asked {
        Asked { kind: Kind::Prompt, mode: PermissionMode::Default, served: Served { gh: true, ..Served::default() } }
    }
    fn made(task: &Task, a: Asked, extra: Extra) -> Res<(Spec, bool)> {
        let manifest = json!({"initializeResult": {"instructions": "The board."}, "toolsListResult": {"tools": [{"name": "get_task"}]}});
        let l = Launch {
            run: "r1",
            dir: Dir { run: "r1".into(), path: "/data/runs/r1".into() },
            kind: a.kind,
            cwd: "/w".into(),
            exe: "/bin/huntaway",
            home: "/home/me",
            config_dir: Some("~/.codex-work".into()),
            tmp: Some("/tmp/t".into()),
            model: None,
            effort: None,
            mode: a.mode,
            tools: RunTools::default(),
            served: a.served,
            github_account: None,
            prompt: "Do it.".into(),
            prompt_id: "p1".into(),
            system_prompt: "You are.".into(),
            mcp: BoardMcp { url: "http://127.0.0.1:1/api/mcp/r1/".into(), secret: "s".into(), manifest },
        };
        let extra = Extra { program: "codex".into(), git_dir: Some("/w/.git".into()), cache_dirs: vec!["/c".into()], ..extra };
        launch(task, l, extra)
    }
    fn names(spec: &Spec) -> Vec<String> {
        spec.mcp_servers.as_ref().unwrap().as_object().unwrap().keys().cloned().collect()
    }
    fn session(id: Option<&str>) -> Task {
        Task { id: "t1".into(), session_id: id.map(str::to_owned), ..Task::default() }
    }

    #[test]
    fn a_new_conversation_has_the_boards_tools_as_its_own() {
        let (spec, own) = made(&session(None), asked(), Extra::default()).unwrap();
        assert_eq!((spec.program.as_str(), spec.args.join(" ")), ("/bin/huntaway", "codex-run /data/runs/r1/codex.json".into()));
        assert_eq!(spec.prompt, "{\"type\":\"user\",\"uuid\":\"p1\",\"message\":{\"role\":\"user\",\"content\":\"Do it.\"}}\n");
        assert!(spec.env.contains(&("CODEX_HOME".into(), Some("/home/me/.codex-work".into()))));
        assert!(spec.env.contains(&("HUNTAWAY_CODEX_BIN".into(), Some("codex".into()))));
        let codex = spec.codex.as_ref().unwrap();
        assert_eq!((&codex["approval_policy"], &codex["sandbox"]), (&json!("untrusted"), &json!("workspace-write")));
        assert_eq!(codex["writable_roots"], json!(["/w/.git", "/c", "/tmp/t"]));
        assert_eq!((own, &codex["board_tools"]["name"], codex.get("revert_before_turn")), (true, &json!("huntaway"), None));
        assert_eq!((names(&spec), spec.mcp_run.unwrap().in_process), (vec!["huntaway".into(), "gh".into()], false));
    }

    #[test]
    fn one_that_goes_on_has_them_as_it_was_started() {
        let auto = || Asked { mode: PermissionMode::Auto, ..asked() };
        let (kept, own) = made(&session(Some("s1")), auto(), Extra { session_board_tools: true, ..Extra::default() }).unwrap();
        let codex = kept.codex.as_ref().unwrap();
        assert_eq!((own, &codex["board_tools"], &codex["review_waits"], names(&kept)), (false, &Value::Null, &json!(false), vec!["gh".to_owned()]));
        assert!(kept.mcp_run.unwrap().in_process);
        let (old, _) = made(&session(Some("s1")), auto(), Extra::default()).unwrap();
        assert_eq!((names(&old), &old.codex.unwrap()["review_waits"]), (vec!["huntaway".into(), "gh".into()], &json!(true)));
        let (compact, own) = made(&session(Some("s1")), Asked { kind: Kind::Compact, ..asked() }, Extra::default()).unwrap();
        assert_eq!((compact.input, own, &compact.codex.unwrap()["compact"]), (false, false, &json!(true)));
    }

    #[test]
    fn a_reviewer_reads_the_work_and_writes_elsewhere() {
        let task = Task { kind: TaskKind::Review, ..session(None) };
        let files = review_filesystem(vec!["/w/target".into()], vec!["/w".into()]);
        let codex = made(&task, asked(), Extra { review_filesystem: files, ..Extra::default() }).unwrap().0.codex.unwrap();
        assert_eq!((&codex["sandbox"], &codex["filesystem"]), (&json!("read-only"), &json!({"/w": "read", "/w/target": "write"})));
        assert!(codex["developer_instructions"].as_str().unwrap().ends_with("(e.g. `CARGO_TARGET_DIR`)."));
        assert!(codex["disabled_mcp_tools"]["gh"].as_array().unwrap().contains(&json!("pr_merge")));
    }

    #[test]
    fn rules_plugins_and_settings() {
        let with =
            |decision| Extra { rules: Some(Rules { rules: vec![ApprovalRule { tool: "Bash".into(), decision }], expiry_minutes: 30 }), ..Extra::default() };
        let all = || Asked { mode: PermissionMode::BypassPermissions, ..asked() };
        let codex = made(&session(None), all(), with(RuleDecision::Ask)).unwrap().0.codex.unwrap();
        assert_eq!((&codex["approval_policy"], &codex["approval_rules"]["rules"][0]["decision"]), (&json!("untrusted"), &json!("ask")));
        assert!(made(&session(None), all(), with(RuleDecision::Never)).unwrap_err().text().contains("Codex can't be stopped from using"));
        let plugin = |name: &str, pre_approved| PluginServer { name: name.into(), pre_approved, tools: vec![] };
        let served = || Served { settings: true, plugins: vec![plugin("notes", true), plugin("asks", false)], ..Served::default() };
        let (spec, _) = made(&session(None), Asked { served: served(), ..asked() }, Extra::default()).unwrap();
        assert_eq!((names(&spec).join(" "), &spec.codex.unwrap()["approved_mcp_servers"]), ("huntaway notes asks".into(), &json!(["notes"])));
        let assistant = Task { task_type: Some(TaskType::Assistant), ..session(None) };
        let (spec, _) = made(&assistant, Asked { served: served(), ..asked() }, Extra::default()).unwrap();
        assert!(names(&spec).contains(&"settings".to_owned()) && spec.mcp_run.unwrap().settings);
    }

    #[test]
    fn an_effort_a_model_does_not_have_is_its_own() {
        let model = crate::contract::types::AgentModel {
            id: "m".into(),
            is_default: true,
            efforts: vec!["low".into(), "high".into()],
            default_effort: Some("low".into()),
            ..Default::default()
        };
        let of = |asked: &str, model: Option<&str>, all: &[_]| effort(Some(asked.into()), model, all).unwrap();
        assert_eq!((of("high", None, std::slice::from_ref(&model)), of("max", Some("m"), &[model])), ("high".into(), "low".into()));
        assert_eq!((of("max", Some("x"), &[]), effort(None, None, &[])), ("max".into(), None));
    }
}
