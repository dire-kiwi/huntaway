//! The MCP servers of a Codex run as Codex has them, with what the user's approval rules say of their tools.

use serde_json::{Map, Value, json};

use super::spec::Policy;
use crate::agents::access::*;
use crate::agents::rules::{Rules, decide};
use crate::contract::types::{ApprovalRule, RuleDecision};

/// How long Codex waits for a tool of the board's servers, in seconds.
fn timeout(server: &str) -> Option<u64> {
    match server {
        BOARD_SERVER => Some(3600 + 300),
        GH_SERVER => Some(600),
        DESKTOP_SERVER => Some(300),
        SPACES_SERVER => Some(3600),
        BROWSER_SERVER | "images" => Some(900),
        _ => None,
    }
}
fn each(tools: &[&str], mode: &str) -> Value {
    tools.iter().map(|t| ((*t).to_owned(), json!({"approval_mode": mode}))).collect::<Map<_, _>>().into()
}

/// A server as Codex's config has it; none for one of a kind that Codex doesn't know.
pub fn config(name: &str, server: &Value, approved: bool, disabled: &[String], review_waits: bool) -> Option<Value> {
    let mut out = json!({});
    match server["type"].as_str().unwrap_or("stdio") {
        "stdio" => {
            out["command"] = server.get("command")?.clone();
            for k in ["args", "env"].into_iter().filter(|k| !server[*k].is_null()) {
                out[k] = server[k].clone();
            }
        }
        "http" | "streamable-http" => {
            out["url"] = server.get("url")?.clone();
            if server["headers"].as_object().is_some_and(|h| !h.is_empty()) {
                out["http_headers"] = server["headers"].clone();
            }
        }
        _ => return None,
    }
    if let Some(secs) = timeout(name) {
        out["tool_timeout_sec"] = json!(secs);
    }
    if name == crate::agents::rules::GOOGLE_SERVER {
        out["startup_timeout_sec"] = json!(120);
    }
    if approved || name == BOARD_SERVER {
        out["default_tools_approval_mode"] = json!("approve");
    }
    match name {
        BOARD_SERVER if review_waits => out["tools"] = each(&["wait"], "prompt"),
        DESKTOP_SERVER => out["tools"] = each(&DESKTOP_READS, "approve"),
        SPACES_SERVER => out["tools"] = each(&[&SPACES_READS[..], &SPACES_ASKS_ITSELF].concat(), "approve"),
        _ => {}
    }
    if !disabled.is_empty() {
        out["disabled_tools"] = json!(disabled);
    }
    Some(out)
}

fn may_match(pattern: &str, prefix: &str) -> bool {
    let own = format!("{prefix}__");
    match pattern.split_once('*') {
        None => pattern == prefix || pattern.starts_with(&own),
        Some((start, _)) => own.starts_with(start) || start.starts_with(&own),
    }
}
/// Whether rules say no to something, or to ask, so that nothing is allowed for not being named.
fn strict(rules: &[&ApprovalRule]) -> bool {
    rules.iter().any(|r| r.decision != RuleDecision::Allow)
}

/// A server with the user's rules about its tools; none when it may not be used at all.
pub fn with_rules(rules: &Rules, server: &str, config: Value) -> Option<Value> {
    if server == BOARD_SERVER || server == LEGACY_BOARD_SERVER {
        return Some(config);
    }
    let prefix = tool_prefix(server).to_lowercase();
    let lower = |r: &ApprovalRule| r.tool.to_lowercase();
    let mine: Vec<&ApprovalRule> = rules.rules.iter().filter(|r| may_match(&lower(r), &prefix)).collect();
    if mine.iter().any(|r| r.decision == RuleDecision::Never && lower(r) == prefix) {
        return None;
    }
    if mine.is_empty() {
        return Some(config);
    }
    let named = |d: RuleDecision| {
        let of = mine.iter().filter(move |r| r.decision == d && !r.tool.contains('*'));
        of.filter_map(|r| lower(r).strip_prefix(&format!("{prefix}__")).map(str::to_owned)).collect::<Vec<_>>()
    };
    let decided = |tool: &str| decide(&rules.rules, &format!("{prefix}__{}", tool.to_lowercase())).map(|r| r.decision);
    let mut out = config;
    let mut tools = out["tools"].as_object().cloned().unwrap_or_default();
    if strict(&mine) {
        out["default_tools_approval_mode"] = json!("prompt");
        tools.retain(|t, v| v["approval_mode"] != "approve" || matches!(decided(t), None | Some(RuleDecision::Allow)));
    }
    for (d, mode) in [(RuleDecision::Allow, "approve"), (RuleDecision::Ask, "prompt")] {
        for tool in named(d).into_iter().filter(|t| decided(t) == Some(d)) {
            tools.insert(tool, json!({"approval_mode": mode}));
        }
    }
    out["tools"] = tools.into();
    let never = named(RuleDecision::Never);
    if !never.is_empty() {
        let mut all = out["disabled_tools"].as_array().cloned().unwrap_or_default();
        all.extend(never.into_iter().map(Value::from));
        out["disabled_tools"] = all.into();
    }
    Some(out)
}

