//! Adding a project from GitHub (apps/server/src/github/GithubRepos.ts and repos/model.ts; 6.11): the accounts gh is
//! signed in to, and the repositories an account can clone. gh acts as the given account, or as gh's active one.
//!
//! Cloning a repository and creating one (`projects.clone`, `projects.createOnGithub`, with their folder locks and
//! rollbacks) are `clone.rs`'s (R7.14).

use std::collections::HashMap;

use huntaway_board::Areas;

use crate::git::Git;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use huntaway_protocol::rpc::github_repos::{
    GithubAccount, GithubAccounts, GithubRepo, GithubRepoList,
};
use huntaway_shared::gh::{account_name, parse_account};
use serde_json::Value;

use super::gh::{Gh, GhCallOptions};
use super::js;

/// How many pages of 100 of the repositories the account owns or collaborates on are listed.
pub const PAGES: usize = 3;
/// How many repositories a search finds at most.
pub const SEARCH_RESULTS: usize = 50;
/// How long an account's login and organizations are kept for its searches.
const OWNERS_TTL: Duration = Duration::from_secs(5 * 60);

/// The GraphQL query for the repositories the account has contributed to lately, others' only.
pub const CONTRIBUTED: &str = concat!(
    "query=query { viewer { repositoriesContributedTo(first: 100, includeUserRepositories: false, ",
    "contributionTypes: [COMMIT, PULL_REQUEST, PULL_REQUEST_REVIEW, ISSUE, REPOSITORY]) { nodes { nameWithOwner name description isPrivate ",
    "isFork isArchived pushedAt url } } } }"
);

/// The REST API's page `n` of the repositories the account owns or collaborates on, newest push first.
pub fn user_repos_page(n: usize) -> String {
    format!("user/repos?affiliation=owner,collaborator&sort=pushed&per_page=100&page={n}")
}

fn str_(v: Option<&Value>) -> Option<String> {
    v.and_then(Value::as_str).map(str::to_owned)
}

fn field<'a>(v: &'a Value, k: &str) -> Option<&'a Value> {
    v.as_object().and_then(|o| o.get(k))
}

/// What the dialog shows of a repository from GitHub's REST API, or None for one without a `full_name`.
pub fn rest_repo(r: &Value) -> Option<GithubRepo> {
    let full_name = str_(field(r, "full_name"))?;
    Some(GithubRepo {
        name: str_(field(r, "name")).unwrap_or_else(|| {
            full_name
                .rsplit('/')
                .next()
                .unwrap_or(&full_name)
                .to_owned()
        }),
        description: str_(field(r, "description")),
        private: field(r, "private")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        fork: field(r, "fork").and_then(Value::as_bool).unwrap_or(false),
        archived: field(r, "archived")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        pushed_at: str_(field(r, "pushed_at")),
        url: str_(field(r, "html_url")),
        full_name,
    })
}

/// [`rest_repo`] for a repository from the GraphQL API.
pub fn graphql_repo(r: &Value) -> Option<GithubRepo> {
    let pick = |k: &str| field(r, k).cloned().unwrap_or(Value::Null);
    rest_repo(&serde_json::json!({
        "full_name": pick("nameWithOwner"), "name": pick("name"), "description": pick("description"),
        "private": pick("isPrivate"), "fork": pick("isFork"), "archived": pick("isArchived"),
        "pushed_at": pick("pushedAt"), "html_url": pick("url"),
    }))
}

/// The repositories of an answer that is a list of them, as shown.
pub fn repos_of(v: Option<&Value>, of: fn(&Value) -> Option<GithubRepo>) -> Vec<GithubRepo> {
    v.and_then(Value::as_array)
        .map(|a| a.iter().filter_map(of).collect())
        .unwrap_or_default()
}

/// The repositories the GraphQL query found the account contributed to.
pub fn contributed_of(v: &Value) -> Vec<GithubRepo> {
    let nodes = field(v, "data")
        .and_then(|d| field(d, "viewer"))
        .and_then(|d| field(d, "repositoriesContributedTo"))
        .and_then(|d| field(d, "nodes"));
    repos_of(nodes, graphql_repo)
}

/// The logins of `gh api user/orgs`'s answer.
pub fn orgs_of(v: &Value) -> Vec<String> {
    v.as_array()
        .map(|a| a.iter().filter_map(|o| str_(field(o, "login"))).collect())
        .unwrap_or_default()
}

