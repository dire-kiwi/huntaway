//! Where a gh command goes: the hosts and repositories its arguments name, read with the help of gh's own help
//! (docs/plan/inventory/03-mcp.md 2.10, "Targets on other hosts are refused"). From huntaway's mcp/gh_mcp/targets.ts
//! and `url_host` of mcp/gh_mcp/env.ts. No I/O: the board and `gh-run` read gh's help themselves (`help_command` says
//! which) and keep it.

use crate::js;
use crate::keys::ascii_lower;

/// The host of a URL (`https://`, `ssh://`, …), lowercase; none for anything else.
pub fn url_host(given: &str) -> Option<String> {
    let s = ascii_lower(js::trim(given));
    let i = s.find("://")?;
    let scheme = &s[..i];
    let rest = &s[i + 3..];
    if scheme.is_empty()
        || !scheme
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "+.-".contains(c))
    {
        return None;
    }
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host = authority.rsplit('@').next().unwrap_or("");
    Some(host.split(':').next().unwrap_or("").to_owned())
}

/// A repository's host, given as `HOST/OWNER/REPO` or a URL (`OWNER/REPO` has none). As given (`HOST` isn't
/// lowercased), as the TypeScript has it.
pub fn repo_host(r: &str) -> Option<String> {
    let parts: Vec<&str> = js::trim(r).split('/').collect();
    if parts.len() == 3 {
        return Some(parts[0].to_owned());
    }
    url_host(r)
}

/// gh options whose value is where a command goes: a host, or a repository (see `repo_host`).
const TARGET_OPTIONS: &[&str] = &["--hostname", "--repo", "--source", "--branch-repo"];

fn starts_with_any(s: &str, cs: &str) -> bool {
    s.chars().next().is_some_and(|c| cs.contains(c))
}

fn words_of(s: &str) -> Vec<&str> {
    s.split(js::is_ws).filter(|w| !w.is_empty()).collect()
}

/// An option in gh's help: its short name, its long name, and whether it takes a value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HelpOption {
    pub short: Option<char>,
    pub long: String,
    pub takes_value: bool,
}

/// What gh's help says about one of its commands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommandHelp {
    /// How many words name it (`pr view` is two).
    pub path: usize,
    pub options: Vec<HelpOption>,
    /// Its arguments as its usage has them (`[<number> | <url> | <branch>]`, `<files>...`).
    pub arguments: Vec<String>,
}

/// `gh <command> --help`, read; none when it has no usage.
pub fn parse_help(help: &str) -> Option<CommandHelp> {
    let lines: Vec<&str> = help.split('\n').collect();
    let at = lines.iter().position(|l| js::trim(l) == "USAGE")?;
    let line = js::trim(lines.get(at + 1)?);
    let usage = line.strip_prefix("gh ")?;
    let words = words_of(usage);
    let path = words
        .iter()
        .take_while(|w| !starts_with_any(w, "<[{"))
        .count();
    let rest = words[path..].join(" ");
    // Its groups at the top level, `[<number> | <url>]`, `<files>...`, up to `[flags]` and `--`.
    let mut arguments = Vec::new();
    let mut group = String::new();
    let mut depth = 0i32;
    for c in rest.chars().chain([' ']) {
        if "[{<".contains(c) {
            depth += 1;
        } else if "]}>".contains(c) {
            depth -= 1;
        }
        if c == ' ' && depth == 0 {
            let g = std::mem::take(&mut group);
            if g == "[flags]" || g.starts_with("[--") || g == "--" {
                break;
            }
            if !g.is_empty() {
                arguments.push(g);
            }
        } else {
            group.push(c);
        }
    }
    let mut options = Vec::new();
    for raw in &lines {
        let l = js::trim_start(raw);
        if !l.starts_with('-') {
            continue;
        }
        // `-q, --jq expression   Filter …`: its names, then its value's, before the description.
        let ws = words_of(l.split("  ").next().unwrap_or(""));
        let names: Vec<&str> = ws
            .iter()
            .map(|w| w.trim_end_matches(','))
            .take_while(|n| n.starts_with('-'))
            .collect();
        let Some(long) = names.iter().find(|n| n.starts_with("--")) else {
            continue;
        };
        let short = names
            .iter()
            .find(|n| !n.starts_with("--"))
            .and_then(|s| s.chars().nth(1));
        options.push(HelpOption {
            short,
            long: (*long).to_owned(),
            takes_value: ws.len() > names.len(),
        });
    }
    Some(CommandHelp {
        path,
        options,
        arguments,
    })
}

