//! Projects (apps/server/src/projects/Projects.ts; docs/plan/06-server.md, Projects): a folder on this host and the
//! settings its tasks inherit. Each change is checked as the TypeScript checks it, in its order (what needs the file
//! system or git outside the transaction, the rest inside it), written in one transaction with its `project` (or
//! `project_deleted`) event, and offered to the reactor (`ProjectChanged`) where the TypeScript offers it.
//!
//! What the RPCs reach through other areas in the TypeScript is here too, as far as it needs no worktree or run:
//! `Relocation.update` without a new folder (a new folder is refused as unavailable: relocation is `huntaway-git`'s,
//! R5) and `Worktrees.deleteProject` for a project none of whose tasks has a worktree (its tasks' start refs are
//! dropped; one with worktrees is refused as unavailable).
//!
//! - `checks`: what a field's value must be. `keys`: project keys. `repo`: the SQL beyond the store's rows.

pub mod checks;
pub mod keys;
pub mod repo;
pub mod setup;
#[cfg(test)]
mod tests;

use std::collections::HashSet;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use huntaway_platform::changes::Change;
use huntaway_platform::keyed_lock::LockKey;
use huntaway_protocol::contracts::{NewProject, Project, ProjectPatch, Reviewer};
use huntaway_protocol::errors::RpcError;
use huntaway_protocol::rpc::projects::Branch;
use huntaway_store::rows::json::{self as store_json, TaskKind};
use huntaway_store::rows::project::{self, ProjectRow};
use huntaway_store::rows::relocation as relocation_rows;
use huntaway_store::rows::{agent_config, profile, task};
use rusqlite::Connection;
use serde_json::Value;

use self::checks::{
    ReviewerChecks, blank, check_config_ids, check_file_list, check_github_account,
    check_group_name, check_name, check_preview_url, check_review_rounds, path_starts_with,
    refuse_while_running, reviewers_value, tidy_status_scripts, trim,
};
use self::keys::{ProjectKeys, check_key, former_keys_after, new_project_key, normalize_key};
use crate::git::{self, GitFacts};
use crate::{Areas, Fail, new_id, now, wire};

/// `~` and `~/…` as the home folder, the path trimmed (settings/Folders.ts `expandTilde`).
pub fn expand_tilde(path: &str, home: &str) -> String {
    let p = trim(path);
    if p == "~" {
        return home.to_owned();
    }
    match p.strip_prefix("~/") {
        Some(rest) => format!("{}/{rest}", home.trim_end_matches('/')),
        None => p.to_owned(),
    }
}

fn not_found(id: &str) -> Fail {
    Fail::Error(RpcError::not_found("project", id))
}

fn invalid(field: &str, reason: impl Into<String>) -> Fail {
    Fail::Error(RpcError::invalid(field, reason))
}

/// The project's row, or `NotFound("project", id)`.
fn row(c: &Connection, id: &str) -> Result<ProjectRow, Fail> {
    project::get(c, id)?.ok_or_else(|| not_found(id))
}

/// A profile's projects' keys, archived ones too (`ProjectRepo.list`).
fn keyed(c: &Connection, profile_id: &str) -> Result<Vec<ProjectKeys>, Fail> {
    Ok(project::list(c, profile_id)?
        .into_iter()
        .map(|p| ProjectKeys {
            id: p.id,
            name: p.name,
            key: p.key,
            former_keys: p.former_keys,
        })
        .collect())
}

/// `realpath`, else the path made absolute (`fs.realPath` or `path.resolve`).
fn canonical(p: &str) -> String {
    match std::fs::canonicalize(p) {
        Ok(real) => real.to_string_lossy().into_owned(),
        Err(_) => {
            let path = Path::new(p);
            let abs = if path.is_absolute() {
                path.to_path_buf()
            } else {
                std::env::current_dir().unwrap_or_default().join(path)
            };
            normalize(&abs.to_string_lossy())
        }
    }
}

/// `path.resolve`'s tidying of an absolute path: no `.`, `..` taken back, no trailing or doubled slashes.
fn normalize(p: &str) -> String {
    let mut out: Vec<&str> = vec![];
    for c in p.split('/') {
        match c {
            "" | "." => {}
            ".." => {
                out.pop();
            }
            c => out.push(c),
        }
    }
    format!("/{}", out.join("/"))
}

