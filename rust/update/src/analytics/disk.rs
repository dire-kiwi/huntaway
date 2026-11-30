//! What a profile's projects take up on this host (apps/server/src/analytics/Disk.ts; the old disk.ts, HA-183, HA-184):
//! each project's repository and its `.git`, its tasks' worktrees and the stray ones (worktrees of its repository in
//! its worktrees folder that no task or project on the host has), its scratch and data folders, its runs' folders; the
//! profile's scratch folder and runs in no project; the database, its backups and the disk the data folder is on.
//!
//! Sizes are what files take on disk (allocated blocks, as `du`), each hard-linked file counted once per folder. Nothing
//! is cached: the folders are walked when the report is asked for, on a blocking thread of their own. Paths are
//! compared as the TypeScript compares them, as strings normalised as Node's `path.normalize` does.

use std::collections::{HashMap, HashSet};
use std::os::unix::fs::MetadataExt;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use huntaway_platform::db::Db;
use huntaway_platform::proc::{Proc, RunOptions};
use huntaway_protocol::errors::RpcError;
use huntaway_protocol::rpc::analytics::{
    DiskProject, DiskReport, DiskReportFilesystem, DiskSize, DiskWorktree,
};
use huntaway_store::datadir::DataDir;

use super::Fail;
use super::repo::{self, DiskProjectRow, WorktreeRow};

/// How many days a finished run's folder is kept (the old `runs.KEEP_DAYS`).
pub const RUNS_KEPT_DAYS: i64 = 14;

const ZERO: DiskSize = DiskSize {
    bytes: 0.,
    files: 0,
};

fn add(a: &DiskSize, b: &DiskSize) -> DiskSize {
    DiskSize {
        bytes: a.bytes + b.bytes,
        files: a.files + b.files,
    }
}

/// Node's `path.normalize` on POSIX: `.` parts and doubled slashes gone, `..` parts taken back, a trailing slash kept.
pub fn normalize(p: &str) -> String {
    if p.is_empty() {
        return ".".into();
    }
    let absolute = p.starts_with('/');
    let trailing = p.ends_with('/');
    let mut parts: Vec<&str> = Vec::new();
    for part in p.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                if parts.last().is_some_and(|l| *l != "..") {
                    parts.pop();
                } else if !absolute {
                    parts.push("..");
                }
            }
            _ => parts.push(part),
        }
    }
    let mut out = parts.join("/");
    if out.is_empty() && !absolute {
        out = ".".into();
    }
    if !out.is_empty() && trailing {
        out.push('/');
    }
    if absolute { format!("/{out}") } else { out }
}

/// Node's `path.join`.
pub fn join(a: &str, b: &str) -> String {
    match (a.is_empty(), b.is_empty()) {
        (true, true) => ".".into(),
        (true, false) => normalize(b),
        (false, true) => normalize(a),
        (false, false) => normalize(&format!("{a}/{b}")),
    }
}

/// A path as compared: `.` parts, doubled and trailing slashes don't count.
pub fn clean(p: &str) -> String {
    let n = normalize(p);
    if n.len() > 1 {
        let t = n.trim_end_matches('/');
        if t.is_empty() {
            "/".into()
        } else {
            t.to_owned()
        }
    } else {
        n
    }
}

/// `inner` is `outer` or inside it.
pub fn within(inner: &str, outer: &str) -> bool {
    let (i, o) = (clean(inner), clean(outer));
    i == o
        || i.starts_with(&if o == "/" {
            "/".to_owned()
        } else {
            format!("{o}/")
        })
}

/// The folders under `root` (not `root` itself) among `others`, cleaned, once each, sorted.
pub fn nested(root: &str, others: &[String]) -> Vec<String> {
    let root_clean = clean(root);
    let mut out: Vec<String> = others
        .iter()
        .filter(|o| within(o, root) && clean(o) != root_clean)
        .map(|o| clean(o))
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    out.sort();
    out
}

fn real_path(p: &str) -> Option<String> {
    std::fs::canonicalize(p)
        .ok()
        .map(|r| r.to_string_lossy().into_owned())
}

fn canonical(p: &str) -> String {
    real_path(p).unwrap_or_else(|| clean(p))
}

