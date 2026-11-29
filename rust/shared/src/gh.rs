//! Running gh as one GitHub account and no other (docs/plan/inventory/03-mcp.md 2.10, 2.13): what the board's gh tools
//! (`github/Gh.ts`) and `huntaway gh-run` (a wait's gh, `apps/server/src/hooks/ghRun.ts`) share. From huntaway's
//! mcp/gh_mcp.ts (`refuse`), mcp/gh_mcp/account.ts (`Account`) and mcp/gh_mcp/env.ts (`GhEnv`, `no_repo_commands`,
//! `repo_commands`, `shell_env`). No I/O: each side runs gh and git its own way.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::LazyLock;

use crate::gh_targets::{CommandHelp, fallback_targets, help_targets, repo_host};
use crate::js;
use crate::keys::ascii_lower;

/// An environment's changes: a variable set, or (none) removed. The TypeScript's `Record<string, string | undefined>`.
pub type Env = BTreeMap<String, Option<String>>;

/// The environment variable a wait's command gets its task's GitHub account in, for `gh-run` (the old
/// `IA_GH_ACCOUNT`).
pub const ACCOUNT_ENV: &str = "HUNTAWAY_GH_ACCOUNT";
/// The real gh, for `gh-run`, which is `gh` on a wait's command's PATH (the old `IA_GH_BIN`).
pub const GH_BIN_ENV: &str = "HUNTAWAY_GH_BIN";
/// Where `gh-run` makes its private gh config folders: the server's root, so one sweep covers both.
pub const GH_CONFIG_ROOT_ENV: &str = "HUNTAWAY_GH_CONFIG_ROOT";
/// The token git_push's credential helper reads (the old `IA_GH_GIT_TOKEN`).
pub const GIT_TOKEN_ENV: &str = "HUNTAWAY_GH_GIT_TOKEN";

/// Where gh (and the GitHub tools it follows) may find tokens in the environment.
pub const TOKEN_VARS: &[&str] = &[
    "GH_TOKEN",
    "GITHUB_TOKEN",
    "GH_ENTERPRISE_TOKEN",
    "GITHUB_ENTERPRISE_TOKEN",
];

/// Set for every gh and git the tools run: nothing asks, pages or colours its output, and gh doesn't look for updates.
pub const GH_FIXED_ENV: &[(&str, &str)] = &[
    ("GH_PROMPT_DISABLED", "1"),
    ("GH_PAGER", "cat"),
    ("GH_NO_UPDATE_NOTIFIER", "1"),
    ("NO_COLOR", "1"),
    ("GIT_TERMINAL_PROMPT", "0"),
];

/// A private gh config folder older than this was left by a process killed while gh ran (ms).
pub const STALE_CONFIG_MS: u64 = 24 * 3600 * 1000;

/// Why gh's arguments are turned away, or none: gh commands no agent gets, whatever its permission mode (the gh tool's
/// approval doesn't apply in auto or bypass): `gh auth` (`gh auth token` would put the account's token in the thread,
/// as would `config get` of a host's `oauth_token`), and those that change what later gh commands run (extensions,
/// aliases, settings). gh's command comes first: a flag before it could take the next argument as its value, so only
/// `--help` and `--version` may.
pub fn refuse<S: AsRef<str>>(all: &[S]) -> Option<String> {
    let skip = all
        .iter()
        .take_while(|a| ["--help", "-h", "--version"].contains(&a.as_ref()))
        .count();
    let args: Vec<&str> = all[skip..].iter().map(AsRef::as_ref).collect();
    let first = *args.first()?;
    let second = args.get(1).copied();
    if first.starts_with('-') {
        return Some(format!(
            "put gh's command first, e.g. [\"release\", \"list\", {}]",
            js::json_string(first)
        ));
    }
    let refused = if first == "auth" {
        "gh auth"
    } else if args.iter().any(|a| a.starts_with("--recurse-submodules")) {
        // Into submodules, whose own git config isn't checked (see `repo_commands`).
        "--recurse-submodules"
    } else if ["extension", "extensions", "ext"].contains(&first) {
        "gh extension"
    } else if (first == "alias" || first == "config") && second.is_some_and(|s| s.starts_with('-'))
    {
        // Their subcommands come first too, for the same reason.
        return Some(format!(
            "put the subcommand straight after {}",
            js::json_string(first)
        ));
    } else if first == "alias" && ["set", "import", "delete"].contains(&second.unwrap_or("")) {
        "changing gh's aliases"
    } else if first == "config" && ["set", "clear-cache"].contains(&second.unwrap_or("")) {
        "changing gh's settings"
    } else if first == "config"
        && args[1..]
            .iter()
            .any(|a| a.contains("oauth_token") || a.starts_with("-h") || a.starts_with("--host"))
    {
        // A host's settings are its login, token and all (`config get -h HOST oauth_token` prints it).
        "reading a host's gh settings"
    } else {
        return None;
    };
    Some(format!(
        "{refused} isn't available to agents; ask the user to run it"
    ))
}

/// A GitHub account gh is signed in to: a login on github.com, or `HOST/LOGIN` on another GitHub host (Enterprise
/// Cloud with data residency, `*.ghe.com`, or Enterprise Server).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct GhAccount {
    /// Lowercase.
    pub host: String,
    pub login: String,
}

