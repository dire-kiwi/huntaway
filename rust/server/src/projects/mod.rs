//! Projects: a repository each, with how its agents work in it.

pub mod checks;
pub mod keys;
pub mod repo;

use std::path::Path;
use std::time::Duration;

use serde_json::json;

use crate::app::App;
use crate::contract::types::{ConflictReason, NewProject, Project, ProjectPatch};
use crate::error::{Error, Res, conflict, invalid};
use crate::platform::changes::Change;
use crate::platform::config::expand;
use crate::platform::db::Tx;
use crate::platform::lock::Lock;
use crate::platform::proc::proc;
use crate::platform::row::{Cols, Rows};
use crate::platform::text::{some, uuid};
use crate::platform::time;
use crate::profiles::checks::{Reviewing, blanked, config_ids, github_account, is_are, refuse_while_running, reviewers_value};
use crate::warn;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct GitFacts {
    pub is_git: bool,
    pub has_commits: bool,
}

/// Runs git in a folder: what it wrote when it went well.
async fn git(dir: &str, args: &[&str]) -> Result<String, String> {
    let out = proc("git").args(["-C", dir]).args(args.iter().copied()).limit(Duration::from_secs(20)).run().await?;
    if out.ok() { Ok(out.stdout) } else { Err(out.why()) }
}

pub async fn git_facts(dir: &str) -> GitFacts {
    let is_git = Path::new(dir).join(".git").exists();
    GitFacts { is_git, has_commits: is_git && git(dir, &["rev-parse", "--verify", "--quiet", "HEAD^{commit}"]).await.is_ok() }
}

/// What a repository is known by wherever it is: its first commits; `git` before it has any, and nothing without git.
pub async fn fingerprint(dir: &str) -> String {
    if !Path::new(dir).join(".git").exists() {
        return String::new();
    }
    let roots = git(dir, &["rev-list", "--max-parents=0", "HEAD"]).await.unwrap_or_default();
    let mut roots: Vec<&str> = roots.split_whitespace().collect();
    roots.sort_unstable();
    if roots.is_empty() { "git".into() } else { roots.join(" ") }
}
/// Whether a fingerprint is a repository's history, by which another folder is known to be the same.
pub fn is_history(fingerprint: Option<&str>) -> bool {
    fingerprint.is_some_and(|f| !f.is_empty() && f != "git")
}

async fn check_base_branch(given: Option<&String>) -> Res<Option<String>> {
    let Some(name) = given.and_then(|b| some(b)) else { return Ok(None) };
    let ok = !name.contains("@{") && proc("git").args(["check-ref-format", "--branch", &name]).cwd("/").run().await.is_ok_and(|o| o.ok());
    if ok { Ok(Some(name)) } else { Err(invalid("base_branch", format!("base_branch \"{name}\" isn't a valid branch name"))) }
}

pub fn canonical(path: &str) -> String {
    Path::new(path).canonicalize().map_or_else(|_| path.to_owned(), |p| p.to_string_lossy().into_owned())
}

async fn init_repository(dir: &str, name: &str, branch: &str) -> Result<(), String> {
    git(dir, &["init", "-q", "-b", branch]).await?;
    std::fs::write(Path::new(dir).join("README.md"), format!("# {name}\n")).map_err(|e| format!("writing README.md: {e}"))?;
    git(dir, &["add", "README.md"]).await?;
    let mut args = vec![];
    for (key, or) in [("user.name", "user.name=Huntaway"), ("user.email", "user.email=huntaway@localhost")] {
        if git(dir, &["config", key]).await.is_ok_and(|v| !v.trim().is_empty()) {
            continue;
        }
        args.extend(["-c", or]);
    }
    args.extend(["commit", "-q", "-m", "Initial commit"]);
    git(dir, &args).await.map(|_| ())
}

fn told(t: &Tx<'_>, project: &Project) {
    t.emit(json!({"type": "project", "project": project}));
}

pub fn get(app: &App, id: &str) -> Res<Project> {
    app.read(|t| repo::need(t, id))
}

pub fn list(app: &App, profile: &str, archived: bool) -> Res<Vec<Project>> {
    app.read(|t| {
        crate::profiles::need(t, profile)?;
        Ok(repo::of_profile(t, profile)?.into_iter().filter(|p| p.archived_at.is_some() == archived).collect())
    })
}

