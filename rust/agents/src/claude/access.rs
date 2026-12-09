//! What a run may use (apps/server/src/agents/claude/access.ts; inventory 01, section 5): the board's tools, GitHub's,
//! the desktop's, spaces', the browser's, and what a reviewer may not touch. Plain functions over what the launch
//! knows; the Codex reviewer's sandbox and efforts are here too, as in the TypeScript.

use huntaway_protocol::contracts::PermissionMode;
use huntaway_shared::approval_rules::BOARD_SERVER_NAMES;
use serde::Deserialize;
use serde_json::{Map, Value};

/// The board's own MCP server.
pub const BOARD_SERVER: &str = BOARD_SERVER_NAMES[0];
/// Its name before the rename to Huntaway.
pub const LEGACY_BOARD_SERVER: &str = BOARD_SERVER_NAMES[1];
pub const GH_SERVER: &str = "gh";
pub const DOCS_SERVER: &str = "docs";
pub const DESKTOP_SERVER: &str = "desktop";
pub const SPACES_SERVER: &str = "spaces";
pub const BROWSER_SERVER: &str = "browser";
/// HE-145: Claude Code's own server for Claude in Chrome (`--chrome`), as it names it: the user's Chrome, through its
/// extension.
pub const CHROME_SERVER: &str = "claude-in-chrome";

/// The gh server's tools that only read, so they run without asking.
pub const GH_READ_ONLY: [&str; 8] = [
    "pr_view",
    "pr_list",
    "pr_checks",
    "pr_diff",
    "issue_view",
    "issue_list",
    "run_list",
    "run_view",
];
/// The rest, which reviewers don't get.
pub const GH_WRITES: [&str; 9] = [
    "pr_create",
    "pr_comment",
    "pr_edit",
    "pr_merge",
    "issue_create",
    "issue_comment",
    "api",
    "gh",
    "git_push",
];
/// The desktop's tools that only look.
pub const DESKTOP_READS: [&str; 8] = [
    "health",
    "apps",
    "windows",
    "read",
    "screen",
    "zoom",
    "verify",
    "op_status",
];
/// The desktop's tools that change something.
pub const DESKTOP_WRITES: [&str; 3] = ["act", "launch", "clipboard"];
/// The spaces server's tools that only look.
pub const SPACES_READS: [&str; 3] = ["list_spaces", "space_list_tools", "space_view"];
/// Those that change a Space, which reviewers don't get.
pub const SPACES_WRITES: [&str; 7] = [
    "create_space",
    "start_space",
    "stop_space",
    "delete_space",
    "space_bash",
    "space_sign_in",
    "space_request_sign_ins",
];
/// Those that ask the user themselves, whatever the mode.
pub const SPACES_ASKS_ITSELF: [&str; 3] =
    ["delete_space", "space_sign_in", "space_request_sign_ins"];

/// The browser server's tools (HE-62: the task's own sandboxed web browser), all pre-approved.
pub const BROWSER_TOOLS: [&str; 10] = [
    "navigate",
    "snapshot",
    "click",
    "type",
    "press",
    "hover",
    "scroll",
    "evaluate",
    "screenshot",
    "close",
];

/// What a reviewer may use without asking: reading, and git and gh that only read.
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
/// What a reviewer doesn't get.
pub const REVIEW_DISALLOWED: [&str; 3] = ["Edit", "Write", "NotebookEdit"];

/// What a run in a project gets on top of the board's own setup (the project's skills and servers).
#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
pub struct RunTools {
    /// Directory holding `.claude/skills`, for `--add-dir`.
    pub skills_dir: Option<String>,
    /// Extra `mcpServers` entries, in order.
    pub mcp_servers: Map<String, Value>,
    pub allowed: Vec<String>,
    pub disallowed: Vec<String>,
}

/// How Claude Code names a server in its tool names (`mcp__<name>__<tool>`).
pub fn tool_prefix(server: &str) -> String {
    let name: String = server
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect();
    format!("mcp__{name}")
}

/// The board tools a Claude run gets without asking: in auto mode each of `tools` but `wait`, otherwise the server.
pub fn board_tools_allowed(mode: PermissionMode, tools: &[String]) -> Vec<String> {
    if mode != PermissionMode::Auto {
        return vec![format!("mcp__{BOARD_SERVER}")];
    }
    tools
        .iter()
        .filter(|t| *t != "wait")
        .map(|t| format!("mcp__{BOARD_SERVER}__{t}"))
        .collect()
}

