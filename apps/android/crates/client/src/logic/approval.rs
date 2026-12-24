//! Which of a profile's approval rules holds for a tool (packages/shared/src/approvalRules.ts).

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Decision {
    Allow,
    #[default]
    Ask,
    Never,
}

impl Decision {
    pub const ALL: [Self; 3] = [Self::Allow, Self::Ask, Self::Never];

    pub fn name(self) -> &'static str {
        match self {
            Self::Allow => "allow",
            Self::Ask => "ask",
            Self::Never => "never",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rule {
    pub tool: String,
    pub decision: Decision,
}

/// `ApprovalRulesView`: a profile's rules, and what a dialog says of them.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Rules {
    pub rules: Vec<Rule>,
    pub expiry_minutes: i64,
    pub is_default: bool,
    pub board_server: String,
    pub google_server: String,
    pub create_task_tools: Vec<String>,
}

/// Whether `text` is `pattern`, in which `*` stands for anything.
fn glob(pattern: &[u8], text: &[u8]) -> bool {
    let (mut p, mut t, mut star) = (0, 0, None);
    while t < text.len() {
        if pattern.get(p) == Some(&b'*') {
            star = Some((p, t));
            p += 1;
        } else if pattern.get(p) == Some(&text[t]) {
            (p, t) = (p + 1, t + 1);
        } else if let Some((at, mark)) = star {
            star = Some((at, mark + 1));
            (p, t) = (at + 1, mark + 1);
        } else {
            return false;
        }
    }
    pattern[p..].iter().all(|c| *c == b'*')
}

fn matches(pattern: &str, tool: &str) -> bool {
    let (p, t) = (pattern.trim().to_lowercase(), tool.to_lowercase());
    if p.is_empty() {
        return false;
    }
    if p.contains('*') {
        return glob(p.as_bytes(), t.as_bytes());
    }
    let server = p.strip_prefix("mcp__").is_some_and(|name| !name.contains("__"));
    t == p || (server && t.starts_with(&format!("{p}__")))
}

/// The rule that holds for `tool`: the strictest of those that match, the first of those that are as strict.
pub fn decide<'a>(rules: &'a [Rule], tool: &str) -> Option<&'a Rule> {
    if matches!(tool, "AskUserQuestion" | "request_user_input" | "ExitPlanMode") {
        return None;
    }
    let mut best: Option<&Rule> = None;
    for rule in rules.iter().filter(|r| matches(&r.tool, tool)) {
        if best.is_none_or(|b| rule.decision > b.decision) {
            best = Some(rule);
        }
    }
    best
}

/// The first tool or pattern that has more than one rule.
pub fn repeated(rules: &[Rule]) -> Option<&str> {
    let key = |r: &Rule| r.tool.trim().to_lowercase();
    let twice = |r: &&Rule| !key(r).is_empty() && rules.iter().filter(|o| key(o) == key(r)).count() > 1;
    rules.iter().find(twice).map(|r| r.tool.trim())
}

/// What becomes of a routine's prompt that nobody answers.
pub fn expiry_said(minutes: i64) -> String {
    let count = |n: i64, one: &str| super::badges::plural(usize::try_from(n).unwrap_or_default(), one);
    match minutes {
        m if m <= 0 => "Prompts from routines wait until they're answered.".into(),
        m if m % 60 == 0 => format!("Prompts from routines are denied after {} unanswered.", count(m / 60, "hour")),
        m => format!("Prompts from routines are denied after {} unanswered.", count(m, "minute")),
    }
}

/// A call that the rules asked about or turned away (`ApprovalAction`).
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Logged {
    pub id: String,
    pub task_id: String,
    pub tool_name: String,
    pub summary: String,
    pub rule: String,
    pub decision: String,
    /// `pending`, `allowed`, `denied`, `expired`, `skipped` or `blocked`.
    pub outcome: String,
    pub answered_by: Option<String>,
    pub created_at: String,
}

impl Logged {
    /// How it ended, and by whom.
    pub fn said(&self) -> String {
        let by = self.answered_by.as_deref();
        let who = |by| match by {
            "user" => "you, on the board",
            "push" => "you, from a notification",
            "telegram" => "you, on Telegram",
            "mode" => "Don't ask mode",
            "rule" => "a never rule",
            other => other,
        };
        match (self.outcome.as_str(), by) {
            ("pending", _) => "Waiting for your answer".into(),
            ("blocked", _) => "Blocked by a never rule".into(),
            ("skipped", _) => "Skipped: you sent a message instead of answering".into(),
            ("expired", Some("expiry")) => "Expired: nobody answered it in time".into(),
            ("expired", Some("ended")) => "Expired: its run ended first".into(),
            ("expired", _) => "Expired".into(),
            ("allowed", Some(by)) => format!("Allowed by {}", who(by)),
            ("denied", Some(by)) => format!("Denied by {}", who(by)),
            (other, _) => other.into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(tool: &str, decision: Decision) -> Rule {
        Rule { tool: tool.into(), decision }
    }

    #[test]
    fn the_strictest_rule_that_matches_holds() {
        let rules = [rule("mcp__google", Decision::Allow), rule("mcp__google__*delete*", Decision::Never), rule(" MCP__google__send ", Decision::Ask)];
        let of = |tool: &str| decide(&rules, tool).map(|r| r.decision);
        assert_eq!(
            [of("mcp__google__read"), of("mcp__google__send"), of("mcp__google__bulk_delete_all")],
            [Some(Decision::Allow), Some(Decision::Ask), Some(Decision::Never)]
        );
        assert_eq!([of("mcp__googles__read"), of("Bash"), of("AskUserQuestion")], [None; 3]);
        assert_eq!(decide(&[rule("*", Decision::Never)], "ExitPlanMode"), None);
        assert!(glob(b"a*b*c", b"axxbyybzc") && !glob(b"a*b*c", b"axxc") && glob(b"**", b"") && !glob(b"a", b""));
    }

    #[test]
    fn a_tool_has_one_rule() {
        assert_eq!(repeated(&[rule("Bash", Decision::Ask), rule("", Decision::Ask), rule("", Decision::Ask), rule("bash ", Decision::Never)]), Some("Bash"));
        assert_eq!(repeated(&[rule("Bash", Decision::Ask)]), None);
        assert_eq!(expiry_said(120), "Prompts from routines are denied after 2 hours unanswered.");
        assert_eq!(
            (expiry_said(90), expiry_said(0)),
            ("Prompts from routines are denied after 90 minutes unanswered.".into(), "Prompts from routines wait until they're answered.".into())
        );
    }
}
