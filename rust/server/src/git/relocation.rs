//! Moving a project's repository to another folder.

use std::collections::{BTreeSet, HashMap};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use rusqlite::Connection;
use tokio::sync::{OwnedRwLockReadGuard, RwLock};

use super::files::relink;
use super::run::{Git, canonical, git};
use super::worktrees::folder_name;
use crate::app::{App, Inner};
use crate::contract::types::*;
use crate::error::{Error, Res, conflict, invalid};
use crate::platform::changes::Actor;
use crate::platform::row::Rows;
use crate::platform::text::{some, trim_path};
use crate::profiles::checks::{is_are, refuse_while_running};
use crate::profiles::configs;
use crate::projects::{self, Moved};
use crate::tasks::repo::{self, Edit, put};
use crate::{tasks, warn};

/// Which projects' folders are in use by worktrees being set up, and which are being moved.
#[derive(Default)]
pub struct Moves(Mutex<HashMap<String, Arc<RwLock<()>>>>);
impl Moves {
    fn of(&self, project: &str) -> Arc<RwLock<()>> {
        let mut all = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        all.retain(|_, l| Arc::strong_count(l) > 1);
        all.entry(project.to_owned()).or_default().clone()
    }
}

/// Keeps a project's folder where it is.
pub async fn hold(app: &Inner, project: &str) -> OwnedRwLockReadGuard<()> {
    app.moves.of(project).read_owned().await
}
/// Until the project's repository isn't being moved.
pub async fn settled(app: &Inner, project: &str) {
    drop(hold(app, project).await);
}

/// Where a path is now that was in one of the folders that moved.
struct Mapping {
    from: Vec<String>,
    to: String,
}
impl Mapping {
    /// A folder that moved, by its name and by where that led.
    fn of(old: &str, to: &str) -> Self {
        let mut from = vec![old.to_owned()];
        from.extend(canonical(old).filter(|real| *real != trim_path(old)));
        Self { from, to: to.to_owned() }
    }
    /// The path there, for one that was in the folder.
    fn at(&self, path: &str) -> Option<String> {
        let rest = self.from.iter().find_map(|f| Path::new(path).strip_prefix(f).ok())?;
        Some(if rest.as_os_str().is_empty() { self.to.clone() } else { format!("{}/{}", self.to, rest.to_string_lossy()) })
    }
    /// The same, when that is another path.
    fn moved(&self, path: &str) -> Option<String> {
        self.at(path).filter(|to| trim_path(to) != trim_path(path))
    }
}

fn no(why: impl Into<String>) -> Error {
    invalid("repo_path", why)
}
fn is_git_root(dir: &str) -> bool {
    Path::new(dir).join(".git").exists()
}
fn threads_of(c: &Connection, project: &str) -> Res<Vec<Task>> {
    repo::wanted(c, "t.project_id = ? AND t.kind IN ('task', 'review') ORDER BY t.rowid", [project])
}

/// Whether the project's folder can be moved to `to`.
fn check_move(app: &Inner, project: &Project, to: &str, threads: &[Task]) -> Res<()> {
    let old = &project.repo_path;
    let inside = |p: &Project| p.id != project.id && Path::new(&app.config.expand(&p.repo_path)).starts_with(app.config.expand(old));
    let others: Vec<String> = app.read(|t| projects::repo::all(t))?.into_iter().filter(inside).map(|p| p.name).collect();
    if !others.is_empty() {
        let who = if others.len() == 1 { "project" } else { "projects" };
        return Err(conflict(
            ConflictReason::InUse,
            format!("{old} is also the folder of {who} {}; move it there, or set each project's new path without moving", others.join(", ")),
        ));
    }
    if Path::new(old).is_symlink() {
        let target = canonical(old).unwrap_or_else(|| "a missing folder".into());
        return Err(no(format!("{old} is a link to {target}; set the repository path to the folder itself instead of moving the link")));
    }
    if !Path::new(old).is_dir() {
        return Err(no(format!("{old} doesn't exist, so there's nothing to move; if the folder has already moved, set its new path without moving")));
    }
    if Path::new(to).symlink_metadata().is_ok() {
        return Err(no(format!("{to} already exists")));
    }
    if !Path::new(to).parent().is_some_and(Path::is_dir) {
        return Err(no(format!("{to}'s parent folder doesn't exist")));
    }
    if Path::new(to).starts_with(old) {
        return Err(no(format!("{to} is inside {old}")));
    }
    let running = i64::try_from(threads.iter().filter(|t| t.running).count()).unwrap_or(i64::MAX);
    refuse_while_running(running, |n| {
        format!("{n} of the project's agents {} running; stop {} before moving its folder", is_are(n), if n == 1 { "it" } else { "them" })
    })
}