/// A config's ids, as the checks of reviewers and configs take them.
fn config_ids(c: &Connection) -> Result<HashSet<String>, Fail> {
    Ok(agent_config::list(c)?.into_iter().map(|c| c.id).collect())
}

/// A value of one serde type as another of the same JSON (the protocol's types to the store's).
fn convert<A: serde::Serialize, B: serde::de::DeserializeOwned>(a: &A) -> Result<B, Fail> {
    serde_json::to_value(a)
        .and_then(serde_json::from_value)
        .map_err(|e| Fail::Defect(format!("a value that doesn't convert: {e}")))
}

fn store_reviewers(list: Option<Vec<Reviewer>>) -> Result<Option<Vec<store_json::Reviewer>>, Fail> {
    list.map(|l| l.iter().map(convert).collect()).transpose()
}

fn wire_reviewers(list: &Option<Vec<store_json::Reviewer>>) -> Result<Vec<Reviewer>, Fail> {
    list.iter().flatten().map(convert).collect()
}

/// `n of the project's agents is (are) running`.
fn agents_running(n: i64) -> String {
    format!(
        "{n} of the project's agents {} running",
        if n == 1 { "is" } else { "are" }
    )
}

/// 6.11: a project's paths after its folder moved (`Relocation`), to store with the change that moved it. The
/// worktrees and scratch folders are given when they were inside the repository folder and moved with it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Relocated {
    pub repo_path: String,
    pub worktrees_root: Option<String>,
    pub scratch_path: Option<String>,
    /// The new folder's fingerprint (`Projects.fingerprint`).
    pub repo_root: String,
}

/// Whether a fingerprint is the commits a repository's history started from, which tell it apart from others (unlike
/// `git`, a repository without commits yet, or "", a folder that wasn't one when it was looked at) (`isHistory`).
pub fn is_history(fingerprint: Option<&str>) -> bool {
    matches!(fingerprint, Some(f) if !f.is_empty() && f != "git")
}

/// How `write` is writing: a change, or a preview (rolled back).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Writing {
    Update,
    Preview,
}

/// What the patch's fields that need the file system or git make, checked outside the transaction.
#[derive(Default)]
struct Outside {
    base_branch: Option<Option<String>>,
    worktrees_root: Option<String>,
    repo_path: Option<String>,
}

/// A write's way out of its transaction: a failure, or a preview's result (which rolls it back).
enum Out {
    Fail(Fail),
    Previewed(Box<Project>),
}

impl From<rusqlite::Error> for Out {
    fn from(e: rusqlite::Error) -> Self {
        Out::Fail(e.into())
    }
}

impl From<Fail> for Out {
    fn from(e: Fail) -> Self {
        Out::Fail(e)
    }
}

impl From<RpcError> for Out {
    fn from(e: RpcError) -> Self {
        Out::Fail(e.into())
    }
}

impl From<huntaway_store::Error> for Out {
    fn from(e: huntaway_store::Error) -> Self {
        Out::Fail(e.into())
    }
}

/// How often a project waiting to be ready for worktrees is looked at again.
const UNREADY_SWEEP: Duration = Duration::from_secs(3);
/// How often every project's git facts are read again.
const GIT_SWEEP: Duration = Duration::from_secs(5 * 60);

/// Which projects `projects_refresh_gits` reads again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sweep {
    All,
    Unready,
}

impl Areas {
    fn home_text(&self) -> String {
        self.home.to_string_lossy().into_owned()
    }

    /// A base branch as stored: None (or blank) for the default, else a name git takes for a branch.
    async fn check_base_branch(&self, v: Option<&str>) -> Result<Option<String>, Fail> {
        let Some(name) = blank(v) else {
            return Ok(None);
        };
        let ok = git::valid_branch(&self.proc, &name)
            .await
            .map_err(|e| Fail::Defect(e.to_string()))?;
        if !ok {
            return Err(invalid(
                "base_branch",
                format!("base_branch \"{name}\" isn't a valid branch name"),
            ));
        }
        Ok(Some(name))
    }

    /// `projects.get` (`Projects.get`), as stored.
    pub fn projects_get(&self, id: &str) -> Result<Project, Fail> {
        self.db.read(|c| wire::wire_project(&row(c, id)?))
    }

