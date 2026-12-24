//! The user's approval rules for the assistant's tools (`packages/shared/src/approvalRules.ts`): which of them it may
//! use, which it asks about, and which it never may.

use serde_json::{Value, json};

use super::access::{BOARD_SERVER, BOARD_SERVERS, tool_of, tool_prefix};
use crate::contract::types::{ApprovalRule, ApprovalRulesViewDefaults, PermissionMode, RuleDecision};
use crate::error::{Res, invalid};
use crate::platform::text::quote;

pub type Rules = ApprovalRulesViewDefaults;

pub const EXPIRY_MINUTES: i64 = 30;
const MAX_EXPIRY_MINUTES: i64 = 7 * 24 * 60;
const MAX_RULES: usize = 200;
const MAX_PATTERN: usize = 200;
/// The assistant's server for the user's mail, calendar and files.
pub const GOOGLE_SERVER: &str = "google";
pub const CREATE_TASK_TOOLS: [&str; 1] = ["create_task"];
/// The board's tools that ask the user themselves.
pub const ASKS_ITSELF: [&str; 5] = ["delete_task", "create_project", "create_automation", "update_automation", "delete_automation"];
/// The tools no rule is about: a question, or a plan, is always for the user.
const FOR_THE_USER: [&str; 3] = ["AskUserQuestion", "request_user_input", "ExitPlanMode"];

pub const BLOCKED: &str = "Blocked by the user's approval rules";
pub const HOOK_FAILED: &str = "The user's approval rules couldn't be checked for this call (their hook failed), so it was refused. Don't try another way to do the same thing: tell the user the rules' hook isn't working.";
pub const CODE_MODE_ENV: &str = "CLAUDE_CODE_EXPERIMENTAL_CODE_MODE";

const ALLOWED: [&str; 7] = ["search*", "get*", "list*", "read*", "check*", "query*", "*draft*"];
const ASKED: [&str; 15] = [
    "*send*",
    "create*event*",
    "modify*event*",
    "update*event*",
    "delete*event*",
    "*share*",
    "*add*permission*",
    "*update*permission*",
    "*remove*permission*",
    "set*permission*",
    "*message*label*",
    "manage*",
    "update*file*",
    "create*filter*",
    "*transfer*",
];
const NEVER: [&str; 7] = ["*trash*", "*delete*mail*", "*mail*delete*", "*delete*message*", "*delete*file*", "*delete*drive*", "*drive*delete*"];

pub fn defaults() -> Rules {
    let of = |patterns: &[&str], decision| patterns.iter().map(|p| ApprovalRule { tool: tool_of(GOOGLE_SERVER, p), decision }).collect::<Vec<_>>();
    let rules = [of(&ALLOWED, RuleDecision::Allow), of(&ASKED, RuleDecision::Ask), of(&NEVER, RuleDecision::Never)].concat();
    Rules { rules, expiry_minutes: EXPIRY_MINUTES }
}

fn rank(d: RuleDecision) -> u8 {
    match d {
        RuleDecision::Allow => 0,
        RuleDecision::Ask => 1,
        RuleDecision::Never => 2,
    }
}

fn glob(p: &[char], t: &[char]) -> bool {
    let (mut pi, mut ti, mut star, mut mark) = (0, 0, None, 0);
    while ti < t.len() {
        if p.get(pi) == Some(&'*') {
            star = Some(pi);
            pi += 1;
            mark = ti;
        } else if p.get(pi) == Some(&t[ti]) {
            pi += 1;
            ti += 1;
        } else if let Some(star) = star {
            pi = star + 1;
            mark += 1;
            ti = mark;
        } else {
            return false;
        }
    }
    p[pi..].iter().all(|c| *c == '*')
}

/// Whether a rule is about a tool: by its name, its server's (`mcp__google`), or a pattern with `*`; in any case.
pub fn matches(pattern: &str, tool: &str) -> bool {
    let (p, t) = (pattern.trim().to_lowercase(), tool.to_lowercase());
    if p.is_empty() {
        return false;
    }
    if !p.contains('*') {
        let server = p.strip_prefix("mcp__").is_some_and(|rest| !rest.contains("__"));
        return t == p || (server && t.starts_with(&format!("{p}__")));
    }
    glob(&p.chars().collect::<Vec<_>>(), &t.chars().collect::<Vec<_>>())
}

pub fn is_board_tool(tool: &str) -> bool {
    let t = tool.to_lowercase();
    BOARD_SERVERS.iter().map(|n| tool_prefix(n)).any(|n| t == n || t.starts_with(&format!("{n}__")))
}

