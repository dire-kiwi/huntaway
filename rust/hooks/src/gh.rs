//! `gh-hook` (apps/server/src/hooks/gh.ts; docs/plan/inventory/03-mcp.md 2.13): Claude Code's PreToolUse hook for Bash
//! in runs that have the board's `gh` MCP server. It turns away commands that run gh, saying to use the server's tools
//! instead: gh in Bash may not reach GitHub from the sandbox, and would act as gh's active account rather than the
//! run's.

use std::io::Write;

use huntaway_protocol::json_text;
use huntaway_shared::approval_rules::{HookAnswer, HookOutput, PermissionDecision, field};
use huntaway_shared::shell::runs_program;
use serde_json::Value;

/// The board's gh MCP server's name, which its tools go by (`mcp__gh__pr_view`).
pub const GH_SERVER: &str = "gh";

/// Why the hook refused a call it couldn't read.
pub const UNREADABLE: &str = "The board's gh hook couldn't read this tool call, so it was refused.";

/// What the hook says when it fails (gh-hook.ts's `FAILED`).
pub const FAILED: &str = "The board's gh hook failed, so this call was refused. Don't run gh in Bash: use the gh MCP server's tools.";

/// Why a tool call (a hook's input) is turned away, if it is.
pub fn hook_denial(call: &Value) -> Option<String> {
    let command = field(call, "tool_input")
        .and_then(|i| field(i, "command"))?
        .as_str()?;
    if field(call, "tool_name").and_then(Value::as_str) != Some("Bash") {
        return None;
    }
    if !runs_program(command, "gh") {
        return None;
    }
    Some(format!(
        "Don't run the GitHub CLI (gh) in Bash here: use the `{GH_SERVER}` MCP server's tools instead (mcp__{GH_SERVER}__pr_view, \
         pr_create, pr_checks, pr_merge, issue_view, api and the others; mcp__{GH_SERVER}__gh runs any other gh command, with \
         gh's arguments). They run gh outside the sandbox as the GitHub account this project uses. Run the rest of the \
         command on its own."
    ))
}

/// Decides the call `input` gives (Claude Code's PreToolUse JSON): a denial printed for a command that runs gh, nothing
/// for any other. Input that isn't JSON is refused with exit code 2, as a PreToolUse hook blocks a call. Returns the
/// exit code.
pub fn bash_hook(
    input: impl FnOnce() -> std::io::Result<String>,
    out: &mut impl Write,
    err: &mut impl Write,
) -> i32 {
    let Some(call) = input()
        .ok()
        .and_then(|text| json_text::from_str::<Value>(&text).ok())
    else {
        let _ = writeln!(err, "{UNREADABLE}");
        return 2;
    };
    if let Some(reason) = hook_denial(&call) {
        let answer = HookAnswer {
            hook_specific_output: HookOutput {
                hook_event_name: "PreToolUse".to_owned(),
                permission_decision: PermissionDecision::Deny,
                permission_decision_reason: reason,
            },
        };
        match serde_json::to_string(&answer) {
            Ok(text) => {
                let _ = writeln!(out, "{text}");
            }
            Err(_) => {
                let _ = writeln!(err, "{FAILED}");
                return 2;
            }
        }
    }
    0
}

// apps/server/src/hooks/gh-hook.test.ts's cases, as the hook decides.
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn bash(command: &str) -> Value {
        json!({ "tool_name": "Bash", "tool_input": { "command": command } })
    }

    #[test]
    fn turns_away_gh_in_bash() {
        for c in [
            "gh pr view 3",
            "cd /x && gh pr create --fill",
            "GH_TOKEN=x /usr/bin/gh api user",
            "echo $(gh pr list)",
            "timeout 60 gh run watch",
            "bash -c 'gh pr checks'",
            "env -u; gh api user",
            "$'g\\x68' api user",
            "builtin command gh api user",
            "eval 'gh api user'",
            // One the reader can't make sense of (a substitution that never ends) is turned away too.
            "echo $(gh pr view",
        ] {
            assert!(
                hook_denial(&bash(c)).is_some_and(|d| d.contains("mcp__gh__pr_view")),
                "{c}"
            );
        }
        for c in [
            "git push -u origin x",
            "grep -r gh src",
            "echo gh",
            "ls ~/.config/gh",
            "cargo test gh_mcp",
        ] {
            assert_eq!(hook_denial(&bash(c)), None, "{c}");
        }
        assert_eq!(hook_denial(&json!({})), None);
        // Not Bash, or no command.
        assert_eq!(
            hook_denial(&json!({ "tool_name": "Read", "tool_input": { "command": "gh pr list" } })),
            None
        );
        assert_eq!(hook_denial(&json!({ "tool_name": "Bash" })), None);
    }

    #[test]
    fn reads_a_command_with_half_an_emoji_in_it() {
        for (command, denied) in [
            (r"echo cut \ud83d", false),
            (r"gh pr view cut \ud83d", true),
        ] {
            let call = format!(r#"{{"tool_name":"Bash","tool_input":{{"command":"{command}"}}}}"#);
            let (mut out, mut err) = (vec![], vec![]);
            assert_eq!(
                bash_hook(move || Ok(call), &mut out, &mut err),
                0,
                "{command}"
            );
            assert_eq!(!out.is_empty(), denied, "{command}");
        }
    }

    #[test]
    fn refuses_what_it_cant_read() {
        let (mut out, mut err) = (vec![], vec![]);
        assert_eq!(bash_hook(|| Ok("not json".into()), &mut out, &mut err), 2);
        assert_eq!(String::from_utf8(err).unwrap(), format!("{UNREADABLE}\n"));
        let (mut out, mut err) = (vec![], vec![]);
        let call = bash("gh pr list").to_string();
        assert_eq!(bash_hook(move || Ok(call), &mut out, &mut err), 0);
        let v: Value = serde_json::from_slice(&out).unwrap();
        assert_eq!(v["hookSpecificOutput"]["permissionDecision"], "deny");
    }
}