    /// `projects.create` (`Projects.create`): a project on a folder of this host, made if missing (an absolute path
    /// only) as a git repository on its base branch (`main` by default) with a placeholder README committed. Its key is
    /// the one given or derived from its name; its base branch the one given or the branch checked out. Emits `project`.
    pub async fn projects_create(&self, input: &NewProject) -> Result<Project, Fail> {
        if self
            .db
            .read(|c| profile::get(c, &input.profile_id))?
            .is_none()
        {
            return Err(Fail::Error(RpcError::not_found(
                "profile",
                input.profile_id.as_str(),
            )));
        }
        let repo_path = expand_tilde(&input.repo_path, &self.home_text());
        if repo_path.is_empty() {
            return Err(invalid("repo_path", "repo_path is required"));
        }
        let asked = self
            .check_base_branch(input.base_branch.as_ref().and_then(|b| b.as_deref()))
            .await?;
        let made = !Path::new(&repo_path).exists();
        if made {
            // A new project folder: made, but only somewhere unambiguous.
            if !Path::new(&repo_path).is_absolute() {
                return Err(invalid("repo_path", format!("{repo_path} does not exist")));
            }
            std::fs::create_dir_all(&repo_path)
                .map_err(|e| invalid("repo_path", format!("creating {repo_path}: {e}")))?;
        }
        if !Path::new(&repo_path).is_dir() {
            return Err(invalid(
                "repo_path",
                format!("{repo_path} is not a directory"),
            ));
        }
        let repo_path = canonical(&repo_path);
        let name = blank(input.name.as_deref()).unwrap_or_else(|| {
            Path::new(&repo_path)
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .filter(|n| !n.is_empty())
                .unwrap_or_else(|| "Project".into())
        });
        if made {
            git::init_repository(
                &self.proc,
                &repo_path,
                &name,
                asked.as_deref().unwrap_or("main"),
            )
            .await;
        }
        let facts = git::facts(&self.proc, &repo_path).await;
        let current = git::current_branch(&self.proc, &repo_path).await;
        let base_branch = asked.or(current);
        let repo_root = git::fingerprint(&self.proc, &repo_path, Some(facts)).await;
        let id = new_id();
        let dir = self.data.project_dir(&id);
        let scratch = dir.join("scratch");
        let worktrees = dir.join("worktrees");
        std::fs::create_dir_all(&scratch)
            .map_err(|e| Fail::Defect(format!("creating {}: {e}", scratch.display())))?;
        let text = |p: &Path| p.to_string_lossy().into_owned();
        let key_given = blank(input.key.as_ref().and_then(|k| k.as_deref()));
        let use_worktrees = input.use_worktrees.flatten().unwrap_or(true);
        self.db.tx(|tx| {
            // The key is checked and stored in one transaction, so no other change takes it meanwhile.
            let others = keyed(tx, &input.profile_id)?;
            let key = match &key_given {
                None => new_project_key(&others, &name),
                Some(k) => check_key(&others, None, &normalize_key(k))?,
            };
            let mut new = ProjectRow::new(
                &id,
                &input.profile_id,
                &name,
                key,
                &repo_path,
                text(&scratch),
                text(&worktrees),
                now(),
            );
            new.base_branch = base_branch.clone();
            // Kept for a folder that isn't a git repository yet, for when it becomes one.
            new.use_worktrees = use_worktrees;
            new.is_git = facts.is_git;
            new.has_commits = facts.has_commits;
            new.repo_root = Some(repo_root.clone());
            // HE-29: a failed check or a conflict on a task's pull request in review wakes its agent to fix it.
            new.watch_pull_requests = store_json::WatchPullRequests::Failures;
            project::insert(tx, &new)?;
            let project = wire::wire_project(&row(tx, &id)?)?;
            tx.emit("project", [("project".into(), to_value(&project)?)]);
            Ok(project)
        })
    }

