//! What a profile's projects, worktrees and runs take on disk.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

use serde::Deserialize;

use super::need_profile;
use crate::app::App;
use crate::contract::types::*;
use crate::error::{Res, defect};
use crate::platform::lock::held;
use crate::platform::row::Rows;
use crate::platform::text::trim_path;

pub const RUNS_KEPT_DAYS: i64 = 14;
/// The most threads that walk folders at once.
const THREADS: usize = 8;

/// Every profile's report is asked for at once under All: one at a time keeps the threads to one report's.
static MEASURING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

#[derive(Clone, Deserialize)]
struct Project {
    id: String,
    name: String,
    key: String,
    repo_path: String,
    scratch_path: String,
    worktrees_root: String,
}
#[derive(Clone, Deserialize)]
struct Worktree {
    id: String,
    kind: String,
    number: i64,
    title: String,
    status: String,
    path: String,
}

#[expect(clippy::cast_precision_loss, reason = "no disk has as many bytes as a float can't count")]
fn allocated(info: &fs::Metadata) -> f64 {
    (info.blocks() * 512) as f64
}
fn add(a: DiskSize, b: &DiskSize) -> DiskSize {
    DiskSize { bytes: a.bytes + b.bytes, files: a.files + b.files }
}
fn canonical(path: &str) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| trim_path(path).into())
}
fn is_within(inner: impl AsRef<Path>, outer: impl AsRef<Path>) -> bool {
    inner.as_ref().starts_with(outer)
}

/// What a folder takes, without these below it; a file with more names counts once.
fn size_of(root: &Path, without: &[PathBuf]) -> Option<DiskSize> {
    if !fs::symlink_metadata(root).ok()?.is_dir() {
        return None;
    }
    let (mut size, mut seen, mut left) = (DiskSize::default(), HashSet::new(), vec![root.to_owned()]);
    while let Some(dir) = left.pop() {
        for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
            let Ok(info) = entry.metadata() else { continue };
            if info.is_dir() {
                let path = entry.path();
                if !without.contains(&path) {
                    left.push(path);
                }
            } else if info.nlink() > 1 && !seen.insert((info.dev(), info.ino())) {
                continue;
            } else {
                size.files += 1;
            }
            size.bytes += allocated(&info);
        }
    }
    Some(size)
}

/// The agents and the server come first. Only Linux has a thread's own priority, and only root could raise it again, so
/// this is for threads that end with their work.
fn give_way() {
    #[cfg(target_os = "linux")]
    // SAFETY: neither call takes a pointer, and 0 is the thread that calls.
    unsafe {
        if libc::getpriority(libc::PRIO_PROCESS, 0) < 10 {
            libc::setpriority(libc::PRIO_PROCESS, 0, 10);
        }
    }
}

/// A folder, and those below it that aren't counted with it.
type Walk = (PathBuf, Vec<PathBuf>);
/// Folders' sizes, each walked once. It is asked for them all first, then measures them together, and is asked again.
#[derive(Default)]
struct Sizes {
    known: HashMap<Walk, Option<DiskSize>>,
    wanted: Vec<Walk>,
}
impl Sizes {
    fn measure(&mut self) {
        let wanted = std::mem::take(&mut self.wanted);
        let (next, known) = (AtomicUsize::new(0), std::sync::Mutex::new(&mut self.known));
        let threads = std::thread::available_parallelism().map_or(1, usize::from).min(THREADS).min(wanted.len());
        std::thread::scope(|all| {
            for _ in 0..threads {
                all.spawn(|| {
                    give_way();
                    while let Some(walk) = wanted.get(next.fetch_add(1, Ordering::Relaxed)) {
                        let size = size_of(&walk.0, &walk.1);
                        held(&known).insert(walk.clone(), size);
                    }
                });
            }
        });
    }
    /// What it takes without those of the others that are in it.
    fn of(&mut self, root: &str, others: &[&str]) -> Option<DiskSize> {
        let root = PathBuf::from(trim_path(root));
        let mut without: Vec<PathBuf> = others.iter().map(|o| trim_path(o).into()).filter(|o: &PathBuf| *o != root && is_within(o, &root)).collect();
        without.sort();
        without.dedup();
        let walk = (root, without);
        if let Some(size) = self.known.get(&walk) {
            return size.clone();
        }
        self.wanted.push(walk);
        None
    }
    fn sum(&mut self, roots: &[String]) -> DiskSize {
        roots.iter().fold(DiskSize::default(), |sum, root| add(sum, &self.of(root, &[]).unwrap_or_default()))
    }
}

