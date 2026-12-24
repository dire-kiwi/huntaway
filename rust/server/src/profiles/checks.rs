//! What a profile, an agent config and a project may be given.

use std::collections::HashSet;

use crate::contract::types::{ConflictReason, Profile, Reviewer};
use crate::error::{Res, conflict, invalid};
use crate::platform::config::expand;
use crate::platform::text::some;

pub const MAX_REVIEWERS: usize = 6;
const MAX_SKILLS: usize = 20;
const MAX_PROMPT: usize = 20_000;

/// Trimmed, and none when there is nothing left.
pub fn blank(v: Option<&String>) -> Option<String> {
    v.and_then(|t| some(t))
}
/// The same for a field that may have been left out.
pub fn blanked(v: &Option<Option<String>>) -> Option<Option<String>> {
    v.as_ref().map(|t| blank(t.as_ref()))
}

/// What the reviewers of a profile or a project are checked against.
pub struct Reviewing<'a> {
    /// Those it has: one with a config that is gone may stay.
    pub saved: Vec<&'a Reviewer>,
    pub configs: &'a HashSet<String>,
    /// Whether one that is only the defaults counts as none.
    pub defaults_too: bool,
}

pub fn reviewers(list: &[Reviewer], with: &Reviewing<'_>, summarizers: bool) -> Res<Vec<Reviewer>> {
    let what = if summarizers { "summarizers" } else { "reviewers" };
    let no = |why: String| Err(invalid(what, why));
    if list.len() > MAX_REVIEWERS {
        return no(format!("there can be at most {MAX_REVIEWERS} {what}"));
    }
    let mut out = Vec::new();
    for r in list {
        let prompt = blank(r.prompt.as_ref());
        if prompt.as_ref().is_some_and(|p| p.chars().count() > MAX_PROMPT) {
            return no(format!("a prompt can be at most {MAX_PROMPT} characters"));
        }
        let mut skills: Vec<String> = Vec::new();
        for given in r.skills.iter().flatten() {
            let skill = given.trim().trim_start_matches(['/', '$']).trim();
            if skill.is_empty() || skills.iter().any(|s| s == skill) {
                continue;
            }
            if skill.contains(char::is_whitespace) {
                return no(format!("\"{skill}\" isn't a skill's name: skills are named without spaces"));
            }
            skills.push(skill.to_owned());
        }
        if skills.len() > MAX_SKILLS {
            return no(format!("a {} can use at most {MAX_SKILLS} skills", if summarizers { "summarizer" } else { "reviewer" }));
        }
        let id = blank(r.claude_config_id.as_ref());
        if let Some(id) = &id
            && !with.saved.iter().any(|s| s.claude_config_id.as_ref() == Some(id))
            && !with.configs.contains(id)
        {
            return no(format!("no agent config {id}"));
        }
        out.push(Reviewer {
            claude_config_id: id,
            model: blank(r.model.as_ref()),
            effort: blank(r.effort.as_ref()),
            name: blank(r.name.as_ref()).filter(|_| summarizers),
            skills: Some(skills).filter(|s| !s.is_empty()),
            prompt,
        });
    }
    Ok(out)
}

/// The same, as it is kept: none for no reviewers of its own.
pub fn reviewers_value(given: Option<&Vec<Reviewer>>, with: &Reviewing<'_>, summarizers: bool) -> Res<Option<Vec<Reviewer>>> {
    let Some(given) = given else { return Ok(None) };
    let list = reviewers(given, with, summarizers)?;
    let only_defaults = with.defaults_too && list.len() == 1 && list[0] == Reviewer::default();
    Ok(Some(list).filter(|l| !l.is_empty() && !only_defaults))
}

/// A GitHub login, or `host/login` for another host than github.com.
pub fn parse_github_account(s: &str) -> Option<String> {
    let t = s.trim();
    let (host, login) = t.split_once('/').unwrap_or(("github.com", t));
    let word = |s: &str, more: &str| s.chars().all(|c| c.is_ascii_alphanumeric() || more.contains(c));
    let login_ok = !login.is_empty() && login.len() <= 100 && !login.starts_with('-') && word(login, "_-");
    let host_ok = !host.is_empty() && !host.starts_with(['-', '.']) && word(host, ".:-");
    if !login_ok || !host_ok {
        return None;
    }
    let host = host.to_ascii_lowercase();
    Some(if host == "github.com" { login.to_owned() } else { format!("{host}/{login}") })
}

pub fn github_account(v: Option<&String>) -> Res<Option<String>> {
    match blank(v) {
        Some(account) if parse_github_account(&account).is_none() => {
            Err(invalid("github_account", "github_account must be a GitHub login, or HOST/LOGIN for another GitHub host"))
        }
        account => Ok(account),
    }
}