fn is_dir(p: &str) -> bool {
    std::fs::metadata(p).is_ok_and(|m| m.is_dir())
}

/// What a file takes on disk: its allocated blocks.
fn allocated(m: &std::fs::Metadata) -> f64 {
    (m.blocks() * 512) as f64
}

/// What `root` takes up on disk, leaving out `skip` (and what's under it); None when it isn't a folder. Symbolic links
/// aren't followed; the root's own blocks aren't counted, a skipped folder's own are.
pub fn dir_size(root: &str, skip: &[String]) -> Option<DiskSize> {
    let top = std::fs::symlink_metadata(root).ok()?;
    if !top.is_dir() {
        return None;
    }
    let skipped: HashSet<String> = skip.iter().map(|s| clean(s)).collect();
    let mut seen: HashSet<(u64, u64)> = HashSet::new();
    let (mut bytes, mut files) = (0., 0);
    let mut stack = vec![root.to_owned()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let p = join(&dir, &entry.file_name().to_string_lossy());
            let Ok(info) = std::fs::symlink_metadata(&p) else {
                continue;
            };
            if info.is_dir() {
                if !skipped.contains(&clean(&p)) {
                    stack.push(p);
                }
                bytes += allocated(&info);
                continue;
            }
            // A hard link to a file already counted isn't counted again.
            if info.nlink() > 1 && !seen.insert((info.dev(), info.ino())) {
                continue;
            }
            bytes += allocated(&info);
            files += 1;
        }
    }
    Some(DiskSize { bytes, files })
}

/// The git dir of the checkout at `dir`: its `.git` folder, or where its `.git` file points.
fn git_dir(dir: &str) -> Option<String> {
    let dot_git = join(dir, ".git");
    let info = std::fs::symlink_metadata(&dot_git).ok()?;
    if info.is_dir() {
        return real_path(&dot_git);
    }
    let text = std::fs::read_to_string(&dot_git).unwrap_or_default();
    let line = text
        .split('\n')
        .map(|l| l.strip_suffix('\r').unwrap_or(l))
        .find(|l| l.starts_with("gitdir:"))?;
    let target = line[7..].trim();
    real_path(&if target.starts_with('/') {
        target.to_owned()
    } else {
        join(dir, target)
    })
}

/// The repository's own git dir (the one its linked worktrees share), from a checkout's git dir.
fn common_dir(git: &str) -> String {
    match std::fs::read_to_string(join(git, "commondir")) {
        Err(_) => git.to_owned(),
        Ok(c) => {
            let t = c.trim();
            canonical(&if t.starts_with('/') {
                t.to_owned()
            } else {
                join(git, t)
            })
        }
    }
}

/// `dir` is a linked worktree (not a main checkout) of the repository whose git dir is `common`.
fn linked_worktree_of(dir: &str, common: &str) -> bool {
    git_dir(dir).is_some_and(|g| within(&g, &join(common, "worktrees")) && common_dir(&g) == common)
}

/// `df -Pk`'s last line: the disk's size and what's free, in bytes, as `Number` reads its fields.
pub fn parse_df(code: i32, stdout: &str) -> Option<DiskReportFilesystem> {
    let fields: Vec<&str> = if code == 0 {
        stdout
            .trim()
            .split('\n')
            .next_back()
            .unwrap_or("")
            .split_whitespace()
            .collect()
    } else {
        Vec::new()
    };
    let number = |i: usize| -> f64 {
        match fields.get(i) {
            None => f64::NAN,
            Some(&"") => 0.,
            Some(s) => s.parse().unwrap_or(f64::NAN),
        }
    };
    let (total, free) = (number(1), number(3));
    (total.is_finite() && free.is_finite() && fields.len() >= 4).then_some(DiskReportFilesystem {
        total: total * 1024.,
        free: free * 1024.,
    })
}

/// A folder to measure, leaving out the folders under it that are measured on their own.
struct Walk {
    root: String,
    skip: Vec<String>,
}

/// Each distinct walk once.
#[derive(Default)]
struct Sizes(HashMap<(String, Vec<String>), Option<DiskSize>>);

impl Sizes {
    fn size(&mut self, w: Walk) -> Option<DiskSize> {
        self.0
            .entry((w.root, w.skip))
            .or_insert_with_key(|(root, skip)| dir_size(root, skip))
            .clone()
    }
}