    /// `Projects.update`: its settings changed under its lock. A new folder (`repo_path` elsewhere, `move_repo`) is
    /// refused: that is relocation's (`huntaway_git::relocation::Relocation::update`, which `projects.update` is).
    /// `archived` archives it (refused while one of its agents runs) or brings it back. Emits `project`.
    pub async fn projects_update(&self, id: &str, patch: &ProjectPatch) -> Result<Project, Fail> {
        let _held = self.locks.lock(LockKey::Project(id.to_owned())).await;
        let before = self.projects_get(id)?;
        let after = self.write(id, patch, Writing::Update, None).await?;
        // What its tasks take from its settings follows them, by the reactor (4.5: previews of pull requests); 6.6:
        // and one that starts using workflows has its Review tab's reviews moved into one.
        if after.pr_preview_url != before.pr_preview_url
            || (after.use_workflows && !before.use_workflows)
        {
            self.changes.offer(Change::ProjectChanged {
                before: Box::new(before),
                after: Box::new(after.clone()),
            });
        }
        Ok(after)
    }

    /// `Projects.relocate` (6.11): under the project's lock, the rest of the patch written and rolled back first (so a
    /// change that can't be stored doesn't leave the folder somewhere the project doesn't say), then `move_` (which
    /// moves or follows the folder), then the change stored with the new paths, which are stored alone if the change
    /// then fails. Emits `project`.
    pub async fn projects_relocate<F, Fut>(
        &self,
        id: &str,
        patch: &ProjectPatch,
        move_: F,
    ) -> Result<Project, Fail>
    where
        F: FnOnce(Project) -> Fut,
        Fut: std::future::Future<Output = Result<Relocated, Fail>>,
    {
        let _held = self.locks.lock(LockKey::Project(id.to_owned())).await;
        let before = self.projects_get(id)?;
        let mut rest = patch.clone();
        rest.repo_path = None;
        rest.move_repo = None;
        self.write(id, &rest, Writing::Preview, None).await?;
        let moved = move_(before.clone()).await?;
        let after = match self.write(id, &rest, Writing::Update, Some(&moved)).await {
            Ok(a) => a,
            Err(e) => {
                // The folder has moved all the same, so the project says where it is now.
                let stored = self.db.tx(|tx| {
                    let mut r = row(tx, id)?;
                    r.repo_path = moved.repo_path.clone();
                    r.repo_root = Some(moved.repo_root.clone());
                    if let Some(s) = &moved.scratch_path {
                        r.scratch_path = s.clone();
                    }
                    if let Some(w) = &moved.worktrees_root {
                        r.worktrees_root = w.clone();
                    }
                    project::update(tx, &r)?;
                    let p = wire::wire_project(&row(tx, id)?)?;
                    tx.emit("project", [("project".into(), to_value(&p)?)]);
                    Ok::<_, Fail>(())
                });
                if let Err(f) = stored {
                    tracing::warn!(module = "projects", "storing {id}'s new folder: {f:?}");
                }
                return Err(e);
            }
        };
        if after.pr_preview_url != before.pr_preview_url {
            self.changes.offer(Change::ProjectChanged {
                before: Box::new(before),
                after: Box::new(after.clone()),
            });
        }
        Ok(after)
    }

    /// `Projects.fingerprint`: what tells the repository at `dir` apart after a move.
    pub async fn projects_fingerprint(&self, dir: &str) -> String {
        git::fingerprint(&self.proc, dir, None).await
    }

    /// `Projects.repoRoot`: the fingerprint recorded for the project.
    pub fn projects_repo_root(&self, id: &str) -> Result<Option<String>, Fail> {
        Ok(self.db.read(|c| relocation_rows::repo_root(c, id))?)
    }

    async fn record_at(&self, id: &str, repo_path: &str, root: Option<&str>) {
        if is_history(root) || !Path::new(repo_path).is_dir() {
            return;
        }
        let now = self.projects_fingerprint(repo_path).await;
        if Some(now.as_str()) != root
            && let Err(e) = self
                .db
                .tx(|tx| relocation_rows::record_root(tx, id, repo_path, &now))
        {
            tracing::warn!(module = "projects", "recording {id}'s fingerprint: {e}");
        }
    }

    /// `Projects.recordFingerprint`: the project's fingerprint recorded if its history isn't known yet (it has become
    /// a repository, or has its first commit).
    pub async fn projects_record_fingerprint(&self, id: &str) {
        let Ok(Some(p)) = self.db.read(|c| project::get(c, id)) else {
            return;
        };
        let root = self.projects_repo_root(id).ok().flatten();
        self.record_at(id, &p.repo_path, root.as_deref()).await;
    }