/// Whether `to`, where the folder is said to be now, is the project's repository.
async fn check_same(app: &Inner, project: &Project, to: &str, threads: &[Task], map: &Mapping) -> Res<()> {
    let old = &project.repo_path;
    if canonical(old).is_some_and(|a| canonical(to) == Some(a)) {
        return Ok(());
    }
    let not_it = |why: String| Err(no(format!("{to} doesn't look like the project's repository: {why}")));
    if is_git_root(old) {
        return Err(no(format!("{to} isn't the project's repository folder, which is still at {old}")));
    }
    let g = git(app, to);
    let there = |wt: &&String| Path::new(wt).exists() || map.at(wt).is_some_and(|m| Path::new(&m).exists());
    let worktrees: Vec<&String> = threads.iter().filter_map(|t| t.worktree_path.as_ref()).filter(there).collect();
    if !worktrees.is_empty() {
        if !is_git_root(to) {
            return not_it("it isn't a git repository".into());
        }
        let listed: Vec<String> = g.worktrees().await.unwrap_or_default().into_iter().map(|(dir, _)| projects::canonical(&dir)).collect();
        let known = |wt: &str| listed.contains(&projects::canonical(wt)) || map.at(wt).is_some_and(|m| listed.contains(&projects::canonical(&m)));
        let missing: Vec<&str> = worktrees.iter().map(|w| w.as_str()).filter(|w| !known(w)).collect();
        let s = if missing.len() == 1 { "" } else { "s" };
        return if missing.is_empty() { Ok(()) } else { not_it(format!("it doesn't have the task worktree{s} {}", missing.join(", "))) };
    }
    let roots = app.read(|t| projects::repo::repo_root(t, &project.id))?;
    if let Some(roots) = roots.filter(|r| projects::is_history(Some(r))) {
        if !is_git_root(to) {
            return not_it("it isn't a git repository, and the project's was".into());
        }
        let theirs = projects::fingerprint(to).await;
        if !projects::is_history(Some(&theirs)) {
            return not_it("it has no commits, and the project's repository had".into());
        }
        for root in roots.split(' ') {
            if theirs.split(' ').any(|t| t == root) || g.is_ancestor(root, "HEAD").await {
                return Ok(());
            }
        }
        return not_it("it has none of the commits the project's history started from".into());
    }
    let branches: BTreeSet<&str> = threads.iter().filter_map(|t| t.branch.as_deref()).collect();
    if branches.is_empty() {
        let fix = if Path::new(old).exists() {
            "To move the project's folder, move it with the board to a path that doesn't exist yet; to use that folder, add it as a new project"
        } else {
            "Move the folder back and move it with the board instead, or add it as a new project"
        };
        return Err(no(format!("can't tell whether {to} is the same folder as the project's ({old}): the board has no record of its git history. {fix}")));
    }
    for b in branches {
        if g.holds(&["rev-parse", "--verify", "--quiet", &format!("refs/heads/{b}")]).await {
            return Ok(());
        }
    }
    not_it("it has none of its tasks' branches".into())
}

/// Whether the project's folder can be moved to `given`, or be said to be there already.
pub async fn check(app: &Inner, project: &Project, given: &str, move_folder: bool) -> Res<()> {
    let to = app.config.expand(given);
    if !Path::new(&to).is_absolute() {
        return Err(no(format!("the repository path must be absolute (got {given})")));
    }
    let threads = app.read(|t| threads_of(t, &project.id))?;
    if move_folder {
        return check_move(app, project, &to, &threads);
    }
    if !Path::new(&to).is_dir() {
        return Err(no(format!("{to} isn't a folder")));
    }
    let to = projects::canonical(&to);
    check_same(app, project, &to, &threads, &Mapping::of(&project.repo_path, &to)).await
}