/// The strictest rule about a tool.
pub fn decide<'a>(rules: &'a [ApprovalRule], tool: &str) -> Option<&'a ApprovalRule> {
    if FOR_THE_USER.contains(&tool) {
        return None;
    }
    let mut best: Option<&ApprovalRule> = None;
    for r in rules.iter().filter(|r| matches(&r.tool, tool)) {
        if best.is_none_or(|b| rank(r.decision) > rank(b.decision)) {
            best = Some(r);
        }
    }
    best
}
/// The strictest rule about one of the board's own tools, under any of its server's names.
pub fn decide_board<'a>(rules: &'a [ApprovalRule], tool: &str) -> Option<&'a ApprovalRule> {
    let found = BOARD_SERVERS.iter().filter_map(|n| decide(rules, &format!("mcp__{n}__{tool}")));
    found.reduce(|best, r| if rank(r.decision) >= rank(best.decision) { r } else { best })
}
/// While planning, nothing is allowed by a rule.
pub fn for_mode(rules: &[ApprovalRule], mode: PermissionMode) -> Vec<ApprovalRule> {
    rules.iter().filter(|r| mode != PermissionMode::Plan || r.decision != RuleDecision::Allow).cloned().collect()
}

/// Rules as they are saved.
pub fn check(rules: &[ApprovalRule], expiry_minutes: i64) -> Res<Rules> {
    let trimmed = rules.iter().map(|r| ApprovalRule { tool: r.tool.trim().to_owned(), decision: r.decision });
    let rules: Vec<ApprovalRule> = trimmed.filter(|r| !r.tool.is_empty()).collect();
    let lower = |r: &ApprovalRule| r.tool.to_lowercase();
    if let Some((_, twice)) = rules.iter().enumerate().find(|(i, r)| rules[..*i].iter().any(|x| lower(x) == lower(r))) {
        return Err(invalid("rules", format!("\"{}\" has more than one rule: keep one for each tool or pattern", twice.tool)));
    }
    if rules.len() > MAX_RULES {
        return Err(invalid("rules", format!("at most {MAX_RULES} rules")));
    }
    if let Some(bad) = rules.iter().find(|r| r.tool.len() > MAX_PATTERN || r.tool.contains(|c: char| c.is_whitespace() || c.is_control())) {
        return Err(invalid("rules", format!("\"{}\" isn't a tool name or pattern: no spaces, and at most {MAX_PATTERN} characters", bad.tool)));
    }
    if !(0..=MAX_EXPIRY_MINUTES).contains(&expiry_minutes) {
        return Err(invalid("expiry_minutes", format!("expiry_minutes is from 0 to {MAX_EXPIRY_MINUTES} (a week)")));
    }
    Ok(Rules { rules, expiry_minutes })
}

fn cut(s: &str, n: usize) -> String {
    let one = s.split_whitespace().collect::<Vec<_>>().join(" ");
    match one.char_indices().nth(n) {
        Some((at, _)) => format!("{}…", &one[..at]),
        None => one,
    }
}
/// What a call was given, in a line.
pub fn summarize(input: &Value) -> String {
    let said = |v: &Value| v.as_str().map_or_else(|| v.to_string(), str::to_owned);
    match input {
        Value::Null => String::new(),
        Value::Object(o) if o.contains_key("message") && o.get("arguments").is_some_and(Value::is_object) => summarize(&o["arguments"]),
        Value::Object(o) => {
            let parts: Vec<String> = o.iter().filter(|(_, v)| !v.is_null()).map(|(k, v)| format!("{k}: {}", cut(&said(v), 80))).collect();
            cut(&parts.join(", "), 300)
        }
        other => cut(&other.to_string(), 300),
    }
}

/// The calls that a line's results say were blocked by a rule.
pub fn blocked_calls(line: &Value) -> Vec<String> {
    let text = |content: &Value| match content {
        Value::String(s) => s.clone(),
        Value::Array(parts) => parts.iter().filter_map(|p| p["text"].as_str()).collect::<Vec<_>>().join("\n"),
        _ => String::new(),
    };
    let results = line["message"]["content"].as_array().into_iter().flatten();
    let blocked = results.filter(|b| b["type"] == "tool_result" && b["is_error"] == true && text(&b["content"]).contains(BLOCKED));
    blocked.filter_map(|b| b["tool_use_id"].as_str().map(str::to_owned)).collect()
}

pub fn blocked_reason(pattern: &str) -> String {
    format!(
        "{BLOCKED} (never: {pattern}). Don't retry it or try another way to do the same thing: carry on without it, and tell the user what you couldn't do."
    )
}

