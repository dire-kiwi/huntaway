//! Cloning a repository and creating one on GitHub, each added as the profile's project (apps/server/src/github/
//! GithubRepos.ts' `clone`, `create`, `cloneProject` and `createProject`; 6.11): `projects.clone` and
//! `projects.createOnGithub`. gh acts as the profile's GitHub account, or as gh's active one when it has none, as the
//! user's own git (`plain`: hooks and all). A clone or a creation carries on without its caller (a dialog closed
//! meanwhile: it runs in a task of its own), and holds its folder (`LockKey::Folder`) until the project is added, so a
//! request for it meanwhile waits and then finds the project. A failed one takes away only what it made.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use huntaway_board::Fail;
use huntaway_board::projects::expand_tilde;
use huntaway_board::projects::keys::{ProjectKeys, check_key, normalize_key};
use huntaway_platform::keyed_lock::LockKey;
use huntaway_protocol::contracts::{NewProject, Project};
use huntaway_protocol::errors::{ConflictReason, RpcError};
use huntaway_protocol::rpc::github_repos::{
    CloneProject, CreatedRepo, NewGithubProject, NewGithubProjectVisibility,
    ProjectsCreateOnGithubSuccess,
};
use huntaway_shared::gh::parse_account;
use huntaway_store::rows::{profile, project};

use super::gh::GhCallOptions;
use super::repos::{GithubRepos, gh_error};
use crate::git::GitOutput;
use crate::worktree::remote::{is_github_com, remote_repo};

const CLONE_TIMEOUT: Duration = Duration::from_secs(60 * 60);
const CREATE_TIMEOUT: Duration = Duration::from_secs(15 * 60);

/// gh couldn't do it, in its own words (`GithubFailed`: the RPC's `External` `GitHub`).
fn failed(message: impl Into<String>) -> Fail {
    Fail::Error(RpcError::External {
        service: "GitHub".into(),
        reason: message.into(),
    })
}

fn invalid(field: &str, reason: impl Into<String>) -> Fail {
    Fail::Error(RpcError::invalid(field, reason))
}

