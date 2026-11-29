//! Approval rules (docs/plan/inventory/02-agent-support.md 2.6, 03-mcp.md 2.13): what a rule is, which rule decides a
//! tool, and what `huntaway approval-hook` answers for a call. From huntaway's agent/approval_rules/{rules,hook}.ts.
//! The hook runs this for every tool call a rule may match, and the board's UI decides by it as the server does.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The board's MCP server's name, now and before (a rule may use any). The server's `huntaway`; `issue_agent` and
/// `issue-agent` came before it.
pub const BOARD_SERVER_NAMES: &[&str] = &["huntaway", "issue_agent", "issue-agent"];

/// Claude Code's question tool and Codex's: only ever the user's (Permissions' `isQuestion`).
pub const QUESTION_TOOLS: &[&str] = &["AskUserQuestion", "request_user_input"];

/// The tool a plan is put to the user with: only ever the user's.
pub const EXIT_PLAN_TOOL: &str = "ExitPlanMode";

/// What a rule does with the calls it matches, weakest first: when several match, the strongest wins.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Decision {
    Allow,
    Ask,
    Never,
}

impl Decision {
    /// As JSON has it.
    pub fn as_str(self) -> &'static str {
        match self {
            Decision::Allow => "allow",
            Decision::Ask => "ask",
            Decision::Never => "never",
        }
    }

    /// A decision as JSON has it, else none.
    pub fn parse(s: &str) -> Option<Decision> {
        DECISIONS.into_iter().find(|d| d.as_str() == s)
    }
}

pub const DECISIONS: [Decision; 3] = [Decision::Allow, Decision::Ask, Decision::Never];

/// How strong a decision is: allow, then ask, then never.
pub fn rank(d: Decision) -> usize {
    d as usize
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rule {
    /// A tool's name (`mcp__google__send_gmail_message`, `Bash`), an MCP server's prefix for all its tools
    /// (`mcp__google`), or a pattern where `*` stands for anything (`mcp__google__*delete*`), matched without regard to
    /// case.
    pub tool: String,
    pub decision: Decision,
}

/// A profile's rules, and how long its routine runs' prompts wait.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rules {
    pub rules: Vec<Rule>,
    /// Minutes until a prompt raised by a routine run is denied; 0 never.
    pub expiry_minutes: u64,
}

/// A field of a JSON object, if `v` is one and has it.
pub fn field<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
    v.as_object()?.get(key)
}

/// A rule as JSON has it (`{tool, decision}`, other keys ignored), else none.
pub fn parse_rule(v: &Value) -> Option<Rule> {
    let tool = field(v, "tool")?.as_str()?;
    let decision = Decision::parse(field(v, "decision")?.as_str()?)?;
    Some(Rule {
        tool: tool.to_owned(),
        decision,
    })
}

/// A list of rules as JSON has it, else none (one bad rule spoils the list).
pub fn parse_rule_list(v: &Value) -> Option<Vec<Rule>> {
    v.as_array()?.iter().map(parse_rule).collect()
}

/// `*` matches any run of characters, everything else itself.
fn glob(p: &[char], t: &[char]) -> bool {
    let (mut pi, mut ti) = (0, 0);
    let mut star: Option<usize> = None;
    let mut mark = 0;
    while ti < t.len() {
        if pi < p.len() && p[pi] == '*' {
            star = Some(pi);
            mark = ti;
            pi += 1;
        } else if pi < p.len() && p[pi] == t[ti] {
            pi += 1;
            ti += 1;
        } else if let Some(s) = star {
            pi = s + 1;
            mark += 1;
            ti = mark;
        } else {
            return false;
        }
    }
    p[pi..].iter().all(|&c| c == '*')
}

/// Whether `pattern` matches tool `tool` (see `Rule::tool`).
pub fn matches(pattern: &str, tool: &str) -> bool {
    let p = crate::js::trim(pattern).to_lowercase();
    let t = tool.to_lowercase();
    if p.is_empty() {
        return false;
    }
    if !p.contains('*') {
        return t == p
            || (p.starts_with("mcp__")
                && !p[5..].contains("__")
                && t.starts_with(&p)
                && t[p.len()..].starts_with("__"));
    }
    let p: Vec<char> = p.chars().collect();
    let t: Vec<char> = t.chars().collect();
    glob(&p, &t)
}

/// Whether `tool` is one of the board's own, which the board decides as it runs them, not the hook.
pub fn is_board_tool(tool: &str) -> bool {
    let t = tool.to_lowercase();
    BOARD_SERVER_NAMES.iter().any(|n| {
        t.strip_prefix("mcp__")
            .and_then(|r| r.strip_prefix(n))
            .is_some_and(|r| r.is_empty() || r.starts_with("__"))
    })
}

/// Whether rules hold for `tool` at all: questions and plans only ever go to the user.
fn ruled(tool: &str) -> bool {
    !QUESTION_TOOLS.contains(&tool) && tool != EXIT_PLAN_TOOL
}

