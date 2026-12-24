//! What the board knows of `gh`: whose account a command acts as, which hosts it would reach, and what agents may not
//! run. An account's token reaches `gh` and git in ways that nothing else reads.

use std::collections::BTreeSet;
use std::sync::LazyLock;

use regex::Regex;

pub const ACCOUNT_ENV: &str = "HUNTAWAY_GH_ACCOUNT";
pub const GH_BIN_ENV: &str = "HUNTAWAY_GH_BIN";
pub const GH_CONFIG_ROOT_ENV: &str = "HUNTAWAY_GH_CONFIG_ROOT";
pub const GIT_TOKEN_ENV: &str = "HUNTAWAY_GH_GIT_TOKEN";
pub const TOKEN_VARS: [&str; 4] = ["GH_TOKEN", "GITHUB_TOKEN", "GH_ENTERPRISE_TOKEN", "GITHUB_ENTERPRISE_TOKEN"];
pub const GH_FIXED_ENV: [(&str, &str); 5] =
    [("GH_PROMPT_DISABLED", "1"), ("GH_PAGER", "cat"), ("GH_NO_UPDATE_NOTIFIER", "1"), ("NO_COLOR", "1"), ("GIT_TERMINAL_PROMPT", "0")];

/// What a program is run with: each variable's value, or that it isn't there.
pub type Env = Vec<(String, Option<String>)>;
pub fn set(env: &mut Env, name: &str, value: impl Into<Option<String>>) {
    env.push((name.to_owned(), value.into()));
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Account {
    pub host: String,
    pub login: String,
}
impl Account {
    pub fn parse(given: &str) -> Option<Self> {
        let s = given.trim();
        let (host, login) = s.split_once('/').unwrap_or(("github.com", s));
        let word = |c: char| c.is_ascii_alphanumeric() || c == '_';
        let of_host = |c: char| c.is_ascii_alphanumeric() || ".:-".contains(c);
        let is_login = login.starts_with(word) && login.len() <= 100 && login.chars().all(|c| word(c) || c == '-');
        let is_host = host.starts_with(|c: char| c.is_ascii_alphanumeric() || c == ':') && host.chars().all(of_host);
        (is_login && is_host).then(|| Self { host: host.to_ascii_lowercase(), login: login.to_owned() })
    }
    pub fn name(&self) -> String {
        if self.host == "github.com" { self.login.clone() } else { format!("{}/{}", self.host, self.login) }
    }
    fn owns(&self, host: &str) -> bool {
        let host = host.to_ascii_lowercase();
        host == self.host || ["api.", "uploads.", "gist."].iter().any(|p| host.strip_prefix(p) == Some(&self.host))
    }
    pub fn token_args(&self) -> [String; 4] {
        ["auth".into(), "token".into(), format!("--hostname={}", self.host), format!("--user={}", self.login)]
    }
    pub fn not_signed_in(&self, stderr: &str) -> String {
        let host = if self.host == "github.com" { String::new() } else { format!(" --hostname {}", self.host) };
        format!(
            "the GitHub account {} isn't signed in to gh on this host ({}). Sign in to it with `gh auth login{host}`, or pick another account in the profile's or project's settings.",
            self.name(),
            stderr.trim()
        )
    }
    pub fn hosts_yml(&self, token: &str) -> String {
        let quoted = |s: &str| serde_json::Value::from(s).to_string();
        let (host, login, token) = (quoted(&self.host), quoted(&self.login), quoted(token));
        format!(
            "{host}:\n    users:\n        {login}:\n            oauth_token: {token}\n    oauth_token: {token}\n    user: {login}\n    git_protocol: https\n"
        )
    }
    /// What `gh` acts as this account with, whose login is in `dir`.
    pub fn env(&self, dir: &str) -> Env {
        let mut env = without_tokens();
        set(&mut env, "GH_REPO", None);
        set(&mut env, "GH_CONFIG_DIR", dir.to_owned());
        set(&mut env, "GH_HOST", self.host.clone());
        if cfg!(target_os = "linux") {
            // It would ask the user's keyring otherwise.
            set(&mut env, "DBUS_SESSION_BUS_ADDRESS", "disabled:".to_owned());
        }
        env
    }
    /// Git's settings for it to take the token from its environment, and from nowhere else.
    pub fn git_credentials(&self) -> [String; 2] {
        let key = format!("credential.https://{}.helper", self.host);
        [format!("{key}="), format!("{key}=!f() {{ test \"$1\" = get && echo username=x-access-token && echo \"password=${GIT_TOKEN_ENV}\"; }}; f")]
    }

    /// Why a command would reach a host that isn't the account's.
    pub fn check_targets(&self, args: &[String], repo: Option<&str>, help: Option<&Help>) -> Option<String> {
        let mut hosts: Vec<String> = repo.and_then(repo_host).into_iter().collect();
        hosts.extend(help.map_or_else(|| fallback_targets(args), |h| help_targets(h, args)));
        let other = hosts.iter().find(|h| !self.owns(h))?;
        Some(format!("this project's GitHub account is {}, so the gh tools only reach {}: not {other}", self.name(), self.host))
    }
    pub fn check_git_urls(&self, urls: &[String]) -> Option<String> {
        self.check_targets(urls, None, None).or_else(|| {
            let has_login = |url: &String| {
                let lower = url.trim().to_ascii_lowercase();
                let rest = lower.strip_prefix("https://").or_else(|| lower.strip_prefix("http://"));
                rest.is_some_and(|r| r.split(['/', '?', '#']).next().is_some_and(|authority| authority.contains('@')))
            };
            urls.iter().any(has_login).then(|| {
                format!("the remote URL has a login in it, which git would use instead of the GitHub account {}: remove it from the remote's URL", self.name())
            })
        })
    }
}

pub fn without_tokens() -> Env {
    TOKEN_VARS.iter().map(|v| ((*v).to_owned(), None)).collect()
}

/// Settings of git's as its environment gives them.
pub fn git_config(settings: &[String]) -> Env {
    let mut env = Env::new();
    for (n, s) in settings.iter().enumerate() {
        let (key, value) = s.split_once('=').unwrap_or((s, ""));
        set(&mut env, &format!("GIT_CONFIG_KEY_{n}"), key.to_owned());
        set(&mut env, &format!("GIT_CONFIG_VALUE_{n}"), value.to_owned());
    }
    set(&mut env, "GIT_CONFIG_COUNT", settings.len().to_string());
    env
}
/// Has git run nothing that a repository says, for these run outside an agent's sandbox.
pub fn no_repo_commands() -> Env {
    git_config(
        &[
            "core.hooksPath=/dev/null",
            "core.fsmonitor=false",
            "protocol.file.allow=never",
            "submodule.recurse=false",
            "push.recurseSubmodules=no",
            "fetch.recurseSubmodules=false",
        ]
        .map(str::to_owned),
    )
}
/// What of a repository's own settings can run a command, from `git config --show-scope --list`.
pub fn repo_commands(listed: &str) -> Vec<String> {
    static COMMANDS: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"^(core\.(sshcommand|gitproxy|askpass|alternaterefscommand)|credential\..*helper|remote\..*\.(receivepack|uploadpack|proxy|vcs)|http\..*(proxy|sslverify|sslcainfo|sslcapath)|protocol\.(.*\.)?allow|filter\..*\.(clean|smudge|process)|diff\.(.*\.textconv|external)|submodule\..*\.update|gpg\.(.*\.)?program|gpg\.ssh\.defaultkeycommand)$",
        )
        .expect("a pattern")
    });
    let mut out: Vec<String> = vec![];
    for (scope, setting) in listed.lines().filter_map(|l| l.split_once('\t')) {
        let key = setting.split('=').next().unwrap_or_default().to_lowercase();
        if matches!(scope, "local" | "worktree") && COMMANDS.is_match(&key) && !out.contains(&key) {
            out.push(key);
        }
    }
    out
}
pub fn repo_commands_refusal(set: &[String]) -> Option<String> {
    let it = if set.len() == 1 { "it" } else { "them" };
    (!set.is_empty()).then(|| {
        format!(
            "the repository's own git config sets {}, which can run a command or send git's traffic elsewhere, and these tools run git outside your sandbox, so they won't run there: unset {it} (git config --unset), or set {it} in the user's own config if they're the user's",
            set.join(", ")
        )
    })
}
/// Settings that take away the headers git would send, from `git config --get-regexp`.
pub fn header_resets(configured: &str) -> Vec<String> {
    let keys: BTreeSet<&str> = configured.lines().filter_map(|l| l.split(' ').next()).filter(|k| !k.is_empty()).chain(["http.extraheader"]).collect();
    keys.into_iter().map(|k| format!("{k}=")).collect()
}