/// The hosts `args` (gh's arguments, the command first) name where the command goes, by its help.
pub fn help_targets<S: AsRef<str>>(help: &CommandHelp, args: &[S]) -> Vec<String> {
    let mut hosts: Vec<String> = Vec::new();
    let mut target_option = |long: &str, value: &str| {
        if long == "--hostname" {
            hosts.push(ascii_lower(js::trim(value)));
        } else if TARGET_OPTIONS.contains(&long)
            && let Some(h) = repo_host(value)
        {
            hosts.push(h);
        }
    };
    let arg = |i: usize| args.get(i).map(AsRef::as_ref);
    let mut i = 0;
    let mut dashes = false;
    let mut positional: Vec<&str> = Vec::new();
    while i < args.len() {
        let a = args[i].as_ref();
        i += 1;
        if dashes || !a.starts_with('-') || a == "-" {
            positional.push(a);
            continue;
        }
        if a == "--" {
            dashes = true;
        } else if let Some(long) = a.strip_prefix("--") {
            let (name, attached) = match long.find('=') {
                Some(eq) => (format!("--{}", &long[..eq]), Some(&long[eq + 1..])),
                None => (a.to_owned(), None),
            };
            let takes = help.options.iter().any(|o| o.long == name && o.takes_value);
            let value = attached.or(if takes { arg(i) } else { None });
            if takes && attached.is_none() {
                i += 1;
            }
            if let Some(value) = value {
                target_option(&name, value);
            }
        } else {
            // A cluster of short options: the first taking a value takes the rest, or the next word.
            for (here, c) in a.char_indices().skip(1) {
                let Some(opt) = help.options.iter().find(|o| o.short == Some(c)) else {
                    continue;
                };
                if !opt.takes_value {
                    continue;
                }
                let rest = &a[here + c.len_utf8()..];
                let value = if rest.is_empty() {
                    i += 1;
                    arg(i - 1)
                } else {
                    Some(rest.strip_prefix('=').unwrap_or(rest))
                };
                if let Some(value) = value {
                    target_option(&opt.long, value);
                }
                break;
            }
        }
    }
    let last = help.arguments.last().filter(|l| l.ends_with("..."));
    for (words, a) in positional.iter().skip(help.path).enumerate() {
        let Some(g) = help.arguments.get(words).or(last) else {
            continue;
        };
        let argument = ascii_lower(g);
        let repository = argument.contains("repo");
        if (repository || argument.contains("url") || argument.contains("endpoint"))
            && let Some(h) =
                url_host(a).or_else(|| if repository { positional_host(a) } else { None })
        {
            hosts.push(h);
        }
    }
    hosts
}

/// The top-level commands of gh whose help is read (not aliases or extensions, whose `--help` may run something).
const GH_COMMANDS: &[&str] = &[
    "agent-task",
    "api",
    "attestation",
    "auth",
    "browse",
    "cache",
    "codespace",
    "cs",
    "discussion",
    "extension",
    "ext",
    "gist",
    "gpg-key",
    "issue",
    "label",
    "org",
    "pr",
    "project",
    "release",
    "repo",
    "ruleset",
    "run",
    "search",
    "secret",
    "ssh-key",
    "status",
    "variable",
    "workflow",
];

/// The gh command whose help some arguments need: its key for a cache, and gh's arguments for it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HelpCommand {
    pub key: String,
    pub argv: Vec<String>,
}

/// The gh command whose help `args` needs (`gh pr view --help`), if gh has one.
pub fn help_command<S: AsRef<str>>(args: &[S]) -> Option<HelpCommand> {
    let command = args.first()?.as_ref();
    if !GH_COMMANDS.contains(&command) {
        return None;
    }
    let sub = args
        .get(1)
        .map(AsRef::as_ref)
        .filter(|s| !s.is_empty() && s.chars().all(|c| c.is_ascii_lowercase() || c == '-'));
    let mut argv = vec![command.to_owned()];
    argv.extend(sub.map(str::to_owned));
    argv.push("--help".to_owned());
    Some(HelpCommand {
        key: format!("{command} {}", sub.unwrap_or("")),
        argv,
    })
}