/// The rule that decides `tool`: the strongest of those that match it (never, then ask, then allow), the first of
/// equals.
pub fn decide<'a>(rules: &'a Rules, tool: &str) -> Option<&'a Rule> {
    if !ruled(tool) {
        return None;
    }
    let mut best: Option<&Rule> = None;
    for r in &rules.rules {
        if matches(&r.tool, tool) && best.is_none_or(|b| rank(r.decision) > rank(b.decision)) {
            best = Some(r);
        }
    }
    best
}

/// The rules for a run in `mode`: plan mode takes no allow rules, which would let a tool that changes things run while
/// the agent only plans.
pub fn for_mode(rules: &Rules, mode: &str) -> Rules {
    Rules {
        rules: rules
            .rules
            .iter()
            .filter(|r| mode != "plan" || r.decision != Decision::Allow)
            .cloned()
            .collect(),
        expiry_minutes: rules.expiry_minutes,
    }
}

/// Whether any of `rules` asks or refuses, so that a call they can't be checked for is refused.
pub fn strict<'a>(rules: impl IntoIterator<Item = &'a Rule>) -> bool {
    rules.into_iter().any(|r| r.decision != Decision::Allow)
}

// ---------- the hook ----------

/// What a blocked call's result starts with, by which the board finds it in the agent's output and logs it.
pub const BLOCKED: &str = "Blocked by the user's approval rules";

/// The reason a call that rule `pattern` sets to never is turned away with.
pub fn blocked_reason(pattern: &str) -> String {
    format!(
        "{BLOCKED} (never: {pattern}). Don't retry it or try another way to do the same thing: carry on without it, and tell the user what you couldn't do."
    )
}

/// Why a call is refused when the hook couldn't check the rules.
pub const HOOK_FAILED: &str = concat!(
    "The user's approval rules couldn't be checked for this call (their hook failed), so it was refused. ",
    "Don't try another way to do the same thing: tell the user the rules' hook isn't working."
);

/// What a PreToolUse hook's answer decides.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PermissionDecision {
    Allow,
    Ask,
    Deny,
}

/// What a PreToolUse hook prints to decide a call (as JSON, with serde).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HookAnswer {
    #[serde(rename = "hookSpecificOutput")]
    pub hook_specific_output: HookOutput,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HookOutput {
    /// Always `PreToolUse`.
    pub hook_event_name: String,
    pub permission_decision: PermissionDecision,
    pub permission_decision_reason: String,
}

/// The tool a hook's input (Claude Code's PreToolUse JSON) names, if it names one.
pub fn hook_tool(call: &Value) -> Option<&str> {
    field(call, "tool_name")?.as_str()
}

/// What the hook answers for a call (its input), if a rule decides it. The board's own tools are the board's to decide.
pub fn hook_decision(rules: &Rules, call: &Value) -> Option<HookAnswer> {
    let tool = hook_tool(call)?;
    if is_board_tool(tool) {
        return None;
    }
    let r = decide(rules, tool)?;
    let (permission_decision, permission_decision_reason) = match r.decision {
        Decision::Allow => (
            PermissionDecision::Allow,
            format!("Allowed by the user's approval rules ({})", r.tool),
        ),
        Decision::Ask => (
            PermissionDecision::Ask,
            format!("The user's approval rules ask them first ({})", r.tool),
        ),
        Decision::Never => (PermissionDecision::Deny, blocked_reason(&r.tool)),
    };
    Some(HookAnswer {
        hook_specific_output: HookOutput {
            hook_event_name: "PreToolUse".to_owned(),
            permission_decision,
            permission_decision_reason,
        },
    })
}