/// `repos` without repeats (by name, in any case), most recently pushed first; those never pushed to go last.
pub fn latest_first(repos: Vec<GithubRepo>) -> Vec<GithubRepo> {
    let mut seen = std::collections::HashSet::new();
    let mut out: Vec<GithubRepo> = repos
        .into_iter()
        .filter(|r| seen.insert(r.full_name.to_lowercase()))
        .collect();
    out.sort_by(|a, b| match (&a.pushed_at, &b.pushed_at) {
        (x, y) if x == y => std::cmp::Ordering::Equal,
        (None, _) => std::cmp::Ordering::Greater,
        (_, None) => std::cmp::Ordering::Less,
        (Some(x), Some(y)) => y.cmp(x),
    });
    out
}

/// What logins and repository names are made of in `s`, as words.
fn words(s: &str) -> Vec<String> {
    s.split(|c: char| !(c.is_ascii_alphanumeric() || "-_.".contains(c)))
        .filter(|w| !w.is_empty())
        .map(str::to_owned)
        .collect()
}

/// The search API's query for repositories whose names are like `text`, among `owners`', or OWNER's for
/// `OWNER/NAME`. None when there's nothing to search for.
pub fn search_query(text: &str, owners: &[String]) -> Option<String> {
    let (os, name) = match text.find('/') {
        Some(slash) => {
            let owner = words(&text[..slash]);
            (
                if owner.is_empty() {
                    owners.to_vec()
                } else {
                    owner
                },
                words(&text[slash + 1..]),
            )
        }
        None => (owners.to_vec(), words(text)),
    };
    if os.is_empty() || (name.is_empty() && !text.contains('/')) {
        return None;
    }
    let users: Vec<String> = os.iter().map(|o| format!("user:{o}")).collect();
    Some(
        js::js_trim(&format!(
            "{} in:name fork:true {}",
            name.join(" "),
            users.join(" ")
        ))
        .to_owned(),
    )
}

/// What gh said when it failed: its last few lines, less git's "Cloning into …".
pub fn gh_error(stderr: &str) -> String {
    let lines: Vec<&str> = stderr
        .split('\n')
        .map(|l| js::js_trim(l.strip_suffix('\r').unwrap_or(l)))
        .filter(|l| !l.is_empty() && !l.starts_with("Cloning into"))
        .collect();
    if lines.is_empty() {
        "gh failed".into()
    } else {
        lines[lines.len().saturating_sub(6)..].join(" ")
    }
}

/// The accounts of `gh auth status --json=hosts`'s answer, by host (sorted), each as a profile would name it.
pub fn accounts_from_status(v: &Value) -> Vec<GithubAccount> {
    let Some(hosts) = field(v, "hosts").and_then(Value::as_object) else {
        return vec![];
    };
    // `{hosts: Record<string, Array<{login?, active?, state?}>>}`: anything else is none at all.
    if !hosts
        .values()
        .all(|l| l.as_array().is_some_and(|a| a.iter().all(Value::is_object)))
    {
        return vec![];
    }
    let mut names: Vec<&String> = hosts.keys().collect();
    names.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
    names
        .into_iter()
        .flat_map(|host| {
            hosts[host.as_str()]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(move |a| {
                    let login = a.get("login")?.as_str()?;
                    let account = parse_account(&format!("{host}/{login}"))?;
                    Some(GithubAccount {
                        account: account_name(&account),
                        host: account.host.clone(),
                        login: account.login.clone(),
                        active: a.get("active") == Some(&Value::Bool(true)),
                        ok: a.get("state") == Some(&Value::String("success".into())),
                    })
                })
        })
        .collect()
}

/// The accounts and repositories, as gh has them.
pub struct GithubRepos {
    pub gh: Arc<Gh>,
    /// Each account's login and organizations, and when they were looked up.
    known: Mutex<HashMap<String, (Instant, Vec<String>)>>,
    /// What a clone and a creation run (`clone.rs`), the board they add their projects to, and the home `~` is.
    pub(crate) git: Git,
    pub(crate) areas: Option<Arc<Areas>>,
    pub(crate) home: String,
}

