//! What this host says of itself (apps/server/src/settings/About.ts): `public.health`, `host.info` and its own entry of
//! `hub.hosts.watch`, for the board or (R9.4) a read-only rehearsal, which says it is one. `admin.status` is the
//! updater's (`huntaway_update::updater`), over this process's boot id, start and commit.

use std::path::Path;

use huntaway_protocol::host::{CAPABILITIES, Health, Host, HostInfo, PROTOCOL, Rehearsal};
use huntaway_shared::acp::DEFAULT_ACP_PROGRAM;
use huntaway_store::datadir::files::ImportRecord;

use huntaway_platform::config::ServerConfig;
use huntaway_platform::files::on_path;
use huntaway_platform::identity::Identity;

#[derive(Clone)]
pub struct About {
    pub health: Health,
    info: HostInfo,
    pub boot_id: String,
    pub started_at: String,
}

impl About {
    pub fn new(config: &ServerConfig, identity: &Identity) -> About {
        About::of(config, identity, None)
    }

    /// Over `rehearsal`, the import record of a read-only server (None for the board's own): `read_only`, the board it
    /// rehearses, the `read_only` capability, no agents and no updates.
    pub fn of(
        config: &ServerConfig,
        identity: &Identity,
        rehearsal: Option<&ImportRecord>,
    ) -> About {
        // The commit it runs: a checkout's HEAD when it started, else the release's or the deployment's.
        let commit = config
            .source_dir
            .as_deref()
            .and_then(|d| git_line(d, &["rev-parse", "HEAD"]))
            .or_else(|| config.commit.clone());
        let capabilities: Vec<String> = match rehearsal {
            None => CAPABILITIES.iter().map(|s| s.to_string()).collect(),
            Some(_) => vec!["read_only".into()],
        };
        let updates_from = match (rehearsal, &config.source_dir, &config.release_repo) {
            (Some(_), _, _) => None,
            (None, Some(_), _) => Some("checkout".to_owned()),
            (None, None, Some(_)) => Some("releases".to_owned()),
            _ => None,
        };
        // It runs agents unless started with --no-agents: Claude Code; Codex where its CLI is installed (5.2), looked for
        // once, as the server starts; and (HE-69) an ACP agent where Antigravity's is (a config's own command line isn't
        // looked for).
        let agents = rehearsal.is_none() && !config.no_agents;
        let mut agent_clis = vec![];
        if agents {
            agent_clis.push("claude".to_owned());
            if on_path(&config.path, &config.codex_bin) {
                agent_clis.push("codex".to_owned());
            }
            if on_path(&config.path, DEFAULT_ACP_PROGRAM) {
                agent_clis.push("acp".to_owned());
            }
        }
        let health = Health {
            ok: true,
            host_id: identity.host_id.clone(),
            version: config.version.clone(),
            protocol: PROTOCOL,
            capabilities: capabilities.clone(),
            commit: commit.clone(),
            name: Some(identity.host_name.clone()),
        };
        let info = HostInfo {
            host_id: identity.host_id.clone(),
            host_name: identity.host_name.clone(),
            build_id: config
                .commit
                .clone()
                .unwrap_or_else(|| config.version.clone()),
            version: config.version.clone(),
            protocol: PROTOCOL,
            capabilities,
            read_only: rehearsal.is_some(),
            rehearsal: rehearsal.map(|r| Rehearsal {
                from: r.from.clone(),
                imported_at: r.at.clone(),
            }),
            commit,
            updates_from,
            agents,
            agent_clis,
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
        }
    }

    /// The commit this process runs.
    pub fn commit(&self) -> Option<String> {
        self.info.commit.clone()
    }

    /// Whether this is a read-only rehearsal's.
    pub fn read_only(&self) -> bool {
        self.info.read_only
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
}

/// Now as JavaScript's `toISOString` writes it: `2026-11-29T09:31:14.757Z`.
pub fn now_iso() -> String {
    chrono::Utc::now()
        .format("%Y-%m-%dT%H:%M:%S%.3fZ")
        .to_string()
}

fn git_line(dir: &Path, args: &[&str]) -> Option<String> {
    let out = std::process::Command::new("git")
        .args(args)
        .current_dir(dir)
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim().to_owned())
        .filter(|s| !s.is_empty())
}
