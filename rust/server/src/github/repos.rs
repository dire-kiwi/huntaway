//! Projects from GitHub: the logins `gh` has, the repositories one of them can reach, cloning one, and making one from
//! a folder on this computer.

use std::collections::{HashMap, HashSet};
use std::path::{Component, Path, PathBuf};
use std::sync::{LazyLock, Mutex, PoisonError};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::time::Instant;

use super::accounts::Account;
use super::gh::{Call, gh};
use crate::app::App;
use crate::contract::types::*;
use crate::error::{Error, Res, conflict, defect, external, invalid};
use crate::git::remote::{is_github, parse as remote_repo};
use crate::git::run::{Tried, git};
use crate::platform::json;
use crate::platform::lock::Lock;
use crate::platform::text::{secs, some};
use crate::projects::{self, keys, repo as rows};
use crate::{profiles, warn};

const PAGES: usize = 3;
const FOUND: usize = 50;
const OWNERS_KEPT: Duration = secs(300);
const CLONE: Duration = secs(3600);
const CREATE: Duration = secs(900);
/// The repositories that the login has worked on, which aren't its own or an organization's.
const CONTRIBUTED: &str = "query=query { viewer { repositoriesContributedTo(first: 100, includeUserRepositories: false, contributionTypes: [COMMIT, PULL_REQUEST, PULL_REQUEST_REVIEW, ISSUE, REPOSITORY]) { nodes { nameWithOwner name description isPrivate isFork isArchived pushedAt url } } } }";

fn failed(why: impl Into<String>) -> Error {
    external("GitHub", why)
}

fn login_of(v: &Value) -> Option<String> {
    v["login"].as_str().map(str::to_owned)
}
fn accounts_of(status: &Value) -> Vec<GithubAccount> {
    let hosts = status["hosts"].as_object().into_iter().flatten();
    let of = |host: &String, a: &Value| {
        let account = Account::parse(&format!("{host}/{}", a["login"].as_str()?))?;
        Some(GithubAccount { account: account.name(), host: account.host, login: account.login, active: a["active"] == true, ok: a["state"] == "success" })
    };
    hosts.flat_map(|(host, logins)| logins.as_array().into_iter().flatten().filter_map(move |a| of(host, a))).collect()
}
/// The logins that `gh` has on this computer.
pub async fn accounts(app: &App) -> GithubAccounts {
    let not = |error: String| GithubAccounts { accounts: vec![], error: Some(error) };
    match gh(app, &["auth", "status", "--json=hosts"], Call { limit: Some(secs(30)), ..Call::default() }).await {
        Err(why) => not(why),
        Ok(out) => match json::from_str(&out.stdout) {
            Ok(status) if out.ok() => GithubAccounts { accounts: accounts_of(&status), error: None },
            _ => not(format!("gh auth status failed: {}", out.stderr.trim())),
        },
    }
}

/// What `gh` said went wrong, from the end of what it printed.
fn gh_error(stderr: &str) -> String {
    let lines: Vec<&str> = stderr.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with("Cloning into")).collect();
    if lines.is_empty() { "gh failed".into() } else { lines[lines.len().saturating_sub(6)..].join(" ") }
}
async fn asked(app: &App, account: Option<&str>, args: &[&str]) -> Tried<Value> {
    let out = gh(app, args, Call { account, ..Call::default() }).await?;
    if !out.ok() {
        return Err(gh_error(&out.stderr));
    }
    json::from_str(&out.stdout).map_err(|e| format!("couldn't read what gh printed: {e}"))
}