/// Letters, digits, `-`, `_` and `.`, 1 to 100 of them (`nameChars`).
fn name_chars(p: &str) -> bool {
    !p.is_empty()
        && p.len() <= 100
        && p.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

/// `OWNER/REPO` (a trailing `.git` dropped), if `s` is one: logins and repository names are letters, digits, `-`, `_`
/// and `.`, and a login doesn't start with the last three, so it's no option to gh (`checkRepo`).
pub fn check_repo(given: &str) -> Option<String> {
    let s = given.trim();
    let base = s.strip_suffix(".git").unwrap_or(s);
    let (owner, name) = base.split_once('/')?;
    let good = name_chars(owner)
        && !owner.starts_with(['-', '_', '.'])
        && name_chars(name)
        && name != "."
        && name != "..";
    good.then(|| format!("{owner}/{name}"))
}

/// A repository name on GitHub: letters, digits, `-`, `_` and `.`, up to 100 of them (`checkName`).
pub fn check_name(given: &str) -> Option<String> {
    let s = given.trim();
    (name_chars(s) && s != "." && s != "..").then(|| s.to_owned())
}

/// The folder a clone of `OWNER/REPO` goes in, in the clone folder (`repoFolder`).
pub fn repo_folder(repo: &str) -> &str {
    repo.split_once('/').map_or(repo, |(_, r)| r)
}

/// The clone folder of a profile that has not picked one: `~/<name>` (`defaultCloneDir`, profiles/checks.ts).
fn default_clone_dir(name: &str) -> String {
    let n = name.trim().replace('/', "-");
    if n.is_empty() || n == "." || n == ".." {
        "~".into()
    } else {
        format!("~/{n}")
    }
}

/// `path.dirname`.
fn dirname(p: &str) -> String {
    let t = p.trim_end_matches('/');
    if t.is_empty() {
        return if p.starts_with('/') {
            "/".into()
        } else {
            ".".into()
        };
    }
    match t.rfind('/') {
        None => ".".into(),
        Some(0) => "/".into(),
        Some(i) => match t[..i].trim_end_matches('/') {
            "" => "/".into(),
            d => d.to_owned(),
        },
    }
}

/// `path.basename`.
fn basename(p: &str) -> &str {
    p.trim_end_matches('/').rsplit('/').next().unwrap_or("")
}

/// `path.join` of a folder and a plain name.
fn join(dir: &str, name: &str) -> String {
    if dir.ends_with('/') {
        format!("{dir}{name}")
    } else {
        format!("{dir}/{name}")
    }
}

fn exists(p: &str) -> bool {
    Path::new(p).exists()
}

fn lexists(p: &str) -> bool {
    std::fs::symlink_metadata(p).is_ok()
}

fn is_dir(p: &str) -> bool {
    Path::new(p).is_dir()
}

fn canonical(p: &str) -> Option<String> {
    std::fs::canonicalize(p)
        .ok()
        .map(|r| r.to_string_lossy().into_owned())
}

fn entries(p: &str) -> Vec<String> {
    std::fs::read_dir(p)
        .map(|d| {
            d.flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default()
}

/// Takes `p` away, whatever it is (a symlink goes itself).
fn remove_all(p: &str) {
    match std::fs::symlink_metadata(p) {
        Ok(m) if m.is_dir() => {
            let _ = std::fs::remove_dir_all(p);
        }
        Ok(_) => {
            let _ = std::fs::remove_file(p);
        }
        Err(_) => {}
    }
}

/// The folder `p` (absolute) names, however it's written, as the file system would have it once the folders in it
/// that aren't there yet are made: each part that's there resolved (symlinks too), `..` the parent of what came
/// before. So it's the same before a clone makes them as after (`folder`).
pub fn folder(p: &str) -> String {
    let mut out = if p.starts_with('/') {
        "/".to_owned()
    } else {
        String::new()
    };
    for name in p.split('/') {
        if name.is_empty() || name == "." {
            continue;
        }
        if name == ".." {
            if !(out == "/" || out.is_empty()) {
                let d = dirname(&out);
                out = if d == "." { String::new() } else { d };
            }
            continue;
        }
        out = if out.is_empty() {
            name.to_owned()
        } else {
            join(&out, name)
        };
        if let Some(c) = canonical(&out) {
            out = c;
        }
    }
    out
}

impl GithubRepos {
    async fn ok(&self, dir: &str, args: &[&str]) -> Option<GitOutput> {
        self.git.run(dir, args).await.ok()
    }

    /// The protocol gh is set up to clone from `host` with (`https` or `ssh`), in its own config.
    async fn git_protocol(&self, host: &str) -> Option<String> {
        let args: Vec<String> = ["config", "get", "git_protocol", "--host", host]
            .iter()
            .map(|s| (*s).to_owned())
            .collect();
        let out = self
            .gh
            .gh(
                &args,
                &GhCallOptions::as_account(None, Duration::from_secs(10)),
            )
            .await
            .ok()?;
        let s = out.stdout.trim();
        (out.code == Some(0) && !s.is_empty()).then(|| s.to_owned())
    }

    /// Whether `dir` is a clone of `repo` on `host`: the top of a git repository with a remote there.
    async fn is_clone_of(&self, dir: &str, host: &str, repo: &str) -> bool {
        let Some(top) = self.ok(dir, &["rev-parse", "--show-toplevel"]).await else {
            return false;
        };
        if !top.ok {
            return false;
        }
        match (canonical(top.stdout.trim()), canonical(dir)) {
            (Some(a), Some(b)) if a == b => {}
            _ => return false,
        }
        let urls = self
            .ok(dir, &["config", "--get-regexp", "^remote\\..*\\.url$"])
            .await;
        for line in urls.map(|u| u.stdout).unwrap_or_default().split('\n') {
            let Some(sp) = line.find(' ') else { continue };
            let Some((h, r)) = remote_repo(line[sp + 1..].trim()) else {
                continue;
            };
            let host_ok = if host == "github.com" {
                is_github_com(&h)
            } else {
                h == host
            };
            if host_ok && r.to_lowercase() == repo.to_lowercase() {
                return true;
            }
        }
        false
    }

    /// Whether the clone in `dir` is checked out whole: HEAD is a commit, and nothing of it is missing from the index
    /// and files.
    async fn checked_out(&self, dir: &str) -> bool {
        match self
            .ok(dir, &["rev-parse", "--verify", "--quiet", "HEAD^{commit}"])
            .await
        {
            Some(h) if h.ok => {}
            _ => return false,
        }
        self.ok(dir, &["status", "--porcelain", "--untracked-files=no"])
            .await
            .is_some_and(|s| s.ok && s.stdout.trim().is_empty())
    }

    /// Takes away what a failed clone left in `dest`: the folder, or what's in it if it was there (empty) before.
    fn remove_clone(dest: &str, existed: bool) {
        if !existed {
            return remove_all(dest);
        }
        for e in entries(dest) {
            remove_all(&join(dest, &e));
        }
    }

    /// Clones `OWNER/REPO` into `dest` (a new or empty folder) as `account`. A clone of it there already is kept as it
    /// is. A failed clone is taken away again, leaving the folder as it was. Whether it cloned.
    pub async fn clone_repo(
        &self,
        account: Option<&str>,
        repo: &str,
        dest: &str,
    ) -> Result<bool, Fail> {
        let host = account
            .and_then(parse_account)
            .map(|a| a.host)
            .unwrap_or_else(|| "github.com".into());
        let existed = exists(dest);
        if existed {
            if self.is_clone_of(dest, &host, repo).await {
                return Ok(false);
            }
            if !entries(dest).is_empty() {
                return Err(failed(format!("{dest} already exists")));
            }
        } else {
            let parent = dirname(dest);
            std::fs::create_dir_all(&parent)
                .map_err(|e| failed(format!("couldn't create {parent}: {e}")))?;
        }
        // The account's own gh config clones over HTTPS, so SSH is asked for by URL when that's what gh is set up to
        // use.
        let ssh = account.is_some() && self.git_protocol(&host).await.as_deref() == Some("ssh");
        let target = if ssh {
            format!("git@{host}:{repo}.git")
        } else if host != "github.com" {
            format!("{host}/{repo}")
        } else {
            repo.to_owned()
        };
        let out = self
            .gh
            .gh(
                &["repo".into(), "clone".into(), target, dest.to_owned()],
                &GhCallOptions {
                    account: account.map(str::to_owned),
                    plain: true,
                    timeout: Some(CLONE_TIMEOUT),
                    env: vec![("GIT_TERMINAL_PROMPT".into(), "0".into())],
                    ..Default::default()
                },
            )
            .await;
        if let Ok(o) = &out
            && o.code == Some(0)
        {
            return Ok(true);
        }
        let why = match &out {
            Ok(o) => gh_error(&o.stderr),
            Err(e) => e.message.clone(),
        };
        let cloned = self.is_clone_of(dest, &host, repo).await;
        // gh adds a fork's parent as its `upstream` remote once it has cloned it, which can fail with the clone whole.
        // Git keeps a clone whose checkout failed (to look into), which isn't.
        if cloned && out.is_ok() && self.checked_out(dest).await {
            return Ok(true);
        }
        if cloned {
            Self::remove_clone(dest, existed);
        }
        Err(failed(format!("couldn't clone {repo}: {why}")))
    }

    /// Creates the repository `name` (under `owner`, the account's login by default) from the folder `given` with `gh
    /// repo create --source --remote origin [--push]`: a folder that isn't a repository is made one, a new folder is
    /// made, and a failure leaves the folder as it was.
    pub async fn create_repo(
        &self,
        account: Option<&str>,
        given: &str,
        owner_in: Option<&str>,
        name: &str,
        private: bool,
    ) -> Result<CreatedRepo, Fail> {
        let parsed = account.and_then(parse_account);
        let host = parsed
            .as_ref()
            .map(|a| a.host.clone())
            .unwrap_or_else(|| "github.com".into());
        let owner = match owner_in.map(str::trim) {
            None | Some("") => parsed.as_ref().map(|a| a.login.clone()),
            Some(o) => Some(o.to_owned()),
        };
        if let Some(o) = &owner
            && check_repo(&format!("{o}/{name}")).is_none()
        {
            return Err(failed(format!("{o}/{name} isn't a GitHub repository name")));
        }
        // The folder the path names, however it's written, before anything's made or checked, so that what's rolled
        // back is what this call made and nothing that was there.
        let dir = folder(given);
        // The folders this call makes, the destination first and then those above it that weren't there. A failure
        // takes the destination away (all of it is this call's) and the others only while they're empty.
        let mut created: Vec<String> = vec![];
        let mut a = dir.clone();
        while !lexists(&a) {
            created.push(a.clone());
            let up = dirname(&a);
            if up == a {
                break;
            }
            a = up;
        }
        let undo = |inited: bool| {
            if let Some((first, above)) = created.split_first() {
                remove_all(first);
                for f in above {
                    if !entries(f).is_empty() {
                        break;
                    }
                    remove_all(f);
                }
            } else if inited {
                remove_all(&join(&dir, ".git"));
            }
        };
        let fail = |inited: bool, message: String| {
            undo(inited);
            Err(failed(message))
        };
        if !created.is_empty()
            && let Err(e) = std::fs::create_dir_all(&dir)
        {
            return fail(false, format!("couldn't create {dir}: {e}"));
        }
        let probe = match self.git.run(&dir, &["rev-parse", "--show-toplevel"]).await {
            Ok(p) => p,
            Err(e) => return fail(false, e.to_string()),
        };
        let top = if probe.ok {
            canonical(probe.stdout.trim())
        } else {
            None
        };
        // Git metadata that's there but that git won't open (another owner's, damaged) isn't initialised over, and
        // isn't ours to take away if the repository can't be created.
        if top.is_none() && lexists(&join(&dir, ".git")) {
            return fail(
                false,
                format!(
                    "{dir} has a .git that git can't use, so no repository was created: {}",
                    probe.stderr.trim()
                ),
            );
        }
        let inited = top.is_none();
        if let Some(top) = &top {
            if Some(top) != canonical(&dir).as_ref() {
                return fail(
                    false,
                    format!("{dir} is inside the repository {top}: pick its top folder"),
                );
            }
            if self
                .ok(&dir, &["remote", "get-url", "origin"])
                .await
                .is_some_and(|o| o.ok)
            {
                return fail(false, format!("{dir} already has a remote called origin"));
            }
        } else {
            match self.ok(&dir, &["init", "-q"]).await {
                Some(i) if i.ok => {}
                i => {
                    return fail(
                        false,
                        format!(
                            "git init failed: {}",
                            i.map(|i| i.stderr.trim().to_owned())
                                .unwrap_or_else(|| "git couldn't run".into())
                        ),
                    );
                }
            }
        }
        let has_commits = self
            .ok(&dir, &["rev-parse", "--verify", "--quiet", "HEAD^{commit}"])
            .await
            .is_some_and(|o| o.ok);
        let named = match &owner {
            None => name.to_owned(),
            Some(o) => format!("{o}/{name}"),
        };
        let target = if host == "github.com" {
            named
        } else {
            format!("{host}/{named}")
        };
        let mut args: Vec<String> = vec![
            "repo".into(),
            "create".into(),
            target.clone(),
            if private { "--private" } else { "--public" }.into(),
            "--source".into(),
            dir.clone(),
            "--remote".into(),
            "origin".into(),
        ];
        if has_commits {
            args.push("--push".into());
        }
        let out = self
            .gh
            .gh(
                &args,
                &GhCallOptions {
                    account: account.map(str::to_owned),
                    plain: true,
                    cwd: Some(dir.clone()),
                    timeout: Some(CREATE_TIMEOUT),
                    env: vec![("GIT_TERMINAL_PROMPT".into(), "0".into())],
                    ..Default::default()
                },
            )
            .await;
        let why = match &out {
            Err(e) => Some(e.message.clone()),
            Ok(o) if o.code == Some(0) => None,
            Ok(o) => Some(gh_error(&o.stderr)),
        };
        // gh makes the repository and adds the remote before it pushes, so a push that fails leaves both.
        let remote = self
            .ok(&dir, &["remote", "get-url", "origin"])
            .await
            .filter(|o| o.ok)
            .map(|o| o.stdout.trim().to_owned());
        let from_remote = remote.as_deref().and_then(remote_repo).map(|r| r.1);
        let printed = out.as_ref().ok().and_then(|o| {
            o.stdout
                .split('\n')
                .rev()
                .find_map(|l| remote_repo(l.trim()).map(|r| r.1))
        });
        let full = printed
            .or(from_remote)
            .or_else(|| owner.as_ref().map(|o| format!("{o}/{name}")));
        let full = match full {
            Some(f) if !(why.is_some() && remote.is_none()) => f,
            _ => {
                return fail(
                    inited,
                    format!(
                        "couldn't create {target}: {}",
                        why.as_deref().unwrap_or("gh didn't say what it made")
                    ),
                );
            }
        };
        // The account's own gh config adds an HTTPS remote, so SSH is asked for by URL when that's what gh is set up to
        // use.
        if account.is_some() && self.git_protocol(&host).await.as_deref() == Some("ssh") {
            let url = format!("git@{host}:{full}.git");
            self.ok(&dir, &["remote", "set-url", "origin", &url]).await;
        }
        Ok(CreatedRepo {
            full_name: full,
            pushed: has_commits && why.is_none(),
            push_error: why.map(|w| format!("couldn't push to {target}: {w}")),
        })
    }

    fn areas(&self) -> Result<&Arc<huntaway_board::Areas>, Fail> {
        self.areas
            .as_ref()
            .ok_or_else(|| Fail::Defect("no board for GitHub's projects".into()))
    }

    fn profile(&self, id: &str) -> Result<huntaway_store::rows::profile::ProfileRow, Fail> {
        self.areas()?
            .db
            .read(|c| profile::get(c, id))?
            .ok_or_else(|| Fail::Error(RpcError::not_found("profile", id)))
    }

    /// A key that would stop the project being added, checked before anything's made (and again as it's added).
    fn precheck_key(&self, profile_id: &str, given: Option<&str>) -> Result<Option<String>, Fail> {
        let trimmed = given.map(str::trim).unwrap_or("");
        if trimmed.is_empty() {
            return Ok(None);
        }
        let keyed: Vec<ProjectKeys> = self
            .areas()?
            .db
            .read(|c| project::list(c, profile_id))?
            .into_iter()
            .map(|p| ProjectKeys {
                id: p.id,
                name: p.name,
                key: p.key,
                former_keys: p.former_keys,
            })
            .collect();
        Ok(Some(check_key(&keyed, None, &normalize_key(trimmed))?))
    }

    /// Refused when `dest` is one of the profile's projects already.
    fn not_a_project(&self, profile_id: &str, dest: &str, dir: &str) -> Result<(), Fail> {
        for p in self.areas()?.db.read(|c| project::list(c, profile_id))? {
            if folder(&expand_tilde(&p.repo_path, &self.home)) == dir {
                return Err(Fail::Error(RpcError::Conflict {
                    reason: ConflictReason::InUse,
                    detail: format!("{dest} is already the project \"{}\"", p.name),
                }));
            }
        }
        Ok(())
    }

    fn new_project(
        profile_id: &str,
        name: Option<String>,
        dest: &str,
        key: Option<String>,
    ) -> NewProject {
        NewProject {
            profile_id: profile_id.to_owned(),
            name: Some(name.unwrap_or_default()),
            repo_path: dest.to_owned(),
            key: Some(key),
            base_branch: Some(None),
            use_worktrees: Some(None),
        }
    }

    /// `projects.clone`: the clone added as the profile's project.
    pub async fn clone_project(self: &Arc<Self>, input: &CloneProject) -> Result<Project, Fail> {
        let profile = self.profile(&input.profile_id)?;
        let Some(repo) = check_repo(&input.repo) else {
            return Err(invalid(
                "repo",
                "repo must be a GitHub repository, as OWNER/REPO",
            ));
        };
        let given = input
            .repo_path
            .clone()
            .flatten()
            .map(|g| g.trim().to_owned())
            .unwrap_or_default();
        let clone_dir = match profile.clone_dir.as_deref().map(str::trim) {
            None | Some("") => default_clone_dir(&profile.name),
            Some(d) => d.to_owned(),
        };
        let dest = if !given.is_empty() {
            expand_tilde(&given, &self.home)
        } else {
            join(&expand_tilde(&clone_dir, &self.home), repo_folder(&repo))
        };
        if !dest.starts_with('/') {
            return Err(invalid(
                "repo_path",
                "repo_path must be an absolute path, or start with ~/",
            ));
        }
        let key = self.precheck_key(&profile.id, input.key.clone().flatten().as_deref())?;
        let dir = folder(&dest);
        let me = self.clone();
        let name = input.name.clone().flatten();
        self.reserved(dir.clone(), async move {
            me.not_a_project(&profile.id, &dest, &dir)?;
            me.clone_repo(profile.github_account.as_deref(), &repo, &dest)
                .await?;
            me.areas()?
                .projects_create(&Self::new_project(&profile.id, name, &dest, key))
                .await
        })
        .await
    }

    /// `projects.createOnGithub`: the folder's repository made on GitHub, and the folder added as the profile's project.
    pub async fn create_project(
        self: &Arc<Self>,
        input: &NewGithubProject,
    ) -> Result<ProjectsCreateOnGithubSuccess, Fail> {
        let profile = self.profile(&input.profile_id)?;
        let dest = expand_tilde(input.repo_path.trim(), &self.home);
        if input.repo_path.trim().is_empty() || !dest.starts_with('/') {
            return Err(invalid(
                "repo_path",
                "repo_path must be an absolute path, or start with ~/",
            ));
        }
        if exists(&dest) && !is_dir(&dest) {
            return Err(invalid("repo_path", format!("{dest} is not a directory")));
        }
        let wanted = match input.repo_name.clone().flatten() {
            Some(n) if !n.trim().is_empty() => n,
            _ => basename(&dest).to_owned(),
        };
        let Some(repo_name) = check_name(&wanted) else {
            return Err(invalid(
                "repo_name",
                "the repository's name must be letters, digits, - _ and . (up to 100)",
            ));
        };
        let key = self.precheck_key(&profile.id, input.key.clone().flatten().as_deref())?;
        let dir = folder(&dest);
        let me = self.clone();
        let name = input.name.clone().flatten();
        let owner = input.owner.clone().flatten();
        let private = input.visibility == NewGithubProjectVisibility::Private;
        self.reserved(dir.clone(), async move {
            me.not_a_project(&profile.id, &dest, &dir)?;
            let made = me
                .create_repo(
                    profile.github_account.as_deref(),
                    &dest,
                    owner.as_deref(),
                    &repo_name,
                    private,
                )
                .await?;
            if let Some(e) = &made.push_error {
                tracing::warn!(module = "github", "{e}");
            }
            let said = |why: &str| {
                format!(
                    "created {} on GitHub, but couldn't add the project: {why}",
                    made.full_name
                )
            };
            let project = match me
                .areas()?
                .projects_create(&Self::new_project(&profile.id, name, &dest, key))
                .await
            {
                Ok(p) => p,
                Err(Fail::Error(RpcError::Invalid { field, reason })) => {
                    return Err(invalid(&field, said(&reason)));
                }
                Err(Fail::Error(RpcError::Conflict { reason, detail })) => {
                    return Err(Fail::Error(RpcError::Conflict {
                        reason,
                        detail: said(&detail),
                    }));
                }
                Err(e) => return Err(e),
            };
            Ok(ProjectsCreateOnGithubSuccess {
                project,
                github: made,
            })
        })
        .await
    }

    /// `work` in a task of its own, so it carries on when its caller goes; its folder held meanwhile.
    async fn reserved<A: Send + 'static>(
        &self,
        dir: String,
        work: impl std::future::Future<Output = Result<A, Fail>> + Send + 'static,
    ) -> Result<A, Fail> {
        let locks = self.areas()?.locks.clone();
        tokio::spawn(async move {
            let _held = locks.lock(LockKey::Folder(dir)).await;
            work.await
        })
        .await
        .unwrap_or_else(|e| Err(Fail::Defect(format!("the clone or creation stopped: {e}"))))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_repositories_and_names() {
        assert_eq!(check_repo(" o/r.git ").as_deref(), Some("o/r"));
        assert_eq!(check_repo("-o/r"), None);
        assert_eq!(check_repo("o/.."), None);
        assert_eq!(check_repo("o"), None);
        assert_eq!(check_name(" a.b-c_d ").as_deref(), Some("a.b-c_d"));
        assert_eq!(check_name("a b"), None);
        assert_eq!(repo_folder("o/r"), "r");
        assert_eq!(dirname("/a/b"), "/a");
        assert_eq!(dirname("/a"), "/");
        assert_eq!(dirname("/"), "/");
        assert_eq!(folder("/no/such/../place/./x"), "/no/place/x");
    }
}