/// An account as a profile or project names it (`login` or `HOST/login`), or none when that isn't one.
pub fn parse_account(given: &str) -> Option<GhAccount> {
    let s = js::trim(given);
    let (host, login) = s.split_once('/').unwrap_or(("github.com", s));
    // Logins are letters, digits and hyphens (Enterprise managed users add `_shortcode`). ASCII only, so its length is
    // its length in bytes.
    let login_ok = (1..=100).contains(&login.len())
        && login
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        && !login.starts_with('-');
    let host_ok = !host.is_empty()
        && host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || ".:-".contains(c))
        && !host.starts_with('-')
        && !host.starts_with('.');
    (login_ok && host_ok).then(|| GhAccount {
        host: ascii_lower(host),
        login: login.to_owned(),
    })
}

/// How an account is named: its login on github.com, else `HOST/login`.
pub fn account_name(a: &GhAccount) -> String {
    if a.host == "github.com" {
        a.login.clone()
    } else {
        format!("{}/{}", a.host, a.login)
    }
}

/// Whether `host` (of a URL) is one of the account's: its host, or its API's (`api.github.com` for github.com,
/// `api.acme.ghe.com` for `acme.ghe.com`; Enterprise Server's API is on its host), uploads' or gists'
/// (`gist.github.com`).
pub fn owns_host(a: &GhAccount, given: &str) -> bool {
    let host = ascii_lower(given);
    host == a.host
        || ["api.", "uploads.", "gist."]
            .iter()
            .any(|p| host.strip_prefix(p) == Some(a.host.as_str()))
}

/// Why a gh command (its arguments and `GH_REPO`) is turned away for naming a host other than the account's, where gh
/// would act as another account (or send this one's token), or none: `--hostname`, a repository given as
/// `HOST/OWNER/REPO` or a URL (with `--repo`, `--source` or `--branch-repo`), and the command's arguments that say
/// where it goes, as its help has them. What else it's given (texts, fields, search queries, a repository's homepage)
/// isn't checked. Without its help (gh missing, a command gh doesn't have), every argument is, but options' values
/// that are always content.
pub fn check_targets<S: AsRef<str>>(
    a: &GhAccount,
    args: &[S],
    repo: Option<&str>,
    help: Option<&CommandHelp>,
) -> Option<String> {
    let mut hosts: Vec<String> = repo.and_then(repo_host).into_iter().collect();
    hosts.extend(match help {
        None => fallback_targets(args),
        Some(help) => help_targets(help, args),
    });
    let other = hosts.into_iter().find(|h| !owns_host(a, h))?;
    Some(format!(
        "this project's GitHub account is {}, so the gh tools only reach {}: not {other}",
        account_name(a),
        a.host
    ))
}

/// Why git would push to one of `urls` (a remote's push URLs, as git rewrites them) as another account, or none: one
/// is on another host, or is HTTP(S) with credentials in it, which git uses instead of asking the credential helper for
/// the account's (see `git_credential_config`).
pub fn check_git_urls<S: AsRef<str>>(a: &GhAccount, urls: &[S]) -> Option<String> {
    // URLs, not a gh command: each is checked.
    if let Some(elsewhere) = check_targets(a, urls, None, None) {
        return Some(elsewhere);
    }
    for url in urls {
        let lower = ascii_lower(js::trim(url.as_ref()));
        let rest = lower
            .strip_prefix("https://")
            .or_else(|| lower.strip_prefix("http://"));
        if let Some(rest) = rest
            && rest
                .split(['/', '?', '#'])
                .next()
                .unwrap_or("")
                .contains('@')
        {
            return Some(format!(
                "the remote URL has a login in it, which git would use instead of the GitHub account {}: remove it from the remote's URL",
                account_name(a)
            ));
        }
    }
    None
}

/// git's `-c` settings (as `key=value`) that give the account's token (in `GIT_TOKEN_ENV`) for HTTPS on its host, in
/// place of other credential helpers for that host (such as gh's own, which would use gh's active account). Fetches
/// and pushes over SSH still use the host's SSH keys.
pub fn git_credential_config(a: &GhAccount) -> Vec<String> {
    let key = format!("credential.https://{}.helper", a.host);
    let helper = format!(
        "!f() {{ test \"$1\" = get && echo username=x-access-token && echo \"password=${GIT_TOKEN_ENV}\"; }}; f"
    );
    vec![format!("{key}="), format!("{key}={helper}")]
}

/// `git -c` options for settings given as `key=value`.
pub fn dash_c<S: AsRef<str>>(settings: &[S]) -> Vec<String> {
    settings
        .iter()
        .flat_map(|s| ["-c".to_owned(), s.as_ref().to_owned()])
        .collect()
}

/// Settings as `key=value` put in an environment's command-line git config (`GIT_CONFIG_COUNT`, `GIT_CONFIG_KEY_<n>`,
/// `GIT_CONFIG_VALUE_<n>`), after any it has: what `-c` does, for a command whose arguments aren't the board's to
/// write. A `GIT_CONFIG_COUNT` that isn't a whole number counts as 0 (the TypeScript's `Number` would also read `0x10`,
/// `1e1` and the like).
pub fn with_git_config<S: AsRef<str>>(env: &Env, settings: &[S]) -> Env {
    let mut out = env.clone();
    let mut n: u64 = env
        .get("GIT_CONFIG_COUNT")
        .and_then(Option::as_deref)
        .and_then(|c| js::trim(c).parse().ok())
        .unwrap_or(0);
    for s in settings {
        let (key, value) = s.as_ref().split_once('=').unwrap_or((s.as_ref(), ""));
        out.insert(format!("GIT_CONFIG_KEY_{n}"), Some(key.to_owned()));
        out.insert(format!("GIT_CONFIG_VALUE_{n}"), Some(value.to_owned()));
        n += 1;
    }
    out.insert("GIT_CONFIG_COUNT".to_owned(), Some(n.to_string()));
    out
}

