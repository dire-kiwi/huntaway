//! Changing a project's repository folder (apps/server/src/git/Relocation.ts, 6.11; docs/plan/inventory/04-git-review.md
//! §2.20): pointing the project at where its folder is now (after it was moved or renamed outside the board), or moving
//! the folder there. Either way the paths stored inside the folder (worktrees kept in it, the worktrees folder) move
//! along, the task worktrees are reconnected to the repository (`git worktree repair`, and by hand where an older git
//! leaves a link), and Claude conversations that ran in the old folders are copied to where Claude looks for them in
//! the new ones, so those tasks can still be resumed.
//!
//! A move marks the project moving ([`Relocation::settled`] waits for it to end) and is refused while a worktree setup
//! holds the folder ([`Relocation::hold`], the git area's `Board::hold_project`). The move and the write recording where
//! the folder went run in a task of their own, so a caller going away can't cut them in two.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};

use huntaway_board::projects::{Relocated, is_history};
use huntaway_board::{Areas, Fail};
use huntaway_platform::changes::Actor;
use huntaway_protocol::contracts::{Project, ProjectPatch};
use huntaway_protocol::errors::{ConflictReason, RpcError};
use huntaway_store::rows::agent_config;
use huntaway_store::rows::json::{Agent, TaskKind};
use huntaway_store::rows::relocation as rows;
use huntaway_store::rows::task::TaskRow;
use tokio::sync::watch;

use crate::git::{Git, GitOutput};
use crate::paths::{expand_home, lines, path_starts_with, same_path, strip_path_prefix};
use crate::worktree::files::relink;
use crate::worktree::folder::folder_name;

/// The name of the folder Claude Code keeps the conversations run in `cwd` in (`claudeProjectDir`).
pub fn claude_project_dir(cwd: &str) -> String {
    cwd.chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect()
}

/// Where the paths inside the old folder (by the path stored or the one it really was at) are now.
#[derive(Clone)]
struct Mapping {
    from: Vec<String>,
    to: String,
}

impl Mapping {
    fn of(&self, p: &str) -> Option<String> {
        for f in &self.from {
            if let Some(rest) = strip_path_prefix(p, f) {
                return Some(if rest.is_empty() {
                    self.to.clone()
                } else {
                    format!("{}/{rest}", self.to)
                });
            }
        }
        None
    }
}

fn repo_path(reason: impl Into<String>) -> Fail {
    Fail::Error(RpcError::invalid("repo_path", reason))
}

fn conflict(reason: ConflictReason, detail: impl Into<String>) -> Fail {
    Fail::Error(RpcError::Conflict {
        reason,
        detail: detail.into(),
    })
}

fn exists(p: &str) -> bool {
    Path::new(p).exists()
}

fn is_dir(p: &str) -> bool {
    Path::new(p).is_dir()
}

fn is_file(p: &str) -> bool {
    Path::new(p).is_file()
}

fn is_git_root(p: &str) -> bool {
    exists(&format!("{p}/.git"))
}

fn real_path(p: &str) -> Option<String> {
    std::fs::canonicalize(p)
        .ok()
        .map(|r| r.to_string_lossy().into_owned())
}

fn canonical(p: &str) -> String {
    real_path(p).unwrap_or_else(|| p.to_owned())
}

fn read_text(p: &str) -> Option<String> {
    std::fs::read_to_string(p).ok()
}