fn logged(what: String, done: std::io::Result<()>) {
    if let Err(e) = done {
        warn!("relocation", "{what}: {e}");
    }
}
fn entries(dir: &str) -> Vec<String> {
    let mut all: Vec<String> = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path().to_string_lossy().into_owned()).collect();
    all.sort();
    all
}

/// Points the repository and its worktrees at each other again.
fn relink_git(common: &str, map: &Mapping, worktrees: &[String]) {
    let fix = |file: String, prefix: &str| {
        let Ok(text) = std::fs::read_to_string(&file) else { return };
        if let Some(to) = text.trim_end().strip_prefix(prefix).and_then(|old| map.moved(old)) {
            logged(format!("pointing {file} at {to}"), std::fs::write(&file, format!("{prefix}{to}\n")));
        }
    };
    worktrees.iter().for_each(|wt| fix(format!("{wt}/.git"), "gitdir: "));
    entries(&format!("{common}/worktrees")).into_iter().for_each(|d| fix(format!("{d}/gitdir"), ""));
}

/// The submodules' repositories in a folder, the inner ones first.
fn modules_in(dir: &str) -> Vec<String> {
    let mut all = vec![];
    for e in entries(dir).into_iter().filter(|e| Path::new(e).is_dir()) {
        if Path::new(&e).join("HEAD").is_file() && Path::new(&e).join("config").is_file() {
            all.extend(modules_in(&format!("{e}/modules")));
            all.push(e);
        } else {
            all.extend(modules_in(&e));
        }
    }
    all
}
/// A path without `.` and `..`, whatever is there.
fn plain(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::ParentDir => drop(out.pop()),
            Component::CurDir => {}
            part => out.push(part),
        }
    }
    out
}
fn relative(from: &Path, to: &Path) -> String {
    let (from, to): (Vec<_>, Vec<_>) = (from.components().collect(), to.components().collect());
    let same = from.iter().zip(&to).take_while(|(a, b)| a == b).count();
    let up = std::iter::repeat_n(Component::ParentDir, from.len() - same);
    up.chain(to[same..].iter().copied()).collect::<PathBuf>().to_string_lossy().into_owned()
}
/// The same for submodules, whose repositories and checkouts name each other too.
async fn relink_submodules(g: Git<'_>, common: &str, map: &Mapping) {
    let mut modules = modules_in(&format!("{common}/modules"));
    modules.extend(entries(&format!("{common}/worktrees")).iter().flat_map(|d| modules_in(&format!("{d}/modules"))));
    let Some(old) = map.from.last() else { return };
    for module in modules {
        let (at, config) = (Path::new(&module), format!("{module}/config"));
        let Some(tree) = g.says(&["config", "-f", &config, "--get", "core.worktree"]).await else { continue };
        // Its checkout is named from where the repository was.
        let was = at.strip_prefix(g.dir).map_or_else(|_| at.to_owned(), |inside| Path::new(old).join(inside));
        let checkout = plain(&was.join(&tree)).to_string_lossy().into_owned();
        let checkout = map.at(&checkout).unwrap_or(checkout);
        let link = format!("{checkout}/.git");
        let Some(linked) = std::fs::read_to_string(&link).ok().and_then(|t| t.trim_end().strip_prefix("gitdir: ").map(str::to_owned)) else { continue };
        let checkout = Path::new(&checkout);
        if plain(&checkout.join(linked)) != at {
            logged(format!("pointing {link} at {module}"), std::fs::write(&link, format!("gitdir: {}\n", relative(checkout, at))));
        }
        if plain(&at.join(tree)) != checkout
            && let Err(why) = g.out(&["config", "-f", &config, "core.worktree", &relative(at, checkout)]).await
        {
            warn!("relocation", "pointing {module} at {}: {why}", checkout.display());
        }
    }
}