/// A repository as the REST API has it, or as GraphQL does.
fn repository(r: &Value, rest: bool) -> Option<GithubRepo> {
    let text = |key: &str| r[key].as_str().map(str::to_owned);
    let one = |of_rest, of_graphql| if rest { of_rest } else { of_graphql };
    let full_name = text(one("full_name", "nameWithOwner"))?;
    Some(GithubRepo {
        name: text("name").unwrap_or_else(|| folder_of(&full_name).to_owned()),
        description: text("description"),
        private: r[one("private", "isPrivate")] == true,
        fork: r[one("fork", "isFork")] == true,
        archived: r[one("archived", "isArchived")] == true,
        pushed_at: text(one("pushed_at", "pushedAt")),
        url: text(one("html_url", "url")),
        full_name,
    })
}
fn repositories(list: &Value, rest: bool) -> Vec<GithubRepo> {
    list.as_array().into_iter().flatten().filter_map(|r| repository(r, rest)).collect()
}
/// Each once, the last pushed to first.
fn latest_first(mut repos: Vec<GithubRepo>) -> Vec<GithubRepo> {
    let mut seen = HashSet::new();
    repos.retain(|r| seen.insert(r.full_name.to_lowercase()));
    repos.sort_by(|a, b| b.pushed_at.cmp(&a.pushed_at));
    repos
}

/// GitHub's search for what the user typed: a name, or `OWNER/name`.
fn search_query(text: &str, owners: &[String]) -> Option<String> {
    let words = |s: &str| s.split(|c: char| !(c.is_ascii_alphanumeric() || "-_.".contains(c))).filter(|w| !w.is_empty()).map(str::to_owned).collect::<Vec<_>>();
    let (owner, name) = text.split_once('/').map_or((None, text), |(owner, name)| (Some(words(owner)), name));
    let slash = owner.is_some();
    let owners = owner.filter(|o| !o.is_empty()).unwrap_or_else(|| owners.to_vec());
    let name = words(name);
    if owners.is_empty() || (name.is_empty() && !slash) {
        return None;
    }
    let users: Vec<String> = owners.iter().map(|o| format!("user:{o}")).collect();
    Some(format!("{} in:name fork:true {}", name.join(" "), users.join(" ")).trim().to_owned())
}

/// The login and its organizations, whose repositories are searched.
async fn owners(app: &App, account: Option<&str>) -> Tried<Vec<String>> {
    type Known = HashMap<(String, String), (Instant, Vec<String>)>;
    static KNOWN: LazyLock<Mutex<Known>> = LazyLock::new(Mutex::default);
    let key = (app.config.gh_bin.clone(), account.unwrap_or_default().to_owned());
    let kept = KNOWN.lock().unwrap_or_else(PoisonError::into_inner).get(&key).filter(|k| k.0.elapsed() < OWNERS_KEPT).map(|k| k.1.clone());
    if let Some(kept) = kept {
        return Ok(kept);
    }
    let (user, orgs) = tokio::join!(asked(app, account, &["api", "user"]), asked(app, account, &["api", "user/orgs?per_page=100"]));
    let mut owners = vec![login_of(&user?).ok_or(NOBODY)?];
    owners.extend(orgs.unwrap_or_default().as_array().into_iter().flatten().filter_map(login_of));
    KNOWN.lock().unwrap_or_else(PoisonError::into_inner).insert(key, (Instant::now(), owners.clone()));
    Ok(owners)
}
const NOBODY: &str = "gh didn't say which GitHub account it's signed in as";