impl GithubRepos {
    /// The lists only.
    pub fn new(gh: Arc<Gh>) -> GithubRepos {
        GithubRepos {
            gh,
            known: Mutex::new(HashMap::new()),
            git: Git::new(vec![]),
            areas: None,
            home: String::new(),
        }
    }

    /// The lists, and cloning and creating repositories as projects of `areas` (`projects.clone`,
    /// `projects.createOnGithub`).
    pub fn with_projects(gh: Arc<Gh>, git: Git, areas: Arc<Areas>, home: &str) -> GithubRepos {
        GithubRepos {
            git,
            areas: Some(areas),
            home: home.to_owned(),
            ..GithubRepos::new(gh)
        }
    }

    /// What gh prints as JSON, as `account`, or why it failed.
    async fn gh_json(&self, account: Option<&str>, args: &[String]) -> Result<Value, String> {
        let out = self
            .gh
            .gh(
                args,
                &GhCallOptions::as_account(account.map(str::to_owned), Duration::from_secs(60)),
            )
            .await
            .map_err(|e| e.message)?;
        if out.code != Some(0) {
            return Err(gh_error(&out.stderr));
        }
        huntaway_protocol::json_text::from_str(&out.stdout)
            .map_err(|e| format!("couldn't read what gh printed: {e}"))
    }

    /// The accounts gh is signed in to on this host; `error` says why there are none.
    pub async fn accounts(&self) -> GithubAccounts {
        let args = [
            "auth".to_owned(),
            "status".to_owned(),
            "--json=hosts".to_owned(),
        ];
        match self
            .gh
            .gh(
                &args,
                &GhCallOptions::as_account(None, Duration::from_secs(30)),
            )
            .await
        {
            Err(e) => GithubAccounts {
                accounts: vec![],
                error: Some(e.message),
            },
            Ok(out) => match huntaway_protocol::json_text::from_str::<Value>(&out.stdout) {
                Ok(v) if out.code == Some(0) => GithubAccounts {
                    accounts: accounts_from_status(&v),
                    error: None,
                },
                _ => GithubAccounts {
                    accounts: vec![],
                    error: Some(format!(
                        "gh auth status failed: {}",
                        js::js_trim(&out.stderr)
                    )),
                },
            },
        }
    }

    /// The login `account` acts as, then its organizations: the owners a search looks among. Kept a while.
    async fn owners(&self, account: Option<&str>) -> Result<Vec<String>, String> {
        let key = account.unwrap_or("").to_owned();
        if let Some((at, owners)) = self
            .known
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&key)
            && at.elapsed() < OWNERS_TTL
        {
            return Ok(owners.clone());
        }
        let user_args = ["api".to_owned(), "user".to_owned()];
        let orgs_args = ["api".to_owned(), "user/orgs?per_page=100".to_owned()];
        let (user, orgs) = tokio::join!(
            self.gh_json(account, &user_args),
            self.gh_json(account, &orgs_args)
        );
        let user = user?;
        let Some(login) = str_(field(&user, "login")) else {
            return Err("gh didn't say which GitHub account it's signed in as".into());
        };
        // Without them (a token that can't list them), it searches the account's own.
        let mut list = vec![login];
        if let Ok(orgs) = orgs {
            list.extend(orgs_of(&orgs));
        }
        self.known
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(key, (Instant::now(), list.clone()));
        Ok(list)
    }

    async fn find(
        &self,
        account: Option<&str>,
        query: Option<&str>,
    ) -> Result<(Option<String>, Vec<GithubRepo>), String> {
        if let Some(query) = query {
            let os = self.owners(account).await?;
            let Some(q) = search_query(query, &os) else {
                return Ok((os.first().cloned(), vec![]));
            };
            let args: Vec<String> = [
                "api",
                "-X",
                "GET",
                "search/repositories",
                "-f",
                &format!("q={q}"),
                "-f",
                &format!("per_page={SEARCH_RESULTS}"),
            ]
            .iter()
            .map(|s| (*s).to_owned())
            .collect();
            let found = self.gh_json(account, &args).await?;
            return Ok((
                os.first().cloned(),
                repos_of(field(&found, "items"), rest_repo),
            ));
        }
        let user_args = ["api".to_owned(), "user".to_owned()];
        let first_args = ["api".to_owned(), user_repos_page(1)];
        let contributed_args = [
            "api".to_owned(),
            "graphql".to_owned(),
            "-f".to_owned(),
            CONTRIBUTED.to_owned(),
        ];
        let (user, first, contributed) = tokio::join!(
            self.gh_json(account, &user_args),
            self.gh_json(account, &first_args),
            self.gh_json(account, &contributed_args)
        );
        let user = user?;
        let first = first?;
        let Some(login) = str_(field(&user, "login")) else {
            return Err("gh didn't say which GitHub account it's signed in as".into());
        };
        let mut all = repos_of(Some(&first), rest_repo);
        for n in 2..=PAGES {
            if all.len() < (n - 1) * 100 {
                break;
            }
            let page = self
                .gh_json(account, &["api".to_owned(), user_repos_page(n)])
                .await?;
            all.extend(repos_of(Some(&page), rest_repo));
        }
        // Without them (an organization's SSO, say), its own are still listed.
        if let Ok(c) = contributed {
            all.extend(contributed_of(&c));
        }
        Ok((Some(login), latest_first(all)))
    }

    /// The repositories `account` (gh's active one when None) can clone: without `query`, those it owns,
    /// collaborates on or has contributed to, newest push first; with one, those named like it among its own and its
    /// organizations'.
    pub async fn list(&self, account: Option<&str>, query: Option<&str>) -> GithubRepoList {
        let q = query.map(js::js_trim).filter(|q| !q.is_empty());
        match self.find(account, q).await {
            Err(e) => GithubRepoList {
                account: account.map(str::to_owned),
                repos: vec![],
                error: Some(e),
            },
            Ok((login, repos)) => GithubRepoList {
                account: account.map(str::to_owned).or(login),
                repos,
                error: None,
            },
        }
    }
}

