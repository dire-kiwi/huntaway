//! What a Codex run is started with (apps/server/src/agents/codex/spec.ts; inventory 01, section 3 "Codex Spec"):
//! `codex.json` in the run's folder, which the adapter (`huntaway-rs codex-run`) reads, and which also marks the run as
//! Codex's. The launch decides it (`launch.rs`); the adapter turns it into `thread/start`'s parameters
//! ([`thread_params`]). Like the rest of a run's folder it is a stable format: read back leniently
//! ([`spec_from_json`]), as serde read it in the old server.

use huntaway_shared::approval_rules::{Rules, parse_rule_list};
use serde::Serialize;
use serde_json::{Map, Value, json};

use crate::rules::DEFAULT_EXPIRY_MINUTES;

/// What a run needs from the launch, saved as `codex.json` (its keys in this order, as the TypeScript writes them).
#[derive(Debug, Clone, PartialEq, Serialize, Default)]
pub struct CodexSpec {
    pub cwd: String,
    /// The Codex thread to resume (the task's session id).
    pub thread_id: Option<String>,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub approval_policy: String,
    pub approvals_reviewer: String,
    /// `read-only`, `workspace-write` or `danger-full-access`.
    pub sandbox: String,
    /// Codex's plan mode (collaboration mode `plan`).
    pub plan: bool,
    /// Compact the conversation instead of running a prompt.
    pub compact: bool,
    pub developer_instructions: String,
    /// Stdin is stream-json input (a user message, an interrupt, an answer to a request), not just the prompt.
    pub input: bool,
    /// Writable on top of the working directory (e.g. a worktree's git directory).
    pub writable_roots: Vec<String>,
    /// With a `read-only` sandbox, paths to `write` besides the temp directories and paths inside those to keep
    /// `read`, through a permission profile ([`REVIEW_PROFILE`]).
    pub filesystem: Map<String, Value>,
    /// Holds the project's skills, one directory each.
    pub skills_dir: Option<String>,
    /// MCP servers whose tools run without asking (the board's always does).
    pub approved_mcp_servers: Vec<String>,
    /// MCP tools the agent doesn't get, by server (a reviewer's gh tools that write).
    pub disabled_mcp_tools: Map<String, Value>,
    /// Codex's reviewer reviews the board's `wait` calls on its MCP server (auto mode), command included.
    pub review_waits: bool,
    /// The app-server's requests go to the run's output as they are, and their answers come back on its input.
    pub requests_on_output: bool,
    /// The board's tools as a `namespace` dynamic tool for a new thread; None to give none.
    pub board_tools: Option<Value>,
    /// Revert the thread to before this turn first (a rewind's `before_turn`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub revert_before_turn: Option<String>,
    /// The user's approval rules, which its MCP servers' configs hold.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub approval_rules: Option<Rules>,
    /// Config overrides for its app-server (`codex -c key=value app-server`): telemetry's.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub config_overrides: Option<Vec<String>>,
}

fn strings(v: Option<&Value>) -> Vec<String> {
    match v.and_then(Value::as_array) {
        Some(a) if a.iter().all(Value::is_string) => a
            .iter()
            .filter_map(|s| s.as_str().map(str::to_owned))
            .collect(),
        _ => vec![],
    }
}

fn opt_string(v: Option<&Value>) -> Option<String> {
    v.and_then(Value::as_str).map(str::to_owned)
}

/// Approval rules as serde read them (`expiry_minutes` defaulting), else None.
pub fn parse_rules(v: &Value) -> Option<Rules> {
    let o = v.as_object()?;
    let rules = parse_rule_list(o.get("rules").unwrap_or(&Value::Null))?;
    match o.get("expiry_minutes") {
        None => Some(Rules {
            rules,
            expiry_minutes: DEFAULT_EXPIRY_MINUTES,
        }),
        Some(e) => {
            let n = e.as_f64()?;
            (n.fract() == 0.0 && n >= 0.0).then_some(Rules {
                rules,
                expiry_minutes: n as u64,
            })
        }
    }
}

/// Whether a value is a `namespace` dynamic tool.
fn is_namespace(v: &Value) -> bool {
    v.get("type").and_then(Value::as_str) == Some("namespace")
        && v.get("name").is_some_and(Value::is_string)
        && v.get("tools").is_some_and(Value::is_array)
}

