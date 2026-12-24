//! What the board's projects take up on disk (apps/web/src/components/settings/DiskUsage.tsx).

use std::collections::HashSet;

use serde::Deserialize;

use super::{NEUTRAL, PALETTE, Target, plural};
use crate::logic::board::status_label;
use crate::model::Status;

#[derive(Clone, Copy, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Size {
    pub bytes: f64,
    pub files: i64,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Worktree {
    pub task_id: Option<String>,
    pub number: Option<i64>,
    pub title: Option<String>,
    pub status: Option<String>,
    pub path: String,
    pub size: Size,
}

impl Worktree {
    fn status(&self) -> Option<Status> {
        serde_json::from_value(self.status.clone()?.into()).ok()
    }

    /// It is of a task that is done, or of none: it can usually go.
    pub fn spare(&self) -> bool {
        self.task_id.is_none() || self.status() == Some(Status::Done)
    }

    pub fn status_said(&self) -> &'static str {
        if self.task_id.is_none() { "No task" } else { self.status().map_or("", status_label) }
    }

    pub fn name(&self) -> &str {
        self.path.trim_end_matches(['/', '\\']).rsplit(['/', '\\']).next().unwrap_or(&self.path)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
struct ProjectRow {
    id: String,
    name: String,
    key: String,
    repo_path: String,
    repo: Option<Size>,
    git: Option<Size>,
    worktrees: Vec<Worktree>,
    other: Size,
    runs: Size,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
struct Filesystem {
    total: f64,
    free: f64,
}

/// What `analytics.diskUsage` answers with.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Report {
    projects: Vec<ProjectRow>,
    scratch: Size,
    runs: Size,
    runs_kept_days: Option<usize>,
    database: Option<f64>,
    backups: Option<Size>,
    filesystem: Option<Filesystem>,
    elapsed_ms: f64,
}

/// The parts of a project, and how strong its colour is for each.
pub const PARTS: [(&str, f32); 4] = [("Repository", 1.0), ("Worktrees", 0.6), ("Agent runs", 0.38), ("Scratch & data", 0.2)];

#[derive(Clone, Debug, PartialEq)]
pub struct Project {
    pub id: String,
    pub host: String,
    pub host_name: String,
    pub name: String,
    pub key: String,
    pub color: u32,
    pub path: String,
    pub repo: Option<Size>,
    pub git: Option<Size>,
    pub worktrees: Vec<Worktree>,
    pub other: Size,
    pub runs: Size,
}

impl Project {
    /// By [`PARTS`].
    pub fn parts(&self) -> [f64; 4] {
        [self.repo.map_or(0.0, |r| r.bytes), self.worktrees.iter().map(|w| w.size.bytes).sum(), self.runs.bytes, self.other.bytes]
    }

    pub fn total(&self) -> f64 {
        self.parts().iter().sum()
    }

    pub fn files(&self) -> i64 {
        self.repo.map_or(0, |r| r.files) + self.worktrees.iter().map(|w| w.size.files).sum::<i64>() + self.runs.files + self.other.files
    }

    pub fn has_done(&self) -> bool {
        self.worktrees.iter().any(|w| w.task_id.is_some() && w.spare())
    }

    pub fn key_of(&self, w: &Worktree) -> String {
        w.number.map_or_else(String::new, |n| format!("{}-{n}", self.key))
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Disk {
    pub projects: Vec<Project>,
    pub scratch: f64,
    /// Of the threads that are in no project.
    pub runs: f64,
    pub databases: f64,
    /// What is said of each host's disk.
    pub hosts: Vec<String>,
    pub took_ms: f64,
}

/// `whole`: the reports are of every profile, so that what holds them all is counted.
pub fn disk(reports: &[(&Target, &Report)], whole: bool) -> Disk {
    let mut out = Disk::default();
    let mut seen = HashSet::new();
    for (target, r) in reports {
        for p in &r.projects {
            let color = PALETTE.get(out.projects.len()).copied().unwrap_or(NEUTRAL);
            out.projects.push(Project {
                id: p.id.clone(),
                host: target.host.clone(),
                host_name: target.host_name.clone(),
                name: p.name.clone(),
                key: p.key.clone(),
                color,
                path: p.repo_path.clone(),
                repo: p.repo,
                git: p.git,
                worktrees: p.worktrees.clone(),
                other: p.other,
                runs: p.runs,
            });
        }
        out.scratch += r.scratch.bytes;
        out.runs += r.runs.bytes;
        out.took_ms = out.took_ms.max(r.elapsed_ms);
        let Some(fs) = r.filesystem.filter(|_| seen.insert(&target.host)) else { continue };
        let mut said = format!("{}'s data disk: {} free of {}.", target.host_name, bytes(fs.free), bytes(fs.total));
        if let Some(database) = r.database.filter(|_| whole) {
            out.databases += database;
            said.push_str(&format!(" Its database takes {}.", bytes(database)));
        }
        if let Some(b) = r.backups.filter(|b| whole && b.files > 0) {
            let of = match b.files {
                1 => "A backup of it, made when its version changed, takes".to_owned(),
                n => format!("{n} backups of it, made when its version changed, take"),
            };
            said.push_str(&format!(" {of} {} (in the backups folder of its data dir, where older ones can be deleted).", bytes(b.bytes)));
        }
        if let Some(days) = r.runs_kept_days {
            said.push_str(&format!(" It keeps a run's folder for {} after the run ends.", plural(days, "day")));
        }
        out.hosts.push(said);
    }
    out.projects.sort_by(|a, b| b.total().total_cmp(&a.total()));
    out
}

pub fn bytes(n: f64) -> String {
    let (mut n, mut unit) = (n, 0);
    let units = ["B", "KB", "MB", "GB", "TB"];
    while n >= 1024.0 && unit < units.len() - 1 {
        (n, unit) = (n / 1024.0, unit + 1);
    }
    if unit == 0 || n >= 100.0 { format!("{n:.0} {}", units[unit]) } else { format!("{n:.1} {}", units[unit]) }
}

/// What became of the worktree of a done task (`projects.removeMergedWorktrees`).
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Removed {
    pub task_id: String,
    pub number: i64,
    pub title: String,
    pub removed: bool,
    pub detail: String,
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::logic::analytics::tests::target;

    #[test]
    fn a_disk_is_told_by_project() {
        let tree = |task: Option<&str>, status: Option<&str>, path: &str| json!({ "task_id": task, "number": task.map(|_| 3), "title": "T", "status": status, "path": path, "size": { "bytes": 1000, "files": 10 } });
        let report: Report = serde_json::from_value(json!({
            "projects": [
                { "id": "small", "name": "Small", "key": "S", "repo_path": "/s", "repo": null, "git": null, "worktrees": [], "other": { "bytes": 1, "files": 1 }, "runs": { "bytes": 0, "files": 0 } },
                { "id": "p", "name": "Demo", "key": "DE", "repo_path": "/r", "repo": { "bytes": 5000, "files": 50 }, "git": { "bytes": 4000, "files": 5 },
                    "worktrees": [tree(Some("a"), Some("done"), "/w/a"), tree(Some("b"), Some("todo"), "/w/b"), tree(None, None, "/w/gone/")],
                    "other": { "bytes": 0, "files": 0 }, "runs": { "bytes": 500, "files": 2 } },
            ],
            "scratch": { "bytes": 7, "files": 1 }, "runs": { "bytes": 8, "files": 1 }, "runs_kept_days": 14, "database": 2048,
            "backups": { "bytes": 1024, "files": 1 }, "filesystem": { "total": 1_099_511_627_776_u64, "free": 1_073_741_824 }, "elapsed_ms": 120,
        }))
        .unwrap();
        let (a, b) = (target("Work"), target("Home"));
        let d = disk(&[(&a, &report), (&b, &report)], true);
        let p = &d.projects[0];
        assert_eq!((p.name.as_str(), p.color, p.total(), p.files(), p.has_done()), ("Demo", PALETTE[1], 8500.0, 82, true));
        assert_eq!(
            p.worktrees.iter().map(|w| (w.status_said(), w.spare(), w.name())).collect::<Vec<_>>(),
            [("Done", true, "a"), ("To do", false, "b"), ("No task", true, "gone")]
        );
        assert_eq!((p.key_of(&p.worktrees[0]), d.scratch, d.databases, d.hosts.len()), ("DE-3".into(), 14.0, 2048.0, 1));
        assert!(d.hosts[0].starts_with("Studio's data disk: 1.0 GB free of 1.0 TB. Its database takes 2.0 KB. A backup of it"));
        assert_eq!(
            disk(&[(&a, &report)], false).hosts[0],
            "Studio's data disk: 1.0 GB free of 1.0 TB. It keeps a run's folder for 14 days after the run ends."
        );
    }

    #[test]
    fn sizes_are_short() {
        assert_eq!([0.0, 1023.0, 1536.0, 150.0 * 1024.0].map(bytes), ["0 B", "1023 B", "1.5 KB", "150 KB"]);
    }
}