pub fn clone_dir(v: Option<&String>, home: &str) -> Res<Option<String>> {
    match blank(v) {
        Some(dir) if !expand(&dir, home).starts_with('/') => Err(invalid("clone_dir", "clone_dir must be an absolute path, or start with ~/")),
        dir => Ok(dir),
    }
}

pub fn tint(v: Option<&String>) -> Res<Option<String>> {
    let ok = |t: &str| t.len() == 7 && t.starts_with('#') && t[1..].chars().all(|c| c.is_ascii_hexdigit());
    match blank(v) {
        Some(t) if !ok(&t) => Err(invalid("tint", "tint must be null or a colour like #7c7cf8")),
        t => Ok(t.map(|t| t.to_lowercase())),
    }
}

pub fn agent_access(own_name: &str, given: &[String]) -> Vec<String> {
    let mut names: Vec<String> = given.iter().filter_map(|n| some(n)).filter(|n| n != own_name).collect();
    names.sort();
    names.dedup();
    if names.iter().any(|n| n == "*") { vec!["*".into()] } else { names }
}

pub fn profile_name(given: &str, own: Option<&str>, profiles: &[Profile]) -> Res<String> {
    let name = some(given).ok_or_else(|| invalid("name", "name is required"))?;
    match profiles.iter().find(|p| Some(p.id.as_str()) != own && p.name.eq_ignore_ascii_case(&name)) {
        Some(other) => Err(conflict(ConflictReason::DuplicateName, format!("there's a profile named {} already", other.name))),
        None => Ok(name),
    }
}

pub fn config_ids(ids: &[String], configs: &HashSet<String>) -> Res<Vec<String>> {
    let mut out: Vec<String> = Vec::new();
    for id in ids {
        if !configs.contains(id) {
            return Err(invalid("claude_config_ids", format!("no agent config {id}")));
        }
        if !out.contains(id) {
            out.push(id.clone());
        }
    }
    Ok(out)
}

/// The config the assistant or the threads use: one of the profile's.
pub fn thread_config(field: &str, v: Option<&String>, ids: &[String]) -> Res<Option<String>> {
    match blank(v) {
        Some(id) if !ids.contains(&id) => Err(invalid(field, format!("{field} must be one of the profile's agent configs, or null for its default"))),
        id => Ok(id),
    }
}

pub fn refuse_while_running(running: i64, detail: impl FnOnce(i64) -> String) -> Res<()> {
    if running > 0 { Err(conflict(ConflictReason::AgentRunning, detail(running))) } else { Ok(()) }
}

pub fn is_are(n: i64) -> &'static str {
    if n == 1 { "is" } else { "are" }
}

/// Whether `path` is `root` or in it, by its names.
pub fn is_in(path: &str, root: &str) -> bool {
    let parts = |p: &str| p.split('/').filter(|c| !c.is_empty() && *c != ".").map(str::to_owned).collect::<Vec<_>>();
    path.starts_with('/') == root.starts_with('/') && parts(path).starts_with(&parts(root))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn github_accounts() {
        assert_eq!(parse_github_account("octo-cat").as_deref(), Some("octo-cat"));
        assert_eq!(parse_github_account("GitHub.com/octo").as_deref(), Some("octo"));
        assert_eq!(parse_github_account("GHE.example.com/octo").as_deref(), Some("ghe.example.com/octo"));
        assert_eq!(parse_github_account("-x"), None);
        assert_eq!(parse_github_account("a b"), None);
    }

    #[test]
    fn reviewers_are_tidied() {
        let configs = HashSet::from(["c".to_owned()]);
        let with = Reviewing { saved: vec![], configs: &configs, defaults_too: true };
        let one = Reviewer { claude_config_id: Some(" c ".into()), skills: Some(vec!["/review".into(), "$review".into()]), ..Reviewer::default() };
        let got = reviewers_value(Some(&vec![one]), &with, false).unwrap().unwrap();
        assert_eq!(got[0].claude_config_id.as_deref(), Some("c"));
        assert_eq!(got[0].skills.as_deref(), Some(&["review".to_owned()][..]));
        assert_eq!(reviewers_value(Some(&vec![Reviewer::default()]), &with, false).unwrap(), None);
        let gone = Reviewer { claude_config_id: Some("x".into()), ..Reviewer::default() };
        assert_eq!(reviewers(&[gone], &with, false).unwrap_err().text(), "no agent config x");
    }

    #[test]
    fn folders_in_folders() {
        assert!(is_in("/a/b/c", "/a/b/"));
        assert!(!is_in("/a/bc", "/a/b"));
        assert!(!is_in("a/b", "/a"));
    }
}
