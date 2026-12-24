//! What the host says about itself: to anyone (`health`), and to who may read the board (`host.info`).

use rusqlite::Connection;

use super::store;
use crate::app::Inner;
use crate::contract::types::{Health, HostInfo, HostRole, PROTOCOL, UpdatesFrom};
use crate::error::Res;
use crate::platform::config::Config;
use crate::platform::identity::Identity;
use crate::platform::proc::{on_path, proc};
use crate::platform::text::some;

const CAPABILITIES: &[&str] = &["settings_sync", "mesh", "device_pairing", "images", "project_assistants"];

pub struct About {
    pub health: Health,
    pub updates_from: Option<UpdatesFrom>,
    clis: Vec<String>,
}

impl About {
    pub async fn look(config: &Config, identity: &Identity) -> Self {
        let head = match &config.source_dir {
            Some(dir) => proc("git").args(["rev-parse", "HEAD"]).cwd(dir).run().await.ok().filter(|r| r.ok()).and_then(|r| some(&r.stdout)),
            None => None,
        };
        let mut clis = vec!["claude".to_owned()];
        if on_path(&config.path, &config.codex_bin) {
            clis.push("codex".into());
        }
        if on_path(&config.path, "agy") {
            clis.push("acp".into());
        }
        Self {
            health: Health {
                ok: true,
                host_id: identity.host_id.clone(),
                name: Some(identity.host_name.clone()),
                version: config.version.clone(),
                protocol: PROTOCOL,
                capabilities: CAPABILITIES.iter().map(|c| (*c).to_owned()).collect(),
                commit: head.or_else(|| config.commit.clone()),
            },
            updates_from: if config.source_dir.is_some() { Some(UpdatesFrom::Checkout) } else { config.release_repo.as_ref().map(|_| UpdatesFrom::Releases) },
            clis,
        }
    }
}

pub fn info(app: &Inner, c: &Connection) -> Res<HostInfo> {
    let health = &app.about.health;
    let access = store::get(c, "host_role")?.as_deref() == Some("access");
    Ok(HostInfo {
        host_id: health.host_id.clone(),
        host_name: app.identity.host_name.clone(),
        build_id: app.config.commit.clone().unwrap_or_else(|| app.config.version.clone()),
        version: health.version.clone(),
        protocol: PROTOCOL,
        capabilities: health.capabilities.clone(),
        read_only: false,
        rehearsal: None,
        commit: health.commit.clone(),
        updates_from: app.about.updates_from,
        agents: !app.config.no_agents,
        agent_clis: if app.config.no_agents { vec![] } else { app.about.clis.clone() },
        data_dir: app.dir.text(),
        hostname: app.identity.host_name.clone(),
        home: Some(app.config.home.clone()),
        role: Some(if access { HostRole::Access } else { HostRole::Projects }),
    })
}