async fn find(app: &App, account: Option<&str>, query: Option<&str>) -> Tried<(Option<String>, Vec<GithubRepo>)> {
    if let Some(query) = query {
        let owners = owners(app, account).await?;
        let login = owners.first().cloned();
        let Some(q) = search_query(query, &owners) else { return Ok((login, vec![])) };
        let (q, page) = (format!("q={q}"), format!("per_page={FOUND}"));
        let found = asked(app, account, &["api", "-X", "GET", "search/repositories", "-f", &q, "-f", &page]).await?;
        return Ok((login, repositories(&found["items"], true)));
    }
    let page = |n: usize| format!("user/repos?affiliation=owner,collaborator&sort=pushed&per_page=100&page={n}");
    let (first, graphql) = (page(1), ["api", "graphql", "-f", CONTRIBUTED]);
    let own = ["api", first.as_str()];
    let (user, own, contributed) = tokio::join!(asked(app, account, &["api", "user"]), asked(app, account, &own), asked(app, account, &graphql));
    let login = login_of(&user?).ok_or(NOBODY)?;
    let mut all = repositories(&own?, true);
    for n in 2..=PAGES {
        if all.len() < (n - 1) * 100 {
            break;
        }
        all.extend(repositories(&asked(app, account, &["api", &page(n)]).await?, true));
    }
    let contributed = contributed.unwrap_or_default();
    all.extend(repositories(&contributed["data"]["viewer"]["repositoriesContributedTo"]["nodes"], false));
    Ok((Some(login), latest_first(all)))
}
/// The repositories an account can reach: its own and those it worked on, or what a search finds.
pub async fn list(app: &App, account: Option<String>, query: Option<&str>) -> GithubRepoList {
    match find(app, account.as_deref(), query.and_then(some).as_deref()).await {
        Ok((login, repos)) => GithubRepoList { account: account.or(login), repos, error: None },
        Err(why) => GithubRepoList { account, repos: vec![], error: Some(why) },
    }
}

/// Whether `gh` is set to use SSH with a host.
async fn uses_ssh(app: &App, host: &str) -> bool {
    let said = gh(app, &["config", "get", "git_protocol", "--host", host], Call { limit: Some(secs(10)), ..Call::default() }).await;
    said.is_ok_and(|o| o.ok() && o.stdout.trim() == "ssh")
}

fn canonical(path: &str) -> Option<PathBuf> {
    Path::new(path).canonicalize().ok()
}
fn is_there(path: &Path) -> bool {
    path.symlink_metadata().is_ok()
}
fn is_empty(dir: &Path) -> bool {
    std::fs::read_dir(dir).map_or(true, |mut d| d.next().is_none())
}
fn remove(path: &Path) {
    let _ = if path.is_dir() && !path.is_symlink() { std::fs::remove_dir_all(path) } else { std::fs::remove_file(path) };
}
/// A folder with the links there are on its way followed, whether or not it is there.
fn folder(path: &str) -> PathBuf {
    let mut out = PathBuf::new();
    for part in Path::new(path).components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            part => out.push(part),
        }
        out = out.canonicalize().unwrap_or(out);
    }
    out
}

async fn is_clone_of(app: &App, dir: &str, host: &str, repo: &str) -> bool {
    let g = git(app, dir);
    let Ok(top) = g.out(&["rev-parse", "--show-toplevel"]).await else { return false };
    if canonical(dir).is_none() || canonical(top.trim()) != canonical(dir) {
        return false;
    }
    let urls = g.out(&["config", "--get-regexp", r"^remote\..*\.url$"]).await.unwrap_or_default();
    let same = |(at, name): (String, String)| {
        let there = if host == "github.com" { is_github(&at) } else { at == host };
        there && name.eq_ignore_ascii_case(repo)
    };
    urls.lines().filter_map(|l| remote_repo(l.split_once(' ')?.1.trim())).any(same)
}
/// Whether a clone got as far as its files.
async fn checked_out(app: &App, dir: &str) -> bool {
    let g = git(app, dir);
    g.commit("HEAD").await.is_some() && g.out(&["status", "--porcelain", "--untracked-files=no"]).await.is_ok_and(|s| s.trim().is_empty())
}