pub async fn create(app: &App, input: &NewProject) -> Res<Project> {
    app.read(|t| crate::profiles::need(t, &input.profile_id))?;
    let no = |why: String| Err(invalid("repo_path", why));
    let path = expand(input.repo_path.trim(), &app.config.home);
    if path.is_empty() {
        return no("repo_path is required".into());
    }
    let asked = check_base_branch(input.base_branch.as_ref().and_then(Option::as_ref)).await?;
    let made = !Path::new(&path).exists();
    if made {
        if !path.starts_with('/') {
            return no(format!("{path} does not exist"));
        }
        std::fs::create_dir_all(&path).map_err(|e| invalid("repo_path", format!("creating {path}: {e}")))?;
    }
    if !Path::new(&path).is_dir() {
        return no(format!("{path} is not a directory"));
    }
    let path = canonical(&path);
    let folder = Path::new(&path).file_name().map(|n| n.to_string_lossy().into_owned());
    let name = input.name.as_deref().and_then(some).or(folder).unwrap_or_else(|| "Project".into());
    if made && let Err(why) = init_repository(&path, &name, asked.as_deref().unwrap_or("main")).await {
        warn!("projects", "couldn't make {path} a git repository: {why}");
    }
    let facts = git_facts(&path).await;
    let base = match asked {
        Some(branch) => Some(branch),
        None => git(&path, &["symbolic-ref", "--short", "HEAD"]).await.ok().and_then(|b| some(&b)),
    };
    let root = fingerprint(&path).await;
    let id = uuid();
    let own = app.dir.project(&id);
    std::fs::create_dir_all(own.join("scratch"))?;
    app.tx(|t| {
        let others = repo::of_profile(t, &input.profile_id)?;
        let key = match input.key.as_ref().and_then(Option::as_deref).and_then(some) {
            Some(key) => keys::check(&others, None, keys::normal(&key))?,
            None => keys::new(&others, &name),
        };
        let cols = Cols::new()
            .set("id", &id)
            .set("created_at", time::now())
            .set("profile_id", &input.profile_id)
            .set("name", &name)
            .set("key", key)
            .set("repo_path", &path)
            .set("scratch_path", own.join("scratch").to_string_lossy())
            .set("worktrees_root", own.join("worktrees").to_string_lossy())
            .set("base_branch", base)
            .set("use_worktrees", input.use_worktrees.flatten().unwrap_or(true))
            .set("is_git", facts.is_git)
            .set("has_commits", facts.has_commits)
            .set("repo_root", root)
            .set("watch_pull_requests", "failures");
        t.insert("projects", &cols)?;
        let project = repo::need(t, &id)?;
        told(t, &project);
        Ok(project)
    })
}

/// Where a project's folders were moved to.
#[derive(Clone, Debug, Default)]
pub struct Moved {
    pub repo_path: String,
    pub worktrees_root: Option<String>,
    pub scratch_path: Option<String>,
    pub repo_root: String,
}
impl Moved {
    fn cols(&self) -> Cols {
        let mut cols = Cols::new().set("repo_path", &self.repo_path).set("repo_root", &self.repo_root);
        cols.put_given("scratch_path", &self.scratch_path);
        cols.put_given("worktrees_root", &self.worktrees_root);
        cols
    }
}

#[derive(Clone, Copy)]
enum Writing<'a> {
    Update,
    /// Only to see what the project would be.
    Preview,
    Relocated(&'a Moved),
}

/// The changes that need the disk or git to be checked.
async fn outside(app: &App, before: &Project, patch: &ProjectPatch, how: Writing<'_>) -> Res<Cols> {
    let mut cols = Cols::new();
    let home = &app.config.home;
    let elsewhere = patch.repo_path.as_ref().map(|p| expand(p, home));
    if patch.move_repo == Some(true) || elsewhere.as_ref().is_some_and(|p| *p != before.repo_path) {
        if !matches!(how, Writing::Preview) {
            return Err(invalid("repo_path", "a project's folder is changed by relocating it"));
        }
        cols.put_given("repo_path", &elsewhere);
    }
    if let Some(branch) = &patch.base_branch {
        cols.put("base_branch", check_base_branch(branch.as_ref()).await?);
    }
    if let Some(root) = &patch.worktrees_root {
        let no = |why: &str| Err(invalid("worktrees_root", why));
        let Some(root) = some(root) else { return no("worktrees_root can't be empty") };
        let root = expand(&root, home);
        if !root.starts_with('/') {
            return no("worktrees_root must be an absolute path, or start with ~/");
        }
        if canonical(&root) == canonical(&before.repo_path) {
            return no("worktrees_root can't be the repository folder: give it a folder of its own");
        }
        cols.put("worktrees_root", root);
    }
    Ok(cols)
}

fn script(given: &Option<Option<String>>) -> Option<String> {
    given.as_ref().map(|s| s.clone().unwrap_or_default())
}

