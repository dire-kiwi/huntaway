//! What an agent may use without asking, and what it isn't given: the board's own servers, the tools of a run, and
//! the efforts and folders its CLI is told of.

use std::collections::BTreeMap;

use serde_json::Value;

use crate::contract::types::{PermissionMode, Profile, Project, Task, TaskKind};
use crate::platform::text::some;

pub const BOARD_SERVER: &str = "huntaway";
/// The board's server under the name that older runs and configs know it by.
pub const LEGACY_BOARD_SERVER: &str = "issue_agent";
/// The names a server of the user's can't have.
pub const BOARD_SERVERS: [&str; 3] = [BOARD_SERVER, LEGACY_BOARD_SERVER, "issue-agent"];
pub const GH_SERVER: &str = "gh";
pub const DOCS_SERVER: &str = "docs";
pub const DESKTOP_SERVER: &str = "desktop";
pub const SPACES_SERVER: &str = "spaces";
pub const BROWSER_SERVER: &str = "browser";
pub const CHROME_SERVER: &str = "claude-in-chrome";

pub const GH_READ_ONLY: [&str; 8] = ["pr_view", "pr_list", "pr_checks", "pr_diff", "issue_view", "issue_list", "run_list", "run_view"];
pub const GH_WRITES: [&str; 9] = ["pr_create", "pr_comment", "pr_edit", "pr_merge", "issue_create", "issue_comment", "api", "gh", "git_push"];
pub const DESKTOP_READS: [&str; 8] = ["health", "apps", "windows", "read", "screen", "zoom", "verify", "op_status"];
pub const DESKTOP_WRITES: [&str; 3] = ["act", "launch", "clipboard"];
pub const SPACES_READS: [&str; 3] = ["list_spaces", "space_list_tools", "space_view"];
pub const SPACES_WRITES: [&str; 7] = ["create_space", "start_space", "stop_space", "delete_space", "space_bash", "space_sign_in", "space_request_sign_ins"];
/// The ones that ask the user themselves, so that the agent's CLI needn't.
pub const SPACES_ASKS_ITSELF: [&str; 3] = ["delete_space", "space_sign_in", "space_request_sign_ins"];
pub const BROWSER_TOOLS: [&str; 10] = ["navigate", "snapshot", "click", "type", "press", "hover", "scroll", "evaluate", "screenshot", "close"];

pub const REVIEW_ALLOWED: [&str; 16] = [
    "Read",
    "Grep",
    "Glob",
    "Skill",
    "Agent",
    "Task",
    "Bash(git diff:*)",
    "Bash(git log:*)",
    "Bash(git show:*)",
    "Bash(git status:*)",
    "Bash(git merge-base:*)",
    "Bash(git rev-parse:*)",
    "Bash(gh pr view:*)",
    "Bash(gh pr diff:*)",
    "Bash(gh pr list:*)",
    "Bash(gh pr checks:*)",
];
pub const REVIEW_DISALLOWED: [&str; 3] = ["Edit", "Write", "NotebookEdit"];

/// The skills and servers of the user's that a run is given.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RunTools {
    pub skills_dir: Option<String>,
    pub mcp_servers: BTreeMap<String, Value>,
    pub allowed: Vec<String>,
    pub disallowed: Vec<String>,
}

impl RunTools {
    /// Whether the board's own server of this name is given: not where the user has one named so, or turned it off.
    pub fn uses(&self, name: &str, served: bool) -> bool {
        served && !self.mcp_servers.contains_key(name) && !self.disallowed.contains(&tool_prefix(name))
    }
}

/// What a server's tools are named by.
pub fn tool_prefix(server: &str) -> String {
    let name: String = server.chars().map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '-' { c } else { '_' }).collect();
    format!("mcp__{name}")
}
pub fn tool_of(server: &str, tool: &str) -> String {
    format!("{}__{tool}", tool_prefix(server))
}

/// In auto mode Claude Code asks about `wait` itself, and each other tool is named.
pub fn board_allowed(mode: PermissionMode, tools: &[String]) -> Vec<String> {
    if mode == PermissionMode::Auto {
        tools.iter().filter(|t| *t != "wait").map(|t| tool_of(BOARD_SERVER, t)).collect()
    } else {
        vec![tool_prefix(BOARD_SERVER)]
    }
}