pub fn url_host(given: &str) -> Option<String> {
    let s = given.trim().to_ascii_lowercase();
    let (scheme, rest) = s.split_once("://")?;
    if scheme.is_empty() || !scheme.chars().all(|c| c.is_ascii_alphanumeric() || "+.-".contains(c)) {
        return None;
    }
    let authority = rest.split(['/', '?', '#']).next()?;
    authority.rsplit('@').next()?.split(':').next().map(str::to_owned)
}
fn repo_host(repo: &str) -> Option<String> {
    match repo.trim().split('/').collect::<Vec<_>>()[..] {
        [host, _, _] => Some(host.to_owned()),
        _ => url_host(repo),
    }
}
/// The host an argument that isn't an option may name: `git@host:o/r`, `host/o/r`.
fn positional_host(arg: &str) -> Option<String> {
    if arg.starts_with(['-', '.', '/', '~']) || arg.contains(char::is_whitespace) {
        return None;
    }
    if let Some((user_host, _)) = arg.split_once(':').filter(|(before, _)| !before.contains('/')) {
        let (user, host) = user_host.rsplit_once('@').map_or((None, user_host), |(u, h)| (Some(u), h));
        let named = !host.is_empty() && host.chars().all(|c| c.is_ascii_alphanumeric() || ".-".contains(c));
        return (named && (user.is_some() || host.contains('.'))).then(|| host.to_ascii_lowercase());
    }
    let parts: Vec<&str> = arg.split('/').collect();
    let host = parts[0];
    let named = host.chars().all(|c| c.is_ascii_alphanumeric() || ".-:".contains(c)) && host.contains(['.', ':']);
    (named && parts.len() >= 3 && !parts[1].is_empty() && !parts[2].is_empty()).then(|| host.split(':').next().unwrap_or_default().to_ascii_lowercase())
}

