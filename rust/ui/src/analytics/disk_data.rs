//! The Disk tab's data (settings/disk.ts): what each host reports its projects' repositories, worktrees, scratch folders
//! and agent runs take up, merged across hosts.

use huntaway_protocol::domain::Status;
use huntaway_protocol::rpc::analytics::{DiskProject, DiskReport, DiskSize};

use crate::analytics::model::{Answered, NEUTRAL, PALETTE, js_round};

#[derive(Debug, Clone, PartialEq)]
pub struct DWorktree {
    /// None for a worktree of the project's repository, in its worktrees folder, that no task on the host has.
    pub task_id: Option<String>,
    /// e.g. "IA-35".
    pub key: Option<String>,
    pub title: Option<String>,
    pub status: Option<Status>,
    pub path: String,
    pub size: DiskSize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DProject {
    pub id: String,
    pub host_id: String,
    pub host_name: String,
    pub name: String,
    pub color: &'static str,
    pub repo_path: String,
    pub repo: Option<DiskSize>,
    pub git: Option<DiskSize>,
    pub worktrees: Vec<DWorktree>,
    /// All the worktrees together.
    pub worktree_total: f64,
    pub other: DiskSize,
    /// Its agent runs' folders (output and logs).
    pub runs: DiskSize,
    pub total: f64,
}

/// A host's data folder's disk, with its database's size and how long it keeps runs.
#[derive(Debug, Clone, PartialEq)]
pub struct DFilesystem {
    pub host_name: String,
    pub total: f64,
    pub free: f64,
    pub database: Option<f64>,
    pub backups: Option<DiskSize>,
    pub runs_kept_days: Option<i64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Disk {
    /// Biggest first.
    pub projects: Vec<DProject>,
    /// The profiles' own scratch folders.
    pub scratch: f64,
    /// The agent runs' folders of tasks in no project.
    pub runs: f64,
    pub filesystems: Vec<DFilesystem>,
    /// Hosts that couldn't be asked, and why.
    pub errors: Vec<String>,
    /// The slowest host's time to measure.
    pub elapsed_ms: f64,
}

/// A worktree whose task is done, or that no task has: it can likely go.
pub fn reclaimable(w: &DWorktree) -> bool {
    w.task_id.is_none() || w.status == Some(Status::Done)
}

/// What "Reclaim space" removes: the projects with worktrees of done tasks.
pub fn reclaim_targets(data: &Disk) -> Vec<&DProject> {
    data.projects
        .iter()
        .filter(|p| {
            p.worktrees
                .iter()
                .any(|w| w.task_id.is_some() && w.status == Some(Status::Done))
        })
        .collect()
}

fn status_of(s: Option<&str>) -> Option<Status> {
    serde_json::from_value(serde_json::Value::String(s?.to_string())).ok()
}

fn project(p: &DiskProject, host_id: &str, host_name: &str, color: &'static str) -> DProject {
    let worktrees: Vec<DWorktree> = p
        .worktrees
        .iter()
        .map(|w| DWorktree {
            task_id: w.task_id.clone(),
            key: w.number.map(|n| format!("{}-{n}", p.key)),
            title: w.title.clone(),
            status: status_of(w.status.as_deref()),
            path: w.path.clone(),
            size: w.size.clone(),
        })
        .collect();
    let worktree_total: f64 = worktrees.iter().map(|w| w.size.bytes).sum();
    DProject {
        id: p.id.clone(),
        host_id: host_id.to_string(),
        host_name: host_name.to_string(),
        name: p.name.clone(),
        color,
        repo_path: p.repo_path.clone(),
        repo: p.repo.clone(),
        git: p.git.clone(),
        total: p.repo.as_ref().map_or(0., |r| r.bytes)
            + worktree_total
            + p.other.bytes
            + p.runs.bytes,
        worktrees,
        worktree_total,
        other: p.other.clone(),
        runs: p.runs.clone(),
    }
}

/// What `profile`'s projects take up (every profile's when it's none), from each host's report on each of its profiles.
/// A host's database holds every profile's data, so it's only counted for every profile.
pub fn disk_of(
    profile: Option<&str>,
    reports: &[Answered<DiskReport>],
    errors: Vec<String>,
) -> Disk {
    let mut out = Disk {
        projects: vec![],
        scratch: 0.,
        runs: 0.,
        filesystems: vec![],
        errors,
        elapsed_ms: 0.,
    };
    let mut slot = 0;
    let mut seen = std::collections::HashSet::new();
    for Answered { target, report } in reports {
        // Colour follows the project in creation order, as on the activity tabs.
        for p in &report.projects {
            let color = PALETTE.get(slot).copied().unwrap_or(NEUTRAL);
            slot += 1;
            out.projects
                .push(project(p, &target.host, &target.host_name, color));
        }
        out.scratch += report.scratch.bytes;
        out.runs += report.runs.bytes;
        out.elapsed_ms = out.elapsed_ms.max(report.elapsed_ms);
        // Every profile on a host reports the same disk.
        if let Some(fs) = &report.filesystem
            && seen.insert(target.host.clone())
        {
            out.filesystems.push(DFilesystem {
                host_name: target.host_name.clone(),
                total: fs.total,
                free: fs.free,
                database: if profile.is_none() {
                    report.database
                } else {
                    None
                },
                backups: if profile.is_none() {
                    report.backups.clone()
                } else {
                    None
                },
                runs_kept_days: Some(report.runs_kept_days),
            });
        }
    }
    out.projects.sort_by(|a, b| {
        b.total
            .partial_cmp(&a.total)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    out
}

/// Binary units, as `du -h` counts them: "512 B", "4.2 MB", "18 GB".
pub fn bytes(n: f64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut n = n;
    let mut i = 0;
    while n >= 1024. && i < UNITS.len() - 1 {
        n /= 1024.;
        i += 1;
    }
    if i == 0 || n >= 100. {
        format!("{} {}", js_round(n), UNITS[i])
    } else {
        format!("{n:.1} {}", UNITS[i])
    }
}

/// The last part of a path.
pub fn base_name(p: &str) -> String {
    let trimmed = p.trim_end_matches(['/', '\\']);
    trimmed.rsplit(['/', '\\']).next().unwrap_or(p).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analytics::model::Target;
    use huntaway_protocol::rpc::analytics::{DiskReportFilesystem, DiskWorktree};

    fn size(bytes: f64, files: i64) -> DiskSize {
        DiskSize { bytes, files }
    }

    fn target(host: &str) -> Target {
        Target {
            host: host.into(),
            host_name: format!("{host} host"),
            profile_id: "p".into(),
            profile: "Default".into(),
        }
    }

    fn report(projects: Vec<DiskProject>) -> DiskReport {
        DiskReport {
            projects,
            scratch: size(4096., 1),
            runs: size(8192., 2),
            runs_kept_days: 14,
            database: Some(1_048_576.),
            backups: None,
            filesystem: Some(DiskReportFilesystem {
                total: 1e12,
                free: 4e11,
            }),
            elapsed_ms: 12.,
        }
    }

    fn proj(id: &str, repo: f64, worktrees: &[f64]) -> DiskProject {
        DiskProject {
            id: id.into(),
            name: id.to_uppercase(),
            key: id.to_uppercase(),
            repo_path: format!("/r/{id}"),
            repo: Some(size(repo, 10)),
            git: Some(size(repo / 2., 5)),
            worktrees: worktrees
                .iter()
                .enumerate()
                .map(|(i, b)| DiskWorktree {
                    task_id: (i > 0).then(|| format!("t{i}")),
                    kind: Some("task".into()),
                    number: (i > 0).then_some(i as i64),
                    title: Some("A task".into()),
                    status: Some(if i == 1 { "done" } else { "in_progress" }.into()),
                    path: format!("/w/{id}/{i}/"),
                    size: size(*b, 1),
                })
                .collect(),
            other: size(100., 1),
            runs: size(200., 1),
        }
    }

    #[test]
    fn sizes_as_du_writes_them() {
        assert_eq!(bytes(512.), "512 B");
        assert_eq!(bytes(4.2 * 1024. * 1024.), "4.2 MB");
        assert_eq!(bytes(18. * 1024f64.powi(3)), "18.0 GB");
        assert_eq!(bytes(150. * 1024.), "150 KB");
        assert_eq!(base_name("/a/b/c/"), "c");
        assert_eq!(base_name("c"), "c");
    }

    #[test]
    fn projects_biggest_first_coloured_in_creation_order() {
        let reports = vec![
            Answered {
                target: target("a"),
                report: report(vec![proj("x", 100., &[]), proj("y", 5000., &[10., 20.])]),
            },
            Answered {
                target: target("a"),
                report: report(vec![proj("z", 1000., &[])]),
            },
        ];
        let d = disk_of(None, &reports, vec![]);
        let order: Vec<(&str, &str)> = d
            .projects
            .iter()
            .map(|p| (p.id.as_str(), p.color))
            .collect();
        assert_eq!(
            order,
            [("y", PALETTE[1]), ("z", PALETTE[2]), ("x", PALETTE[0])]
        );
        let y = &d.projects[0];
        assert_eq!(y.worktree_total, 30.);
        assert_eq!(y.total, 5000. + 30. + 100. + 200.);
        assert_eq!(y.worktrees[1].key.as_deref(), Some("Y-1"));
        // One host's disk once, with its database for every profile's.
        assert_eq!(d.filesystems.len(), 1);
        assert_eq!(d.filesystems[0].database, Some(1_048_576.));
        assert_eq!(d.scratch, 8192.);
        // A profile's own: the database isn't counted.
        let mine = disk_of(Some("Default"), &reports, vec![]);
        assert_eq!(mine.filesystems[0].database, None);
        // A stray worktree (no task) and a done task's can go; only the done task's are removed by Reclaim space.
        assert!(y.worktrees.iter().all(reclaimable));
        assert_eq!(reclaim_targets(&d).len(), 1);
    }
}