/// What the walk needs from the database, read before it starts.
struct Rows {
    owned: Vec<String>,
    runs: Vec<repo::RunProjectRow>,
    projects: Vec<(DiskProjectRow, Vec<WorktreeRow>)>,
}

fn project_usage(
    data: &DataDir,
    root: &str,
    p: &DiskProjectRow,
    all_tasks: &[WorktreeRow],
    owned: &HashSet<String>,
    runs: &[String],
    sizes: &mut Sizes,
) -> DiskProject {
    let tasks: Vec<&WorktreeRow> = all_tasks.iter().filter(|t| is_dir(&t.path)).collect();
    let common = git_dir(&p.repo_path).map(|g| common_dir(&g));
    let mut stray: Vec<String> = Vec::new();
    if let Some(common) = &common {
        let names: Vec<String> = std::fs::read_dir(&p.worktrees_root)
            .map(|rd| {
                rd.flatten()
                    .map(|e| e.file_name().to_string_lossy().into_owned())
                    .collect()
            })
            .unwrap_or_default();
        for name in names {
            let d = join(&p.worktrees_root, &name);
            if !is_dir(&d) || owned.contains(&canonical(&d)) {
                continue;
            }
            if linked_worktree_of(&d, common) {
                stray.push(d);
            }
        }
    }
    stray.sort();
    let project_dir = data.project_dir(&p.id).to_string_lossy().into_owned();
    let wt_paths: Vec<String> = tasks
        .iter()
        .map(|t| t.path.clone())
        .chain(stray.iter().cloned())
        .collect();
    // Everything measured on its own, so the folders that hold them leave them out.
    let mut separate = wt_paths.clone();
    separate.extend([
        p.worktrees_root.clone(),
        root.to_owned(),
        project_dir.clone(),
        p.scratch_path.clone(),
    ]);
    let git = join(&p.repo_path, ".git");
    let mut repo_skip = nested(&p.repo_path, &separate);
    repo_skip.push(clean(&git));
    let mut in_project = wt_paths.clone();
    in_project.push(p.worktrees_root.clone());
    let mut other = vec![Walk {
        root: project_dir.clone(),
        skip: nested(&project_dir, &in_project),
    }];
    if !within(&p.scratch_path, &project_dir) {
        other.push(Walk {
            root: p.scratch_path.clone(),
            skip: nested(&p.scratch_path, &wt_paths),
        });
    }
    let git_size = sizes.size(Walk {
        root: git.clone(),
        skip: nested(&git, &separate),
    });
    let mut worktrees: Vec<DiskWorktree> = Vec::new();
    for t in tasks {
        worktrees.push(DiskWorktree {
            task_id: Some(t.id.clone()),
            kind: Some(t.kind.clone()),
            number: Some(t.number),
            title: Some(t.title.clone()),
            status: Some(t.status.clone()),
            path: t.path.clone(),
            size: sizes
                .size(Walk {
                    root: t.path.clone(),
                    skip: vec![],
                })
                .unwrap_or(ZERO),
        });
    }
    for s in stray {
        let size = sizes
            .size(Walk {
                root: s.clone(),
                skip: vec![],
            })
            .unwrap_or(ZERO);
        worktrees.push(DiskWorktree {
            task_id: None,
            kind: None,
            number: None,
            title: None,
            status: None,
            path: s,
            size,
        });
    }
    // Biggest first; stable, as JavaScript's sort is.
    worktrees.sort_by(|a, b| b.size.bytes.total_cmp(&a.size.bytes));
    let repo_size = sizes.size(Walk {
        root: p.repo_path.clone(),
        skip: repo_skip,
    });
    let other_size = other
        .into_iter()
        .fold(ZERO, |n, w| add(&n, &sizes.size(w).unwrap_or(ZERO)));
    let runs_size = runs.iter().fold(ZERO, |n, r| {
        add(
            &n,
            &sizes
                .size(Walk {
                    root: r.clone(),
                    skip: vec![],
                })
                .unwrap_or(ZERO),
        )
    });
    DiskProject {
        id: p.id.clone(),
        name: p.name.clone(),
        key: p.key.clone(),
        repo_path: p.repo_path.clone(),
        repo: repo_size.map(|r| add(&r, git_size.as_ref().unwrap_or(&ZERO))),
        git: git_size,
        worktrees,
        other: other_size,
        runs: runs_size,
    }
}