/// A folder's entries' paths, sorted by name.
fn read_dir(dir: &str) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .map(|d| {
            d.flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    names.into_iter().map(|n| join(dir, &n)).collect()
}

/// `path.normalize` without a trailing slash: `.` and `..` worked out from the path alone.
fn normalize(p: &str) -> String {
    let absolute = p.starts_with('/');
    let mut parts: Vec<&str> = vec![];
    for c in p.split('/') {
        match c {
            "" | "." => {}
            ".." => {
                if parts.last().is_some_and(|l| *l != "..") {
                    parts.pop();
                } else if !absolute {
                    parts.push("..");
                }
            }
            c => parts.push(c),
        }
    }
    let body = parts.join("/");
    match (absolute, body.is_empty()) {
        (true, _) => format!("/{body}"),
        (false, true) => ".".into(),
        (false, false) => body,
    }
}

/// `path.join`.
fn join(a: &str, b: &str) -> String {
    normalize(&format!("{a}/{b}"))
}

/// `path.dirname`.
fn dirname(p: &str) -> String {
    let n = normalize(p);
    match n.rfind('/') {
        None => ".".into(),
        Some(0) => "/".into(),
        Some(i) => n[..i].to_owned(),
    }
}

/// `path.relative(from, to)`, both absolute.
fn relative(from: &str, to: &str) -> String {
    let a: Vec<String> = normalize(from)
        .split('/')
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect();
    let b: Vec<String> = normalize(to)
        .split('/')
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect();
    let common = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let mut out: Vec<&str> = std::iter::repeat_n("..", a.len() - common).collect();
    out.extend(b[common..].iter().map(String::as_str));
    out.join("/")
}

#[derive(Default)]
struct Moves {
    /// The projects whose folders are moving, and what their moves' ends are awaited by.
    moving: HashMap<String, watch::Receiver<bool>>,
    /// How many worktree setups hold each project's folder where it is.
    holds: HashMap<String, usize>,
}

/// What holds a project's folder where it is (a worktree setup), until dropped.
pub struct Hold {
    relocation: Arc<Relocation>,
    project: String,
}

impl Drop for Hold {
    fn drop(&mut self) {
        let mut s = self.relocation.state.lock().unwrap();
        if let Some(n) = s.holds.get_mut(&self.project) {
            *n -= 1;
            if *n == 0 {
                s.holds.remove(&self.project);
            }
        }
    }
}

/// Changing a project's folder (`Relocation`).
pub struct Relocation {
    git: Git,
    areas: Arc<Areas>,
    home: String,
    /// The server's agents' `CLAUDE_CONFIG_DIR`, the config folder of a thread with none of its own.
    claude_config_dir: Option<String>,
    state: Mutex<Moves>,
}

async fn until_done(mut rx: watch::Receiver<bool>) {
    let _ = rx.wait_for(|done| *done).await;
}

impl Relocation {
    pub fn new(
        git: Git,
        areas: Arc<Areas>,
        home: &str,
        claude_config_dir: Option<String>,
    ) -> Arc<Relocation> {
        Arc::new(Relocation {
            git,
            areas,
            home: home.to_owned(),
            claude_config_dir,
            state: Mutex::default(),
        })
    }

    fn home(&self, p: &str) -> String {
        expand_home(p, &self.home)
    }

    async fn git_quiet(&self, dir: &str, args: &[&str]) -> Option<GitOutput> {
        self.git.run(dir, args).await.ok()
    }

    // ---- moving and holding ----

    /// Waits while the project's folder is moving, so what's read of the project afterwards says where it is.
    pub async fn settled(&self, project: &str) {
        let rx = self.state.lock().unwrap().moving.get(project).cloned();
        if let Some(rx) = rx {
            until_done(rx).await;
        }
    }

    /// Whether the project's folder is moving now.
    pub fn is_moving(&self, project: &str) -> bool {
        self.state.lock().unwrap().moving.contains_key(project)
    }

    /// Holds the project's folder where it is (around a worktree setup), once a move under way is done.
    pub async fn hold(self: &Arc<Self>, project: &str) -> Hold {
        loop {
            let wait = {
                let mut s = self.state.lock().unwrap();
                match s.moving.get(project) {
                    Some(rx) => rx.clone(),
                    None => {
                        *s.holds.entry(project.to_owned()).or_default() += 1;
                        return Hold {
                            relocation: self.clone(),
                            project: project.to_owned(),
                        };
                    }
                }
            };
            until_done(wait).await;
        }
    }

    /// Marks the project's folder as moving until the sender is dropped (or sent): refused while a setup holds it;
    /// after a move under way.
    async fn start_moving(&self, project: &str) -> Result<Moving<'_>, Fail> {
        loop {
            let wait = {
                let mut s = self.state.lock().unwrap();
                if s.holds.get(project).copied().unwrap_or(0) > 0 {
                    return Err(conflict(
                        ConflictReason::InUse,
                        "one of the project's task worktrees is being set up; move its folder once that's done",
                    ));
                }
                match s.moving.get(project) {
                    Some(rx) => rx.clone(),
                    None => {
                        let (tx, rx) = watch::channel(false);
                        s.moving.insert(project.to_owned(), rx);
                        return Ok(Moving {
                            relocation: self,
                            project: project.to_owned(),
                            done: tx,
                        });
                    }
                }
            };
            until_done(wait).await;
        }
    }

    // ---- checks ----

    /// The paths `old` goes by: as stored, and where the folder really is (where Claude kept the conversations run in
    /// it).
    fn old_folders(old: &str) -> Vec<String> {
        match real_path(old) {
            Some(real) if !same_path(&real, old) => vec![old.to_owned(), real],
            _ => vec![old.to_owned()],
        }
    }

    /// The worktrees registered in `repo`, by their real paths.
    pub async fn worktree_list(&self, repo: &str) -> std::collections::HashSet<String> {
        let Some(o) = self
            .git_quiet(repo, &["worktree", "list", "--porcelain"])
            .await
        else {
            return Default::default();
        };
        lines(&o.stdout)
            .into_iter()
            .filter_map(|l| l.strip_prefix("worktree "))
            .map(canonical)
            .collect()
    }

    fn threads(&self, project: &str) -> Result<Vec<TaskRow>, Fail> {
        Ok(self.areas.db.read(|c| rows::threads(c, project))?)
    }

    fn check_move(&self, project: &Project, to: &str, threads: &[TaskRow]) -> Result<(), Fail> {
        let old = &project.repo_path;
        // Only this project's paths follow the folder: another project's (in any profile) on it, or on a folder
        // inside it, would be left pointing where it was, with its agents' folder gone from under them.
        let others: Vec<rows::Folder> = self
            .areas
            .db
            .read(rows::folders)?
            .into_iter()
            .filter(|p| {
                p.id != project.id && path_starts_with(&self.home(&p.repo_path), &self.home(old))
            })
            .collect();
        if !others.is_empty() {
            let names: Vec<&str> = others.iter().map(|p| p.name.as_str()).collect();
            return Err(conflict(
                ConflictReason::InUse,
                format!(
                    "{old} is also the folder of {} {}; move it there, or set each project's new path without moving",
                    if others.len() == 1 {
                        "project"
                    } else {
                        "projects"
                    },
                    names.join(", ")
                ),
            ));
        }
        if std::fs::read_link(old).is_ok() {
            let target = real_path(old).unwrap_or_else(|| "a missing folder".into());
            return Err(repo_path(format!(
                "{old} is a link to {target}; set the repository path to the folder itself instead of moving the link"
            )));
        }
        if !is_dir(old) {
            return Err(repo_path(format!(
                "{old} doesn't exist, so there's nothing to move; if the folder has already moved, set its new path without moving"
            )));
        }
        if exists(to) {
            return Err(repo_path(format!("{to} already exists")));
        }
        let parent = dirname(to);
        if !is_dir(&parent) || same_path(&parent, to) {
            return Err(repo_path(format!("{to}'s parent folder doesn't exist")));
        }
        if path_starts_with(to, old) {
            return Err(repo_path(format!("{to} is inside {old}")));
        }
        // Their agents are in the folder, or run git in it.
        let n = threads.iter().filter(|t| t.running).count();
        if n > 0 {
            return Err(conflict(
                ConflictReason::AgentRunning,
                format!(
                    "{n} of the project's agents {} running; stop {} before moving its folder",
                    if n == 1 { "is" } else { "are" },
                    if n == 1 { "it" } else { "them" }
                ),
            ));
        }
        Ok(())
    }

    /// Checks that `to` is the project's repository (after it was moved there, or by another path to it), so its
    /// tasks' worktrees and branches are still there and its agents work on it.
    async fn check_same_repo(
        &self,
        project: &Project,
        to: &str,
        threads: &[TaskRow],
        map: &Mapping,
    ) -> Result<(), Fail> {
        let old = &project.repo_path;
        if let Some(a) = real_path(old)
            && Some(&a) == real_path(to).as_ref()
        {
            return Ok(());
        }
        let not_it = |why: &str| {
            repo_path(format!(
                "{to} doesn't look like the project's repository: {why}"
            ))
        };
        if exists(old) && is_git_root(old) {
            // The folder is still there, so it hasn't moved, and `to` (which isn't it, or a link to it) is another
            // folder, even if it's a checkout of the same repository.
            return Err(repo_path(format!(
                "{to} isn't the project's repository folder, which is still at {old}"
            )));
        }
        // The folder has moved: the repository there has the project's worktrees (those kept inside it moved along,
        // and it still knows them by their old paths)…
        let worktrees: Vec<&str> = threads
            .iter()
            .filter_map(|t| t.worktree_path.as_deref())
            .filter(|wt| exists(wt) || map.of(wt).is_some_and(|m| exists(&m)))
            .collect();
        if !worktrees.is_empty() {
            if !is_git_root(to) {
                return Err(not_it("it isn't a git repository"));
            }
            let listed = self.worktree_list(to).await;
            let missing: Vec<&str> = worktrees
                .iter()
                .copied()
                .filter(|wt| {
                    // By its old path, or its new one if it has been repaired already.
                    let moved = map.of(wt);
                    !(listed.contains(&canonical(wt))
                        || listed.contains(*wt)
                        || moved.is_some_and(|m| listed.contains(&canonical(&m))))
                })
                .collect();
            if missing.is_empty() {
                return Ok(());
            }
            return Err(not_it(&format!(
                "it doesn't have the task worktree{} {}",
                if missing.len() == 1 { "" } else { "s" },
                missing.join(", ")
            )));
        }
        // …or the history it started from…
        let roots = self.areas.projects_repo_root(&project.id)?;
        if let Some(roots) = roots.as_deref().filter(|r| is_history(Some(r))) {
            if !is_git_root(to) {
                return Err(not_it("it isn't a git repository, and the project's was"));
            }
            let theirs = self.areas.projects_fingerprint(to).await;
            if !is_history(Some(&theirs)) {
                return Err(not_it(
                    "it has no commits, and the project's repository had",
                ));
            }
            let ours: Vec<&str> = theirs.split(' ').collect();
            if roots.split(' ').any(|r| ours.contains(&r)) {
                return Ok(());
            }
            // A shallow clone's history starts where it was cut off, which is no root once the rest is fetched
            // (HA-42): the commit is in the history all the same.
            for r in roots.split(' ') {
                if self
                    .git_quiet(to, &["merge-base", "--is-ancestor", r, "HEAD"])
                    .await
                    .is_some_and(|o| o.ok)
                {
                    return Ok(());
                }
            }
            return Err(not_it(
                "it has none of the commits the project's history started from",
            ));
        }
        // …or, when the board doesn't know its history, its tasks' branches.
        let mut branches: Vec<&str> = vec![];
        for b in threads.iter().filter_map(|t| t.branch.as_deref()) {
            if !branches.contains(&b) {
                branches.push(b);
            }
        }
        if branches.is_empty() {
            let fix = if exists(old) {
                "To move the project's folder, move it with the board to a path that doesn't exist yet; to use that folder, add it as a new project"
            } else {
                "Move the folder back and move it with the board instead, or add it as a new project"
            };
            return Err(repo_path(format!(
                "can't tell whether {to} is the same folder as the project's ({old}): the board has no record of its git history. {fix}"
            )));
        }
        for b in branches {
            let r = format!("refs/heads/{b}");
            if self
                .git_quiet(to, &["rev-parse", "--verify", "--quiet", &r])
                .await
                .is_some_and(|o| o.ok)
            {
                return Ok(());
            }
        }
        Err(not_it("it has none of its tasks' branches"))
    }

    /// Whether the project's folder can change to `given` (see [`Relocation::update`]), changing nothing.
    pub async fn check(
        &self,
        project: &Project,
        given: &str,
        move_folder: bool,
    ) -> Result<(), Fail> {
        let to = self.home(given);
        if !to.starts_with('/') {
            return Err(repo_path(format!(
                "the repository path must be absolute (got {given})"
            )));
        }
        let threads = self.threads(&project.id)?;
        if move_folder {
            return self.check_move(project, &to, &threads);
        }
        if !is_dir(&to) {
            return Err(repo_path(format!("{to} isn't a folder")));
        }
        let n = canonical(&to);
        let map = Mapping {
            from: Self::old_folders(&project.repo_path),
            to: n.clone(),
        };
        self.check_same_repo(project, &n, &threads, &map).await
    }

    // ---- the change ----

    /// The git folder `repo` and its worktrees share: its .git, or for a linked checkout, its main checkout's.
    async fn common_dir(&self, repo: &str) -> Option<String> {
        self.git_quiet(
            repo,
            &["rev-parse", "--path-format=absolute", "--git-common-dir"],
        )
        .await
        .filter(|o| o.ok)
        .map(|o| o.stdout.trim().to_owned())
    }

    /// Points git's links between the worktrees and their git folder `common` at where they are now when they still
    /// name an old folder: older versions of `git worktree repair` leave a link alone while its old path still leads
    /// to the right place (through a symlink, say).
    fn relink_git(common: &str, map: &Mapping, worktrees: &[String]) {
        let fix = |file: &str, prefix: &str| {
            let Some(text) = read_text(file) else { return };
            let t = text.trim_end();
            let Some(old) = t.strip_prefix(prefix) else {
                return;
            };
            let Some(n) = map.of(old) else { return };
            if same_path(&n, old) {
                return;
            }
            if let Err(e) = std::fs::write(file, format!("{prefix}{n}\n")) {
                tracing::warn!(module = "relocation", "pointing {file} at {n}: {e}");
            }
        };
        // Each worktree's .git file names its folder in the git folder's worktrees, and that folder's gitdir file
        // names the worktree's .git file (the project's own too, when it's a linked checkout).
        for wt in worktrees {
            fix(&format!("{wt}/.git"), "gitdir: ");
        }
        for d in read_dir(&format!("{common}/worktrees")) {
            fix(&format!("{d}/gitdir"), "");
        }
    }

    /// The submodules' git folders in `dir` (a .git/modules), theirs included: a name may have slashes in it.
    fn find_modules(dir: &str) -> Vec<String> {
        let mut out = vec![];
        for e in read_dir(dir) {
            if !is_dir(&e) {
                continue;
            }
            if is_file(&format!("{e}/HEAD")) && is_file(&format!("{e}/config")) {
                out.extend(Self::find_modules(&format!("{e}/modules")));
                out.push(e);
            } else {
                out.extend(Self::find_modules(&e));
            }
        }
        out
    }

    /// Reconnects the submodules checked out in the moved repository folder `repo` and its worktrees with their git
    /// folders in `common`. Git links the two with paths relative to each other, which no longer lead there once only
    /// one of them has moved. Links that still lead to the right place are left as they are.
    async fn relink_submodules(&self, repo: &str, common: &str, map: &Mapping, from: &[String]) {
        let mut modules = Self::find_modules(&format!("{common}/modules"));
        for d in read_dir(&format!("{common}/worktrees")) {
            modules.extend(Self::find_modules(&format!("{d}/modules")));
        }
        // Where the repository was, as git saw it.
        let Some(old) = from.last() else { return };
        for module in modules {
            let config_file = format!("{module}/config");
            let Some(o) = self
                .git_quiet(
                    repo,
                    &["config", "-f", &config_file, "--get", "core.worktree"],
                )
                .await
            else {
                continue;
            };
            if !o.ok {
                continue;
            }
            let wtree = o.stdout.trim().to_owned();
            // The checkout, from where the module's folder was (moved along if it's in the folder), and where it is
            // now.
            let was = match strip_path_prefix(&module, repo) {
                Some(inside) => join(old, &inside),
                None => module.clone(),
            };
            let at = normalize(&join(&was, &wtree));
            let checkout = map.of(&at).unwrap_or(at);
            let gitfile = format!("{checkout}/.git");
            let Some(text) = read_text(&gitfile) else {
                continue;
            };
            let Some(linked) = text.trim_end().strip_prefix("gitdir: ") else {
                continue;
            };
            let linked_at = if linked.starts_with('/') {
                normalize(linked)
            } else {
                join(&checkout, linked)
            };
            if !same_path(&linked_at, &module) {
                let rel = relative(&checkout, &module);
                if let Err(e) = std::fs::write(&gitfile, format!("gitdir: {rel}\n")) {
                    tracing::warn!(module = "relocation", "pointing {gitfile} at {module}: {e}");
                }
            }
            let wtree_at = if wtree.starts_with('/') {
                normalize(&wtree)
            } else {
                join(&module, &wtree)
            };
            if !same_path(&wtree_at, &checkout) {
                let rel = relative(&module, &checkout);
                if let Some(set) = self
                    .git_quiet(repo, &["config", "-f", &config_file, "core.worktree", &rel])
                    .await
                    && !set.ok
                {
                    tracing::warn!(
                        module = "relocation",
                        "pointing {module} at {checkout}: {}",
                        set.stderr.trim()
                    );
                }
            }
        }
    }

    /// The Claude config folder a thread's conversation is in (the old `task_config_dir`); none for a Codex or an ACP
    /// thread.
    fn conversation_dir(&self, t: &TaskRow, session: &str) -> Result<Option<String>, Fail> {
        let db = &self.areas.db;
        let mut cfg = match &t.claude_config_id {
            Some(id) => db.read(|c| agent_config::get(c, id))?,
            None => None,
        };
        if cfg.is_none() && t.claude_config_id.is_some() {
            // Its config is gone: the first it can use.
            let first = db.read(|c| {
                let project = match &t.project_id {
                    Some(p) => huntaway_board::tasks::repo::project(c, p)?,
                    None => None,
                };
                let ids = huntaway_board::tasks::repo::configs(c, &t.profile_id, project.as_ref())?;
                match ids.first() {
                    Some(id) => Ok::<_, Fail>(agent_config::get(c, id)?),
                    None => Ok(None),
                }
            })?;
            cfg = first;
        }
        if cfg.as_ref().is_some_and(|c| c.agent != Agent::Claude) {
            return Ok(None);
        }
        let current = cfg
            .as_ref()
            .map(|c| c.config_dir.trim().to_owned())
            .filter(|d| !d.is_empty());
        let was = db
            .read(|c| rows::session_config_dir(c, &t.id, session))?
            .map(|w| w.trim().to_owned());
        let mut dir = current.clone();
        if let Some(was) = was
            && was != current.clone().unwrap_or_default()
        {
            dir = if was.is_empty() {
                None
            } else if exists(&self.home(&was)) {
                Some(was)
            } else {
                current
            };
        }
        Ok(Some(
            self.home(
                &dir.or_else(|| self.claude_config_dir.clone())
                    .unwrap_or_else(|| "~/.claude".into()),
            ),
        ))
    }

    /// Claude Code keeps a conversation under its config's `projects/<folder>`, named after the folder it ran in, and
    /// only resumes it from there. Copies the thread's, if it ran in one of `from`, to `to`'s, leaving the original.
    fn copy_session(&self, t: &TaskRow, from: &[String], to: &str) {
        let Some(sid) = &t.session_id else { return };
        let dir = match self.conversation_dir(t, sid) {
            Ok(Some(d)) => d,
            Ok(None) => return,
            Err(e) => {
                tracing::warn!(module = "relocation", "{}'s conversation: {e:?}", t.id);
                return;
            }
        };
        let dest = format!("{dir}/projects/{}", claude_project_dir(to));
        for f in from {
            let src = format!("{dir}/projects/{}", claude_project_dir(f));
            if src == dest || !exists(&format!("{src}/{sid}.jsonl")) {
                continue;
            }
            // The transcript, and its folder of subagents' transcripts and tool results.
            for name in [format!("{sid}.jsonl"), sid.clone()] {
                let (a, b) = (format!("{src}/{name}"), format!("{dest}/{name}"));
                if !exists(&a) {
                    continue;
                }
                if let Err(e) = copy_newer(Path::new(&a), Path::new(&b)) {
                    tracing::warn!(module = "relocation", "copying {a} to {b}: {e}");
                }
            }
            return;
        }
    }

    /// The folder a task's worktree is in, or was in before it was removed, which is where setting it up again puts
    /// it.
    fn worktree_folder(&self, project: &Project, task: &TaskRow) -> Option<String> {
        if let Some(wt) = &task.worktree_path {
            return Some(wt.clone());
        }
        task.branch.as_ref()?;
        Some(format!(
            "{}/{}",
            self.home(&project.worktrees_root),
            folder_name(
                &project.key,
                &project.former_keys,
                task.branch.as_deref(),
                &task.title,
                task.number,
                task.set_branch.as_deref(),
            )
        ))
    }

    /// Changes `project`'s folder to `given`, moving it there first when `move_folder`: the project's paths to store.
    async fn change(
        &self,
        project: &Project,
        given: &str,
        move_folder: bool,
    ) -> Result<Relocated, Fail> {
        self.check(project, given, move_folder).await?;
        let to = self.home(given);
        let old = &project.repo_path;
        let from = Self::old_folders(old);
        let threads = self.threads(&project.id)?;
        if move_folder && let Err(e) = std::fs::rename(old, &to) {
            let hint = if e.raw_os_error() == Some(libc::EXDEV) {
                " (it's on another filesystem: move it yourself, then set the new path)"
            } else {
                ""
            };
            return Err(repo_path(format!("moving {old} to {to}: {e}{hint}")));
        }
        let n = canonical(&to);
        let map = Mapping {
            from: from.clone(),
            to: n.clone(),
        };
        // Worktrees kept inside the repository moved along with it.
        let mut moved: Vec<String> = vec![];
        for t in &threads {
            let Some(wt) = &t.worktree_path else { continue };
            let Some(dest) = map.of(wt).filter(|d| !same_path(d, wt)) else {
                continue;
            };
            let set = dest.clone();
            let _ = self
                .areas
                .tasks_change(
                    &t.id,
                    move |_| {
                        Some(huntaway_board::tasks::columns::TaskColumns {
                            worktree_path: Some(Some(set)),
                            ..Default::default()
                        })
                    },
                    &Actor::Board,
                )
                .await;
            moved.push(dest);
        }
        if is_git_root(&n) {
            // Points the worktrees' .git files at the repository's new place, and the repository at the worktrees that
            // moved.
            let mut args: Vec<&str> = vec!["worktree", "repair"];
            args.extend(moved.iter().map(String::as_str));
            match self.git.run(&n, &args).await {
                Err(e) => tracing::warn!(module = "relocation", "git worktree repair in {n}: {e}"),
                Ok(o) if !o.ok => {
                    tracing::warn!(
                        module = "relocation",
                        "git worktree repair in {n}: {}",
                        o.stderr.trim()
                    )
                }
                Ok(_) => {}
            }
            let worktrees: Vec<String> = threads
                .iter()
                .filter_map(|t| t.worktree_path.as_deref())
                .map(|wt| map.of(wt).unwrap_or_else(|| wt.to_owned()))
                .collect();
            let common = self
                .common_dir(&n)
                .await
                .unwrap_or_else(|| format!("{n}/.git"));
            Self::relink_git(&common, &map, &worktrees);
            // The folders linked into them lead into the old folder.
            for wt in &worktrees {
                relink(&self.git, wt, &project.link_folders, |p| map.of(p)).await;
            }
            self.relink_submodules(&n, &common, &map, &from).await;
        }
        let inside = |p: &str| map.of(p).filter(|d| d != p);
        let scratch = inside(&project.scratch_path);
        // Each thread's conversation, from the folder it ran in: the repository, or its worktree (a review thread's is
        // the task's it reviews).
        for t in &threads {
            self.copy_session(t, &from, &n);
            let owner_id = if t.kind == TaskKind::Review {
                t.parent_id.clone()
            } else {
                Some(t.id.clone())
            };
            let owner = owner_id.and_then(|o| threads.iter().find(|x| x.id == o));
            if let Some(was) = owner.and_then(|o| self.worktree_folder(project, o))
                && let Some(dest) = map.of(&was).filter(|d| !same_path(d, &was))
            {
                self.copy_session(t, &[was], &dest);
            }
        }
        // Scratch tasks that were the project's scratch chats work in its scratch folder.
        if let Some(scratch) = &scratch {
            let chats = self
                .areas
                .db
                .read(|c| rows::in_work_dir(c, &project.scratch_path))?;
            for t in chats {
                self.copy_session(&t, std::slice::from_ref(&project.scratch_path), scratch);
                let set = scratch.clone();
                let _ = self
                    .areas
                    .tasks_change(
                        &t.id,
                        move |_| {
                            Some(huntaway_board::tasks::columns::TaskColumns {
                                work_dir: Some(Some(set)),
                                ..Default::default()
                            })
                        },
                        &Actor::Board,
                    )
                    .await;
            }
        }
        Ok(Relocated {
            repo_path: n.clone(),
            worktrees_root: inside(&project.worktrees_root),
            scratch_path: scratch,
            repo_root: self.areas.projects_fingerprint(&n).await,
        })
    }

    /// `projects.update` (`Relocation.update`, and an agent's approved `update_project`): `Projects.update`, and with
    /// a new `repo_path` the project's folder changes: with `move_repo` the folder is moved there (refused while a
    /// worktree setup holds it, its agents run, another project is on it…), else it is checked to be the project's
    /// repository where it is now. Either way its worktrees, links and conversations follow.
    pub async fn update(self: &Arc<Self>, id: &str, patch: &ProjectPatch) -> Result<Project, Fail> {
        let before = self.areas.projects_get(id)?;
        let given = patch.repo_path.as_deref().map(str::trim).map(str::to_owned);
        let changes = given
            .as_deref()
            .is_some_and(|g| self.home(g) != before.repo_path);
        if patch.move_repo == Some(true) && !changes {
            return Err(Fail::Error(RpcError::invalid(
                "move_repo",
                "move_repo needs a new repo_path to move the folder to",
            )));
        }
        if !changes {
            let mut rest = patch.clone();
            rest.move_repo = None;
            rest.repo_path = None;
            return self.areas.projects_update(id, &rest).await;
        }
        let given = given.unwrap_or_default();
        let move_folder = patch.move_repo == Some(true);
        // From the folder's move to the write that records where it went, one step a caller going away can't cut in
        // two: a task of its own.
        let me = self.clone();
        let id = id.to_owned();
        let patch = patch.clone();
        tokio::spawn(async move {
            // Agents of the project wait to start until the project says where it is now (`settled`).
            let _moving = me.start_moving(&id).await?;
            let mover = me.clone();
            me.areas
                .projects_relocate(&id, &patch, move |p| async move {
                    mover.change(&p, &given, move_folder).await
                })
                .await
        })
        .await
        .unwrap_or_else(|e| Err(Fail::Defect(format!("the move stopped: {e}"))))
    }
}