async fn write(app: &App, id: &str, patch: &ProjectPatch, how: Writing<'_>) -> Res<Project> {
    let read = get(app, id)?;
    let mut cols = outside(app, &read, patch, how).await?;
    let facts = git_facts(if let Writing::Relocated(moved) = how { &moved.repo_path } else { &read.repo_path }).await;
    if let Writing::Relocated(moved) = how {
        let mut to = moved.cols();
        to.merge(cols);
        cols = to;
    }
    let mut preview = None;
    let done = app.tx(|t| {
        let before = repo::need(t, id)?;
        let profile = crate::profiles::get(t, &before.profile_id)?;
        let theirs = profile.iter().flat_map(|p| p.reviewers.iter().chain(&p.summarizers));
        let known = crate::profiles::configs::ids(t)?;
        let with = Reviewing { saved: before.reviewers.iter().chain(&before.summarizers).chain(theirs).collect(), configs: &known, defaults_too: false };
        if let Some(name) = &patch.name {
            cols.put("name", checks::name(name)?);
        }
        if let Some(key) = &patch.key {
            let key = keys::normal(key);
            if key != before.key {
                let key = keys::check(&repo::of_profile(t, &before.profile_id)?, Some(id), key)?;
                cols.put_json("former_keys", &keys::former_after(&before, &key));
                cols.put("key", key);
            }
        }
        if patch.archived == Some(true) && before.archived_at.is_none() {
            refuse_while_running(repo::running(t, id)?, |n| {
                let them = if n == 1 { "it" } else { "them" };
                format!("{n} of the project's agents {} running; stop {them} before archiving it", is_are(n))
            })?;
            cols.put("archived_at", time::now());
        } else if patch.archived == Some(false) {
            cols.put("archived_at", None::<String>);
        }
        cols.put_given("setup_script", &script(&patch.setup_script));
        cols.put_given("teardown_script", &script(&patch.teardown_script));
        cols.put_given("status_script", &script(&patch.status_script));
        if let Some(scripts) = &patch.status_scripts {
            cols.put_json("status_scripts", &checks::status_scripts(scripts.as_ref())?);
        }
        cols.put_given("use_worktrees", &patch.use_worktrees);
        cols.put_given("permission_mode", &patch.permission_mode);
        cols.put_given("model", &blanked(&patch.model));
        cols.put_given("output_style", &blanked(&patch.output_style));
        cols.put_given("unlimited_agent_messages", &patch.unlimited_agent_messages);
        cols.put_given("auto_review", &patch.auto_review);
        cols.put_given("review_rounds", &patch.review_rounds.map(checks::review_rounds).transpose()?);
        cols.put_given("auto_summary", &patch.auto_summary);
        if let Some(list) = &patch.reviewers {
            cols.put_json("reviewers", &reviewers_value(list.as_ref(), &with, false)?);
        }
        if let Some(list) = &patch.summarizers {
            cols.put_json("summarizers", &reviewers_value(list.as_ref(), &with, true)?);
        }
        if let Some(ids) = &patch.claude_config_ids {
            let ids = ids.as_ref().map(|ids| config_ids(ids, &known)).transpose()?.filter(|ids| !ids.is_empty());
            cols.put_json("claude_config_ids", &ids);
        }
        cols.put_given("start_prompt", &blanked(&patch.start_prompt));
        cols.put_given("review_prompt", &blanked(&patch.review_prompt));
        cols.put_given("merge_prompt", &blanked(&patch.merge_prompt));
        if let Some(group) = &patch.group_name {
            cols.put("group_name", checks::group_name(group.as_ref())?);
        }
        cols.put_given("merge_approval", &patch.merge_approval);
        cols.put_given("require_pr_approval", &patch.require_pr_approval);
        if let Some(account) = &patch.github_account {
            cols.put("github_account", github_account(account.as_ref())?);
        }
        cols.put_given("done_when_merged", &patch.done_when_merged);
        cols.put_given("use_workflows", &patch.use_workflows);
        cols.put_given("pull_requests", &patch.pull_requests);
        cols.put_given("watch_pull_requests", &patch.watch_pull_requests);
        if let Some(url) = &patch.pr_preview_url {
            cols.put("pr_preview_url", checks::preview_url(url.as_ref())?);
        }
        if let Some(files) = &patch.copy_files {
            cols.put("copy_files", checks::file_list("copy_files", files.as_ref())?);
        }
        if let Some(folders) = &patch.link_folders {
            cols.put("link_folders", checks::file_list("link_folders", folders.as_ref())?);
        }
        cols.put("is_git", facts.is_git);
        cols.put("has_commits", facts.has_commits);
        t.update("projects", id, &cols)?;
        let project = repo::need(t, id)?;
        if matches!(how, Writing::Preview) {
            preview = Some(project);
            // Taken back.
            return Err(Error::Interrupted);
        }
        told(t, &project);
        if project.pr_preview_url != before.pr_preview_url || (project.use_workflows && !before.use_workflows) {
            t.change(Change::Project { before: Box::new(before), after: Box::new(project.clone()) });
        }
        Ok(project)
    });
    preview.map_or(done, Ok)
}

