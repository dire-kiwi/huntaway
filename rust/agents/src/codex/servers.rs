//! A Codex run's MCP servers and approval rules (apps/server/src/agents/codex/servers.ts; inventory 03, 2.13): the
//! servers of the run's `mcp.json` as Codex's config takes them, changed to hold the user's rules, and what the rules
//! do to the run's approval policy. Codex has no hook to hold a rule with, so its servers' configs ask (or turn a tool
//! off), and a never rule on Codex's own tools refuses the run.

use huntaway_shared::approval_rules::{Decision, Rule, Rules, decide, strict};
use huntaway_shared::images::IMAGES_SERVER;
use serde_json::{Map, Value, json};

use super::items::tool_prefix;
use super::spec::CodexPolicy;
use crate::claude::access::{
    BOARD_SERVER, BROWSER_SERVER, DESKTOP_READS, DESKTOP_SERVER, GH_SERVER, LEGACY_BOARD_SERVER,
    SPACES_ASKS_ITSELF, SPACES_READS, SPACES_SERVER,
};
use crate::json::js_trim;

/// How long a board call may take: `wait` blocks for as long as it's asked to (an hour), and more besides.
pub const BOARD_TOOL_TIMEOUT_SEC: u64 = 3600 + 300;

/// The Google Workspace server the assistant is given: `uvx` fetches it the first time, slower than Codex's 10 s start.
fn is_google(name: &str) -> bool {
    name == "google"
}

fn approve_all<'a>(tools: impl IntoIterator<Item = &'a &'a str>) -> Value {
    let mut o = Map::new();
    for t in tools {
        o.insert((*t).to_owned(), json!({ "approval_mode": "approve" }));
    }
    Value::Object(o)
}

/// A Claude-style `mcpServers` entry as Codex's `mcp_servers` config, or None for one Codex can't run.
pub fn mcp_server_config(
    name: &str,
    c: &Value,
    approved: bool,
    disabled: &[String],
    review_waits: bool,
) -> Option<Map<String, Value>> {
    let c = c.as_object()?;
    let mut out = Map::new();
    let kind = c.get("type").and_then(Value::as_str).unwrap_or("stdio");
    match kind {
        "stdio" => {
            out.insert("command".into(), c.get("command")?.clone());
            for k in ["args", "env"] {
                if let Some(v) = c.get(k).filter(|v| !v.is_null()) {
                    out.insert(k.into(), v.clone());
                }
            }
        }
        "http" | "streamable-http" => {
            out.insert("url".into(), c.get("url")?.clone());
            if let Some(h) = c.get("headers").and_then(Value::as_object)
                && !h.is_empty()
            {
                out.insert("http_headers".into(), Value::Object(h.clone()));
            }
        }
        _ => return None,
    }
    if name == BOARD_SERVER {
        // send_to_task and friends can take a while (setting up a worktree), and wait blocks for as long as it's asked.
        out.insert("tool_timeout_sec".into(), BOARD_TOOL_TIMEOUT_SEC.into());
    } else if name == GH_SERVER {
        out.insert("tool_timeout_sec".into(), 600.into());
    } else if is_google(name) {
        out.insert("startup_timeout_sec".into(), 120.into());
    }
    if approved || name == BOARD_SERVER {
        out.insert("default_tools_approval_mode".into(), "approve".into());
    }
    // Every wait goes to the reviewer, which sees its arguments: a wait's command runs as the agent's own would.
    if name == BOARD_SERVER && review_waits {
        out.insert(
            "tools".into(),
            json!({ "wait": { "approval_mode": "prompt" } }),
        );
    }
    if name == DESKTOP_SERVER {
        // Its read-only tools need no approval; its actions ask.
        out.insert("tool_timeout_sec".into(), 300.into());
        out.insert("tools".into(), approve_all(DESKTOP_READS.iter()));
    }
    if name == SPACES_SERVER {
        // Its read-only tools need no approval, nor delete_space and space_sign_in, which ask the user themselves; the
        // rest ask. Making the first Space builds its image, which takes minutes.
        out.insert("tool_timeout_sec".into(), 3600.into());
        out.insert(
            "tools".into(),
            approve_all(SPACES_READS.iter().chain(SPACES_ASKS_ITSELF.iter())),
        );
    }
    if name == BROWSER_SERVER {
        // HE-62: its first call on a host downloads Chrome.
        out.insert("tool_timeout_sec".into(), 900.into());
    }
    if name == IMAGES_SERVER {
        // HE-148: an image takes up to five minutes, and may wait for others being made first.
        out.insert("tool_timeout_sec".into(), 900.into());
    }
    if !disabled.is_empty() {
        out.insert("disabled_tools".into(), json!(disabled));
    }
    Some(out)
}

/// Whether a pattern (lowercase) may match a tool of the server with tool prefix `prefix`.
fn may_match_server(pattern: &str, prefix: &str) -> bool {
    let literal = pattern.split('*').next().unwrap_or("");
    let own = format!("{prefix}__");
    if !pattern.contains('*') {
        return pattern == prefix || pattern.starts_with(&own);
    }
    own.starts_with(literal) || literal.starts_with(&own)
}