    /// `Projects.recordFingerprints`: `projects_record_fingerprint` for every project, while their folders are where
    /// the board expects them (the recorder's pass).
    pub async fn projects_record_fingerprints(&self) {
        let Ok(list) = self.db.read(relocation_rows::unrecorded) else {
            return;
        };
        for (id, repo_path, root) in list {
            self.record_at(&id, &repo_path, root.as_deref()).await;
        }
    }

    /// `Projects.preview`: what `update` would make of it, checked as `update` checks it, without changing it.
    pub async fn projects_preview(&self, id: &str, patch: &ProjectPatch) -> Result<Project, Fail> {
        self.write(id, patch, Writing::Preview, None).await
    }

    /// The patch's fields that need the file system or git, checked outside the transaction.
    async fn check_outside(
        &self,
        before: &Project,
        patch: &ProjectPatch,
        how: Writing,
    ) -> Result<Outside, Fail> {
        let home = self.home_text();
        let mut out = Outside::default();
        if patch.move_repo == Some(true)
            || patch
                .repo_path
                .as_deref()
                .is_some_and(|p| expand_tilde(p, &home) != before.repo_path)
        {
            // 6.11: a new folder is relocation's; a preview shows it as given.
            if how != Writing::Preview {
                return Err(invalid(
                    "repo_path",
                    "a project's folder is changed by relocating it",
                ));
            }
            if let Some(p) = &patch.repo_path {
                out.repo_path = Some(expand_tilde(p, &home));
            }
        }
        if let Some(b) = &patch.base_branch {
            out.base_branch = Some(self.check_base_branch(b.as_deref()).await?);
        }
        if let Some(root) = &patch.worktrees_root {
            let given = trim(root);
            if given.is_empty() {
                return Err(invalid("worktrees_root", "worktrees_root can't be empty"));
            }
            let root = expand_tilde(given, &home);
            // A relative folder would be made against the server's folder but used by git from the repository's,
            // which puts worktrees in the main checkout; and it can't be the checkout.
            if !root.starts_with('/') {
                return Err(invalid(
                    "worktrees_root",
                    "worktrees_root must be an absolute path, or start with ~/",
                ));
            }
            if canonical(&root) == canonical(&before.repo_path) {
                return Err(invalid(
                    "worktrees_root",
                    "worktrees_root can't be the repository folder: give it a folder of its own",
                ));
            }
            out.worktrees_root = Some(root);
        }
        Ok(out)
    }