/// Whether a run asks about its own waits, by how it was started: in auto mode, unless waiting was allowed.
pub fn approves_own_waits(args: &[String]) -> bool {
    let auto = args.windows(2).any(|w| w[0] == "--permission-mode" && w[1] == "auto");
    let Some(at) = args.iter().position(|a| a == "--allowedTools").filter(|_| auto) else { return false };
    let mut listed = args[at + 1..].iter().take_while(|a| !a.starts_with("--")).flat_map(|a| a.split([',', ' ']));
    !listed.any(|t| [BOARD_SERVER, LEGACY_BOARD_SERVER].iter().any(|s| t == tool_prefix(s) || t == tool_of(s, "wait")))
}

pub fn gh_allowed(task: &Task) -> Vec<String> {
    let merge = (task.merging && task.kind == TaskKind::Task).then_some("pr_merge");
    GH_READ_ONLY.into_iter().chain(merge).map(|t| tool_of(GH_SERVER, t)).collect()
}
pub fn desktop_allowed() -> Vec<String> {
    DESKTOP_READS.iter().map(|t| tool_of(DESKTOP_SERVER, t)).collect()
}
pub fn spaces_allowed() -> Vec<String> {
    SPACES_READS.iter().chain(&SPACES_ASKS_ITSELF).map(|t| tool_of(SPACES_SERVER, t)).collect()
}

/// The GitHub account agents use there: the project's, else the profile's.
pub fn github_account(project: Option<&Project>, profile: &Profile) -> Option<String> {
    let own = |s: Option<&String>| s.and_then(|s| some(s));
    own(project.and_then(|p| p.github_account.as_ref())).or_else(|| own(profile.github_account.as_ref()))
}

/// Claude Code's name for an effort.
pub fn claude_effort(effort: &str) -> &str {
    match effort {
        "ultra" => "max",
        "minimal" => "low",
        other => other,
    }
}

/// The folders of package managers' caches, which a sandboxed agent writes to.
pub fn cache_dirs(home: &str, env: impl Fn(&str) -> Option<String>) -> Vec<String> {
    let base = |name: &str, fallback: &str| env(name).filter(|e| e.starts_with('/')).unwrap_or_else(|| format!("{home}/{fallback}"));
    let (cargo, data) = (base("CARGO_HOME", ".cargo"), base("XDG_DATA_HOME", ".local/share"));
    vec![base("XDG_CACHE_HOME", ".cache"), format!("{home}/.npm"), format!("{cargo}/registry"), format!("{cargo}/git"), format!("{data}/pnpm")]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(line: &str) -> Vec<String> {
        line.split('|').map(str::to_owned).collect()
    }

    #[test]
    fn a_servers_tools_are_named_after_it() {
        assert_eq!(tool_prefix("my server.v2"), "mcp__my_server_v2");
        assert_eq!(tool_of("gh", "pr_view"), "mcp__gh__pr_view");
    }

    #[test]
    fn a_run_asks_about_its_waits_in_auto_mode_only() {
        assert!(approves_own_waits(&args("-p|--permission-mode|auto|--allowedTools|mcp__huntaway__get_task,Read|--model|x")));
        assert!(!approves_own_waits(&args("-p|--permission-mode|auto|--allowedTools|mcp__huntaway__wait Read")));
        assert!(!approves_own_waits(&args("-p|--permission-mode|auto|--allowedTools|Read|mcp__issue_agent|--verbose")));
        assert!(!approves_own_waits(&args("-p|--permission-mode|default|--allowedTools|Read")));
        assert!(!approves_own_waits(&args("-p|--permission-mode|auto")));
    }

    #[test]
    fn waiting_is_left_to_be_asked_about_in_auto_mode() {
        let tools = ["get_task".to_owned(), "wait".to_owned()];
        assert_eq!(board_allowed(PermissionMode::Auto, &tools), ["mcp__huntaway__get_task"]);
        assert_eq!(board_allowed(PermissionMode::Default, &tools), ["mcp__huntaway"]);
    }

    #[test]
    fn a_users_own_server_stands_in_for_the_boards() {
        let mut tools = RunTools::default();
        assert!(tools.uses("gh", true) && !tools.uses("gh", false));
        tools.disallowed = vec!["mcp__docs".into()];
        tools.mcp_servers.insert("gh".into(), Value::Null);
        assert!(!tools.uses("gh", true) && !tools.uses("docs", true) && tools.uses("desktop", true));
    }

    #[test]
    fn caches_are_where_the_environment_says() {
        let env = |name: &str| (name == "CARGO_HOME").then(|| "/c".to_owned()).or_else(|| (name == "XDG_CACHE_HOME").then(|| "rel".to_owned()));
        assert_eq!(cache_dirs("/h", env), ["/h/.cache", "/h/.npm", "/c/registry", "/c/git", "/h/.local/share/pnpm"]);
    }
}