/// What `gh`'s own help says of a command.
#[derive(Clone, Debug, PartialEq)]
pub struct Help {
    /// How many words its name has.
    path: usize,
    /// Its options: the short form, the long one, and whether it takes a value.
    options: Vec<(Option<char>, String, bool)>,
    arguments: Vec<String>,
}
impl Help {
    pub fn parse(help: &str) -> Option<Self> {
        let usage = help.lines().skip_while(|l| l.trim() != "USAGE").nth(1)?.trim().strip_prefix("gh ")?;
        let words: Vec<&str> = usage.split_whitespace().collect();
        let path = words.iter().take_while(|w| !w.starts_with(['<', '[', '{'])).count();
        let (mut arguments, mut group, mut depth) = (vec![], String::new(), 0);
        for c in words[path..].join(" ").chars().chain([' ']) {
            match c {
                '[' | '{' | '<' => depth += 1,
                ']' | '}' | '>' => depth -= 1,
                _ => {}
            }
            if c != ' ' || depth != 0 {
                group.push(c);
                continue;
            }
            if group == "[flags]" || group.starts_with("[--") || group == "--" {
                break;
            }
            if !group.is_empty() {
                arguments.push(std::mem::take(&mut group));
            }
        }
        let option = |line: &str| {
            let words: Vec<&str> = line.trim_start().strip_prefix('-').and(line.trim_start().split("  ").next())?.split_whitespace().collect();
            let names: Vec<&str> = words.iter().map(|w| w.trim_end_matches(',')).take_while(|n| n.starts_with('-')).collect();
            let long = names.iter().find(|n| n.starts_with("--"))?;
            let short = names.iter().find(|n| !n.starts_with("--")).and_then(|s| s.chars().nth(1));
            Some((short, (*long).to_owned(), words.len() > names.len()))
        };
        Some(Self { path, options: help.lines().filter_map(option).collect(), arguments })
    }
}