    /// The patch checked and written: the project after it. Emits `project`. A preview is rolled back with its event.
    /// `relocated`: the paths of a folder that moved, stored with it (6.11).
    async fn write(
        &self,
        id: &str,
        patch: &ProjectPatch,
        how: Writing,
        relocated: Option<&Relocated>,
    ) -> Result<Project, Fail> {
        let first = self.projects_get(id)?;
        let outside = self.check_outside(&first, patch, how).await?;
        let facts = git::facts(
            &self.proc,
            relocated.map_or(&first.repo_path, |r| &r.repo_path),
        )
        .await;
        let result = self.db.tx(|tx| {
            let before = row(tx, id)?;
            let profile = profile::get(tx, &before.profile_id)?;
            // Configs deleted since they were saved, here or in the profile's (which a project's own start from), are
            // kept.
            let mut saved = wire_reviewers(&before.reviewers)?;
            saved.extend(wire_reviewers(&before.summarizers)?);
            if let Some(p) = &profile {
                saved.extend(wire_reviewers(&p.reviewers)?);
                saved.extend(wire_reviewers(&p.summarizers)?);
            }
            let known = config_ids(tx)?;
            let reviewer_checks = |summarizers| ReviewerChecks {
                saved: &saved,
                configs: &known,
                summarizers,
                defaults_too: false,
            };
            let key = match &patch.key {
                None => None,
                Some(k) => {
                    let wanted = normalize_key(k);
                    if wanted == before.key {
                        Some(wanted)
                    } else {
                        Some(check_key(
                            &keyed(tx, &before.profile_id)?,
                            Some(id),
                            &wanted,
                        )?)
                    }
                }
            };
            let mut archived_at: Option<Option<String>> = None;
            if patch.archived == Some(true) && before.archived_at.is_none() {
                // Not while one of its agents runs: their tasks would be off the board.
                refuse_while_running(repo::running(tx, id)?, |n| {
                    format!(
                        "{}; stop {} before archiving it",
                        agents_running(n),
                        if n == 1 { "it" } else { "them" }
                    )
                })?;
                archived_at = Some(Some(now()));
            } else if patch.archived == Some(false) {
                archived_at = Some(None);
            }
            let name = patch.name.as_deref().map(check_name).transpose()?;
            let review_rounds = patch.review_rounds.map(check_review_rounds).transpose()?;
            let reviewers = match &patch.reviewers {
                None => None,
                Some(v) => Some(reviewers_value(v.as_deref(), &reviewer_checks(false))?),
            };
            let summarizers = match &patch.summarizers {
                None => None,
                Some(v) => Some(reviewers_value(v.as_deref(), &reviewer_checks(true))?),
            };
            let claude_config_ids = match &patch.claude_config_ids {
                None => None,
                Some(None) => Some(None),
                Some(Some(ids)) => {
                    let ids = check_config_ids(ids, &known)?;
                    Some((!ids.is_empty()).then_some(ids))
                }
            };
            let group_name = patch
                .group_name
                .as_ref()
                .map(|g| check_group_name(g.as_deref()))
                .transpose()?;
            let github_account = patch
                .github_account
                .as_ref()
                .map(|g| check_github_account(g.as_deref()))
                .transpose()?;
            let pr_preview_url = patch
                .pr_preview_url
                .as_ref()
                .map(|u| check_preview_url(u.as_deref()))
                .transpose()?;
            let copy_files = patch
                .copy_files
                .as_ref()
                .map(|v| check_file_list("copy_files", v.as_deref()))
                .transpose()?;
            let link_folders = patch
                .link_folders
                .as_ref()
                .map(|v| check_file_list("link_folders", v.as_deref()))
                .transpose()?;

            let mut r = before.clone();
            if let Some(n) = name {
                r.name = n;
            }
            if let Some(k) = key {
                // The old key keeps naming the project's tasks (OS-2 after OS became OMS).
                if k != before.key {
                    r.former_keys = former_keys_after(&before.key, &before.former_keys, &k);
                }
                r.key = k;
            }
            if let Some(b) = outside.base_branch.clone() {
                r.base_branch = b;
            }
            if let Some(w) = outside.worktrees_root.clone() {
                r.worktrees_root = w;
            }
            let script = |v: &Option<Option<String>>, to: &mut String| {
                if let Some(v) = v {
                    *to = v.clone().unwrap_or_default();
                }
            };
            script(&patch.setup_script, &mut r.setup_script);
            script(&patch.teardown_script, &mut r.teardown_script);
            script(&patch.status_script, &mut r.status_script);
            if let Some(s) = &patch.status_scripts {
                let given = match s {
                    Some(s) => match serde_json::to_value(s) {
                        Ok(Value::Object(m)) => Some(m),
                        _ => None,
                    },
                    None => None,
                };
                r.status_scripts = tidy_status_scripts(given.as_ref());
            }
            if let Some(u) = patch.use_worktrees {
                r.use_worktrees = u;
            }
            if let Some(m) = &patch.permission_mode {
                r.permission_mode = m
                    .as_ref()
                    .and_then(|m| store_json::PermissionMode::parse(m.as_str()));
            }
            let text = |v: &Option<Option<String>>, to: &mut Option<String>| {
                if let Some(v) = v {
                    *to = blank(v.as_deref());
                }
            };
            text(&patch.model, &mut r.model);
            text(&patch.output_style, &mut r.output_style);
            if let Some(a) = patch.auto_review {
                r.auto_review = a;
            }
            if let Some(n) = review_rounds {
                r.review_rounds = n;
            }
            if let Some(v) = reviewers {
                r.reviewers = store_reviewers(v)?;
            }
            if let Some(a) = patch.auto_summary {
                r.auto_summary = a;
            }
            if let Some(v) = summarizers {
                r.summarizers = store_reviewers(v)?;
            }
            if let Some(v) = claude_config_ids {
                r.claude_config_ids = v;
            }
            text(&patch.start_prompt, &mut r.start_prompt);
            text(&patch.review_prompt, &mut r.review_prompt);
            text(&patch.merge_prompt, &mut r.merge_prompt);
            if let Some(g) = group_name {
                r.group_name = g;
            }
            if let Some(a) = archived_at {
                r.archived_at = a;
            }
            if let Some(m) = patch.merge_approval {
                r.merge_approval = m;
            }
            if let Some(m) = patch.require_pr_approval {
                r.require_pr_approval = m;
            }
            if let Some(g) = github_account {
                r.github_account = g;
            }
            if let Some(d) = patch.done_when_merged {
                r.done_when_merged = d;
            }
            if let Some(u) = patch.use_workflows {
                r.use_workflows = u;
            }
            if let Some(p) = patch.pull_requests {
                r.pull_requests = p;
            }
            if let Some(w) = patch
                .watch_pull_requests
                .and_then(|w| store_json::WatchPullRequests::parse(w.as_str()))
            {
                r.watch_pull_requests = w;
            }
            if let Some(u) = pr_preview_url {
                r.pr_preview_url = u;
            }
            if let Some(v) = copy_files {
                r.copy_files = v;
            }
            if let Some(v) = link_folders {
                r.link_folders = v;
            }
            r.is_git = facts.is_git;
            r.has_commits = facts.has_commits;
            if let Some(p) = outside.repo_path.clone() {
                r.repo_path = p;
            }
            // 6.11: where the folder and what moved with it are now. Folders set by the patch win.
            if let Some(m) = relocated {
                r.repo_path = m.repo_path.clone();
                r.repo_root = Some(m.repo_root.clone());
                if let Some(s) = &m.scratch_path {
                    r.scratch_path = s.clone();
                }
                if let (Some(w), None) = (&m.worktrees_root, &outside.worktrees_root) {
                    r.worktrees_root = w.clone();
                }
            }
            project::update(tx, &r)?;
            let after = wire::wire_project(&row(tx, id)?)?;
            tx.emit("project", [("project".into(), to_value(&after)?)]);
            // A preview fails its transaction, which rolls it back with its event.
            if how == Writing::Preview {
                return Err(Out::Previewed(Box::new(after)));
            }
            Ok(after)
        });
        match result {
            Ok(p) => Ok(p),
            Err(Out::Previewed(p)) => Ok(*p),
            Err(Out::Fail(f)) => Err(f),
        }
    }