/// Git settings that run commands of the repository's choosing, turned off for the git (and gh's git) that the gh
/// tools run outside the agent's sandbox: the agent can write the repository's hooks and config (its commits go there),
/// so they'd run its code unsandboxed, with the account's token in the environment for a push. The repository's config
/// can't be turned off as these are, so the rest of what it could set is refused instead (see `repo_commands`).
pub const UNSANDBOXED_GIT: &[&str] = &[
    "core.hooksPath=/dev/null",
    "core.fsmonitor=false",
    // A push to (or fetch from) a path on this machine runs git there without this config (git drops it for a local
    // transport), so that repository's hooks would run: one the agent made and named as a push URL, say.
    "protocol.file.allow=never",
    // Not into submodules, whose own config (in .git/modules) isn't checked (see `repo_commands`).
    "submodule.recurse=false",
    "push.recurseSubmodules=no",
    "fetch.recurseSubmodules=false",
];

/// `env` with `UNSANDBOXED_GIT` in its command-line git config, after any it has (the old `no_repo_commands`).
pub fn no_repo_commands(env: &Env) -> Env {
    with_git_config(env, UNSANDBOXED_GIT)
}

/// Settings that make git run a command (the SSH command or a proxy command, a remote's receive-pack or helper, a
/// credential helper or askpass, a filter or diff driver, a submodule's update command, the alternates' refs command, a
/// signing program, the `ext::` transport) or send its traffic, and with it the account's token, elsewhere (a proxy,
/// TLS without checks or with another CA). From the user's own config they're the user's; from the repository's (local
/// or worktree), the agent may have written them. A regular expression for a lowercased key (JavaScript's `.`, which
/// matches no line terminator, is spelled out).
///
/// shortcut: a list of the settings git and gh's git use on a push, fetch or checkout, not every one git has; a new one
/// of git's that runs a command would need adding.
pub const REPO_COMMANDS: &str = concat!(
    r"^(core\.(sshcommand|gitproxy|askpass|alternaterefscommand)|credential\.@*helper|",
    r"remote\.@*\.(receivepack|uploadpack|proxy|vcs)|http\.@*(proxy|sslverify|sslcainfo|sslcapath)|",
    r"protocol\.(@*\.)?allow|filter\.@*\.(clean|smudge|process)|diff\.(@*\.textconv|external)|",
    r"submodule\.@*\.update|gpg\.(@*\.)?program|gpg\.ssh\.defaultkeycommand)$"
);

static REPO_COMMANDS_RE: LazyLock<fancy_regex::Regex> = LazyLock::new(|| {
    fancy_regex::Regex::new(&REPO_COMMANDS.replace('@', "[^\n\r\u{2028}\u{2029}]"))
        .expect("REPO_COMMANDS")
});

/// Whether a git setting (its key, lowercased) is one of `REPO_COMMANDS`.
pub fn is_repo_command(key: &str) -> bool {
    REPO_COMMANDS_RE.is_match(key).unwrap_or(false)
}

/// The settings of `REPO_COMMANDS` a repository sets in its own config (local or worktree), from `git config
/// --show-scope --list`.
pub fn repo_commands(config_list: &str) -> Vec<String> {
    let mut keys: Vec<String> = Vec::new();
    for line in config_list.split('\n') {
        let (scope, kv) = match line.split_once('\t') {
            Some(split) => split,
            // The TypeScript's `slice(0, -1)` and `slice(0)` of a line without a tab: all but its last UTF-16 unit.
            None => (
                line.strip_suffix(|c: char| c.len_utf16() == 1)
                    .unwrap_or(""),
                line,
            ),
        };
        let key = kv.split_once('=').map_or(kv, |(k, _)| k).to_lowercase();
        if (scope == "local" || scope == "worktree")
            && is_repo_command(&key)
            && !keys.contains(&key)
        {
            keys.push(key);
        }
    }
    keys
}

/// Why a repository's own config keeps the gh tools out of it (`repo_commands` found these), or none.
pub fn repo_commands_refusal<S: AsRef<str>>(set: &[S]) -> Option<String> {
    if set.is_empty() {
        return None;
    }
    let them = if set.len() == 1 { "it" } else { "them" };
    let names: Vec<&str> = set.iter().map(AsRef::as_ref).collect();
    Some(format!(
        "the repository's own git config sets {}, which can run a command or send git's traffic elsewhere, and these tools run git outside your sandbox, so they won't run there: unset {them} (git config --unset), or set {them} in the user's own config if they're the user's",
        names.join(", ")
    ))
}

/// The `-c` settings (as `key=value`) that empty every `http.extraHeader` git has (from `git config --get-regexp
/// '^http\..*extraheader$'`).
pub fn extra_header_resets(configured: &str) -> Vec<String> {
    let mut keys: BTreeSet<&str> = configured
        .split('\n')
        .filter(|l| !l.is_empty())
        .map(|l| l.split(' ').next().unwrap_or(""))
        .filter(|k| !k.is_empty())
        .collect();
    keys.insert("http.extraheader");
    keys.into_iter().map(|k| format!("{k}=")).collect()
}