fn help_targets(help: &Help, args: &[String]) -> Vec<String> {
    let mut hosts = vec![];
    let mut option = |long: &str, value: Option<&str>| match (long, value) {
        ("--hostname", Some(v)) => hosts.push(v.trim().to_ascii_lowercase()),
        ("--repo" | "--source" | "--branch-repo", Some(v)) => hosts.extend(repo_host(v)),
        _ => {}
    };
    let (mut i, mut dashes, mut positional) = (0, false, vec![]);
    while let Some(a) = args.get(i) {
        i += 1;
        if dashes || !a.starts_with('-') || a == "-" {
            positional.push(a);
        } else if a == "--" {
            dashes = true;
        } else if a.starts_with("--") {
            let (name, attached) = a.split_once('=').map_or((a.as_str(), None), |(n, v)| (n, Some(v)));
            let takes = attached.is_none() && help.options.iter().any(|(_, long, value)| long == name && *value);
            option(name, attached.or_else(|| args.get(i).filter(|_| takes).map(String::as_str)));
            i += usize::from(takes);
        } else {
            for (at, c) in a.char_indices().skip(1) {
                let Some((_, long, _)) = help.options.iter().find(|(short, _, value)| *short == Some(c) && *value) else { continue };
                let rest = &a[at + c.len_utf8()..];
                if rest.is_empty() {
                    option(long, args.get(i).map(String::as_str));
                    i += 1;
                } else {
                    option(long, Some(rest.strip_prefix('=').unwrap_or(rest)));
                }
                break;
            }
        }
    }
    for (n, a) in positional.into_iter().skip(help.path).enumerate() {
        let Some(argument) = help.arguments.get(n).or_else(|| help.arguments.last().filter(|l| l.ends_with("..."))) else { continue };
        let argument = argument.to_ascii_lowercase();
        let is_repo = argument.contains("repo");
        if is_repo || argument.contains("url") || argument.contains("endpoint") {
            hosts.extend(url_host(a).or_else(|| if is_repo { positional_host(a) } else { None }));
        }
    }
    hosts
}

const GH_COMMANDS: &str = "agent-task api attestation auth browse cache codespace cs discussion extension ext gist gpg-key issue label org pr project release repo ruleset run search secret ssh-key status variable workflow";
/// The command that prints a command's help, by which it is known too.
pub fn help_command(args: &[String]) -> Option<Vec<String>> {
    let command = args.first().filter(|c| GH_COMMANDS.split(' ').any(|k| k == *c))?;
    let sub = args.get(1).filter(|s| !s.is_empty() && s.chars().all(|c| c.is_ascii_lowercase() || c == '-'));
    Some([command].into_iter().chain(sub).cloned().chain(["--help".to_owned()]).collect())
}

const CONTENT_OPTIONS: &str = "--body --body-file --title --field --raw-field --header --jq --template --input --notes --notes-file --subject --search --label --add-label --remove-label";
/// How many words an option with content of the user's takes, which names no host.
fn content_option(arg: &str, api: bool) -> Option<usize> {
    if arg.starts_with("--") {
        let (name, attached) = arg.split_once('=').map_or((arg, false), |(n, _)| (n, true));
        return CONTENT_OPTIONS.split(' ').any(|o| o == name).then_some(if attached { 1 } else { 2 });
    }
    let letter = arg.strip_prefix('-')?.chars().next()?;
    ("btqF".contains(letter) || (api && "fH".contains(letter))).then_some(if arg.chars().count() == 2 { 2 } else { 1 })
}
fn fallback_targets(args: &[String]) -> Vec<String> {
    let mut hosts = vec![];
    let api = args.first().is_some_and(|a| a == "api");
    let mut i = 0;
    while let Some(a) = args.get(i) {
        if let Some(taken) = content_option(a, api) {
            i += taken;
            continue;
        }
        let value = |flag: &str| {
            let v = a.strip_prefix(flag)?;
            if v.is_empty() {
                return args.get(i + 1).cloned();
            }
            v.strip_prefix('=').or_else(|| (!flag.starts_with("--")).then_some(v)).map(str::to_owned)
        };
        hosts.extend(value("--hostname").or_else(|| match value("--repo").or_else(|| value("-R")) {
            Some(repo) => repo_host(&repo),
            None => url_host(a).or_else(|| positional_host(a)),
        }));
        i += 1;
    }
    hosts
}