    /// `projects.delete` (`Worktrees.deleteProject`, then `Projects.delete`): refused while one of its agents runs;
    /// its tasks' start refs dropped; then the project with its tasks, and its folder in the data folder unless
    /// another uses something in it. Never its repository. Emits `project_deleted`. Its tasks' worktrees are removed
    /// before, by the server's `projects.delete` (`Worktrees::clear_project`, `huntaway-git`).
    pub async fn projects_delete(&self, id: &str) -> Result<(), Fail> {
        let (p, tasks) = self.db.read(|c| {
            let p = row(c, id)?;
            refuse_while_running(repo::running(c, id)?, |n| {
                format!("{}; stop them first", agents_running(n))
            })?;
            Ok::<_, Fail>((p, task::of_project(c, id, TaskKind::Task)?))
        })?;
        let dir = expand_tilde(&p.repo_path, &self.home_text());
        for t in tasks.iter().filter(|t| t.start_from.is_some()) {
            git::forget_start(&self.proc, &dir, &t.id).await;
        }
        {
            let _held = self.locks.lock(LockKey::Project(id.to_owned())).await;
            self.db.tx(|tx| {
                row(tx, id)?;
                refuse_while_running(repo::running(tx, id)?, |n| {
                    format!("{}; stop them first", agents_running(n))
                })?;
                repo::delete(tx, id)?;
                tx.emit("project_deleted", [("id".into(), Value::String(id.into()))]);
                Ok::<_, Fail>(())
            })?;
        }
        let used = self.db.read(repo::used_paths)?;
        remove_unused_dir(&self.data.project_dir(id), &used, "project");
        Ok(())
    }