/// Whether Claude itself approved the `wait` calls of the run with these launch arguments.
pub fn approves_own_waits(args: &[String]) -> bool {
    let auto = args
        .windows(2)
        .any(|w| w[0] == "--permission-mode" && w[1] == "auto");
    let Some(at) = args.iter().position(|a| a == "--allowedTools") else {
        return false;
    };
    if !auto {
        return false;
    }
    let pre: Vec<String> = [BOARD_SERVER, LEGACY_BOARD_SERVER]
        .iter()
        .flat_map(|n| [format!("mcp__{n}"), format!("mcp__{n}__wait")])
        .collect();
    let mut listed: Vec<&str> = vec![];
    for a in &args[at + 1..] {
        if a.starts_with("--") {
            break;
        }
        listed.extend(a.split([',', ' ']));
    }
    !listed.iter().any(|t| pre.iter().any(|p| p == t))
}

/// The gh server's tools a Claude run uses without asking: the read-only ones, and `pr_merge` while its task is
/// merging.
pub fn gh_allowed(merging: bool, kind_is_task: bool) -> Vec<&'static str> {
    let mut out = GH_READ_ONLY.to_vec();
    if merging && kind_is_task {
        out.push("pr_merge");
    }
    out
}

/// Whether a run gets one of the board's HTTP servers: the board serves it, and the project neither turns it off nor
/// has its own by that name.
pub fn uses_server(tools: &RunTools, name: &str, served: bool) -> bool {
    served
        && !tools.mcp_servers.contains_key(name)
        && !tools.disallowed.contains(&tool_prefix(name))
}

/// The desktop tools a run may use without asking: the read-only ones.
pub fn desktop_allowed() -> Vec<String> {
    DESKTOP_READS
        .iter()
        .map(|t| format!("mcp__{DESKTOP_SERVER}__{t}"))
        .collect()
}

/// The desktop tools a run doesn't get: the ones that act, for a reviewer.
pub fn desktop_disallowed(review: bool) -> &'static [&'static str] {
    if review { &DESKTOP_WRITES } else { &[] }
}

/// The spaces tools a run may use without asking.
pub fn spaces_allowed() -> Vec<String> {
    SPACES_READS
        .iter()
        .chain(SPACES_ASKS_ITSELF.iter())
        .map(|t| format!("mcp__{SPACES_SERVER}__{t}"))
        .collect()
}

/// The spaces tools a run doesn't get: the ones that change a Space, for a reviewer.
pub fn spaces_disallowed(review: bool) -> &'static [&'static str] {
    if review { &SPACES_WRITES } else { &[] }
}

/// Trimmed, or None when blank.
fn set(s: Option<&str>) -> Option<String> {
    let t = s?.trim();
    (!t.is_empty()).then(|| t.to_owned())
}

/// The GitHub account a run's gh tools act as: the project's, or else its profile's.
pub fn github_account(project: Option<Option<&str>>, profile: Option<&str>) -> Option<String> {
    project.and_then(set).or_else(|| set(profile))
}

/// The nearest effort Claude has to one only Codex models offer.
pub fn claude_effort(effort: &str) -> &str {
    match effort {
        "ultra" => "max",
        "minimal" => "low",
        e => e,
    }
}

/// A Codex model as `codex app-server` lists it.
#[derive(Debug, Clone, PartialEq)]
pub struct CodexModel {
    pub id: String,
    pub is_default: bool,
    pub efforts: Vec<String>,
    pub default_effort: Option<String>,
}

/// A Codex run's effort, if its model (or the default model) takes it; otherwise that model's own default.
pub fn codex_effort(
    effort: Option<&str>,
    model: Option<&str>,
    models: &[CodexModel],
) -> Option<String> {
    let m = match model {
        Some(id) => models.iter().find(|x| x.id == id),
        None => models.iter().find(|x| x.is_default).or(models.first()),
    };
    if let (Some(e), Some(m)) = (effort, m)
        && !m.efforts.is_empty()
        && !m.efforts.iter().any(|x| x == e)
    {
        return m.default_effort.clone();
    }
    effort.map(str::to_owned)
}