/// A project's folder marked as moving, until dropped.
struct Moving<'a> {
    relocation: &'a Relocation,
    project: String,
    done: watch::Sender<bool>,
}

impl Drop for Moving<'_> {
    fn drop(&mut self) {
        self.relocation
            .state
            .lock()
            .unwrap()
            .moving
            .remove(&self.project);
        let _ = self.done.send(true);
    }
}

/// Copies the files in `from` that `to` doesn't have, or has an older copy of. Copies keep their original's time, so
/// one that hasn't changed on either side since isn't copied again.
fn copy_newer(from: &Path, to: &Path) -> std::io::Result<()> {
    let st = std::fs::metadata(from)?;
    if st.is_dir() {
        std::fs::create_dir_all(to)?;
        for e in std::fs::read_dir(from)? {
            let e = e?;
            copy_newer(&e.path(), &to.join(e.file_name()))?;
        }
        return Ok(());
    }
    let mtime = st.modified().ok();
    let theirs = std::fs::metadata(to).ok().and_then(|m| m.modified().ok());
    if let (Some(t), Some(m)) = (theirs, mtime)
        && t >= m
    {
        return Ok(());
    }
    if let Some(parent) = to.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::copy(from, to)?;
    if let Some(m) = mtime {
        let f = std::fs::File::options().write(true).open(to)?;
        f.set_times(std::fs::FileTimes::new().set_accessed(m).set_modified(m))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_claudes_folder_for_a_working_folder() {
        assert_eq!(
            claude_project_dir("/home/me/my repo.x"),
            "-home-me-my-repo-x"
        );
    }

    #[test]
    fn works_out_paths_as_node_does() {
        assert_eq!(normalize("/a/b/../c/./d/"), "/a/c/d");
        assert_eq!(relative("/a/b/c", "/a/d"), "../../d");
        assert_eq!(relative("/a/b", "/a/b/c/d"), "c/d");
        assert_eq!(dirname("/a/b"), "/a");
        assert_eq!(join("/a/b", "../c"), "/a/c");
    }
}