/// Clones a repository into a folder, unless it is there already.
async fn clone(app: &App, account: Option<&str>, repo: &str, dest: &str) -> Res<()> {
    let host = account.and_then(Account::parse).map_or_else(|| "github.com".to_owned(), |a| a.host);
    let (at, existed) = (Path::new(dest), Path::new(dest).exists());
    if existed {
        if is_clone_of(app, dest, &host, repo).await {
            return Ok(());
        }
        if !is_empty(at) {
            return Err(failed(format!("{dest} already exists")));
        }
    } else if let Some(parent) = at.parent() {
        std::fs::create_dir_all(parent).map_err(|e| failed(format!("couldn't create {}: {e}", parent.display())))?;
    }
    let target = if account.is_some() && uses_ssh(app, &host).await {
        format!("git@{host}:{repo}.git")
    } else if host == "github.com" {
        repo.to_owned()
    } else {
        format!("{host}/{repo}")
    };
    let out = gh(app, &["repo", "clone", &target, dest], Call { account, plain: true, limit: Some(CLONE), ..Call::default() }).await;
    let ran = out.is_ok();
    let why = match out {
        Ok(out) if out.ok() => return Ok(()),
        Ok(out) => gh_error(&out.stderr),
        Err(why) => why,
    };
    if is_clone_of(app, dest, &host, repo).await {
        // A fork's other remote couldn't be fetched, say: it is there all the same.
        if ran && checked_out(app, dest).await {
            return Ok(());
        }
        if existed {
            std::fs::read_dir(at)?.flatten().for_each(|e| remove(&e.path()));
        } else {
            remove(at);
        }
    }
    Err(failed(format!("couldn't clone {repo}: {why}")))
}

/// What making a repository from a folder left there, to take away again when it fails.
struct Made {
    dir: PathBuf,
    /// The folders that weren't there, the innermost first.
    created: Vec<PathBuf>,
    inited: bool,
}
impl Made {
    fn undo(&self) {
        let Some((first, above)) = self.created.split_first() else {
            if self.inited {
                remove(&self.dir.join(".git"));
            }
            return;
        };
        remove(first);
        for dir in above {
            // Only while nothing else is in it.
            if std::fs::remove_dir(dir).is_err() {
                break;
            }
        }
    }
}

/// Makes a folder a repository of its own, if it isn't one yet.
async fn init(app: &App, made: &mut Made) -> Tried<()> {
    let at = made.dir.to_string_lossy().into_owned();
    if !made.created.is_empty() {
        std::fs::create_dir_all(&made.dir).map_err(|e| format!("couldn't create {at}: {e}"))?;
    }
    let g = git(app, &at);
    let probe = g.run(&["rev-parse", "--show-toplevel"]).await.map_err(|e| e.text())?;
    if let Some(top) = probe.ok().then(|| canonical(probe.stdout.trim())).flatten() {
        if Some(&top) != canonical(&at).as_ref() {
            return Err(format!("{at} is inside the repository {}: pick its top folder", top.display()));
        }
        if g.out(&["remote", "get-url", "origin"]).await.is_ok() {
            return Err(format!("{at} already has a remote called origin"));
        }
        return Ok(());
    }
    if is_there(&made.dir.join(".git")) {
        return Err(format!("{at} has a .git that git can't use, so no repository was created: {}", probe.stderr.trim()));
    }
    made.inited = true;
    g.out(&["init", "-q"]).await.map(drop).map_err(|e| format!("git init failed: {e}"))
}