// apps/server/src/github/repos/model.test.ts.
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn searches_the_names_of_the_owners_repositories() {
        let owners = vec!["me".to_owned(), "acme".to_owned()];
        assert_eq!(
            search_query("hunt", &owners).as_deref(),
            Some("hunt in:name fork:true user:me user:acme")
        );
        assert_eq!(
            search_query("other/hu nt", &owners).as_deref(),
            Some("hu nt in:name fork:true user:other")
        );
        assert_eq!(
            search_query("other/", &owners).as_deref(),
            Some("in:name fork:true user:other")
        );
        assert_eq!(
            search_query("in:readme", &owners).as_deref(),
            Some("in readme in:name fork:true user:me user:acme")
        );
        assert_eq!(search_query("  ", &owners), None);
        assert_eq!(search_query("x", &[]), None);
    }

    #[test]
    fn lists_each_repository_once_most_recently_pushed_first() {
        let r = |n: &str, at: Option<&str>| {
            rest_repo(&json!({ "full_name": n, "pushed_at": at })).unwrap()
        };
        let out = latest_first(vec![
            r("o/a", None),
            r("o/b", Some("2026-01-01")),
            r("O/B", Some("2027-01-01")),
            r("o/c", Some("2026-06-01")),
        ]);
        let names: Vec<&str> = out.iter().map(|r| r.full_name.as_str()).collect();
        assert_eq!(names, ["o/c", "o/b", "o/a"]);
    }

    #[test]
    fn says_what_gh_said_last_and_reads_the_accounts_by_host() {
        assert_eq!(
            gh_error("Cloning into 'x'...\nerror: one\r\nfatal: two\n"),
            "error: one fatal: two"
        );
        assert_eq!(gh_error(""), "gh failed");
        let accounts = accounts_from_status(&json!({ "hosts": {
            "github.com": [{ "login": "me", "active": true, "state": "success" }, { "login": "bad name" }],
            "acme.ghe.com": [{ "login": "Octo", "state": "error" }],
        } }));
        let names: Vec<(&str, bool, bool)> = accounts
            .iter()
            .map(|a| (a.account.as_str(), a.active, a.ok))
            .collect();
        assert_eq!(
            names,
            [("acme.ghe.com/Octo", false, false), ("me", true, true)]
        );
        assert!(accounts_from_status(&json!({ "hosts": { "x": "y" } })).is_empty());
        let g = graphql_repo(
            &json!({ "nameWithOwner": "o/r", "isPrivate": true, "url": "https://github.com/o/r" }),
        )
        .unwrap();
        assert_eq!(
            (g.name.as_str(), g.private, g.url.as_deref()),
            ("r", true, Some("https://github.com/o/r"))
        );
    }
}
