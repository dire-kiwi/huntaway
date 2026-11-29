//! The approval rules' Claude half (apps/server/src/agents/rules.ts): the rules a profile starts with, and what a
//! Claude run is launched with to hold them (the PreToolUse hooks, `--disallowedTools`, the prompt tool). Matching a
//! rule is `huntaway-shared`'s.

use huntaway_shared::approval_rules::{Decision, HOOK_FAILED, Rule, Rules, is_board_tool, strict};
use serde::Serialize;
use serde_json::{Map, Value, json};

/// How long a prompt from a routine run waits for an answer by default, in minutes.
pub const DEFAULT_EXPIRY_MINUTES: u64 = 30;

/// The MCP server name the Google defaults are written for.
pub const GOOGLE_SERVER: &str = "google";

fn rule(tool: String, decision: Decision) -> Rule {
    Rule { tool, decision }
}

/// The rules a profile starts with: for the Google server, reading, searching and drafting are allowed; sending,
/// changing and sharing ask; deleting and trashing is never.
pub fn default_rules() -> Vec<Rule> {
    let g = |p: &str| format!("mcp__{GOOGLE_SERVER}__{p}");
    let allow = [
        "search*", "get*", "list*", "read*", "check*", "query*", "*draft*",
    ];
    let ask = [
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
    let never = [
        "*trash*",
        "*delete*mail*",
        "*mail*delete*",
        "*delete*message*",
        "*delete*file*",
        "*delete*drive*",
        "*drive*delete*",
    ];
    allow
        .iter()
        .map(|p| rule(g(p), Decision::Allow))
        .chain(ask.iter().map(|p| rule(g(p), Decision::Ask)))
        .chain(never.iter().map(|p| rule(g(p), Decision::Never)))
        .collect()
}

/// The defaults, with the default expiry.
pub fn default_rule_set() -> Rules {
    Rules {
        rules: default_rules(),
        expiry_minutes: DEFAULT_EXPIRY_MINUTES,
    }
}

/// A PreToolUse hook entry of Claude Code's `--settings`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ClaudeHook {
    pub matcher: String,
    pub hooks: Vec<HookCommand>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct HookCommand {
    pub r#type: &'static str,
    pub command: String,
    pub timeout: u64,
}

/// `s` quoted for the shell.
pub fn quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// The hook's rules: all but the board's tools' (the board decides those as it runs them).
fn hook_rules(rules: &Rules) -> Vec<Rule> {
    rules
        .rules
        .iter()
        .filter(|r| !is_board_tool(&r.tool))
        .cloned()
        .collect()
}

/// The PreToolUse hook entry for a Claude run with `rules` (already for its mode), if it has any for the hook:
/// `'<exe>' approval-hook '<rules json>'`.
pub fn claude_hook(exe: &str, rules: &Rules) -> Option<ClaudeHook> {
    let own = hook_rules(rules);
    if own.is_empty() {
        return None;
    }
    let text = serde_json::to_string(&own).unwrap_or_default();
    let mut command = format!("{} approval-hook {}", quote(exe), quote(&text));
    if strict(&own) {
        command.push_str(&format!(
            " || {{ [ $? -eq 2 ] || echo {} >&2; exit 2; }}",
            quote(HOOK_FAILED)
        ));
    }
    Some(ClaudeHook {
        matcher: claude_matcher(&own),
        hooks: vec![HookCommand {
            r#type: "command",
            command,
            timeout: 30,
        }],
    })
}

/// Lowercase ASCII `s` as a regular expression matching every name that lowercases to it.
fn any_case(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        match c {
            'k' => out.push_str("[kK\\u212A]"),
            'i' => out.push_str("[iI\\u0130]"),
            'a'..='z' => {
                out.push('[');
                out.push(c);
                out.push(c.to_ascii_uppercase());
                out.push(']');
            }
            '\\' | '^' | '$' | '.' | '*' | '+' | '?' | '(' | ')' | '[' | ']' | '{' | '}' | '|'
            | '/' => {
                out.push('\\');
                out.push(c);
            }
            _ => out.push(c),
        }
    }
    out
}