pub async fn update(app: &App, id: &str, patch: &ProjectPatch) -> Res<Project> {
    let _held = app.lock(Lock::Project, id).await;
    write(app, id, patch, Writing::Update).await
}

/// The project as it would be after a change that isn't made.
pub async fn preview(app: &App, id: &str, patch: &ProjectPatch) -> Res<Project> {
    write(app, id, patch, Writing::Preview).await
}

/// Changes a project whose folders `work` moves, once the rest of the change is known to be fine.
pub async fn relocate<F: Future<Output = Res<Moved>>>(app: &App, id: &str, patch: &ProjectPatch, work: impl FnOnce(Project) -> F) -> Res<Project> {
    let _held = app.lock(Lock::Project, id).await;
    let before = get(app, id)?;
    let rest = ProjectPatch { repo_path: None, move_repo: None, ..patch.clone() };
    write(app, id, &rest, Writing::Preview).await?;
    let moved = work(before).await?;
    let done = write(app, id, &rest, Writing::Relocated(&moved)).await;
    if done.is_err() {
        // The folders are where they are now, whatever becomes of the rest.
        app.tx(|t| {
            t.update("projects", id, &moved.cols())?;
            told(t, &repo::need(t, id)?);
            Ok(())
        })?;
    }
    done
}

pub async fn delete(app: &App, id: &str) -> Res<()> {
    let _held = app.lock(Lock::Project, id).await;
    let used = app.tx(|t| {
        repo::need(t, id)?;
        refuse_while_running(repo::running(t, id)?, |n| format!("{n} of the project's agents {} running; stop them first", is_are(n)))?;
        repo::delete(t, id)?;
        t.emit(json!({"type": "project_deleted", "id": id}));
        crate::profiles::used_paths(t)
    })?;
    crate::profiles::remove_unused(&app.dir.project(id), &used, "project");
    Ok(())
}

/// Looks again at whether its folder is a git repository, and has commits.
pub async fn refresh_git(app: &App, id: &str) -> Res<Project> {
    let _held = app.lock(Lock::Project, id).await;
    let project = get(app, id)?;
    let facts = git_facts(&project.repo_path).await;
    if (project.is_git, project.has_commits) == (facts.is_git, facts.has_commits) {
        return Ok(project);
    }
    app.tx(|t| {
        t.update("projects", id, &Cols::new().set("is_git", facts.is_git).set("has_commits", facts.has_commits))?;
        let project = repo::need(t, id)?;
        told(t, &project);
        Ok(project)
    })
}

async fn sweep(app: &App, unready: bool) -> Res<()> {
    let sql = if unready {
        "SELECT id FROM projects WHERE use_worktrees = 1 AND (is_git = 0 OR has_commits = 0) AND archived_at IS NULL"
    } else {
        "SELECT id FROM projects"
    };
    for id in app.read(|t| t.list::<String>(sql, []))? {
        // One that was deleted meanwhile needs no look.
        let _ = refresh_git(app, &id).await;
    }
    Ok(())
}

/// Writes down what a project's repository is, for finding it again when its folder moves.
pub async fn record_fingerprint(app: &App, id: &str) -> Res<()> {
    let (project, root) = app.read(|t| Ok((repo::need(t, id)?, repo::repo_root(t, id)?)))?;
    if is_history(root.as_deref()) || !Path::new(&project.repo_path).is_dir() {
        return Ok(());
    }
    let now = fingerprint(&project.repo_path).await;
    if root.as_deref() != Some(&now) {
        app.tx(|t| repo::record_root(t, id, &project.repo_path, &now))?;
    }
    Ok(())
}

/// Keeps what is known of the projects' repositories up to date.
pub fn watch(app: &App) {
    for (unready, every) in [(true, 3), (false, 300)] {
        let app = app.clone();
        crate::app::spawn("projects", async move {
            loop {
                if let Err(e) = sweep(&app, unready).await {
                    warn!("projects", "refreshing the projects' git facts: {e}");
                }
                tokio::time::sleep(Duration::from_secs(every)).await;
            }
        });
    }
    let app = app.clone();
    crate::app::spawn("projects", async move {
        loop {
            for id in app.read(|t| t.list::<String>("SELECT id FROM projects WHERE repo_root IS NULL OR repo_root IN ('', 'git')", []))? {
                if let Err(e) = record_fingerprint(&app, &id).await {
                    warn!("projects", "recording the projects' repositories: {e}");
                }
            }
            tokio::time::sleep(Duration::from_secs(3600)).await;
        }
    });
}

/// Refuses work in a project that is archived.
pub fn unarchived(project: &Project) -> Res<()> {
    match project.archived_at {
        Some(_) => Err(conflict(ConflictReason::Archived, format!("the project \"{}\" is archived; unarchive it in the board's settings first", project.name))),
        None => Ok(()),
    }
}