/// A mode's policy where the user's rules want them asked: the user then answers, not Codex's own reviewer.
pub fn policy(rules: Option<&Rules>, mode: Policy) -> Result<Policy, String> {
    let Some(rules) = rules else { return Ok(mode) };
    let own = |d: RuleDecision| rules.rules.iter().find(move |r| r.decision == d && !r.tool.trim().to_lowercase().starts_with("mcp__"));
    if let Some(never) = own(RuleDecision::Never) {
        return Err(format!(
            "The assistant's approval rule \"{}: never\" is for the agent's own tools, which Codex can't be stopped from using: \
             it runs commands it takes as safe without asking. Change the rule to ask, or give the assistant a Claude config.",
            never.tool
        ));
    }
    let asks = strict(&rules.rules.iter().collect::<Vec<_>>());
    if own(RuleDecision::Ask).is_some() {
        let sandbox = if mode.sandbox == "danger-full-access" { "workspace-write" } else { mode.sandbox };
        return Ok(Policy { approval: "untrusted", reviewer: "user", sandbox });
    }
    Ok(Policy { reviewer: if asks && mode.reviewer == "auto_review" { "user" } else { mode.reviewer }, ..mode })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contract::types::PermissionMode;
    use RuleDecision::{Allow, Ask, Never};

    fn rules(list: &[(&str, RuleDecision)]) -> Rules {
        Rules { rules: list.iter().map(|(tool, decision)| ApprovalRule { tool: (*tool).into(), decision: *decision }).collect(), expiry_minutes: 30 }
    }
    fn desktop() -> Value {
        config("desktop", &json!({"type": "http", "url": "u"}), false, &[], false).unwrap()
    }

    #[test]
    fn servers_are_codexs() {
        let http = json!({"type": "http", "url": "u", "headers": {"A": "b"}, "timeout": 1});
        assert_eq!(
            config("huntaway", &http, false, &[], true).unwrap(),
            json!({"url": "u", "http_headers": {"A": "b"}, "tool_timeout_sec": 3900, "default_tools_approval_mode": "approve", "tools": {"wait": {"approval_mode": "prompt"}}})
        );
        assert_eq!(
            config("mine", &json!({"command": "c", "args": ["a"]}), true, &["x".into()], false).unwrap(),
            json!({"command": "c", "args": ["a"], "default_tools_approval_mode": "approve", "disabled_tools": ["x"]})
        );
        assert_eq!(config("mine", &json!({"type": "sse", "url": "u"}), true, &[], false), None);
        assert_eq!(config("mine", &json!({"type": "stdio"}), true, &[], false), None);
    }

    #[test]
    fn rules_hold_for_a_servers_tools() {
        let r =
            rules(&[("mcp__g__get*", Allow), ("mcp__g__read_mail", Allow), ("mcp__g__send_mail", Ask), ("mcp__g__delete_mail", Never), ("mcp__off", Never)]);
        let g = with_rules(&r, "g", json!({"default_tools_approval_mode": "approve", "disabled_tools": ["x"]})).unwrap();
        assert_eq!((&g["default_tools_approval_mode"], &g["disabled_tools"]), (&json!("prompt"), &json!(["x", "delete_mail"])));
        assert_eq!(g["tools"], json!({"read_mail": {"approval_mode": "approve"}, "send_mail": {"approval_mode": "prompt"}}));
        assert_eq!(with_rules(&r, "off", json!({})), None);
        assert_eq!(with_rules(&r, "other", json!({"command": "o"})), Some(json!({"command": "o"})));
        assert_eq!(with_rules(&rules(&[("*", Never)]), "huntaway", json!({})), Some(json!({})));
        assert_eq!(with_rules(&rules(&[("*delete*", Never)]), "other", json!({})).unwrap()["default_tools_approval_mode"], "prompt");
        let allowed = with_rules(&rules(&[("mcp__g__get_mail", Allow)]), "g", json!({})).unwrap();
        assert_eq!(allowed, json!({"tools": {"get_mail": {"approval_mode": "approve"}}}));
        for pattern in ["mcp__desktop__*", "mcp__desktop", "mcp__*", "*"] {
            assert_eq!(with_rules(&rules(&[(pattern, Ask)]), "desktop", desktop()).unwrap()["tools"], json!({}), "{pattern}");
        }
        let some = with_rules(&rules(&[("mcp__desktop__screen", Never), ("mcp__desktop__zoom", Ask)]), "desktop", desktop()).unwrap();
        let tools = &some["tools"];
        assert_eq!((tools.get("screen"), &tools["zoom"]["approval_mode"], &tools["windows"]["approval_mode"]), (None, &json!("prompt"), &json!("approve")));
    }

    #[test]
    fn rules_about_codexs_own_tools_ask_the_user() {
        let of = |r: Option<Rules>, mode| policy(r.as_ref(), Policy::of(mode, false)).map(|p| (p.approval, p.reviewer, p.sandbox));
        assert_eq!(of(None, PermissionMode::Auto), Ok(("on-request", "auto_review", "workspace-write")));
        let mcp = || Some(rules(&[("mcp__g__send*", Ask)]));
        assert_eq!(of(mcp(), PermissionMode::Auto), Ok(("on-request", "user", "workspace-write")));
        assert_eq!(of(mcp(), PermissionMode::BypassPermissions), Ok(("never", "user", "danger-full-access")));
        let bash = || Some(rules(&[("Bash", Ask)]));
        assert_eq!(of(bash(), PermissionMode::BypassPermissions), Ok(("untrusted", "user", "workspace-write")));
        assert_eq!(of(bash(), PermissionMode::Plan), Ok(("untrusted", "user", "read-only")));
        assert!(of(Some(rules(&[("Bash", Never)])), PermissionMode::Default).unwrap_err().contains("\"Bash: never\""));
    }
}