// huntaway's agent/approval_rules/tests.test.ts, the matcher's and the hook's decision's cases (packages/shared's
// approvalRules.test.ts).
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn rule(tool: &str, decision: Decision) -> Rule {
        Rule {
            tool: tool.to_owned(),
            decision,
        }
    }
    fn rules(list: &[(&str, Decision)]) -> Rules {
        Rules {
            rules: list.iter().map(|&(t, d)| rule(t, d)).collect(),
            expiry_minutes: 30,
        }
    }
    fn decided(r: &Rules, tool: &str) -> Option<Decision> {
        decide(r, tool).map(|r| r.decision)
    }
    fn call(tool: &str) -> Value {
        json!({ "hook_event_name": "PreToolUse", "tool_name": tool, "tool_input": { "to": "bob@example.com" } })
    }
    use Decision::{Allow, Ask, Never};

    #[test]
    fn the_boards_server_names_and_the_tools_no_rule_holds_for() {
        assert_eq!(
            BOARD_SERVER_NAMES,
            ["huntaway", "issue_agent", "issue-agent"]
        );
        let all = rules(&[("*", Never)]);
        for t in ["AskUserQuestion", "request_user_input", "ExitPlanMode"] {
            assert_eq!(decided(&all, t), None, "{t}");
        }
    }

    #[test]
    fn a_rule_names_a_tool_a_server_or_a_pattern() {
        let cases = [
            ("Bash", "Bash", true),
            ("Bash", "BashOutput", false),
            (
                "mcp__google__send_gmail_message",
                "mcp__google__send_gmail_message",
                true,
            ),
            // A server's prefix is all its tools, and only its.
            ("mcp__google", "mcp__google__send_gmail_message", true),
            ("mcp__google", "mcp__googlemaps__search", false),
            (
                "mcp__google__send",
                "mcp__google__send_gmail_message",
                false,
            ),
            // Patterns, without regard to case.
            ("mcp__google__*delete*", "mcp__google__delete_event", true),
            (
                "mcp__google__*Delete*",
                "mcp__google__gmail_deleteMessage",
                true,
            ),
            ("mcp__*__send*", "mcp__mail__send_now", true),
            ("mcp__google__*delete*", "mcp__other__delete_event", false),
            ("*", "anything", true),
            ("", "anything", false),
            ("a*b", "acbd", false),
            ("a*b*", "acbd", true),
        ];
        for (pattern, tool, want) in cases {
            assert_eq!(matches(pattern, tool), want, "{pattern} {tool}");
        }
    }

    #[test]
    fn the_strongest_matching_rule_decides() {
        let r = rules(&[
            ("mcp__google", Allow),
            ("mcp__google__*send*", Ask),
            ("mcp__google__*delete*", Never),
        ]);
        assert_eq!(decided(&r, "mcp__google__search"), Some(Allow));
        assert_eq!(decided(&r, "mcp__google__send_mail"), Some(Ask));
        assert_eq!(decided(&r, "mcp__google__send_then_delete"), Some(Never));
        assert_eq!(decided(&r, "Bash"), None);
        // Questions and plans are the user's whatever the rules.
        let all = rules(&[("*", Never)]);
        assert_eq!(decided(&all, "AskUserQuestion"), None);
        assert_eq!(decided(&all, "ExitPlanMode"), None);
        assert_eq!(decided(&all, "request_user_input"), None);
    }

    #[test]
    fn plan_mode_takes_no_allow_rules() {
        let r = rules(&[
            ("mcp__g__get*", Allow),
            ("mcp__g__send*", Ask),
            ("mcp__g__del*", Never),
        ]);
        assert_eq!(decided(&for_mode(&r, "plan"), "mcp__g__get_mail"), None);
        assert_eq!(
            decided(&for_mode(&r, "plan"), "mcp__g__send_mail"),
            Some(Ask)
        );
        assert_eq!(
            decided(&for_mode(&r, "default"), "mcp__g__get_mail"),
            Some(Allow)
        );
    }

    #[test]
    fn rules_are_read_from_json_as_given_or_not_at_all() {
        assert_eq!(
            parse_rule_list(&json!([{ "tool": "Bash", "decision": "never", "extra": 1 }])),
            Some(vec![rule("Bash", Never)])
        );
        for bad in [
            json!({ "rules": [] }),
            json!([{ "tool": "x" }]),
            json!([{ "tool": "x", "decision": "maybe" }]),
            json!([{ "tool": 1, "decision": "ask" }]),
            json!("Bash"),
            json!(null),
        ] {
            assert_eq!(parse_rule_list(&bad), None, "{bad}");
        }
    }

    #[test]
    fn the_hook_allows_asks_or_blocks_by_the_rules() {
        let r = rules(&[
            ("mcp__g__get*", Allow),
            ("mcp__g__send*", Ask),
            ("mcp__g__del*", Never),
            ("mcp__huntaway__create_task", Ask),
        ]);
        let out = |tool: &str| {
            hook_decision(&r, &call(tool)).map(|a| a.hook_specific_output.permission_decision)
        };
        assert_eq!(out("mcp__g__get_mail"), Some(PermissionDecision::Allow));
        assert_eq!(out("mcp__g__send_mail"), Some(PermissionDecision::Ask));
        assert_eq!(out("mcp__g__delete_mail"), Some(PermissionDecision::Deny));
        // Nothing to say about the rest, nor about the board's tools, which the board decides itself.
        assert_eq!(out("mcp__g__other"), None);
        assert_eq!(out("mcp__huntaway__create_task"), None);
        let deny = hook_decision(&r, &call("mcp__g__delete_mail")).expect("a decision");
        let reason = &deny.hook_specific_output.permission_decision_reason;
        assert!(
            reason.starts_with(&format!("{BLOCKED} (never: mcp__g__del*)")),
            "{reason}"
        );
        assert_eq!(deny.hook_specific_output.hook_event_name, "PreToolUse");
        // Not in the TypeScript's tests: the JSON the hook prints, in its field order.
        assert_eq!(
            serde_json::to_string(&hook_decision(&r, &call("mcp__g__get_mail"))).unwrap(),
            r#"{"hookSpecificOutput":{"hookEventName":"PreToolUse","permissionDecision":"allow","permissionDecisionReason":"Allowed by the user's approval rules (mcp__g__get*)"}}"#
        );
    }
}