/// Why an agent may not run `gh` with these.
pub fn refuse(all: &[String]) -> Option<String> {
    let args: Vec<&str> = all.iter().map(String::as_str).skip_while(|a| matches!(*a, "--help" | "-h" | "--version")).collect();
    let (first, second) = (*args.first()?, args.get(1).copied().unwrap_or_default());
    if first.starts_with('-') {
        return Some(format!("put gh's command first, e.g. [\"release\", \"list\", {}]", serde_json::Value::from(first)));
    }
    if matches!(first, "alias" | "config") && second.starts_with('-') {
        return Some(format!("put the subcommand straight after \"{first}\""));
    }
    let what = match first {
        "auth" => "gh auth",
        _ if args.iter().any(|a| a.starts_with("--recurse-submodules")) => "--recurse-submodules",
        "extension" | "extensions" | "ext" => "gh extension",
        "alias" if matches!(second, "set" | "import" | "delete") => "changing gh's aliases",
        "config" if matches!(second, "set" | "clear-cache") => "changing gh's settings",
        "config" if args[1..].iter().any(|a| a.contains("oauth_token") || a.starts_with("-h") || a.starts_with("--host")) => "reading a host's gh settings",
        _ => return None,
    };
    Some(format!("{what} isn't available to agents; ask the user to run it"))
}

/// The `gh` a wait's command finds first, which runs the real one as the account.
pub fn shim_script(exe: &str) -> String {
    format!("#!/bin/sh\nexec '{}' gh-run \"$@\"\n", exe.replace('\'', "'\\''"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(s: &str) -> Vec<String> {
        s.split(' ').map(str::to_owned).collect()
    }

    #[test]
    fn an_account_reaches_its_own_host_only() {
        let me = Account::parse("me").unwrap();
        for ok in [
            "pr view 1",
            "api repos/o/r/pulls",
            "pr view https://github.com/o/r/pull/1",
            "repo clone git@github.com:o/r",
            "pr create --body see:a/b/c",
            "api -F q=https://x.com/a",
        ] {
            assert_eq!(me.check_targets(&args(ok), None, None), None, "{ok}");
        }
        for no in [
            "api --hostname evil.com x",
            "pr view https://evil.com/o/r/pull/1",
            "pr list -R evil.com/o/r",
            "repo clone git@evil.com:o/r",
            "pr list --repo=evil.com/o/r",
        ] {
            assert!(me.check_targets(&args(no), None, None).is_some(), "{no}");
        }
        assert!(me.check_targets(&args("pr list"), Some("ghe.io/o/r"), None).is_some());
        assert_eq!(me.check_git_urls(&["https://github.com/o/r".into()]), None);
        assert!(me.check_git_urls(&["https://x:y@github.com/o/r".into()]).is_some());
        assert_eq!(Account::parse("GHE.io/me").map(|a| a.name()).as_deref(), Some("ghe.io/me"));
        assert!(Account::parse("-me").is_none() && Account::parse("a b").is_none());
    }

    #[test]
    fn a_commands_help_says_which_arguments_name_a_host() {
        let help = "Clone\n\nUSAGE\n  gh repo clone <repository> [<directory>] [-- <gitflags>...]\n\nFLAGS\n  -u, --upstream-remote-name string   Name\n      --no-upstream   None\n  -R, --repo [HOST/]OWNER/REPO   Repo\n";
        let help = Help::parse(help).unwrap();
        assert_eq!((help.path, help.arguments.clone()), (2, vec!["<repository>".to_owned(), "[<directory>]".to_owned()]));
        assert_eq!(help.options[0], (Some('u'), "--upstream-remote-name".into(), true));
        assert!(!help.options[1].2);
        assert_eq!(help_targets(&help, &args("repo clone -u evil.com/a/b evil.org/o/r x.com/a/b")), ["evil.org"]);
        assert_eq!(help_targets(&help, &args("repo clone -Revil.com/a/b o/r")), ["evil.com"]);
    }

    #[test]
    fn what_agents_may_not_run() {
        for no in ["auth token", "extension install x", "alias set a b", "config get oauth_token", "-R x pr list", "pr checkout 1 --recurse-submodules"] {
            assert!(refuse(&args(no)).is_some(), "{no}");
        }
        for ok in ["pr list", "--version", "config get editor", "alias list"] {
            assert_eq!(refuse(&args(ok)), None, "{ok}");
        }
    }

    #[test]
    fn a_repositorys_own_commands_are_found() {
        let listed = "global\tcredential.helper=x\nlocal\tcore.sshCommand=ssh -i x\nlocal\tuser.name=a\nworktree\tfilter.lfs.clean=c";
        assert_eq!(repo_commands(listed), ["core.sshcommand", "filter.lfs.clean"]);
        assert_eq!(header_resets("http.https://x/.extraheader a b\n"), ["http.extraheader=", "http.https://x/.extraheader="]);
    }
}