/// The folder Claude Code keeps a folder's conversations in.
pub fn claude_project_dir(cwd: &str) -> String {
    cwd.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect()
}
/// Copies a file or folder over an older one.
fn copy_newer(from: &Path, to: &Path) -> std::io::Result<()> {
    let is = from.metadata()?;
    if is.is_dir() {
        std::fs::create_dir_all(to)?;
        return std::fs::read_dir(from)?.try_for_each(|e| e.and_then(|e| copy_newer(&e.path(), &to.join(e.file_name()))));
    }
    if to.metadata().and_then(|t| t.modified()).is_ok_and(|theirs| is.modified().is_ok_and(|ours| theirs >= ours)) {
        return Ok(());
    }
    to.parent().map_or(Ok(()), std::fs::create_dir_all)?;
    std::fs::copy(from, to)?;
    std::fs::File::options().write(true).open(to)?.set_modified(is.modified()?)
}
/// Where the task's conversation with Claude is kept: in the config folder it was started with, while that is there.
fn conversations(app: &Inner, t: &Task, session: &str) -> Res<Option<String>> {
    let (config, was) = app.read(|c| {
        let mut config = t.claude_config_id.as_deref().map_or(Ok(None), |id| configs::get(c, id))?;
        if config.is_none()
            && t.claude_config_id.is_some()
            && let Some(first) = repo::configs(c, &t.profile_id, t.project_id.as_deref())?.first()
        {
            config = configs::get(c, first)?;
        }
        let was: Option<String> = c.one("SELECT config_dir FROM runs WHERE task_id = ? AND session_id = ? ORDER BY seq LIMIT 1", [&t.id, session])?;
        Ok((config, was))
    })?;
    if config.as_ref().is_some_and(|c| c.agent != Agent::Claude) {
        return Ok(None);
    }
    let current = config.and_then(|c| some(&c.config_dir));
    let dir = match was.map(|w| w.trim().to_owned()) {
        Some(was) if Some(&was) != current.as_ref() => match was.as_str() {
            "" => None,
            _ if Path::new(&app.config.expand(&was)).exists() => Some(was),
            _ => current,
        },
        _ => current,
    };
    let dir = dir.or_else(|| app.config.claude_config_dir.clone()).unwrap_or_else(|| "~/.claude".into());
    Ok(Some(app.config.expand(&dir)))
}
/// Copies the task's conversation to where Claude Code looks for it from the new folder.
fn copy_session(app: &Inner, t: &Task, from: &[String], to: &str) -> Res<()> {
    let Some(session) = &t.session_id else { return Ok(()) };
    let Some(dir) = conversations(app, t, session)? else { return Ok(()) };
    let of = |cwd: &str| Path::new(&dir).join("projects").join(claude_project_dir(cwd));
    let dest = of(to);
    let is_there = |src: &PathBuf| *src != dest && src.join(format!("{session}.jsonl")).exists();
    if let Some(src) = from.iter().map(|f| of(f)).find(is_there) {
        for name in [format!("{session}.jsonl"), session.clone()] {
            if src.join(&name).exists() {
                logged(format!("copying {name} to {}", dest.display()), copy_newer(&src.join(&name), &dest.join(&name)));
            }
        }
    }
    Ok(())
}

async fn edited(app: &App, id: &str, set: impl FnOnce(&mut Edit)) -> Res<()> {
    let decide = |t: &Task| {
        let mut edit = Edit::of(t);
        set(&mut edit);
        Some(edit)
    };
    tasks::unless_gone(tasks::change(app, id, Actor::Board, decide).await).map(drop)
}