/// The hook's matcher for `rules`: the MCP servers they name, else every tool, for a rule that isn't for an MCP
/// server's. Case-insensitive by hand and anchored at both ends.
pub fn claude_matcher(rules: &[Rule]) -> String {
    let mut alts: Vec<String> = vec![];
    for r in rules {
        let p = r.tool.trim().to_lowercase();
        let Some(rest) = p.strip_prefix("mcp__") else {
            return "*".into();
        };
        let star = rest.find('*');
        let sep = rest.find("__");
        let in_server = matches!((star, sep), (Some(st), Some(se)) if st < se)
            || (star.is_some() && sep.is_none());
        let prefix = if in_server {
            p[..5 + star.unwrap_or(0)].to_owned()
        } else {
            format!("mcp__{}", sep.map_or(rest, |s| &rest[..s]))
        };
        if !prefix.is_ascii() {
            return "*".into();
        }
        let alt = any_case(&prefix)
            + if in_server {
                "[\\s\\S]*"
            } else {
                "(?:__[\\s\\S]*)?"
            };
        if !alts.contains(&alt) {
            alts.push(alt);
        }
    }
    format!("^(?:{})$", alts.join("|"))
}

/// `--disallowedTools` for a Claude run with `rules`: the tools and servers a rule names exactly that are never.
pub fn claude_disallowed(rules: &Rules) -> Vec<String> {
    hook_rules(rules)
        .into_iter()
        .filter(|r| r.decision == Decision::Never && !r.tool.contains('*'))
        .map(|r| r.tool)
        .collect()
}

/// Whether a Claude run with `rules` needs the board's permission prompt tool even in Bypass: a hook's ask goes to it.
pub fn needs_prompt_tool(rules: &Rules) -> bool {
    hook_rules(rules)
        .iter()
        .any(|r| r.decision == Decision::Ask)
}

/// The PreToolUse hook entry for a Claude run with the board's gh server: `'<exe>' gh-hook` on Bash.
pub fn gh_hook(exe: &str) -> ClaudeHook {
    ClaudeHook {
        matcher: "Bash".into(),
        hooks: vec![HookCommand {
            r#type: "command",
            command: format!("{} gh-hook", quote(exe)),
            timeout: 10,
        }],
    }
}

/// The environment variable that asks Claude Code for its Code Mode (HE-107).
pub const CODE_MODE_ENV: &str = "CLAUDE_CODE_EXPERIMENTAL_CODE_MODE";

/// `--settings` with a Claude run's PreToolUse hooks, in the order given, its output style (HE-102), and Code Mode
/// asked for (HE-107).
pub fn hook_settings(hooks: &[ClaudeHook], output_style: Option<&str>, code_mode: bool) -> String {
    let mut o = Map::new();
    if !hooks.is_empty() {
        o.insert("hooks".into(), json!({ "PreToolUse": hooks }));
    }
    if let Some(s) = output_style {
        o.insert("outputStyle".into(), Value::String(s.into()));
    }
    if code_mode {
        o.insert("env".into(), json!({ CODE_MODE_ENV: "1" }));
    }
    Value::Object(o).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_gh_hook_runs_this_binary() {
        assert_eq!(
            hook_settings(&[gh_hook("/opt/it's here/huntaway")], None, false),
            r#"{"hooks":{"PreToolUse":[{"matcher":"Bash","hooks":[{"type":"command","command":"'/opt/it'\\''s here/huntaway' gh-hook","timeout":10}]}]}}"#
        );
    }

    #[test]
    fn matchers() {
        let r = |t: &str| rule(t.into(), Decision::Ask);
        assert_eq!(claude_matcher(&[r("Bash")]), "*");
        assert_eq!(
            claude_matcher(&[r("mcp__gh__*"), r("mcp__g*")]),
            "^(?:[mM][cC][pP]__[gG][hH](?:__[\\s\\S]*)?|[mM][cC][pP]__[gG][\\s\\S]*)$"
        );
    }
}