/// A `codex.json` read back (serde's defaults for missing fields), or None if it isn't one.
pub fn spec_from_json(v: &Value) -> Option<CodexSpec> {
    let o = v.as_object()?;
    let s = |k: &str| o.get(k).and_then(Value::as_str).map(str::to_owned);
    let (cwd, policy, reviewer, sandbox) = (
        s("cwd")?,
        s("approval_policy")?,
        s("approvals_reviewer")?,
        s("sandbox")?,
    );
    let mut filesystem = Map::new();
    if let Some(f) = o.get("filesystem").and_then(Value::as_object) {
        for (k, x) in f {
            if x.is_string() {
                filesystem.insert(k.clone(), x.clone());
            }
        }
    }
    let mut disabled = Map::new();
    if let Some(d) = o.get("disabled_mcp_tools").and_then(Value::as_object) {
        for (k, x) in d {
            disabled.insert(k.clone(), json!(strings(Some(x))));
        }
    }
    let tools = o.get("board_tools").filter(|t| is_namespace(t)).cloned();
    let overrides = strings(o.get("config_overrides"));
    let approval_rules = match o.get("approval_rules") {
        None | Some(Value::Null) => None,
        // Rules it can't read: the run doesn't start, rather than without them.
        Some(raw) => Some(parse_rules(raw)?),
    };
    Some(CodexSpec {
        cwd,
        thread_id: opt_string(o.get("thread_id")),
        model: opt_string(o.get("model")),
        effort: opt_string(o.get("effort")),
        approval_policy: policy,
        approvals_reviewer: reviewer,
        sandbox,
        plan: o.get("plan") == Some(&Value::Bool(true)),
        compact: o.get("compact") == Some(&Value::Bool(true)),
        developer_instructions: s("developer_instructions").unwrap_or_default(),
        input: o.get("input") == Some(&Value::Bool(true)),
        writable_roots: strings(o.get("writable_roots")),
        filesystem,
        skills_dir: opt_string(o.get("skills_dir")),
        approved_mcp_servers: strings(o.get("approved_mcp_servers")),
        disabled_mcp_tools: disabled,
        review_waits: o.get("review_waits") == Some(&Value::Bool(true)),
        requests_on_output: o.get("requests_on_output") == Some(&Value::Bool(true)),
        board_tools: tools,
        revert_before_turn: s("revert_before_turn"),
        approval_rules,
        config_overrides: (!overrides.is_empty()).then_some(overrides),
    })
}

impl CodexSpec {
    /// The tools disabled on server `name`.
    pub fn disabled_on(&self, name: &str) -> Vec<String> {
        strings(self.disabled_mcp_tools.get(name))
    }
}

/// Codex's approval policy, its approvals' reviewer and its sandbox.
pub type CodexPolicy = (String, String, String);

fn three(a: &str, b: &str, c: &str) -> CodexPolicy {
    (a.into(), b.into(), c.into())
}

/// How a permission mode runs under Codex. Reviewers get a read-only sandbox (they read and report) and run what fits
/// in it unasked; [`CodexSpec::filesystem`] lets them build and test in it.
pub fn policy(mode: &str, review: bool) -> CodexPolicy {
    if mode == "bypassPermissions" {
        return three("never", "user", "danger-full-access");
    }
    if review {
        return three("never", "user", "read-only");
    }
    match mode {
        "dontAsk" => three("never", "user", "workspace-write"),
        "acceptEdits" => three("on-request", "user", "workspace-write"),
        // Codex's own reviewer decides, like Claude's auto mode.
        "auto" => three("on-request", "auto_review", "workspace-write"),
        "plan" => three("untrusted", "user", "read-only"),
        _ => three("untrusted", "user", "workspace-write"),
    }
}

/// The permission profile of a read-only sandbox with [`CodexSpec::filesystem`].
pub const REVIEW_PROFILE: &str = "huntaway-review";

/// Whether the run's sandbox is the review profile's: read-only with paths to write.
pub fn uses_profile(spec: &CodexSpec) -> bool {
    spec.sandbox == "read-only" && !spec.filesystem.is_empty()
}

/// The `thread/start` (and `thread/resume`) parameters for a run, with `servers` as its MCP servers.
pub fn thread_params(
    spec: &CodexSpec,
    cwd: &str,
    servers: &Map<String, Value>,
) -> Map<String, Value> {
    let mut config = Map::new();
    config.insert("mcp_servers".into(), Value::Object(servers.clone()));
    // The plan tool, shown as a todo list.
    config.insert("tools.update_plan.enabled".into(), true.into());
    let profile = uses_profile(spec);
    if profile {
        // A profile replaces the sandbox settings, which mustn't be given alongside it.
        let mut fs = Map::new();
        fs.insert(":tmpdir".into(), "write".into());
        fs.insert(":slash_tmp".into(), "write".into());
        for (k, v) in &spec.filesystem {
            fs.insert(k.clone(), v.clone());
        }
        config.insert("default_permissions".into(), REVIEW_PROFILE.into());
        config.insert(
            "permissions".into(),
            json!({ REVIEW_PROFILE: { "extends": ":read-only", "filesystem": fs, "network": { "enabled": true } } }),
        );
    } else {
        // Agents need the network (git push, gh, package managers), as Claude's do.
        let sww = if spec.writable_roots.is_empty() {
            json!({ "network_access": true })
        } else {
            json!({ "network_access": true, "writable_roots": spec.writable_roots })
        };
        config.insert("sandbox_workspace_write".into(), sww);
    }
    let mut out = Map::new();
    out.insert("cwd".into(), cwd.into());
    out.insert("approvalPolicy".into(), spec.approval_policy.clone().into());
    out.insert(
        "approvalsReviewer".into(),
        spec.approvals_reviewer.clone().into(),
    );
    out.insert("config".into(), Value::Object(config));
    out.insert(
        "developerInstructions".into(),
        spec.developer_instructions.clone().into(),
    );
    if !profile {
        out.insert("sandbox".into(), spec.sandbox.clone().into());
    }
    if let Some(m) = &spec.model {
        out.insert("model".into(), m.clone().into());
    }
    out
}

/// Whether `model` names a Claude model, so a Codex thread shouldn't inherit it from its project, profile or host.
pub fn is_claude_model(model: &str) -> bool {
    let m = crate::json::js_trim(model).to_lowercase();
    ["fable", "opus", "sonnet", "haiku", "default", "opusplan"].contains(&m.as_str())
        || m.starts_with("claude")
}