    /// `Projects.refreshGit`: `is_git` and `has_commits` read from its folder again; `project` emitted when they
    /// changed.
    pub async fn projects_refresh_git(&self, id: &str) -> Result<Project, Fail> {
        let _held = self.locks.lock(LockKey::Project(id.to_owned())).await;
        let repo_path = self.projects_get(id)?.repo_path;
        let facts: GitFacts = git::facts(&self.proc, &repo_path).await;
        self.db.tx(|tx| {
            let mut before = row(tx, id)?;
            if before.is_git == facts.is_git && before.has_commits == facts.has_commits {
                return wire::wire_project(&before);
            }
            before.is_git = facts.is_git;
            before.has_commits = facts.has_commits;
            project::update(tx, &before)?;
            let after = wire::wire_project(&row(tx, id)?)?;
            tx.emit("project", [("project".into(), to_value(&after)?)]);
            Ok(after)
        })
    }

    /// `Projects.refreshGits`: `refresh_git` for every project, or only those that want worktrees and weren't ready.
    pub async fn projects_refresh_gits(&self, which: Sweep) -> Result<(), Fail> {
        let ids = self.db.read(|c| match which {
            Sweep::All => repo::ids(c),
            Sweep::Unready => repo::unready(c),
        })?;
        for id in ids {
            // One deleted meanwhile has nothing to refresh.
            let _ = self.projects_refresh_git(&id).await;
        }
        Ok(())
    }

    /// One loop of the git facts' sweep (`Projects.gitSweeper`): a pass now, then one `every` after each ends, for as
    /// long as the task runs. A pass that fails is logged, and the next runs all the same; each one's end goes to `ran`.
    pub async fn projects_git_sweep(
        self: Arc<Self>,
        which: Sweep,
        every: Duration,
        ran: impl Fn(bool) + Send + 'static,
    ) {
        loop {
            let done = self.projects_refresh_gits(which).await;
            if let Err(e) = &done {
                tracing::warn!(
                    module = "projects",
                    "refreshing the projects' git facts: {e:?}"
                );
            }
            ran(done.is_ok());
            tokio::time::sleep(every).await;
        }
    }

    /// The git facts' sweep (`is_git` and `has_commits` are columns): a project that wants worktrees and isn't ready for
    /// them every [`UNREADY_SWEEP`] (its board says so until it is), and every project every [`GIT_SWEEP`]. A change is
    /// a `project` event, so the board follows.
    pub fn spawn_projects_git_sweeper(self: &Arc<Self>) -> [tokio::task::JoinHandle<()>; 2] {
        [(Sweep::Unready, UNREADY_SWEEP), (Sweep::All, GIT_SWEEP)].map(|(which, every)| {
            tokio::spawn(self.clone().projects_git_sweep(which, every, |_| {}))
        })
    }

    /// `projects.branches`: the repository's branches, newest first, at most 200 (remote-only ones as `origin/x`).
    pub async fn projects_branches(&self, id: &str) -> Result<Vec<Branch>, Fail> {
        let p = self.projects_get(id)?;
        Ok(git::branches(&self.proc, &p.repo_path).await)
    }
}

fn to_value(v: &impl serde::Serialize) -> Result<Value, Fail> {
    serde_json::to_value(v).map_err(|e| Fail::Defect(format!("an event that doesn't encode: {e}")))
}

/// Removes `dir` (a deleted project's or profile's folder in the data folder) unless one of `used` is in it
/// (profiles/dataFolders.ts `removeUnusedDir`). **Moves to `huntaway-board::profiles`** with that area.
pub fn remove_unused_dir(dir: &Path, used: &[String], what: &str) {
    if !dir.is_dir() {
        return;
    }
    let text = dir.to_string_lossy().into_owned();
    let roots = [canonical(&text), text.clone()];
    for p in used {
        if !p.starts_with('/') {
            continue;
        }
        let real = canonical(p);
        if roots
            .iter()
            .any(|root| path_starts_with(&real, root) || path_starts_with(p, root))
        {
            tracing::warn!(
                module = "projects",
                "keeping {text} after deleting its {what}: {p} is in it"
            );
            return;
        }
    }
    if let Err(e) = std::fs::remove_dir_all(dir) {
        tracing::warn!(
            module = "projects",
            "removing {text} after deleting its {what}: {e}"
        );
    }
}