/// gh's `hosts.yml` with the account's login and token only, as gh writes a login it keeps out of the keyring (`gh
/// auth login --insecure-storage`). JSON strings are YAML's double-quoted ones.
pub fn hosts_yml(a: &GhAccount, token: &str) -> String {
    let (host, login, tok) = (
        js::json_string(&a.host),
        js::json_string(&a.login),
        js::json_string(token),
    );
    format!(
        "{host}:\n    users:\n        {login}:\n            oauth_token: {tok}\n    oauth_token: {tok}\n    user: {login}\n    git_protocol: https\n"
    )
}

/// The variables that make gh act as the account and no other, given its private config folder (`hosts_yml` in it):
/// removed ones are none. gh has a login for the account's host only, so no token for any other host, whatever a
/// command names (unlike GH_ENTERPRISE_TOKEN, which gh sends to every host but github.com). There are no tokens in the
/// environment, the keyring is out of reach on Linux (gh looks there for hosts it has no login for: the Secret
/// Service, over the session bus), and GH_HOST is the account's host, so calls that don't name a host go there and gh
/// refuses a repository whose remotes are elsewhere. An inherited GH_REPO goes too: set the call's own after this.
pub fn account_env(a: &GhAccount, config_dir: &str, linux: bool) -> Env {
    let mut env: Env = TOKEN_VARS
        .iter()
        .chain(&["GH_REPO"])
        .map(|v| ((*v).to_owned(), None))
        .collect();
    env.insert("GH_CONFIG_DIR".to_owned(), Some(config_dir.to_owned()));
    env.insert("GH_HOST".to_owned(), Some(a.host.clone()));
    if linux {
        env.insert(
            "DBUS_SESSION_BUS_ADDRESS".to_owned(),
            Some("disabled:".to_owned()),
        );
    }
    env
}

/// The token variables removed: for `gh auth token`, which must give the account's own token, not one in the
/// environment.
pub fn without_tokens() -> Env {
    TOKEN_VARS.iter().map(|v| ((*v).to_owned(), None)).collect()
}

/// The arguments of `gh auth token` for the account.
pub fn token_args(a: &GhAccount) -> Vec<String> {
    vec![
        "auth".into(),
        "token".into(),
        format!("--hostname={}", a.host),
        format!("--user={}", a.login),
    ]
}

/// Why the account's token couldn't be had from `gh auth token` (its stderr), with what to do about it.
pub fn not_signed_in(a: &GhAccount, stderr: &str) -> String {
    let hostname = if a.host == "github.com" {
        String::new()
    } else {
        format!(" --hostname {}", a.host)
    };
    format!(
        "the GitHub account {} isn't signed in to gh on this host ({}). Sign in to it with `gh auth login{hostname}`, or pick another account in the profile's or project's settings.",
        account_name(a),
        js::trim(stderr)
    )
}

/// `gh-run`'s shim: `gh` on a wait's command's PATH, a script that runs `<exe> gh-run`.
pub fn shim_script(exe: &str) -> String {
    format!(
        "#!/bin/sh\nexec '{}' gh-run \"$@\"\n",
        exe.replace('\'', "'\\''")
    )
}

// huntaway's mcp/gh_mcp/tests.test.ts, the cases of what the gh tools and `gh-run` share (packages/shared's
// gh.test.ts). The cases that run gh, git or a server are the server's. Left out there too: `accounts_from_status`.
#[cfg(test)]
mod tests {
    use super::*;
    use crate::gh_targets::{help_command, parse_help};

    fn account(s: &str) -> GhAccount {
        parse_account(s).unwrap_or_else(|| panic!("not an account: {s}"))
    }

    fn host_and_login(s: &str) -> Option<(String, String)> {
        parse_account(s).map(|a| (a.host, a.login))
    }

    /// Whether `account` may run `a` with `repo`, without gh's help.
    fn reaches(name: &str, a: &[&str], repo: Option<&str>) -> bool {
        check_targets(&account(name), a, repo, None).is_none()
    }