/// Moves the folder, or follows it where it was moved, with what names it.
async fn follow(app: &App, project: &Project, given: &str, move_folder: bool) -> Res<Moved> {
    check(app, project, given, move_folder).await?;
    let (to, old) = (app.config.expand(given), &project.repo_path);
    let threads = app.read(|t| threads_of(t, &project.id))?;
    let mut map = Mapping::of(old, &to);
    if move_folder {
        std::fs::rename(old, &to).map_err(|e| {
            let far = e.kind() == std::io::ErrorKind::CrossesDevices;
            let far = if far { " (it's on another filesystem: move it yourself, then set the new path)" } else { "" };
            no(format!("moving {old} to {to}: {e}{far}"))
        })?;
    }
    map.to = projects::canonical(&to);
    let now = map.to.clone();
    let mut moved = vec![];
    for t in &threads {
        if let Some(wt) = t.worktree_path.as_deref().and_then(|wt| map.moved(wt)) {
            edited(app, &t.id, |edit| put!(edit.worktree_path = Some(wt.clone()))).await?;
            moved.push(wt);
        }
    }
    if is_git_root(&now) {
        let g = git(app, &now);
        let repair: Vec<&str> = ["worktree", "repair"].into_iter().chain(moved.iter().map(String::as_str)).collect();
        if let Err(why) = g.out(&repair).await {
            warn!("relocation", "in {now}: {why}");
        }
        let worktrees: Vec<String> = threads.iter().filter_map(|t| t.worktree_path.as_ref()).map(|wt| map.at(wt).unwrap_or_else(|| wt.clone())).collect();
        let common = g.says(&["rev-parse", "--path-format=absolute", "--git-common-dir"]).await.unwrap_or_else(|| format!("{now}/.git"));
        relink_git(&common, &map, &worktrees);
        for wt in &worktrees {
            relink(app, wt, &project.link_folders, |p| map.at(p)).await;
        }
        relink_submodules(g, &common, &map).await;
    }
    let scratch = map.moved(&project.scratch_path);
    for t in &threads {
        copy_session(app, t, &map.from, &now)?;
        let owner = if t.kind == TaskKind::Review { t.parent_id.as_ref() } else { Some(&t.id) };
        let Some(owner) = threads.iter().find(|o| Some(&o.id) == owner) else { continue };
        let planned = |branch: &str| {
            let name = folder_name(project, &owner.title, owner.number, Some(branch), owner.set_branch.as_deref());
            format!("{}/{name}", app.config.expand(&project.worktrees_root))
        };
        let was = owner.worktree_path.clone().or_else(|| owner.branch.as_deref().map(planned));
        if let Some((was, dest)) = was.and_then(|was| map.moved(&was).map(|dest| (was, dest))) {
            copy_session(app, t, &[was], &dest)?;
        }
    }
    if let Some(scratch) = &scratch {
        for t in app.read(|c| repo::wanted(c, "t.work_dir = ? ORDER BY t.rowid", [&project.scratch_path]))? {
            copy_session(app, &t, std::slice::from_ref(&project.scratch_path), scratch)?;
            edited(app, &t.id, |edit| put!(edit.work_dir = Some(scratch.clone()))).await?;
        }
    }
    let repo_root = projects::fingerprint(&now).await;
    Ok(Moved { worktrees_root: map.moved(&project.worktrees_root), scratch_path: scratch, repo_root, repo_path: now })
}

/// Changes a project, moving its folder or following it when its path is another one.
pub async fn update(app: &App, id: &str, patch: &ProjectPatch) -> Res<Project> {
    let before = projects::get(app, id)?;
    let move_folder = patch.move_repo == Some(true);
    let Some(given) = patch.repo_path.as_deref().map(str::trim).filter(|p| app.config.expand(p) != before.repo_path) else {
        if move_folder {
            return Err(invalid("move_repo", "move_repo needs a new repo_path to move the folder to"));
        }
        return projects::update(app, id, &ProjectPatch { move_repo: None, ..patch.clone() }).await;
    };
    projects::relocate(app, id, patch, async |project| {
        let held = || conflict(ConflictReason::InUse, "one of the project's task worktrees is being set up; move its folder once that's done");
        let _moving = app.moves.of(id).try_write_owned().map_err(|_| held())?;
        follow(app, &project, given, move_folder).await
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_of_a_moved_folder() {
        let map = Mapping { from: vec!["/a/repo".into(), "/real/repo".into()], to: "/b/new".into() };
        assert_eq!(map.at("/a/repo").as_deref(), Some("/b/new"));
        assert_eq!(map.at("/real/repo/x/y").as_deref(), Some("/b/new/x/y"));
        assert_eq!(map.at("/a/repository"), None);
        assert_eq!(relative(Path::new("/a/b/c"), Path::new("/a/d/e")), "../../d/e");
        assert_eq!(plain(Path::new("/a/b/../c/./d")), Path::new("/a/c/d"));
        assert_eq!(claude_project_dir("/home/me/a.b_c"), "-home-me-a-b-c");
    }
}