/// Makes a repository on GitHub from a folder, and pushes what is committed there.
async fn create(app: &App, account: Option<&str>, given: &str, owner: Option<&str>, name: &str, private: bool) -> Res<CreatedRepo> {
    let parsed = account.and_then(Account::parse);
    let host = parsed.as_ref().map_or("github.com", |a| a.host.as_str());
    let owner = owner.and_then(some).or_else(|| parsed.as_ref().map(|a| a.login.clone()));
    let full = owner.map(|o| format!("{o}/{name}"));
    if let Some(full) = full.as_ref().filter(|f| check_repo(f).is_none()) {
        return Err(failed(format!("{full} isn't a GitHub repository name")));
    }
    let dir = folder(given);
    let created = dir.ancestors().take_while(|a| !is_there(a)).map(Path::to_path_buf).collect();
    let mut made = Made { dir, created, inited: false };
    if let Err(why) = init(app, &mut made).await {
        made.undo();
        return Err(failed(why));
    }
    let at = made.dir.to_string_lossy().into_owned();
    let g = git(app, &at);
    let commits = g.commit("HEAD").await.is_some();
    let named = full.clone().unwrap_or_else(|| name.to_owned());
    let target = if host == "github.com" { named } else { format!("{host}/{named}") };
    let mut args = vec!["repo", "create", &target, if private { "--private" } else { "--public" }, "--source", &at, "--remote", "origin"];
    args.extend(commits.then_some("--push"));
    let out = gh(app, &args, Call { account, plain: true, cwd: Some(&at), limit: Some(CREATE), ..Call::default() }).await;
    let why = match &out {
        Ok(out) if out.ok() => None,
        Ok(out) => Some(gh_error(&out.stderr)),
        Err(why) => Some(why.clone()),
    };
    let remote = g.out(&["remote", "get-url", "origin"]).await.ok();
    let repo_of = |url: &str| remote_repo(url.trim()).map(|(_, repo)| repo);
    let printed = out.ok().and_then(|o| o.stdout.lines().rev().find_map(repo_of));
    let full = printed.or_else(|| repo_of(remote.as_ref()?)).or(full).filter(|_| why.is_none() || remote.is_some());
    let Some(full) = full else {
        made.undo();
        return Err(failed(format!("couldn't create {target}: {}", why.unwrap_or_else(|| "gh didn't say what it made".into()))));
    };
    if account.is_some() && uses_ssh(app, host).await {
        let _ = g.out(&["remote", "set-url", "origin", &format!("git@{host}:{full}.git")]).await;
    }
    Ok(CreatedRepo { full_name: full, pushed: commits && why.is_none(), push_error: why.map(|why| format!("couldn't push to {target}: {why}")) })
}

/// A repository's name in its owner's place.
fn check_name(given: &str) -> Option<String> {
    let s = given.trim();
    let fits = (1..=100).contains(&s.len()) && s.chars().all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c));
    (fits && s != "." && s != "..").then(|| s.to_owned())
}
fn check_repo(given: &str) -> Option<String> {
    let s = given.trim();
    let (owner, name) = s.strip_suffix(".git").unwrap_or(s).split_once('/')?;
    if owner != owner.trim() || name != name.trim() || owner.starts_with(['-', '_', '.']) {
        return None;
    }
    Some(format!("{}/{}", check_name(owner)?, check_name(name)?))
}
fn folder_of(repo: &str) -> &str {
    repo.split_once('/').map_or(repo, |(_, name)| name)
}
/// Where a profile's clones go unless it says.
fn default_clone_dir(profile: &str) -> String {
    let name = profile.trim().replace('/', "-");
    if name.is_empty() || name == "." || name == ".." { "~".into() } else { format!("~/{name}") }
}

/// The profile, and the key asked for once it is known to be free.
fn checked(app: &App, profile: &str, key: Option<&String>) -> Res<(Profile, Option<String>)> {
    app.read(|t| {
        let profile = profiles::need(t, profile)?;
        let key = match key.and_then(|k| some(k)) {
            Some(key) => Some(keys::check(&rows::of_profile(t, &profile.id)?, None, keys::normal(&key))?),
            None => None,
        };
        Ok((profile, key))
    })
}
fn not_a_project(app: &App, profile: &str, dest: &str, dir: &Path) -> Res<()> {
    let own = app.read(|t| rows::of_profile(t, profile))?.into_iter().find(|p| folder(&app.config.expand(&p.repo_path)) == dir);
    own.map_or(Ok(()), |p| Err(conflict(ConflictReason::InUse, format!("{dest} is already the project \"{}\"", p.name))))
}
/// Does something that uses a folder to its end, one at a time, even when who asked for it goes.
async fn in_folder<T: Send + 'static>(app: &App, dir: &Path, work: impl Future<Output = Res<T>> + Send + 'static) -> Res<T> {
    let (app, id) = (app.clone(), dir.to_string_lossy().into_owned());
    let done = tokio::spawn(async move {
        let _held = app.lock(Lock::Folder, &id).await;
        work.await
    });
    done.await.map_err(defect)?
}
const ABSOLUTE: &str = "repo_path must be an absolute path, or start with ~/";