/// Package managers' caches: in the home directory, or where the environment says.
pub fn cache_dirs_in(home: &str, env: impl Fn(&str) -> Option<String>) -> Vec<String> {
    let base = |name: &str, fallback: &str| match env(name) {
        Some(e) if e.starts_with('/') => e,
        _ => format!("{home}/{fallback}"),
    };
    let cargo = base("CARGO_HOME", ".cargo");
    let data = base("XDG_DATA_HOME", ".local/share");
    vec![
        base("XDG_CACHE_HOME", ".cache"),
        format!("{home}/.npm"),
        format!("{cargo}/registry"),
        format!("{cargo}/git"),
        format!("{data}/pnpm"),
    ]
}

/// A Codex reviewer's sandbox filesystem: it writes `write` and reads `work`, sorted by path (by UTF-8 bytes).
pub fn review_filesystem(write: &[&str], work: &[&str]) -> Vec<(String, &'static str)> {
    let mut m: Vec<(String, &'static str)> = vec![];
    let mut put = |p: &str, mode: &'static str| match m.iter_mut().find(|(k, _)| k == p) {
        Some(e) => e.1 = mode,
        None => m.push((p.to_owned(), mode)),
    };
    for p in write {
        put(p, "write");
    }
    for p in work {
        put(p, "read");
    }
    m.sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));
    m
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOOLS: [&str; 5] = [
        "list_tasks",
        "get_task",
        "get_task_field",
        "create_task",
        "wait",
    ];
    const REVIEW_TOOLS: [&str; 4] = ["get_task", "get_task_field", "wait", "submit_review"];

    fn strings(a: &[&str]) -> Vec<String> {
        a.iter().map(|s| (*s).to_owned()).collect()
    }

    fn args(mode: PermissionMode, review: bool) -> Vec<String> {
        let tools = strings(if review { &REVIEW_TOOLS } else { &TOOLS });
        let mut a = strings(&["-p", "--permission-mode", mode.as_str(), "--allowedTools"]);
        a.extend(board_tools_allowed(mode, &tools));
        a.extend(strings(&[
            "mcp__gh__pr_view",
            "--disallowedTools",
            "mcp__gh__pr_merge",
            "--add-dir",
            "/a",
        ]));
        a
    }

    fn old(mode: &str, allowed: &str) -> Vec<String> {
        strings(&[
            "-p",
            "--permission-mode",
            mode,
            "--allowedTools",
            allowed,
            "mcp__gh__pr_view",
            "--add-dir",
            "/a",
        ])
    }

    #[test]
    fn caches_are_where_the_environment_says_else_in_the_home_folder() {
        assert_eq!(
            cache_dirs_in("/h", |_| None),
            [
                "/h/.cache",
                "/h/.npm",
                "/h/.cargo/registry",
                "/h/.cargo/git",
                "/h/.local/share/pnpm"
            ]
        );
        let env = |k: &str| {
            match k {
                "XDG_CACHE_HOME" => Some("/h/xdg/cache"),
                "XDG_DATA_HOME" => Some("/h/xdg/data"),
                "CARGO_HOME" => Some("/h/cargo"),
                _ => Some(""),
            }
            .map(str::to_owned)
        };
        assert_eq!(
            cache_dirs_in("/h", env),
            [
                "/h/xdg/cache",
                "/h/.npm",
                "/h/cargo/registry",
                "/h/cargo/git",
                "/h/xdg/data/pnpm"
            ]
        );
    }

    #[test]
    fn a_reviewers_work_stays_read_only_inside_a_cache() {
        let fs = review_filesystem(
            &["/home/me/.cache", "/home/me/.cache/w/target"],
            &["/home/me/.cache/w", "/home/me/.cache/repo/.git"],
        );
        let want: Vec<(String, &str)> = vec![
            ("/home/me/.cache".into(), "write"),
            ("/home/me/.cache/repo/.git".into(), "read"),
            ("/home/me/.cache/w".into(), "read"),
            ("/home/me/.cache/w/target".into(), "write"),
        ];
        assert_eq!(fs, want);
    }

    #[test]
    fn only_merging_tasks_merge_without_asking() {
        assert_eq!(gh_allowed(false, true), GH_READ_ONLY.to_vec());
        let mut merging = GH_READ_ONLY.to_vec();
        merging.push("pr_merge");
        assert_eq!(gh_allowed(true, true), merging);
        assert!(!gh_allowed(true, false).contains(&"pr_merge"));
    }

    #[test]
    fn an_effort_a_codex_model_doesnt_take_gives_way_to_its_default() {
        let model = |id: &str, d: bool, efforts: &[&str], de: Option<&str>| CodexModel {
            id: id.into(),
            is_default: d,
            efforts: strings(efforts),
            default_effort: de.map(str::to_owned),
        };
        let models = [
            model(
                "gpt-5.5",
                true,
                &["low", "medium", "high", "xhigh"],
                Some("medium"),
            ),
            model("gpt-6", false, &["low", "max"], None),
            model("odd", false, &[], None),
        ];
        let e = |effort: &str, m: Option<&str>| codex_effort(Some(effort), m, &models);
        assert_eq!(e("max", Some("gpt-5.5")).as_deref(), Some("medium"));
        assert_eq!(e("high", Some("gpt-5.5")).as_deref(), Some("high"));
        assert_eq!(e("max", None).as_deref(), Some("medium"));
        assert_eq!(e("max", Some("gpt-6")).as_deref(), Some("max"));
        assert_eq!(e("high", Some("gpt-6")), None);
        assert_eq!(e("max", Some("gpt-7")).as_deref(), Some("max"));
        assert_eq!(e("max", Some("odd")).as_deref(), Some("max"));
        assert_eq!(codex_effort(None, Some("gpt-5.5"), &models), None);
    }

    #[test]
    fn the_github_account_is_the_projects_or_the_profiles() {
        assert_eq!(github_account(Some(None), None), None);
        assert_eq!(
            github_account(Some(None), Some("me")).as_deref(),
            Some("me")
        );
        assert_eq!(github_account(None, Some("me")).as_deref(), Some("me"));
        assert_eq!(
            github_account(Some(Some("work-me")), Some("me")).as_deref(),
            Some("work-me")
        );
        assert_eq!(
            github_account(Some(Some(" ")), Some("me")).as_deref(),
            Some("me")
        );
    }

    #[test]
    fn unless_the_project_turns_the_gh_server_off_or_has_its_own() {
        let none = RunTools::default();
        assert!(uses_server(&none, "gh", true));
        let off = RunTools {
            disallowed: strings(&["mcp__gh"]),
            ..RunTools::default()
        };
        assert!(!uses_server(&off, "gh", true));
        let mut own = RunTools::default();
        own.mcp_servers
            .insert("gh".into(), Value::Object(Map::new()));
        assert!(!uses_server(&own, "gh", true));
        assert!(!uses_server(&none, "gh", false));
    }

    #[test]
    fn in_auto_mode_claude_reviews_waits_itself() {
        use PermissionMode::*;
        for mode in [Default, AcceptEdits, Plan, DontAsk, BypassPermissions] {
            assert_eq!(
                board_tools_allowed(mode, &strings(&TOOLS)),
                ["mcp__huntaway"]
            );
            assert!(!approves_own_waits(&args(mode, false)), "{mode:?}");
        }
        for review in [false, true] {
            let auto =
                board_tools_allowed(Auto, &strings(if review { &REVIEW_TOOLS } else { &TOOLS }));
            assert!(auto.contains(&"mcp__huntaway__get_task".into()));
            assert!(auto.contains(&"mcp__huntaway__get_task_field".into()));
            assert!(
                !auto
                    .iter()
                    .any(|t| t == "mcp__huntaway__wait" || t == "mcp__huntaway")
            );
            assert_eq!(
                auto.contains(&"mcp__huntaway__submit_review".into()),
                review
            );
            assert!(approves_own_waits(&args(Auto, review)));
        }
        for mode in ["auto", "default", "dontAsk", "plan"] {
            for allowed in [
                "mcp__huntaway",
                "mcp__issue_agent",
                "mcp__issue_agent__wait",
                "mcp__gh__pr_list,mcp__issue_agent",
            ] {
                assert!(!approves_own_waits(&old(mode, allowed)), "{mode} {allowed}");
            }
        }
        assert!(approves_own_waits(&old("auto", "mcp__huntaway__get_task")));
        for mode in [
            "default",
            "dontAsk",
            "plan",
            "acceptEdits",
            "bypassPermissions",
        ] {
            assert!(
                !approves_own_waits(&old(mode, "mcp__huntaway__get_task")),
                "{mode}"
            );
        }
        assert!(!approves_own_waits(&strings(&[
            "codex-run",
            "/runs/r/codex.json"
        ])));
        assert!(!approves_own_waits(&[]));
    }
}