/// The rules that a CLI's hook checks: the board's own tools are checked here.
fn hooked(rules: &[ApprovalRule]) -> Vec<ApprovalRule> {
    rules.iter().filter(|r| !is_board_tool(&r.tool)).cloned().collect()
}

/// Claude Code's hook that applies the rules before a tool is used. A strict one that fails refuses the call.
pub fn claude_hook(exe: &str, rules: &[ApprovalRule]) -> Option<Value> {
    let own = hooked(rules);
    if own.is_empty() {
        return None;
    }
    let mut command = format!("{} approval-hook {}", quote(exe), quote(&json!(own).to_string()));
    if own.iter().any(|r| r.decision != RuleDecision::Allow) {
        command += &format!(" || {{ [ $? -eq 2 ] || echo {} >&2; exit 2; }}", quote(HOOK_FAILED));
    }
    Some(json!({"matcher": claude_matcher(&own), "hooks": [{"type": "command", "command": command, "timeout": 30}]}))
}
pub fn gh_hook(exe: &str) -> Value {
    json!({"matcher": "Bash", "hooks": [{"type": "command", "command": format!("{} gh-hook", quote(exe)), "timeout": 10}]})
}

fn any_case(s: &str) -> String {
    let one = |c: char| match c {
        // The letters that another one lowers to.
        'k' => "[kK\\u212A]".to_owned(),
        'i' => "[iI\\u0130]".to_owned(),
        'a'..='z' => format!("[{c}{}]", c.to_ascii_uppercase()),
        c if "\\^$.*+?()[]{}|/".contains(c) => format!("\\{c}"),
        c => c.to_string(),
    };
    s.chars().map(one).collect()
}
/// A pattern, for JavaScript, of the servers the rules are about, so that the hook isn't run for every tool.
fn claude_matcher(rules: &[ApprovalRule]) -> String {
    let mut alts: Vec<String> = vec![];
    for r in rules {
        let p = r.tool.trim().to_lowercase();
        let Some(rest) = p.strip_prefix("mcp__") else { return "*".into() };
        let (star, sep) = (rest.find('*'), rest.find("__"));
        let in_server = star.filter(|star| sep.is_none_or(|sep| *star < sep));
        let prefix = format!("mcp__{}", &rest[..in_server.or(sep).unwrap_or(rest.len())]);
        if !prefix.is_ascii() {
            return "*".into();
        }
        let alt = any_case(&prefix) + if in_server.is_some() { "[\\s\\S]*" } else { "(?:__[\\s\\S]*)?" };
        if !alts.contains(&alt) {
            alts.push(alt);
        }
    }
    format!("^(?:{})$", alts.join("|"))
}

/// The tools Claude Code isn't given at all.
pub fn claude_disallowed(rules: &[ApprovalRule]) -> Vec<String> {
    hooked(rules).into_iter().filter(|r| r.decision == RuleDecision::Never && !r.tool.contains('*')).map(|r| r.tool).collect()
}
pub fn needs_prompts(rules: &[ApprovalRule]) -> bool {
    hooked(rules).iter().any(|r| r.decision == RuleDecision::Ask)
}

/// Claude Code's `--settings` for a run.
pub fn hook_settings(hooks: &[Value], output_style: Option<&str>, code_mode: bool) -> Value {
    let mut out = json!({});
    if !hooks.is_empty() {
        out["hooks"] = json!({"PreToolUse": hooks});
    }
    if let Some(style) = output_style {
        out["outputStyle"] = json!(style);
    }
    if code_mode {
        out["env"] = json!({CODE_MODE_ENV: "1"});
    }
    out
}

/// What the hook answers about a call; nothing when no rule is about it.
pub fn hook_decision(rules: &[ApprovalRule], call: &Value) -> Option<Value> {
    let tool = call["tool_name"].as_str().filter(|t| !is_board_tool(t))?;
    let r = decide(rules, tool)?;
    let (decision, why) = match r.decision {
        RuleDecision::Allow => ("allow", format!("Allowed by the user's approval rules ({})", r.tool)),
        RuleDecision::Ask => ("ask", format!("The user's approval rules ask them first ({})", r.tool)),
        RuleDecision::Never => ("deny", blocked_reason(&r.tool)),
    };
    Some(json!({"hookSpecificOutput": {"hookEventName": "PreToolUse", "permissionDecision": decision, "permissionDecisionReason": why}}))
}

/// What a rule about one of the board's tools is logged as being about.
pub fn board_tool(tool: &str) -> String {
    tool_of(BOARD_SERVER, tool)
}

#[cfg(test)]
mod tests {
    use super::*;
    use RuleDecision::{Allow, Ask, Never};

