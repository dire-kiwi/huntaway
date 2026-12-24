//! What Claude Code and an agent's shell run to ask the board's rules: `approval-hook`, `gh-hook` and `gh-run`. They
//! start for one call each, so they open nothing of the server. A hook that fails refuses the call, with exit code 2.

use std::io::Read;
use std::process::Command;

use serde_json::{Value, json};

use crate::agents::rules::{HOOK_FAILED, hook_decision};
use crate::contract::types::{ApprovalRule, RuleDecision};
use crate::github::accounts::{ACCOUNT_ENV, Account, Env, GH_BIN_ENV, GH_CONFIG_ROOT_ENV, Help, help_command, no_repo_commands, refuse, set, without_tokens};
use crate::github::gh::account_config;
use crate::platform::config::process_env;
use crate::platform::json;
use crate::platform::shell::runs_program;

fn asked() -> Option<Value> {
    let mut text = String::new();
    std::io::stdin().read_to_string(&mut text).ok()?;
    json::from_str(&text).ok()
}

/// Holds the approval rules it is given in a profile's assistant's calls.
pub fn approval(rules: Option<&String>) -> u8 {
    let rules: Option<Vec<ApprovalRule>> = rules.and_then(|r| json::from_str(r).ok());
    let is_strict = rules.as_ref().is_none_or(|all| all.iter().any(|r| r.decision != RuleDecision::Allow));
    let call = asked().filter(|c| c["tool_name"].is_string());
    match rules.zip(call) {
        Some((rules, call)) => {
            if let Some(answer) = hook_decision(&rules, &call) {
                println!("{answer}");
            }
            0
        }
        // Rules that only allow just don't.
        None if !is_strict => 0,
        None => {
            eprintln!("{HOOK_FAILED}");
            2
        }
    }
}

fn gh_denial(call: &Value) -> Option<&'static str> {
    let command = call["tool_input"]["command"].as_str()?;
    (call["tool_name"] == "Bash" && runs_program(command, "gh")).then_some(
        "Don't run the GitHub CLI (gh) in Bash here: use the `gh` MCP server's tools instead (mcp__gh__pr_view, pr_create, pr_checks, pr_merge, issue_view, api and the others; mcp__gh__gh runs any other gh command, with gh's arguments). They run gh outside the sandbox as the GitHub account this project uses. Run the rest of the command on its own.",
    )
}
/// Turns away the shell commands that run `gh`, which has a server of the board's.
pub fn gh() -> u8 {
    let Some(call) = asked() else {
        eprintln!("The board's gh hook couldn't read this tool call, so it was refused.");
        return 2;
    };
    if let Some(why) = gh_denial(&call) {
        println!("{}", json!({"hookSpecificOutput": {"hookEventName": "PreToolUse", "permissionDecision": "deny", "permissionDecisionReason": why}}));
    }
    0
}

/// `gh` in a wait's command, as the account in its environment, whose token the shell never sees.
pub fn gh_run(args: &[String]) -> u8 {
    match run_gh(args) {
        Ok(code) => code,
        Err(why) => {
            eprintln!("{why}");
            1
        }
    }
}
fn with(command: &mut Command, env: Env) -> &mut Command {
    for (name, value) in env {
        match value {
            Some(value) => command.env(name, value),
            None => command.env_remove(name),
        };
    }
    command
}
fn run_gh(args: &[String]) -> Result<u8, String> {
    let env = |name: &str| process_env(name).filter(|v| !v.is_empty());
    let name = env(ACCOUNT_ENV).ok_or_else(|| format!("{ACCOUNT_ENV} isn't set"))?;
    let account = Account::parse(&name).ok_or_else(|| format!("the GitHub account {name} isn't one gh can use"))?;
    let gh = env(GH_BIN_ENV).unwrap_or_else(|| "gh".into());
    let repo = env("GH_REPO");
    if let Some(why) = refuse(args) {
        return Err(why);
    }
    let help = help_command(args).and_then(|argv| {
        let out = Command::new(&gh).args(argv).env("GH_NO_UPDATE_NOTIFIER", "1").env("NO_COLOR", "1").output().ok()?;
        Help::parse(&String::from_utf8_lossy(&out.stdout)).filter(|_| out.status.success())
    });
    if let Some(why) = account.check_targets(args, repo.as_deref(), help.as_ref()) {
        return Err(why);
    }
    let out = with(Command::new(&gh).args(account.token_args()), without_tokens()).output();
    let out = out.map_err(|e| format!("couldn't get a token for the GitHub account {}: couldn't run gh ({e})", account.name()))?;
    let token = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    if !out.status.success() || token.is_empty() {
        return Err(account.not_signed_in(&String::from_utf8_lossy(&out.stderr)));
    }
    let cache = || env("XDG_CACHE_HOME").filter(|d| d.starts_with('/')).unwrap_or_else(|| format!("{}/.cache", env("HOME").unwrap_or_else(|| "/tmp".into())));
    let root = env(GH_CONFIG_ROOT_ENV).unwrap_or_else(|| format!("{}/huntaway/gh-account", cache()));
    let config = account_config(&root, &account, &token)?;
    let mut own = account.env(config.path());
    own.extend(no_repo_commands());
    set(&mut own, "GH_REPO", repo);
    let status = with(Command::new(&gh).args(args), own).status().map_err(|e| format!("couldn't run gh: {e}"))?;
    Ok(status.code().and_then(|c| u8::try_from(c).ok()).unwrap_or(1))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gh_in_a_shell_is_turned_away() {
        let call = |tool: &str, command: &str| json!({"tool_name": tool, "tool_input": {"command": command}});
        assert!(gh_denial(&call("Bash", "cd x && gh pr view")).is_some());
        assert!(gh_denial(&call("Bash", "git status")).is_none() && gh_denial(&call("Read", "gh")).is_none());
    }
}
