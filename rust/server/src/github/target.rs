//! A pull request on a GitHub host, as a wait names it or a task has it.

use crate::contract::types::WaitPr;
use crate::git::remote::is_github;
use crate::git::run::Tried;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    /// In lower case; `github.com` for any of its names.
    pub host: String,
    pub owner: String,
    pub name: String,
    pub number: i64,
}
impl Target {
    /// `OWNER/REPO`, with the host before it off github.com.
    pub fn repo(&self) -> String {
        let Self { host, owner, name, .. } = self;
        if host == "github.com" { format!("{owner}/{name}") } else { format!("{host}/{owner}/{name}") }
    }
    pub fn url(&self) -> String {
        format!("https://{}/{}/{}/pull/{}", self.host, self.owner, self.name, self.number)
    }
    /// `OWNER/REPO#N`.
    pub fn label(&self) -> String {
        format!("{}#{}", self.repo(), self.number)
    }
    /// What an agent has been told about it is kept under.
    pub fn key(&self) -> String {
        format!("{}/{}/{}#{}", self.host, self.owner, self.name, self.number).to_lowercase()
    }
    pub fn same_repo(&self, other: &Self) -> bool {
        self.host == other.host && self.owner.eq_ignore_ascii_case(&other.owner) && self.name.eq_ignore_ascii_case(&other.name)
    }

    fn within(host: &str, repo: &str, number: i64) -> Option<Self> {
        let (owner, name) = repo.split_once('/')?;
        let ok = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c));
        (ok(owner) && ok(name)).then(|| Self { host: host.to_lowercase(), owner: owner.into(), name: name.into(), number })
    }
}

/// `12`, `+12`, or `7.0` as agents send numbers sometimes.
fn whole(given: &str) -> Option<i64> {
    let n = match given.split_once('.') {
        Some((n, zeros)) if !zeros.is_empty() && zeros.bytes().all(|b| b == b'0') => n,
        _ => given,
    };
    let digits = n.strip_prefix('+').unwrap_or(n);
    let all = !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit());
    all.then(|| digits.parse().ok()).flatten().filter(|n| *n > 0 && *n < 1 << 53)
}

/// The pull request that was given by its number, `OWNER/REPO#12` or URL. A number is in the task's own repository (its
/// host and `OWNER/REPO`).
pub fn parse_target(given: &str, own: Option<(&str, &str)>) -> Tried<Target> {
    let g = given.trim();
    if let Some(rest) = g.strip_prefix("https://").or_else(|| g.strip_prefix("http://")) {
        let parts: Vec<&str> = rest.split(['#', '?']).next().unwrap_or_default().split('/').collect();
        if let [host, owner, name, "pull", number, ..] = parts[..]
            && let Some(n) = whole(number)
        {
            let host = if is_github(&host.to_lowercase()) { "github.com" } else { host };
            return Target::within(host, &format!("{owner}/{name}"), n).ok_or_else(|| format!("{g} isn't a pull request's URL"));
        }
        return Err(format!("{g} isn't a pull request's URL (https://github.com/OWNER/REPO/pull/NUMBER)"));
    }
    if let Some((repo, n)) = g.split_once('#').filter(|(repo, _)| !repo.is_empty())
        && let Some(n) = whole(n)
    {
        return Target::within(own.map_or("github.com", |o| o.0), repo, n).ok_or_else(|| format!("{g} isn't a pull request (OWNER/REPO#NUMBER)"));
    }
    let n = whole(g.trim_start_matches('#')).ok_or_else(|| format!("{g} isn't a pull request: give its number, OWNER/REPO#NUMBER or its URL"))?;
    own.and_then(|(host, repo)| Target::within(host, repo, n)).ok_or_else(|| {
        "this task's repository has no remote on GitHub to find the pull request in: give its URL (https://github.com/OWNER/REPO/pull/NUMBER)".into()
    })
}

/// The pull request a task has.
pub fn of_url(url: Option<&str>) -> Option<Target> {
    parse_target(url?, None).ok()
}
/// The one a stored wait watches.
pub fn of_wait(w: &WaitPr) -> Option<Target> {
    let (host, repo) = match w.repo.matches('/').count() {
        1 => ("github.com", w.repo.as_str()),
        2 => w.repo.split_once('/')?,
        _ => return None,
    };
    let (owner, name) = repo.split_once('/')?;
    Some(Target { host: host.into(), owner: owner.into(), name: name.into(), number: w.number })
}

/// Where a pull request is previewed by a project's template.
pub fn preview_for(template: &str, pr_url: Option<&str>) -> Option<String> {
    Some(template.replace("{pr}", &of_url(pr_url)?.number.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pull_request_is_named_in_several_ways() {
        let own = Some(("github.com", "o/r"));
        let label = |given: &str, own| parse_target(given, own).map(|t| t.label());
        for given in ["12", "#12", "12.0", "+12", "o/r#12", "https://github.com/o/r/pull/12", "http://www.github.com/o/r/pull/12/files?w=1#x"] {
            assert_eq!(label(given, own).unwrap(), "o/r#12", "{given}");
        }
        assert_eq!(label("https://GHE.acme.com/o/r/pull/3", None).unwrap(), "ghe.acme.com/o/r#3");
        assert_eq!(label("a/b#3", Some(("ghe.acme.com", "o/r"))).unwrap(), "ghe.acme.com/a/b#3");
        assert!(label("12", None).unwrap_err().starts_with("this task's repository has no remote"));
        for bad in ["0", "x", "12.5", "https://github.com/o/r/issues/1", "a b/c#1", "o#1"] {
            assert!(parse_target(bad, own).is_err(), "{bad}");
        }
        let kept = |repo: &str| of_wait(&WaitPr { repo: repo.into(), number: 4, ..WaitPr::default() }).map(|t| t.key());
        assert_eq!(kept("O/r").as_deref(), Some("github.com/o/r#4"));
        assert_eq!(kept("ghe.acme.com/o/r").as_deref(), Some("ghe.acme.com/o/r#4"));
        assert_eq!(kept("r"), None);
    }
}