pub async fn clone_project(app: &App, input: CloneProject) -> Res<Project> {
    let (profile, key) = checked(app, &input.profile_id, input.key.as_ref().and_then(Option::as_ref))?;
    let repo = check_repo(&input.repo).ok_or_else(|| invalid("repo", "repo must be a GitHub repository, as OWNER/REPO"))?;
    let given = input.repo_path.flatten().as_deref().and_then(some);
    let own = || {
        let dir = profile.clone_dir.as_deref().and_then(some).unwrap_or_else(|| default_clone_dir(&profile.name));
        format!("{}/{}", app.config.expand(&dir).trim_end_matches('/'), folder_of(&repo))
    };
    let dest = given.map_or_else(own, |g| app.config.expand(&g));
    if !dest.starts_with('/') {
        return Err(invalid("repo_path", ABSOLUTE));
    }
    let dir = folder(&dest);
    let own = app.clone();
    in_folder(app, &dir.clone(), async move {
        not_a_project(&own, &profile.id, &dest, &dir)?;
        clone(&own, profile.github_account.as_deref(), &repo, &dest).await?;
        let new = NewProject { profile_id: profile.id, name: input.name.flatten(), repo_path: dest, key: Some(key), ..NewProject::default() };
        projects::create(&own, &new).await
    })
    .await
}

