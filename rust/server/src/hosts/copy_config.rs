//! Copying an agent config, with its login, from one host to another.

use std::sync::Arc;

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::json;

use super::connections::{self, Live};
use crate::app::App;
use crate::contract::types::{AgentConfig, ConfigArchive, ConfigsImportArchiveAnswer, CopyConfig, HubHostsCopyConfigAnswer, NewAgentConfig};
use crate::error::{Error, Res, invalid, not_found, unavailable};
use crate::platform::text::some;
use crate::profiles::{archives, configs};

enum At {
    Here,
    There(Arc<Live>),
}
impl At {
    fn of(app: &App, id: &str) -> Res<Self> {
        if id == app.identity.host_id { Ok(Self::Here) } else { connections::live(app, id).map(Self::There) }
    }
    fn name<'a>(&'a self, app: &'a App) -> &'a str {
        match self {
            Self::Here => &app.identity.host_name,
            Self::There(live) => &live.hello.name,
        }
    }
    /// What went wrong, as the copy may tell it: a conflict is about this field.
    fn told(&self, app: &App, conflicting: &str, e: Error) -> Error {
        match e {
            Error::Invalid { .. } | Error::Unavailable { .. } => e,
            Error::Conflict { detail, .. } => invalid(conflicting, detail),
            e => unavailable(&format!("the agent configs on {}", self.name(app)), e.text()),
        }
    }
    async fn ask<T: DeserializeOwned>(live: &Live, app: &App, name: &str, payload: impl Serialize) -> Res<T> {
        live.call(app, name, payload).await
    }
    async fn configs(&self, app: &App) -> Res<Vec<AgentConfig>> {
        let all = match self {
            Self::Here => configs::list(app),
            Self::There(live) => Self::ask(live, app, "configs.list", ()).await,
        };
        all.map_err(|e| self.told(app, "config", e))
    }
    async fn create(&self, app: &App, config: &NewAgentConfig) -> Res<AgentConfig> {
        let made = match self {
            Self::Here => configs::create(app, config),
            Self::There(live) => Self::ask(live, app, "configs.create", json!({"config": config})).await,
        };
        made.map_err(|e| self.told(app, "config", e))
    }
    async fn export(&self, app: &App, id: &str) -> Res<ConfigArchive> {
        let archive = match self {
            Self::Here => archives::export(app, id).await,
            Self::There(live) => Self::ask(live, app, "configs.exportArchive", json!({"id": id})).await,
        };
        archive.map_err(|e| self.told(app, "config", e))
    }
    async fn import(&self, app: &App, id: &str, archive: &str, overwrite: bool) -> Res<()> {
        let done: Res<ConfigsImportArchiveAnswer> = match self {
            Self::Here => archives::import(app, id, archive, overwrite).await,
            Self::There(live) => Self::ask(live, app, "configs.importArchive", json!({"id": id, "archive": archive, "overwrite": overwrite})).await,
        };
        done.map(drop).map_err(|e| self.told(app, "overwrite", e))
    }
}

/// `hub.hosts.copyConfig`.
pub async fn copy(app: &App, asked: &CopyConfig) -> Res<HubHostsCopyConfigAnswer> {
    if asked.from_host == asked.to_host {
        return Err(invalid("to_host", "pick two different hosts"));
    }
    let Some(name) = &asked.config else {
        let why = "copy the profile's agent config instead: profiles keep no login of their own";
        return Err(invalid("config", if asked.profile.is_none() { "config is required" } else { why }));
    };
    let (from, to) = (At::of(app, &asked.from_host)?, At::of(app, &asked.to_host)?);
    let source = from.configs(app).await?.into_iter().find(|c| c.name == *name);
    let source = source.ok_or_else(|| not_found(&format!("agent config on {}", from.name(app)), name))?;
    let archive = from.export(app, &source.id).await?;
    let target = match to.configs(app).await?.into_iter().find(|c| c.name == *name) {
        Some(there) => there,
        None => {
            let dir = asked.config_dir.as_deref().and_then(some).unwrap_or(source.config_dir);
            let config = NewAgentConfig {
                name: name.clone(),
                config_dir: Some(dir),
                agent: Some(source.agent),
                command: source.command.map(Some),
                ..NewAgentConfig::default()
            };
            to.create(app, &config).await?
        }
    };
    to.import(app, &target.id, &archive.archive, asked.overwrite == Some(true)).await?;
    Ok(HubHostsCopyConfigAnswer { ok: true, files: Some(archive.files) })
}
