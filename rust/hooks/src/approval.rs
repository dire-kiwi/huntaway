//! `approval-hook '<rules json>'` (apps/server/src/hooks/approval.ts; docs/plan/06-server.md, Hook commands): Claude
//! Code's PreToolUse hook that holds a profile's approval rules in its assistant's Claude runs. The rules are matched
//! by `huntaway_shared::approval_rules` (the web client decides by the same `decide`).

use std::io::Write;

use huntaway_protocol::json_text;
use huntaway_shared::approval_rules::{
    HOOK_FAILED, HookAnswer, Rules, hook_decision, hook_tool, parse_rule_list, strict,
};
use serde_json::Value;

/// Decides the call `input` gives (Claude Code's PreToolUse JSON) by `rules` (the JSON list the command line gives).
///
/// It fails closed: with rules that ask or refuse (or ones it can't read), a call it can't decide (its input
/// unreadable, or the hook failing in any way) is refused with exit code 2. With only allow rules, the call goes on to
/// the run's own permissions, as it would without them. Returns the exit code, having written what it answers (to
/// `out`) or why it refused (to `err`).
pub fn hook(
    rules: Option<&str>,
    input: impl FnOnce() -> std::io::Result<String>,
    out: &mut impl Write,
    err: &mut impl Write,
) -> i32 {
    let parsed = json_text::from_str::<Value>(rules.unwrap_or(""))
        .ok()
        .and_then(|v| parse_rule_list(&v));
    let decided: Result<Option<HookAnswer>, ()> = (|| {
        let parsed = parsed.as_ref().ok_or(())?;
        let text = input().map_err(|_| ())?;
        let call: Value = json_text::from_str(&text).map_err(|_| ())?;
        hook_tool(&call).ok_or(())?;
        Ok(hook_decision(
            &Rules {
                rules: parsed.clone(),
                expiry_minutes: 0,
            },
            &call,
        ))
    })();
    let answer = match decided {
        Ok(a) => a,
        // Failed: refused, unless only allow rules hold (which then just don't allow).
        Err(()) => {
            if parsed.as_ref().is_none_or(strict) {
                let _ = writeln!(err, "{HOOK_FAILED}");
                return 2;
            }
            None
        }
    };
    if let Some(a) = answer {
        match serde_json::to_string(&a) {
            Ok(text) => {
                let _ = writeln!(out, "{text}");
            }
            Err(_) => {
                let _ = writeln!(err, "{HOOK_FAILED}");
                return 2;
            }
        }
    }
    0
}

// apps/server/src/hooks/approval-hook.test.ts, as the hook decides (the binaries' cases are tests/hooks.rs).
#[cfg(test)]
mod tests {
    use super::*;

    const STRICT: &str = r#"[{"tool": "mcp__google__*send*", "decision": "ask"}, {"tool": "mcp__google__*delete*", "decision": "never"}]"#;

    fn call(tool: &str) -> String {
        format!(r#"{{"hook_event_name":"PreToolUse","tool_name":"{tool}","tool_input":{{}}}}"#)
    }

    fn hooked(rules: Option<&str>, input: &str) -> (i32, String, String) {
        let (mut out, mut err) = (vec![], vec![]);
        let given = input.to_owned();
        let code = hook(rules, move || Ok(given), &mut out, &mut err);
        (
            code,
            String::from_utf8(out).unwrap(),
            String::from_utf8(err).unwrap(),
        )
    }

    fn decision(out: &str) -> Option<String> {
        let v: Value = serde_json::from_str(out).ok()?;
        v["hookSpecificOutput"]["permissionDecision"]
            .as_str()
            .map(str::to_owned)
    }

    #[test]
    fn decides_by_the_rules() {
        for (tool, want) in [
            ("mcp__google__send_mail", Some("ask")),
            ("mcp__google__delete_mail", Some("deny")),
            ("mcp__google__get_mail", None),
        ] {
            let (code, out, err) = hooked(Some(STRICT), &call(tool));
            assert_eq!(code, 0, "{tool}: {err}");
            assert_eq!(decision(&out).as_deref(), want, "{tool}");
        }
        let (_, out, _) = hooked(Some(STRICT), &call("mcp__google__send_mail"));
        assert_eq!(
            out,
            "{\"hookSpecificOutput\":{\"hookEventName\":\"PreToolUse\",\"permissionDecision\":\"ask\",\"permissionDecisionReason\":\"The user's approval rules ask them first (mcp__google__*send*)\"}}\n"
        );
    }

    /// Text cut inside an emoji, as `JSON.stringify` writes it, is a call to decide, not one to refuse.
    #[test]
    fn decides_a_call_with_half_an_emoji_in_it() {
        let input = |tool: &str| {
            format!(
                r#"{{"hook_event_name":"PreToolUse","tool_name":"{tool}","tool_input":{{"q":"cut \ud83d"}}}}"#
            )
        };
        let (code, out, _) = hooked(Some(STRICT), &input("mcp__google__get_mail"));
        assert_eq!((code, out.as_str()), (0, ""));
        let (code, out, _) = hooked(Some(STRICT), &input("mcp__google__delete_mail"));
        assert_eq!((code, decision(&out).as_deref()), (0, Some("deny")));
    }

    #[test]
    fn refuses_what_it_cant_check_while_rules_ask_or_refuse() {
        let get = call("mcp__google__get_mail");
        for (rules, input) in [
            (Some(STRICT), "not json"),
            (Some(STRICT), "{}"),
            (Some("not rules"), get.as_str()),
            (Some(STRICT), ""),
            (None, get.as_str()),
            (Some(r#"[{"tool": "x"}]"#), get.as_str()),
            (Some(r#"{"rules": []}"#), get.as_str()),
        ] {
            let (code, out, err) = hooked(rules, input);
            assert_eq!(code, 2, "{rules:?} {input}");
            assert_eq!(err.trim(), HOOK_FAILED);
            assert_eq!(out, "");
        }
        // With only allow rules, the call is left to the run's own permissions.
        let (code, out, _) = hooked(
            Some(r#"[{"tool": "mcp__google__get*", "decision": "allow"}]"#),
            "not json",
        );
        assert_eq!((code, decision(&out)), (0, None));
    }
}