/// A checkout's own git folder.
fn git_dir(dir: &str) -> Option<PathBuf> {
    let path = Path::new(dir).join(".git");
    if fs::symlink_metadata(&path).ok()?.is_dir() {
        return fs::canonicalize(path).ok();
    }
    let text = fs::read_to_string(path).ok()?;
    let to = text.lines().find_map(|l| l.strip_prefix("gitdir:"))?.trim();
    fs::canonicalize(Path::new(dir).join(to)).ok()
}
/// The git folder that a repository's checkouts have in common.
fn common_dir(git: &Path) -> PathBuf {
    let Ok(to) = fs::read_to_string(git.join("commondir")) else { return git.to_owned() };
    let to = git.join(to.trim());
    fs::canonicalize(&to).unwrap_or(to)
}
/// A repository's worktrees in a folder that no task or project has.
fn strays(project: &Project, owned: &HashSet<PathBuf>) -> Vec<String> {
    let Some(common) = git_dir(&project.repo_path).map(|git| common_dir(&git)) else { return vec![] };
    let is_its = |dir: &str| git_dir(dir).is_some_and(|git| is_within(&git, common.join("worktrees")) && common_dir(&git) == common);
    let names = fs::read_dir(&project.worktrees_root).into_iter().flatten().flatten();
    let paths = names.filter(|n| n.path().is_dir()).map(|n| n.path().to_string_lossy().into_owned());
    let mut out: Vec<String> = paths.filter(|p| !owned.contains(&canonical(p)) && is_its(p)).collect();
    out.sort();
    out
}

#[expect(clippy::cast_precision_loss, reason = "no disk has as many bytes as a float can't count")]
fn filesystem(dir: &Path) -> Option<DiskReportFilesystem> {
    use std::os::unix::ffi::OsStrExt;
    let path = std::ffi::CString::new(dir.as_os_str().as_bytes()).ok()?;
    // SAFETY: the path is a C string and `info` is the struct that `statvfs` fills, read only when it says that it did.
    let info = unsafe {
        let mut info: libc::statvfs = std::mem::zeroed();
        (libc::statvfs(path.as_ptr(), &raw mut info) == 0).then_some(info)?
    };
    #[allow(clippy::unnecessary_cast, clippy::useless_conversion, reason = "these are of other widths on macOS")]
    let bytes = |blocks| (blocks as u64 * info.f_frsize as u64) as f64;
    Some(DiskReportFilesystem { total: bytes(info.f_blocks), free: bytes(info.f_bavail) })
}

/// How much room there is where a folder is, in bytes.
#[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "it was a whole number of bytes")]
pub fn free(dir: &Path) -> Option<u64> {
    filesystem(dir).map(|f| f.free as u64)
}

