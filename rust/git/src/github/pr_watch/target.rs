//! A pull request on a GitHub host, as a wait names it or a task's `pr_url` has it
//! (apps/server/src/github/prWatch/target.ts): its forms, and the key what an agent has been told of it is kept under.

use crate::worktree::remote::is_github_com;

/// A pull request on a GitHub host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    /// Lowercase; `github.com` for any of its names.
    pub host: String,
    pub owner: String,
    pub name: String,
    pub number: i64,
}

impl Target {
    /// `OWNER/REPO`, or `HOST/OWNER/REPO` off github.com.
    pub fn repo(&self) -> String {
        if self.host == "github.com" {
            format!("{}/{}", self.owner, self.name)
        } else {
            format!("{}/{}/{}", self.host, self.owner, self.name)
        }
    }

    pub fn url(&self) -> String {
        format!(
            "https://{}/{}/{}/pull/{}",
            self.host, self.owner, self.name, self.number
        )
    }

    /// `OWNER/REPO#N` (with the host off github.com).
    pub fn label(&self) -> String {
        format!("{}#{}", self.repo(), self.number)
    }

    /// What the agent's been told about it is kept under (`pr_watches.pr`).
    pub fn key(&self) -> String {
        format!("{}/{}/{}#{}", self.host, self.owner, self.name, self.number).to_lowercase()
    }
}

/// The pull request a stored wait watches (its `repo` and `number`).
pub fn target_of(repo: &str, number: i64) -> Option<Target> {
    let parts: Vec<&str> = repo.split('/').collect();
    match parts.as_slice() {
        [a, b] => Some(Target {
            host: "github.com".into(),
            owner: (*a).into(),
            name: (*b).into(),
            number,
        }),
        [a, b, c] => Some(Target {
            host: (*a).into(),
            owner: (*b).into(),
            name: (*c).into(),
            number,
        }),
        _ => None,
    }
}

/// An owner's or repository's name as GitHub has them.
fn ok_name(s: &str) -> bool {
    !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
}

/// A whole number written as one (`12`, `+12`, or `7.0`, as agents send numbers sometimes), or None.
fn whole_number(given: &str) -> Option<i64> {
    let mut n = given;
    if let Some(dot) = n.find('.') {
        let zeros = &n[dot + 1..];
        if !zeros.is_empty() && zeros.bytes().all(|b| b == b'0') {
            n = &n[..dot];
        }
    }
    let digits = n.strip_prefix('+').unwrap_or(n);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    // `Number.isSafeInteger`.
    let v: f64 = digits.parse().ok()?;
    (v > 0.0 && v <= 9_007_199_254_740_991.0).then_some(v as i64)
}

fn in_repo(host: &str, repo: &str, n: i64) -> Option<Target> {
    let (owner, name) = repo.split_once('/')?;
    if !ok_name(owner) || !ok_name(name) {
        return None;
    }
    Some(Target {
        host: host.to_lowercase(),
        owner: owner.into(),
        name: name.into(),
        number: n,
    })
}

/// The pull request a wait was given: its number (`12`, `#12`), `OWNER/REPO#12` or URL. A number is in `def` (the
/// task's repository: its host and `OWNER/REPO`), and `OWNER/REPO` on its host. Fails with why it isn't one.
pub fn parse_target(given: &str, def: Option<(&str, &str)>) -> Result<Target, String> {
    let g = super::super::js::js_trim(given);
    let rest = g
        .strip_prefix("https://")
        .or_else(|| g.strip_prefix("http://"));
    if let Some(rest) = rest {
        // Its page or one of its tabs (`/files`), with or without an anchor.
        let page = rest.split(['#', '?']).next().unwrap_or("");
        let parts: Vec<&str> = page.split('/').collect();
        if parts.len() >= 5
            && parts[3] == "pull"
            && let Some(n) = whole_number(parts[4])
        {
            let host = parts[0];
            let host = if is_github_com(&host.to_lowercase()) {
                "github.com"
            } else {
                host
            };
            return in_repo(host, &format!("{}/{}", parts[1], parts[2]), n)
                .ok_or_else(|| format!("{g} isn't a pull request's URL"));
        }
        return Err(format!(
            "{g} isn't a pull request's URL (https://github.com/OWNER/REPO/pull/NUMBER)"
        ));
    }
    let no_repo = "this task's repository has no remote on GitHub to find the pull request in: give its URL (https://github.com/OWNER/REPO/pull/NUMBER)";
    if let Some(hash) = g.find('#')
        && hash > 0
        && let Some(n) = whole_number(&g[hash + 1..])
    {
        return in_repo(def.map_or("github.com", |d| d.0), &g[..hash], n)
            .ok_or_else(|| format!("{g} isn't a pull request (OWNER/REPO#NUMBER)"));
    }
    let Some(n) = whole_number(g.trim_start_matches('#')) else {
        return Err(format!(
            "{g} isn't a pull request: give its number, OWNER/REPO#NUMBER or its URL"
        ));
    };
    let Some((host, repo)) = def else {
        return Err(no_repo.into());
    };
    in_repo(host, repo, n).ok_or_else(|| no_repo.into())
}

/// The pull request at `url` (a task's `pr_url`), or None when it isn't one's URL.
pub fn target_of_url(url: Option<&str>) -> Option<Target> {
    parse_target(url?, None).ok()
}

/// Where pull request `pr_url` is previewed by the project's template (`{pr}` → its number): None without either.
pub fn preview_for(template: Option<&str>, pr_url: Option<&str>) -> Option<String> {
    let t = target_of_url(pr_url)?;
    Some(template?.replace("{pr}", &t.number.to_string()))
}
