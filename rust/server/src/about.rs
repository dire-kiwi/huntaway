//! What this host says of itself (apps/server/src/settings/About.ts, update/Updater.ts's status): `public.health`,
//! `host.info`, its own entry of `hub.hosts.watch`, and `admin.status`.

use std::path::Path;

use huntaway_protocol::host::{CAPABILITIES, Health, Host, HostInfo, PROTOCOL, ServerStatus};

use huntaway_platform::config::{ServerConfig, VERSION};
use huntaway_platform::identity::Identity;

pub struct About {
    pub health: Health,
    info: HostInfo,
    boot_id: String,
    started_at: String,
    source_dir: Option<String>,
}

impl About {
    pub fn new(config: &ServerConfig, identity: &Identity) -> About {
        let commit = config
            .source_dir
            .as_deref()
            .and_then(|d| git_line(d, &["rev-parse", "HEAD"]));
        let capabilities: Vec<String> = CAPABILITIES.iter().map(|s| s.to_string()).collect();
        let updates_from = config.source_dir.as_ref().map(|_| "checkout".to_owned());
        let health = Health {
            ok: true,
            host_id: identity.host_id.clone(),
            version: VERSION.into(),
            protocol: PROTOCOL,
            capabilities: capabilities.clone(),
            commit: commit.clone(),
            name: Some(identity.host_name.clone()),
        };
        let info = HostInfo {
            host_id: identity.host_id.clone(),
            host_name: identity.host_name.clone(),
            // A checkout's build is its version (a release's would be its commit).
            build_id: VERSION.into(),
            version: VERSION.into(),
            protocol: PROTOCOL,
            capabilities,
            read_only: false,
            rehearsal: None,
            commit,
            updates_from,
            // This server runs no agents yet: as the TS server with --no-agents.
            agents: false,
            agent_clis: vec![],
            role: Some("projects".into()),
            data_dir: config.data_dir.display().to_string(),
            hostname: identity.host_name.clone(),
            home: Some(config.home.display().to_string()),
        };
        About {
            health,
            info,
            boot_id: uuid::Uuid::new_v4().to_string(),
            started_at: now_iso(),
            source_dir: config.source_dir.as_ref().map(|d| d.display().to_string()),
        }
    }

    /// `host.info`, with the host's role as its settings have it (`host_role`).
    pub fn info(&self, role: Option<&str>) -> HostInfo {
        let mut info = self.info.clone();
        info.role = Some(
            if role == Some("access") {
                "access"
            } else {
                "projects"
            }
            .into(),
        );
        info
    }

    /// This host as the hub lists it: itself, local and connected.
    pub fn host_entry(&self, role: Option<&str>) -> Host {
        let info = self.info(role);
        Host {
            id: info.host_id,
            name: info.host_name,
            local: true,
            connected: true,
            mode: "local".into(),
            agents: Some(info.agents),
            url: None,
            version: Some(info.version),
            protocol: Some(info.protocol),
            capabilities: info.capabilities,
            commit: info.commit,
            updates_from: info.updates_from,
            last_seen: None,
            last_message_at: None,
            uplink: false,
            mesh: None,
            through: None,
            route: None,
            role: info.role,
            status: None,
            status_reason: None,
        }
    }

    /// `admin.status`: this process, and with a checkout what it is at now. No restart job, no service.
    pub async fn status(&self) -> ServerStatus {
        let running = self.info.commit.clone();
        let mut status = ServerStatus {
            boot_id: self.boot_id.clone(),
            started_at: self.started_at.clone(),
            version: VERSION.into(),
            updates_from: self.info.updates_from.clone(),
            source_dir: self.source_dir.clone(),
            running_commit: running.clone(),
            running_agents: 0,
            restart: None,
            source_commit: None,
            source_branch: None,
            dirty: None,
            new_commits: None,
        };
        let Some(src) = self.source_dir.clone() else {
            return status;
        };
        let (now, branch, dirty, log) = tokio::task::spawn_blocking(move || {
            let src = Path::new(&src);
            let now = git_line(src, &["rev-parse", "HEAD"]);
            let branch = git_line(src, &["symbolic-ref", "--short", "HEAD"]);
            let dirty = git_out(src, &["status", "--porcelain", "--untracked-files=no"])
                .is_some_and(|o| !o.trim().is_empty());
            let log = match (&running, &now) {
                (Some(r), Some(n)) if r != n => git_out(
                    src,
                    &["log", "--format=%h %s", "-n", "30", &format!("{r}..{n}")],
                ),
                _ => None,
            };
            (now, branch, dirty, log)
        })
        .await
        .unwrap_or((None, None, false, None));
        status.source_commit = Some(now);
        status.source_branch = Some(branch);
        status.dirty = Some(dirty);
        status.new_commits = Some(
            log.map(|l| {
                l.lines()
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default(),
        );
        status
    }
}

/// Now as JavaScript's `toISOString` writes it: `2026-11-29T09:31:14.757Z`.
pub fn now_iso() -> String {
    chrono::Utc::now()
        .format("%Y-%m-%dT%H:%M:%S%.3fZ")
        .to_string()
}

fn git_out(dir: &Path, args: &[&str]) -> Option<String> {
    let out = std::process::Command::new("git")
        .args(args)
        .current_dir(dir)
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

fn git_line(dir: &Path, args: &[&str]) -> Option<String> {
    git_out(dir, args)
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
}