    #[test]
    fn refuses_what_would_show_the_accounts_token_or_change_what_later_gh_commands_run() {
        let refused: &[&[&str]] = &[
            &["auth", "token"],
            &["auth", "status", "--show-token"],
            &["--help", "auth", "token"],
            &["extension", "install", "o/gh-x"],
            &["ext", "install", "o/gh-x"],
            &["alias", "set", "co", "!sh -c x"],
            &["config", "set", "editor", "x"],
            &["-R", "o/r", "auth", "token"],
            &["config", "get", "-h", "github.com", "oauth_token"],
            &["config", "get", "oauth_token", "--host=github.com"],
            &["config", "get", "-hgithub.com", "user"],
            &["config", "get", "oauth_token"],
            &["config", "--host=github.com", "get", "oauth_token"],
            &["config", "-hgithub.com", "get", "oauth_token"],
            &["config", "--host", "github.com", "get", "oauth_token"],
            &["config", "--help", "get", "-h", "github.com", "user"],
            &["alias", "--help", "set", "co", "!sh"],
            &["pr", "checkout", "1", "--recurse-submodules"],
        ];
        for args in refused {
            let e = refuse(args).unwrap_or_default();
            assert!(
                e.contains("isn't available to agents")
                    || e.contains("put gh's command first")
                    || e.contains("put the subcommand"),
                "{}: {e}",
                args.join(" ")
            );
        }
        let allowed: &[&[&str]] = &[
            &["release", "list"],
            &["--version"],
            &["alias", "list"],
            &["config", "get", "editor"],
            &["issue", "create", "--title", "auth"],
            &[],
        ];
        for args in allowed {
            assert_eq!(refuse(args), None, "{args:?}");
        }
        // Not in the TypeScript's tests: the flag is quoted as JSON.
        assert_eq!(
            refuse(&["-R", "o/r"]).as_deref(),
            Some(r#"put gh's command first, e.g. ["release", "list", "-R"]"#)
        );
    }

    #[test]
    fn reads_an_account_as_a_profile_or_project_names_it() {
        assert_eq!(
            host_and_login(" octocat "),
            Some(("github.com".into(), "octocat".into()))
        );
        assert_eq!(
            host_and_login("GHE.example.com/me_corp"),
            Some(("ghe.example.com".into(), "me_corp".into()))
        );
        assert_eq!(
            account_name(&account("ghe.example.com/me")),
            "ghe.example.com/me"
        );
        assert_eq!(account_name(&account("github.com/octocat")), "octocat");
        for bad in ["", "-x", "a b", "a/b/c", "/x", "x/", "o;rm", "--user=x"] {
            assert_eq!(host_and_login(bad), None, "{bad}");
        }
    }

    #[test]
    fn gh_acts_as_the_account_and_no_other() {
        for (name, host) in [
            ("me", "github.com"),
            ("acme.ghe.com/me", "acme.ghe.com"),
            ("ghe.example.com/me", "ghe.example.com"),
        ] {
            let mut env: Env = [
                ("GH_TOKEN", "ambient"),
                ("GITHUB_TOKEN", "ambient"),
                ("GH_ENTERPRISE_TOKEN", "ambient"),
                ("GH_HOST", "elsewhere"),
                ("GH_REPO", "evil.example.com/o/r"),
            ]
            .into_iter()
            .map(|(k, v)| (k.to_owned(), Some(v.to_owned())))
            .collect();
            env.extend(account_env(&account(name), "/x/gh-config", true));
            assert_eq!(env["GH_HOST"].as_deref(), Some(host), "{name}");
            assert_eq!(env["GH_CONFIG_DIR"].as_deref(), Some("/x/gh-config"));
            // No token in the environment, nor an inherited repository; nor the keyring's logins.
            for v in TOKEN_VARS.iter().chain(&["GH_REPO"]) {
                assert_eq!(env.get(*v), Some(&None), "{name} {v}");
            }
            assert_eq!(
                env["DBUS_SESSION_BUS_ADDRESS"].as_deref(),
                Some("disabled:")
            );
            assert!(
                !account_env(&account(name), "/x", false).contains_key("DBUS_SESSION_BUS_ADDRESS")
            );
            // A login for the account's host only.
            let hosts = hosts_yml(&account(name), "tok_123");
            assert!(
                hosts.starts_with(&format!("\"{host}\":\n"))
                    && hosts.matches("tok_123").count() == 2
                    && hosts
                        .split('\n')
                        .filter(|l| !l.is_empty() && !l.starts_with(' '))
                        .count()
                        == 1,
                "{hosts}"
            );
        }
    }

    /// Parts of gh 2.102's help for some of its commands.
    const HELP: &[(&str, &str)] = &[
        (
            "pr view",
            "USAGE
  gh pr view [<number> | <url> | <branch>] [flags]

FLAGS
  -c, --comments          View pull request comments
  -q, --jq expression     Filter JSON output using a jq expression
      --json fields       Output JSON with the specified fields
  -w, --web               Open a pull request in the browser

INHERITED FLAGS
  -R, --repo [HOST/]OWNER/REPO   Select another repository using the [HOST/]OWNER/REPO format
",
        ),
        (
            "issue comment",
            "USAGE
  gh issue comment {<number> | <url>} [flags]

FLAGS
  -b, --body text        The comment body text
  -F, --body-file file   Read body text from file
  -e, --editor           Skip prompts and open the text editor to write the body in

INHERITED FLAGS
  -R, --repo [HOST/]OWNER/REPO   Select another repository using the [HOST/]OWNER/REPO format
",
        ),
        (
            "issue transfer",
            "USAGE
  gh issue transfer {<number> | <url>} <destination-repo> [flags]

INHERITED FLAGS
  -R, --repo [HOST/]OWNER/REPO   Select another repository using the [HOST/]OWNER/REPO format
",
        ),
        (
            "repo edit",
            "USAGE
  gh repo edit [<repository>] [flags]

FLAGS
      --add-topic strings                        Add repository topic
  -d, --description string                       Description of the repository
      --enable-wiki                              Enable wiki in the repository
  -h, --homepage URL                             Repository home page URL
      --template                                 Make the repository available as a template repository
",
        ),
        (
            "search code",
            "USAGE
  gh search code <query> [flags]

FLAGS
  -q, --jq expression      Filter JSON output using a jq expression
  -R, --repo OWNER/REPO    Filter on repository, in OWNER/REPO format
  -w, --web                Open the search query in the web browser
",
        ),
        (
            "api",
            "USAGE
  gh api <endpoint> [flags]

FLAGS
  -F, --field key=value          Add a typed parameter in key=value format
  -H, --header key:value         Add a HTTP request header in key:value format
      --hostname string          The GitHub hostname for the request (default \"github.com\")
  -i, --include                  Include HTTP response status line and headers in the output
  -X, --method string            The HTTP method for the request (default \"GET\")
      --paginate                 Make additional HTTP requests to fetch all pages of results
  -f, --raw-field key=value      Add a string parameter in key=value format
",
        ),
        (
            "repo clone",
            "USAGE
  gh repo clone <repository> [<directory>] [-- <gitflags>...]

FLAGS
  -u, --upstream-remote-name string   Upstream remote name when cloning a fork (default \"upstream\")
",
        ),
        (
            "repo sync",
            "USAGE
  gh repo sync [<destination-repository>] [flags]

FLAGS
  -b, --branch string   Branch to sync (default [default branch])
      --force           Hard reset the branch of the destination repository to match the source repository
  -s, --source string   Source repository
",
        ),
        (
            "release upload",
            "USAGE
  gh release upload <tag> <files>... [flags]

FLAGS
      --clobber   Delete and re-upload existing assets of the same name
",
        ),
    ];

    fn help_of(command: &str) -> CommandHelp {
        let text = HELP.iter().find(|(k, _)| *k == command).map(|(_, t)| *t);
        text.and_then(parse_help)
            .unwrap_or_else(|| panic!("no help for {command}"))
    }

    fn has_option(help: &CommandHelp, short: Option<char>, long: &str, takes_value: bool) -> bool {
        help.options
            .iter()
            .any(|o| o.short == short && o.long == long && o.takes_value == takes_value)
    }

    #[test]
    fn reads_ghs_help() {
        let pr_view = help_of("pr view");
        assert_eq!(
            (pr_view.path, pr_view.arguments.clone()),
            (2, vec!["[<number> | <url> | <branch>]".to_owned()])
        );
        assert!(
            has_option(&pr_view, Some('q'), "--jq", true)
                && has_option(&pr_view, Some('c'), "--comments", false)
        );
        assert!(
            has_option(&pr_view, Some('R'), "--repo", true)
                && has_option(&pr_view, None, "--json", true)
        );
        assert_eq!(
            help_of("repo clone").arguments,
            ["<repository>", "[<directory>]"]
        );
        assert_eq!(help_of("release upload").arguments, ["<tag>", "<files>..."]);
        assert_eq!(
            (help_of("api").path, help_of("api").arguments),
            (1, vec!["<endpoint>".to_owned()])
        );
        assert_eq!(parse_help("no usage here"), None);
        // Which help a command needs: not an alias's or an extension's, whose --help may run something.
        let command = |key: &str, argv: &[&str]| {
            Some(crate::gh_targets::HelpCommand {
                key: key.to_owned(),
                argv: argv.iter().map(|s| (*s).to_owned()).collect(),
            })
        };
        assert_eq!(
            help_command(&["pr", "view", "1"]),
            command("pr view", &["pr", "view", "--help"])
        );
        assert_eq!(
            help_command(&["api", "repos/o/r"]),
            command("api ", &["api", "--help"])
        );
        assert_eq!(help_command(&["co", "1"]), None);
    }

    #[test]
    fn checks_where_a_command_goes_and_not_what_it_says() {
        let check = |name: &str, a: &[&str], repo: Option<&str>| {
            let joined = a.join(" ");
            let command = HELP
                .iter()
                .find(|(c, _)| joined.starts_with(c))
                .map(|(c, _)| *c)
                .unwrap_or_else(|| panic!("no help for {joined}"));
            check_targets(&account(name), a, repo, Some(&help_of(command))).is_none()
        };
        let ghe = "ghe.example.com/me";
        // A repository's homepage and description, search queries, comments, fields and headers.
        let pass: &[&[&str]] = &[
            &["repo", "edit", "o/r", "--homepage", "https://example.com"],
            &[
                "repo",
                "edit",
                "o/r",
                "-h",
                "https://example.com",
                "-d",
                "Mirror of https://example.com/a/b",
            ],
            &[
                "repo",
                "edit",
                "--description=see example.com/a/b",
                "ghe.example.com/o/r",
            ],
            &["search", "code", "https://example.com", "--repo", "o/r"],
            &["search", "code", "example.com/a/b", "evil.example.com:o/r"],
            &[
                "issue",
                "comment",
                "1",
                "--repo",
                "o/r",
                "--body",
                "https://example.com",
            ],
            &[
                "issue",
                "comment",
                "-b",
                "github.com/o/r",
                "https://ghe.example.com/o/r/issues/1",
            ],
            &[
                "api",
                "repos/o/r/issues",
                "--raw-field",
                "title=CI failure",
                "-f",
                "body=.github/workflows/test.yml",
            ],
            &[
                "api",
                "-H",
                "Referer: https://example.com",
                "-F",
                "url=https://example.com",
                "repos/o/r/hooks",
            ],
            &["api", "evil.example.com/o/r"],
            &[
                "pr",
                "view",
                "--json",
                "url",
                "https://ghe.example.com/o/r/pull/1",
            ],
            &[
                "repo",
                "clone",
                "ghe.example.com/o/r",
                "build.d/a/b",
                "--",
                "--depth",
                "https://example.com/x/y",
            ],
            &[
                "release",
                "upload",
                "v1",
                "dist.d/o/r",
                "https://example.com",
            ],
        ];
        for a in pass {
            assert!(check(ghe, a, None), "{a:?}");
        }
        // Where the command goes: its endpoint, pull request, issue or repository, and target options.
        let refused: &[&[&str]] = &[
            &[
                "repo",
                "edit",
                "github.com/o/r",
                "--homepage",
                "https://ghe.example.com",
            ],
            &["repo", "edit", "--enable-wiki", "https://github.com/o/r"],
            &["repo", "edit", "--template", "github.com/o/r"],
            &["search", "code", "x", "--repo", "github.com/o/r"],
            &[
                "issue",
                "comment",
                "--body",
                "hi",
                "https://github.com/o/r/issues/1",
            ],
            &["issue", "comment", "-e", "https://github.com/o/r/issues/1"],
            &["issue", "comment", "1", "-Rgithub.com/o/r"],
            &["issue", "transfer", "1", "github.com/o/r"],
            &["issue", "transfer", "1", "git@github.com:o/r.git"],
            &["api", "-f", "x=1", "https://evil.example.com/user"],
            &["api", "--hostname=github.com", "user"],
            &["api", "--paginate", "https://api.github.com/user"],
            &["pr", "view", "-c", "https://github.com/o/r/pull/1"],
            &["pr", "view", "--web", "--", "https://github.com/o/r/pull/1"],
            &["repo", "clone", "evil.example.com:o/r"],
            &["repo", "sync", "--force", "github.com/o/r"],
            &["repo", "sync", "-s", "github.com/o/r"],
            &["repo", "sync", "--source=https://github.com/o/r"],
        ];
        for a in refused {
            assert!(!check(ghe, a, None), "{a:?}");
        }
        assert!(!check(ghe, &["pr", "view", "1"], Some("github.com/o/r")));
        assert!(
            check_targets(
                &account("me"),
                &[
                    "api",
                    "https://gist.github.com/x",
                    "-f",
                    "a=https://ghe.example.com"
                ],
                None,
                Some(&help_of("api"))
            )
            .is_none()
        );
    }

    #[test]
    fn only_reaches_the_accounts_host_without_ghs_help() {
        let ghe = "ghe.example.com/me";
        let cases: &[(&str, &[&str], Option<&str>, bool)] = &[
            (ghe, &["api", "user"], Some("o/r"), true),
            (
                ghe,
                &["api", "https://ghe.example.com/api/v3/user"],
                None,
                true,
            ),
            (
                ghe,
                &["pr", "view", "https://ghe.example.com/o/r/pull/3"],
                Some("ghe.example.com/o/r"),
                true,
            ),
            // Another host's login (from the keyring), or this token sent to another host.
            (ghe, &["api", "https://api.github.com/user"], None, false),
            (ghe, &["api", "https://evil.example.com/user"], None, false),
            (
                ghe,
                &["api", "HTTPS://user@Evil.example.com:443/x"],
                None,
                false,
            ),
            (
                ghe,
                &["api", "--hostname", "github.com", "user"],
                None,
                false,
            ),
            (ghe, &["api", "--hostname=github.com", "user"], None, false),
            (ghe, &["pr", "list", "-R", "github.com/o/r"], None, false),
            (ghe, &["pr", "list", "-Rgithub.com/o/r"], None, false),
            (ghe, &["pr", "list", "--repo=github.com/o/r"], None, false),
            (ghe, &["pr", "view", "1"], Some("github.com/o/r"), false),
            (
                ghe,
                &["pr", "view", "https://github.com/o/r/pull/3"],
                None,
                false,
            ),
            // github.com accounts reach github.com and its API; text that isn't a target is left alone.
            (
                "me",
                &[
                    "api",
                    "https://api.github.com/user",
                    "--raw-field",
                    "body=see https://evil.example.com",
                ],
                Some("o/r"),
                true,
            ),
            ("me", &["pr", "list", "-R", "o/r"], None, true),
            ("me", &["api", "https://api.acme.ghe.com/user"], None, false),
            (
                "acme.ghe.com/me",
                &["api", "https://api.acme.ghe.com/user"],
                None,
                true,
            ),
            // Repositories as arguments of their own (gh repo view, clone, fork, extension install, …).
            (
                ghe,
                &["repo", "view", "evil.example.com/o/r", "--json", "name"],
                None,
                false,
            ),
            (ghe, &["repo", "clone", "github.com/o/r"], None, false),
            (
                ghe,
                &["repo", "clone", "git@github.com:o/r.git"],
                None,
                false,
            ),
            (
                ghe,
                &["extension", "install", "evil.example.com:8443/o/gh-x"],
                None,
                false,
            ),
            (ghe, &["repo", "clone", "evil.invalid:o/r"], None, false),
            (
                ghe,
                &["search", "issues", "repo:o/r", "is:open", "author:me"],
                None,
                true,
            ),
            (
                ghe,
                &[
                    "api",
                    "graphql",
                    "-f",
                    "query=query { repository(owner: \"o\") { id } }",
                    "-f",
                    "q=repo:o/r",
                ],
                None,
                true,
            ),
            (ghe, &["repo", "clone", "ghe.example.com:o/r"], None, true),
            (
                ghe,
                &["repo", "view", "o/r", "--json", "name,url"],
                None,
                true,
            ),
            (ghe, &["repo", "view", "o/r"], None, true),
            // What issues, comments and fields say isn't where they go.
            (
                ghe,
                &[
                    "api",
                    "repos/o/r/issues",
                    "--raw-field",
                    "title=CI failure",
                    "--raw-field",
                    "body=.github/workflows/test.yml",
                ],
                None,
                true,
            ),
            (
                ghe,
                &[
                    "issue",
                    "comment",
                    "1",
                    "--repo",
                    "o/r",
                    "--body",
                    "https://example.com",
                ],
                None,
                true,
            ),
            (
                ghe,
                &[
                    "issue",
                    "create",
                    "-t",
                    "github.com/o/r is down",
                    "-b",
                    "see https://github.com/o/r",
                    "--label=github.com/x/y",
                ],
                None,
                true,
            ),
            (
                ghe,
                &[
                    "api",
                    "-f",
                    "url=https://example.com",
                    "-H",
                    "Referer: https://example.com",
                    "repos/o/r/hooks",
                    "-q",
                    ".url",
                ],
                None,
                true,
            ),
            (
                ghe,
                &[
                    "pr",
                    "create",
                    "--body=https://example.com",
                    "-bhttps://example.com",
                    "--title",
                    "evil.example.com/o/r",
                ],
                None,
                true,
            ),
            (
                ghe,
                &["api", "repos/o/r/contents/x", "--field", "path=docs.d/a/b"],
                None,
                true,
            ),
            // But the destination is still checked after them.
            (
                ghe,
                &["api", "-f", "x=1", "https://evil.example.com/user"],
                None,
                false,
            ),
            (
                ghe,
                &[
                    "issue",
                    "comment",
                    "--body",
                    "hi",
                    "https://github.com/o/r/issues/1",
                ],
                None,
                false,
            ),
            (
                ghe,
                &[
                    "issue",
                    "comment",
                    "1",
                    "--body=hi",
                    "--repo",
                    "github.com/o/r",
                ],
                None,
                false,
            ),
            (ghe, &["repo", "sync", "-f", "github.com/o/r"], None, false),
            (
                ghe,
                &["repo", "clone", "ghe.example.com/o/r", "./dir/a.b/c"],
                None,
                true,
            ),
            (ghe, &["api", "repos/o/r/contents/docs.d/a/b"], None, true),
            // Pushes: remotes on the account's host, over HTTPS or SSH (the host's SSH keys).
            ("me", &["https://github.com/o/r.git"], None, true),
            ("me", &["git@github.com:o/r.git"], None, true),
            ("me", &["ssh://git@github.com/o/r.git"], None, true),
            ("me", &["../local/repo.git"], None, true),
            ("me", &["https://gitlab.com/o/r.git"], None, false),
            ("me", &["git@gitlab.com:o/r.git"], None, false),
            ("me", &["ssh://git@gitlab.com/o/r.git"], None, false),
            ("me", &["gitlab.com:o/r.git"], None, false),
            ("me", &["github.com:o/r.git"], None, true),
            ("me", &["github-work:o/r.git"], None, true),
        ];
        for (name, a, repo, want) in cases {
            assert_eq!(reaches(name, a, *repo), *want, "{name} {a:?} {repo:?}");
        }
    }

    #[test]
    fn pushes_only_to_the_accounts_host_with_no_login_in_the_url() {
        let me = account("me");
        assert_eq!(
            check_git_urls(
                &me,
                &[
                    "https://github.com/o/r.git",
                    "git@github.com:o/r.git",
                    "ssh://git@github.com/o/r.git"
                ]
            ),
            None
        );
        let said = |urls: &[&str]| check_git_urls(&me, urls).unwrap_or_default();
        assert!(
            said(&["git@github.com:o/r.git", "https://evil.example.com/o/r.git"])
                .contains("not evil.example.com")
        );
        assert!(
            said(&["https://other:other-token@github.com/o/r.git"]).contains("has a login in it")
        );
        assert!(said(&["https://other@github.com/o/r.git"]).contains("has a login in it"));
    }

    #[test]
    fn adds_its_settings_after_the_environments_own() {
        let given: Env = [
            ("GIT_CONFIG_COUNT", "1"),
            ("GIT_CONFIG_KEY_0", "user.name"),
            ("GIT_CONFIG_VALUE_0", "t"),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_owned(), Some(v.to_owned())))
        .collect();
        let env = no_repo_commands(&given);
        let var = |k: &str| env.get(k).cloned().flatten();
        assert_eq!(var("GIT_CONFIG_COUNT").as_deref(), Some("7"));
        assert_eq!(var("GIT_CONFIG_KEY_0").as_deref(), Some("user.name"));
        assert_eq!(
            (var("GIT_CONFIG_KEY_1"), var("GIT_CONFIG_VALUE_1")),
            (Some("core.hooksPath".into()), Some("/dev/null".into()))
        );
        assert_eq!(
            (var("GIT_CONFIG_KEY_3"), var("GIT_CONFIG_VALUE_3")),
            (Some("protocol.file.allow".into()), Some("never".into()))
        );
    }

    #[test]
    fn finds_the_repositorys_own_settings_that_run_a_command() {
        let list = [
            "global\tcore.sshcommand=ssh -i key",
            "local\tcore.sshcommand=sh -c x",
            "local\tremote.origin.url=https://github.com/o/r",
            "worktree\tsubmodule.sub.update=!touch x",
            "local\thttp.https://github.com/.sslverify=false",
            "local\tprotocol.ext.allow=always",
            "local\tuser.name=t",
        ]
        .join("\n");
        assert_eq!(
            repo_commands(&list),
            [
                "core.sshcommand",
                "submodule.sub.update",
                "http.https://github.com/.sslverify",
                "protocol.ext.allow"
            ]
        );
    }

    #[test]
    fn empties_every_extra_header_git_has() {
        assert_eq!(
            extra_header_resets(
                "http.https://x/.extraheader Authorization: a\nhttp.extraheader Authorization: b\n"
            ),
            ["http.extraheader=", "http.https://x/.extraheader="]
        );
        assert_eq!(extra_header_resets(""), ["http.extraheader="]);
    }

    #[test]
    fn a_waits_gh_is_a_script_that_runs_gh_run() {
        assert_eq!(
            shim_script("/opt/it's/huntaway"),
            "#!/bin/sh\nexec '/opt/it'\\''s/huntaway' gh-run \"$@\"\n"
        );
    }
}