/// Server `server`'s config for a Codex run with `rules` (already for its mode), changed to hold them: every call asks
/// when a rule that may match one asks or refuses, exact allow and ask rules approve or prompt their tool, exact never
/// rules turn theirs off. None when a rule turns the whole server off. The board's own server is the board's to hold.
pub fn codex_server(
    rules: &Rules,
    server: &str,
    cfg: &Map<String, Value>,
) -> Option<Map<String, Value>> {
    if server == BOARD_SERVER || server == LEGACY_BOARD_SERVER {
        return Some(cfg.clone());
    }
    let prefix = tool_prefix(server).to_lowercase();
    let mine: Vec<&Rule> = rules
        .rules
        .iter()
        .filter(|r| may_match_server(&r.tool.to_lowercase(), &prefix))
        .collect();
    if mine
        .iter()
        .any(|r| r.decision == Decision::Never && r.tool.to_lowercase() == prefix)
    {
        return None;
    }
    if mine.is_empty() {
        return Some(cfg.clone());
    }
    let own = format!("{prefix}__");
    let exact = |d: Decision| -> Vec<String> {
        mine.iter()
            .filter(|r| r.decision == d && !r.tool.contains('*'))
            .map(|r| r.tool.to_lowercase())
            .filter(|t| t.starts_with(&own))
            .map(|t| t[prefix.len() + 2..].to_owned())
            .collect()
    };
    let mut out = cfg.clone();
    let mut tools: Map<String, Value> = out
        .get("tools")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    if strict(mine.iter().copied()) {
        // Every call asks, and the board answers by the rules.
        out.insert("default_tools_approval_mode".into(), "prompt".into());
        // A tool the server's config approves up front (the desktop's reads) asks too when a rule that asks or refuses
        // matches it, as the hook makes it on a Claude run; one no rule matches stays as it was.
        let names: Vec<String> = tools.keys().cloned().collect();
        for t in names {
            let r = decide(rules, &format!("{prefix}__{}", t.to_lowercase()));
            let approves = tools
                .get(&t)
                .and_then(|v| v.get("approval_mode"))
                .and_then(Value::as_str)
                == Some("approve");
            if approves && r.is_some_and(|r| r.decision != Decision::Allow) {
                tools.shift_remove(&t);
            }
        }
    }
    for (d, mode) in [(Decision::Allow, "approve"), (Decision::Ask, "prompt")] {
        for t in exact(d) {
            // Unless a stronger rule matches it too.
            if decide(rules, &format!("{prefix}__{t}")).map(|r| r.decision) == Some(d) {
                tools.insert(t, json!({ "approval_mode": mode }));
            }
        }
    }
    out.insert("tools".into(), Value::Object(tools));
    let never = exact(Decision::Never);
    if !never.is_empty() {
        let mut was: Vec<Value> = out
            .get("disabled_tools")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        was.extend(never.into_iter().map(Value::String));
        out.insert("disabled_tools".into(), Value::Array(was));
    }
    Some(out)
}

/// Whether a rule may match one of an agent's own tools rather than an MCP server's (Bash, and Codex's ApplyPatch).
fn for_own_tools(r: &Rule) -> bool {
    !js_trim(&r.tool).to_lowercase().starts_with("mcp__")
}

/// Whether the run has the user rather than Codex's reviewer answer its approvals.
pub fn needs_user_reviewer(rules: &Rules) -> bool {
    rules
        .rules
        .iter()
        .any(|r| matches!(r.decision, Decision::Ask | Decision::Never))
}

/// What a Codex run needs for the rules (already for its mode) on its own tools: `Ok(asks)` (true for an ask rule, so
/// Codex asks about every command and file change it doesn't take as safe), or why it can't run, for a never rule.
pub fn own_tools(rules: &Rules) -> Result<bool, String> {
    if let Some(r) = rules
        .rules
        .iter()
        .find(|x| x.decision == Decision::Never && for_own_tools(x))
    {
        return Err(format!(
            "The assistant's approval rule \"{}: never\" is for the agent's own tools, which Codex can't be stopped from using: it runs commands it takes as safe without asking. Change the rule to ask, or give the assistant a Claude config.",
            r.tool
        ));
    }
    Ok(rules
        .rules
        .iter()
        .any(|x| x.decision == Decision::Ask && for_own_tools(x)))
}

/// A Codex run's policy with `rules` (already for its mode), from what its mode gives ([`super::spec::policy`]); why
/// it can't run, for a never rule on its own tools.
pub fn codex_policy(rules: Option<&Rules>, mode: CodexPolicy) -> Result<CodexPolicy, String> {
    let Some(rules) = rules else { return Ok(mode) };
    let (mut policy, mut reviewer, mut sandbox) = mode;
    if needs_user_reviewer(rules) && reviewer == "auto_review" {
        reviewer = "user".into();
    }
    if own_tools(rules)? {
        policy = "untrusted".into();
        reviewer = "user".into();
        if sandbox == "danger-full-access" {
            sandbox = "workspace-write".into();
        }
    }
    Ok((policy, reviewer, sandbox))
}