    fn rules(list: &[(&str, RuleDecision)]) -> Vec<ApprovalRule> {
        list.iter().map(|(tool, decision)| ApprovalRule { tool: (*tool).into(), decision: *decision }).collect()
    }
    fn of(tool: &str) -> Option<RuleDecision> {
        decide(&defaults().rules, tool).map(|r| r.decision)
    }

    #[test]
    fn the_strictest_rule_holds() {
        assert_eq!(of("mcp__google__search_gmail_messages"), Some(Allow));
        assert_eq!(of("mcp__google__send_gmail_message"), Some(Ask));
        assert_eq!(of("mcp__google__get_trash"), Some(Never));
        assert_eq!(of("mcp__google__draft_and_send"), Some(Ask));
        assert_eq!((of("Bash"), of("mcp__other__send")), (None, None));
        assert!(decide(&rules(&[("*", Never)]), "AskUserQuestion").is_none() && decide(&rules(&[("*", Never)]), "ExitPlanMode").is_none());
        let board = rules(&[("mcp__huntaway__delete_task", Ask), ("mcp__issue_agent", Allow)]);
        assert_eq!(decide_board(&board, "delete_task").map(|r| r.decision), Some(Ask));
        assert_eq!(for_mode(&board, PermissionMode::Plan).len(), 1);
    }

    #[test]
    fn patterns_match_as_the_apps_say() {
        for (p, t) in [("MCP__Google", "mcp__google__x"), ("Bash", "bash"), ("mcp__g*__se*d", "mcp__google__send"), ("*", "x"), (" a* ", "abc")] {
            assert!(matches(p, t), "{p} {t}");
        }
        for (p, t) in [("", "x"), ("mcp__goo", "mcp__google__x"), ("Bash", "Bash2"), ("mcp__g__a", "mcp__g__a__b"), ("a*c", "ab")] {
            assert!(!matches(p, t), "{p} {t}");
        }
    }

    #[test]
    fn rules_are_checked_before_they_are_saved() {
        let why = |list: &[(&str, RuleDecision)], minutes| check(&rules(list), minutes).unwrap_err().text();
        assert!(why(&[("a", Allow), (" A ", Ask)], 5).contains("more than one rule"));
        assert!(why(&[("a b", Allow)], 5).contains("no spaces"));
        assert!(why(&[], -1).contains("a week"));
        assert_eq!(check(&rules(&[(" a ", Allow), ("  ", Ask)]), 0).unwrap().rules, rules(&[("a", Allow)]));
    }

    #[test]
    fn a_call_is_said_in_a_line() {
        assert_eq!(summarize(&json!({"b": [1, 2], "a": "x\n  y", "c": null})), "b: [1,2], a: x y");
        assert_eq!(summarize(&json!({"message": "Send?", "arguments": {"to": "me"}})), "to: me");
        assert_eq!(summarize(&json!({"a": "é".repeat(90)})), format!("a: {}…", "é".repeat(80)));
    }

    #[test]
    fn the_hook_is_run_for_what_the_rules_are_about() {
        assert_eq!(claude_matcher(&rules(&[("mcp__ab__x*", Ask), ("mcp__ab", Ask)])), "^(?:[mM][cC][pP]__[aA][bB](?:__[\\s\\S]*)?)$");
        assert_eq!(claude_matcher(&rules(&[("mcp__k*", Ask)])), "^(?:[mM][cC][pP]__[kK\\u212A][\\s\\S]*)$");
        assert_eq!(claude_matcher(&rules(&[("mcp__a", Ask), ("Bash", Ask)])), "*");
        assert!(claude_hook("/x", &rules(&[("mcp__huntaway__wait", Ask)])).is_none());
        let command = |d| claude_hook("/x y", &rules(&[("mcp__a", d)])).unwrap()["hooks"][0]["command"].as_str().unwrap().to_owned();
        assert_eq!(
            command(Allow),
            r#"'/x y' approval-hook '[{"decision":"allow","tool":"mcp__a"}]'"#.replace(r#""decision":"allow","tool":"mcp__a""#, &order())
        );
        assert!(command(Never).ends_with("exit 2; }"));
    }
    /// The fields in the order they are written.
    fn order() -> String {
        json!(ApprovalRule { tool: "mcp__a".into(), decision: Allow }).to_string().trim_matches(['{', '}']).to_owned()
    }

    #[test]
    fn a_blocked_call_is_known_by_its_result() {
        let line = |text: &str| json!({"message": {"content": [{"type": "tool_result", "is_error": true, "tool_use_id": "t", "content": [{"type": "text", "text": text}]}]}});
        assert_eq!(blocked_calls(&line(&blocked_reason("x"))), ["t"]);
        assert!(blocked_calls(&line("No such file")).is_empty());
    }
}