/// The walk, on a blocking thread: everything but the disk's free space.
fn walk(data: &DataDir, profile: &str, rows: Rows) -> DiskReport {
    let root = data.root.to_string_lossy().into_owned();
    let mut sizes = Sizes::default();
    let owned: HashSet<String> = rows.owned.iter().map(|p| canonical(p)).collect();
    // Each run's folder, by its task's project.
    let mut by_project: HashMap<Option<String>, Vec<String>> = HashMap::new();
    for r in rows.runs {
        let dir = data.run_dir(&r.id).to_string_lossy().into_owned();
        if !is_dir(&dir) {
            continue;
        }
        by_project.entry(r.project_id).or_default().push(dir);
    }
    let mut projects = Vec::new();
    for (p, worktrees) in &rows.projects {
        let runs = by_project
            .get(&Some(p.id.clone()))
            .cloned()
            .unwrap_or_default();
        projects.push(project_usage(
            data, &root, p, worktrees, &owned, &runs, &mut sizes,
        ));
    }
    let runs = by_project
        .get(&None)
        .map(|rs| {
            rs.iter().fold(ZERO, |n, r| {
                add(
                    &n,
                    &sizes
                        .size(Walk {
                            root: r.clone(),
                            skip: vec![],
                        })
                        .unwrap_or(ZERO),
                )
            })
        })
        .unwrap_or(ZERO);
    let db = data.database().to_string_lossy().into_owned();
    let database = [db.clone(), format!("{db}-wal")]
        .iter()
        .filter_map(|f| std::fs::metadata(f).ok())
        .fold(0., |n, m| n + allocated(&m));
    let scratch = join(&data.profile_dir(profile).to_string_lossy(), "scratch");
    DiskReport {
        projects,
        scratch: sizes
            .size(Walk {
                root: scratch,
                skip: vec![],
            })
            .unwrap_or(ZERO),
        runs,
        runs_kept_days: RUNS_KEPT_DAYS,
        database: Some(database),
        backups: dir_size(&data.backups().to_string_lossy(), &[]),
        filesystem: None,
        elapsed_ms: 0.,
    }
}

fn now_ms() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0., |d| d.as_millis() as f64)
}

/// The disk report of a host's profiles.
pub struct Disk {
    db: Arc<Db>,
    data: DataDir,
    proc: Proc,
}

impl Disk {
    pub fn new(db: Arc<Db>, data: DataDir) -> Disk {
        Disk {
            db,
            data,
            proc: Proc::new(),
        }
    }

    /// `analytics.diskUsage`: NotFound for a profile that isn't here.
    pub async fn report(&self, profile: &str) -> Result<DiskReport, Fail> {
        let rows = self.db.read(|c| -> Result<Option<Rows>, Fail> {
            if !repo::profile_exists(c, profile)? {
                return Ok(None);
            }
            let mut projects = Vec::new();
            for p in repo::disk_projects(c, profile)? {
                let w = repo::worktrees(c, &p.id)?;
                projects.push((p, w));
            }
            Ok(Some(Rows {
                owned: repo::owned_paths(c)?,
                runs: repo::profile_runs(c, profile)?,
                projects,
            }))
        })?;
        let Some(rows) = rows else {
            return Err(RpcError::not_found("profile", profile).into());
        };
        let started = now_ms();
        let (data, who) = (self.data.clone(), profile.to_owned());
        let mut out = tokio::task::spawn_blocking(move || walk(&data, &who, rows))
            .await
            .map_err(|e| Fail::Defect(format!("disk usage: {e}")))?;
        let root = self.data.root.to_string_lossy().into_owned();
        out.filesystem = match self
            .proc
            .run(
                "df",
                &["-Pk", &root],
                RunOptions {
                    timeout: Some(Duration::from_secs(10)),
                    ..RunOptions::default()
                },
            )
            .await
        {
            Ok(r) => parse_df(r.code, &r.stdout),
            Err(_) => None,
        };
        out.elapsed_ms = now_ms() - started;
        Ok(out)
    }
}

#[cfg(test)]
mod tests;