fn measured(app: &App, profile: &str) -> Res<DiskReport> {
    let started = Instant::now();
    let text = |path: PathBuf| path.to_string_lossy().into_owned();
    let (projects, owned, runs) = app.read(|c| {
        need_profile(c, profile)?;
        let projects: Vec<Project> =
            c.rows("SELECT id, name, key, repo_path, scratch_path, worktrees_root FROM projects WHERE profile_id = ? ORDER BY created_at", [profile])?;
        let sql = "SELECT id, kind, number, title, status, worktree_path AS path FROM tasks
            WHERE project_id = ? AND worktree_path IS NOT NULL AND worktree_path <> '' ORDER BY number";
        let projects = projects.into_iter().map(|p| Ok((c.rows::<Worktree>(sql, [&p.id])?, p))).collect::<Res<Vec<_>>>()?;
        let owned: Vec<String> =
            c.list("SELECT worktree_path FROM tasks WHERE worktree_path IS NOT NULL AND worktree_path <> '' UNION SELECT repo_path FROM projects", [])?;
        let mut runs: HashMap<String, Vec<String>> = HashMap::new();
        let mut statement = c.prepare("SELECT r.id, COALESCE(t.project_id, '') FROM runs r JOIN tasks t ON t.id = r.task_id WHERE t.profile_id = ?")?;
        for row in statement.query_map([profile], |r| Ok((r.get::<_, String>(0)?, r.get(1)?)))? {
            let (id, project) = row?;
            runs.entry(project).or_default().push(text(app.dir.run(&id)));
        }
        Ok((projects, owned, runs))
    })?;
    let owned: HashSet<PathBuf> = owned.iter().map(|p| canonical(p)).collect();
    let there = |tasks: Vec<Worktree>| tasks.into_iter().filter(|t| Path::new(&t.path).is_dir()).collect();
    let projects: Vec<_> = projects.into_iter().map(|(tasks, p)| (there(tasks), strays(&p, &owned), p)).collect();
    let mut sizes = Sizes::default();
    let _ = filled(app, profile, projects.clone(), &runs, &mut sizes);
    sizes.measure();
    let report = filled(app, profile, projects, &runs, &mut sizes);
    Ok(DiskReport { elapsed_ms: (started.elapsed().as_secs_f64() * 1000.0).round(), ..report })
}
/// The report, as far as the sizes are known.
fn filled(
    app: &App,
    profile: &str,
    projects: Vec<(Vec<Worktree>, Vec<String>, Project)>,
    runs: &HashMap<String, Vec<String>>,
    sizes: &mut Sizes,
) -> DiskReport {
    let text = |path: PathBuf| path.to_string_lossy().into_owned();
    let runs_of = |project: &str| runs.get(project).cloned().unwrap_or_default();
    let mut out = vec![];
    for (tasks, strays, p) in projects {
        let (folder, data) = (text(app.dir.project(&p.id)), app.dir.text());
        let worktrees: Vec<&str> = tasks.iter().map(|t| &t.path).chain(&strays).map(String::as_str).collect();
        let git = format!("{}/.git", trim_path(&p.repo_path));
        let apart = [&worktrees[..], &[&p.worktrees_root, &data, &folder, &p.scratch_path]].concat();
        let git_size = sizes.of(&git, &apart);
        let repo = sizes.of(&p.repo_path, &[&apart[..], &[&git]].concat()).map(|size| add(size, &git_size.clone().unwrap_or_default()));
        let mut other = sizes.of(&folder, &[&worktrees[..], &[&p.worktrees_root]].concat()).unwrap_or_default();
        if !is_within(trim_path(&p.scratch_path), &folder) {
            other = add(other, &sizes.of(&p.scratch_path, &worktrees).unwrap_or_default());
        }
        let of_task = |t: Worktree| DiskWorktree {
            size: sizes.of(&t.path, &[]).unwrap_or_default(),
            task_id: Some(t.id),
            kind: Some(t.kind),
            number: Some(t.number),
            title: Some(t.title),
            status: Some(t.status),
            path: t.path,
        };
        let mut worktrees: Vec<DiskWorktree> = tasks.into_iter().map(of_task).collect();
        worktrees.extend(strays.into_iter().map(|path| DiskWorktree { size: sizes.of(&path, &[]).unwrap_or_default(), path, ..DiskWorktree::default() }));
        worktrees.sort_by(|a, b| b.size.bytes.total_cmp(&a.size.bytes));
        let runs = sizes.sum(&runs_of(&p.id));
        out.push(DiskProject { id: p.id, name: p.name, key: p.key, repo_path: p.repo_path, repo, git: git_size, worktrees, other, runs });
    }
    let database = app.dir.database();
    let files = [database.clone(), PathBuf::from(format!("{}-wal", database.display()))];
    DiskReport {
        projects: out,
        scratch: sizes.of(&text(app.dir.profile(profile).join("scratch")), &[]).unwrap_or_default(),
        runs: sizes.sum(&runs_of("")),
        runs_kept_days: RUNS_KEPT_DAYS,
        database: Some(files.iter().filter_map(|f| fs::metadata(f).ok()).map(|info| allocated(&info)).sum()),
        backups: sizes.of(&text(app.dir.backups()), &[]),
        filesystem: filesystem(&app.dir.file("")),
        elapsed_ms: 0.0,
    }
}
pub async fn report(app: &App, profile: &str) -> Res<DiskReport> {
    let (app, profile) = (app.clone(), profile.to_owned());
    let _one = MEASURING.lock().await;
    tokio::task::spawn_blocking(move || measured(&app, &profile)).await.map_err(|e| defect(e.to_string()))?
}