pub async fn create_project(app: &App, input: NewGithubProject) -> Res<Value> {
    let (profile, key) = checked(app, &input.profile_id, input.key.as_ref().and_then(Option::as_ref))?;
    let dest = app.config.expand(input.repo_path.trim());
    if !dest.starts_with('/') {
        return Err(invalid("repo_path", ABSOLUTE));
    }
    let at = Path::new(&dest);
    if at.exists() && !at.is_dir() {
        return Err(invalid("repo_path", format!("{dest} is not a directory")));
    }
    let base = || at.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let name = check_name(&input.repo_name.flatten().as_deref().and_then(some).unwrap_or_else(base));
    let name = name.ok_or_else(|| invalid("repo_name", "the repository's name must be letters, digits, - _ and . (up to 100)"))?;
    let dir = folder(&dest);
    let own = app.clone();
    in_folder(app, &dir.clone(), async move {
        not_a_project(&own, &profile.id, &dest, &dir)?;
        let private = input.visibility == NewGithubProjectVisibility::Private;
        let made = create(&own, profile.github_account.as_deref(), &dest, input.owner.flatten().as_deref(), &name, private).await?;
        if let Some(why) = &made.push_error {
            warn!("github", "{why}");
        }
        let new = NewProject { profile_id: profile.id, name: input.name.flatten(), repo_path: dest, key: Some(key), ..NewProject::default() };
        let project = projects::create(&own, &new).await.map_err(|e| match e {
            Error::Invalid { field, reason } => {
                Error::Invalid { field, reason: format!("created {} on GitHub, but couldn't add the project: {reason}", made.full_name) }
            }
            other => other,
        })?;
        Ok(json!({"project": project, "github": made}))
    })
    .await
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;
    use crate::git::tests::sh;
    use crate::testing::board;

    #[test]
    fn a_search_is_among_the_accounts_own() {
        let owners = ["me".to_owned(), "org".into()];
        assert_eq!(search_query("my app", &owners).as_deref(), Some("my app in:name fork:true user:me user:org"));
        assert_eq!(search_query("ann/", &owners).as_deref(), Some("in:name fork:true user:ann"));
        assert_eq!(search_query("ann/x", &owners).as_deref(), Some("x in:name fork:true user:ann"));
        assert_eq!(search_query("!", &owners), None);
    }

    #[test]
    fn repositories_and_accounts_are_read() {
        assert_eq!(check_repo(" o/r.git ").as_deref(), Some("o/r"));
        assert!(["o", "-o/r", "o/..", "o/a b", "o/ r", "o/r/s"].iter().all(|r| check_repo(r).is_none()));
        let status =
            json!({"hosts": {"github.com": [{"login": "me", "active": true, "state": "success"}], "ghe.x.com": [{"login": "you", "state": "error"}, {}]}});
        let found: Vec<_> = accounts_of(&status).into_iter().map(|a| (a.account, a.active, a.ok)).collect();
        assert_eq!(found, [("me".to_owned(), true, true), ("ghe.x.com/you".into(), false, false)]);
        let of = |name: &str, at: Option<&str>| GithubRepo { full_name: name.into(), pushed_at: at.map(str::to_owned), ..GithubRepo::default() };
        let sorted = latest_first(vec![of("o/a", None), of("o/b", Some("2026-01-01")), of("o/c", Some("2026-02-01")), of("O/B", None)]);
        assert_eq!(sorted.iter().map(|r| r.full_name.as_str()).collect::<Vec<_>>(), ["o/c", "o/b", "o/a"]);
        assert_eq!(gh_error("Cloning into 'x'...\n a \n\nb\n"), "a b");
        assert_eq!((default_clone_dir("My/Work"), default_clone_dir(" ")), ("~/My-Work".into(), "~".into()));
    }

    /// A `gh` that clones from a folder and makes repositories there.
    fn fake(b: &crate::testing::Board, clone: &str, create: &str) {
        let script = format!("#!/bin/sh\ncase \"$1 $2\" in\n  'repo clone') {clone} ;;\n  'repo create') {create} ;;\n  *) exit 1 ;;\nesac\n");
        std::fs::write(&b.config.gh_bin, script).unwrap();
        std::fs::set_permissions(&b.config.gh_bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    #[tokio::test]
    async fn a_repository_is_cloned_into_a_project_once() {
        let b = board().await;
        let origin = format!("{}/o/r", b.config.home);
        std::fs::create_dir_all(&origin).unwrap();
        sh(&origin, &["init", "-q", "-b", "trunk"]);
        sh(&origin, &["commit", "-q", "--allow-empty", "-m", "One"]);
        let ask = || CloneProject { profile_id: "p".into(), repo: "o/r".into(), ..CloneProject::default() };
        fake(&b, "mkdir -p \"$4\"; echo 'Cloning into x' >&2; echo 'no such repository' >&2; exit 1", "exit 1");
        let refused = clone_project(&b, ask()).await.unwrap_err();
        assert!(refused.text().contains("couldn't clone o/r: no such repository"), "{}", refused.text());
        fake(&b, &format!("git clone -q {origin} \"$4\" && git -C \"$4\" remote set-url origin https://github.com/o/r.git"), "exit 1");
        let project = clone_project(&b, ask()).await.unwrap();
        assert_eq!((project.name.as_str(), project.base_branch.as_deref()), ("r", Some("trunk")));
        assert!(project.repo_path.ends_with("/Test/r"));
        let again = clone_project(&b, ask()).await.unwrap_err();
        assert!(again.text().contains("is already the project \"r\""), "{}", again.text());
    }

    #[tokio::test]
    async fn a_folder_becomes_a_repository_on_github_or_stays_as_it_was() {
        let b = board().await;
        let dir = format!("{}/new/app", b.config.home);
        let ask = || NewGithubProject { profile_id: "p".into(), repo_path: dir.clone(), owner: Some(Some("me".into())), ..NewGithubProject::default() };
        fake(&b, "exit 1", "echo 'Name already exists' >&2; exit 1");
        let refused = create_project(&b, ask()).await.unwrap_err();
        assert!(refused.text().contains("couldn't create me/app: Name already exists"), "{}", refused.text());
        assert!(!Path::new(&dir).parent().unwrap().exists(), "nothing is left of it");
        fake(&b, "exit 1", "git -C \"$6\" remote add origin https://github.com/me/app.git; echo https://github.com/me/app");
        let made = create_project(&b, ask()).await.unwrap();
        assert_eq!(made["github"], json!({"full_name": "me/app", "pushed": false, "push_error": null}));
        assert_eq!(made["project"]["name"], "app");
    }
}