/// The variables gh's help is read with.
pub const HELP_ENV: &[(&str, &str)] = &[("GH_NO_UPDATE_NOTIFIER", "1"), ("NO_COLOR", "1")];

/// gh's options whose values are content (texts, fields, headers, output formats), not where the command goes: long
/// ones, short ones in any command, and short ones in `gh api`'s (where `-f` is `--raw-field`; elsewhere it may be a
/// flag without a value, such as `--force`).
const CONTENT_OPTIONS: &[&str] = &[
    "--body",
    "--body-file",
    "--title",
    "--field",
    "--raw-field",
    "--header",
    "--jq",
    "--template",
    "--input",
    "--notes",
    "--notes-file",
    "--subject",
    "--search",
    "--label",
    "--add-label",
    "--remove-label",
];
const CONTENT_SHORT: &str = "btqF";
const API_CONTENT_SHORT: &str = "fH";

/// How many arguments a content option at `arg` takes up (two when its value is the next one), if it is one.
fn content_option(arg: &str, api: bool) -> Option<usize> {
    if let Some(long) = arg.strip_prefix("--") {
        let eq = long.find('=');
        let name = &long[..eq.unwrap_or(long.len())];
        return CONTENT_OPTIONS
            .contains(&format!("--{name}").as_str())
            .then_some(if eq.is_some() { 1 } else { 2 });
    }
    let letter = arg.strip_prefix('-')?.chars().next()?;
    let short = CONTENT_SHORT.contains(letter) || (api && API_CONTENT_SHORT.contains(letter));
    short.then_some(if arg.chars().count() == 2 { 2 } else { 1 })
}

/// The hosts a gh command's arguments name, read without its help: `--hostname`, `--repo`'s host, and every other
/// argument's that's a URL or a repository on a host of its own, but the values of content options.
pub fn fallback_targets<S: AsRef<str>>(args: &[S]) -> Vec<String> {
    let mut hosts = Vec::new();
    let api = args.first().is_some_and(|a| a.as_ref() == "api");
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_ref();
        // Texts, fields and the like aren't where the command goes, whatever is in them.
        if let Some(taken) = content_option(a, api) {
            i += taken;
            continue;
        }
        let value = |flag: &str| -> Option<&str> {
            let v = a.strip_prefix(flag)?;
            if v.is_empty() {
                return args.get(i + 1).map(AsRef::as_ref);
            }
            if let Some(v) = v.strip_prefix('=') {
                return Some(v);
            }
            if flag.starts_with("--") {
                None
            } else {
                Some(v)
            }
        };
        if let Some(h) = value("--hostname") {
            hosts.push(h.to_owned());
        } else if let Some(r) = value("--repo").or_else(|| value("-R")) {
            hosts.extend(repo_host(r));
        } else {
            hosts.extend(url_host(a).or_else(|| positional_host(a)));
        }
        i += 1;
    }
    hosts
}

/// The host an argument of a gh command (or a push URL) names when it's a repository on a host of its own:
/// `HOST/OWNER/REPO[/…]` (a host has a `.` or a port in it, so `OWNER/REPO` and API paths don't count), or
/// `[USER@]HOST:PATH` as git has it. Without a user, the host needs a `.`, so search qualifiers (`repo:o/r`, `is:open`)
/// and SSH aliases (`github-work:o/r`, the host's own way to pick an SSH identity) don't count.
pub fn positional_host(arg: &str) -> Option<String> {
    if starts_with_any(arg, "-./~") || arg.chars().any(js::is_ws) {
        return None;
    }
    if let Some(colon) = arg.find(':')
        && !arg[..colon].contains('/')
    {
        let user_host = &arg[..colon];
        let (user, host) = match user_host.rfind('@') {
            Some(at) => (Some(&user_host[..at]), &user_host[at + 1..]),
            None => (None, user_host),
        };
        let hostname = !host.is_empty()
            && host
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-');
        return (hostname && (user.is_some() || host.contains('.'))).then(|| ascii_lower(host));
    }
    let parts: Vec<&str> = arg.split('/').collect();
    let host = parts[0];
    let hostname = host
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || ".-:".contains(c));
    (hostname
        && parts.len() >= 3
        && !parts[1].is_empty()
        && !parts[2].is_empty()
        && (host.contains('.') || host.contains(':')))
    .then(|| ascii_lower(host.split(':').next().unwrap_or("")))
}
