//! The server's parts, as every area gets at them.

use std::sync::Arc;
use std::sync::atomic::{AtomicU16, Ordering};

use tokio::sync::OwnedMutexGuard;

use crate::error::Res;
use crate::platform::changes::Changes;
use crate::platform::config::Config;
use crate::platform::data_dir::DataDir;
use crate::platform::db::{Db, Told, Tx};
use crate::platform::events::Events;
use crate::platform::identity::Identity;
use crate::platform::lock::{Lock, Locks};
use crate::platform::migrations;
use crate::settings;
use crate::threads::live::Live;

pub type App = Arc<Inner>;

pub struct Inner {
    pub config: Config,
    pub dir: DataDir,
    pub identity: Identity,
    pub db: Db,
    pub events: Events,
    pub changes: Changes,
    pub live: Live,
    pub locks: Locks,
    pub http: reqwest::Client,
    pub about: settings::about::About,
    pub config_urls: crate::profiles::configs::Urls,
    pub devices: crate::hosts::devices::Devices,
    pub usage: crate::profiles::usage::Known,
    pub runs: crate::runs::state::Runs,
    pub tools: crate::agents::tools::State,
    pub asks: crate::permissions::State,
    pub moves: crate::git::relocation::Moves,
    pub status_scripts: crate::git::status_scripts::Waiting,
    pub restacks: crate::git::restack::Pending,
    pub links: crate::github::stacks::Links,
    pub mcp: crate::mcp::calls::State,
    pub workflows: crate::workflows::engine::State,
    pub automations: crate::automations::State,
    pub memory: crate::assistant::memory::State,
    pub documents: crate::docs::task_documents::State,
    pub lsp: crate::lsp::State,
    pub browsers: crate::browser::State,
    pub desktop: crate::desktop::State,
    pub plugins: crate::plugins::State,
    pub push: crate::push::State,
    pub hosts: crate::hosts::State,
    pub servers: crate::servers::State,
    pub spaces: crate::spaces::State,
    pub speech: crate::speech::State,
    pub telemetry: crate::telemetry::State,
    pub terminals: crate::terminal::State,
    pub update: crate::update::State,
    /// The port it listens on, once it does.
    port: AtomicU16,
}

impl Inner {
    /// Opens the data folder and its database, brought up to this version.
    pub async fn open(config: Config, progress: migrations::Progress<'_>) -> Result<App, String> {
        let dir = DataDir::open(&config.data_dir)?;
        let identity = Identity::open(&config, &dir)?;
        let file = dir.database();
        let db = Db::open(&file).map_err(|e| format!("can't open the database {}: {e}", file.display()))?;
        for ending in ["", "-wal", "-shm"] {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(format!("{}{ending}", file.display()), std::fs::Permissions::from_mode(0o600));
        }
        db.raw(|c| migrations::run(c, &migrations::all(), &config, &dir, progress))?;
        progress(serde_json::json!({"step": "start"}));
        Self::over(config, dir, identity, db).await
    }

    pub async fn over(config: Config, dir: DataDir, identity: Identity, db: Db) -> Result<App, String> {
        let http = reqwest::Client::builder().user_agent("huntaway").build().map_err(|e| e.to_string())?;
        let about = settings::about::About::look(&config, &identity).await;
        let port = AtomicU16::new(config.port);
        let telemetry = crate::telemetry::State::new(&config, &identity);
        Ok(Arc::new(Self {
            config,
            dir,
            identity,
            db,
            events: Events::default(),
            changes: Changes::default(),
            live: Live::default(),
            locks: Locks::default(),
            http,
            about,
            config_urls: Default::default(),
            devices: Default::default(),
            usage: Default::default(),
            runs: Default::default(),
            tools: Default::default(),
            asks: Default::default(),
            moves: Default::default(),
            status_scripts: Default::default(),
            restacks: Default::default(),
            links: Default::default(),
            mcp: Default::default(),
            workflows: Default::default(),
            automations: Default::default(),
            memory: Default::default(),
            documents: Default::default(),
            lsp: Default::default(),
            browsers: Default::default(),
            desktop: Default::default(),
            plugins: Default::default(),
            push: Default::default(),
            hosts: Default::default(),
            servers: Default::default(),
            spaces: Default::default(),
            speech: Default::default(),
            telemetry,
            terminals: Default::default(),
            update: Default::default(),
            port,
        }))
    }

    /// One piece of work on the database, all of it or none.
    pub fn tx<T>(&self, f: impl FnOnce(&Tx<'_>) -> Res<T>) -> Res<T> {
        self.db.tx(&Told { events: &self.events, changes: &self.changes, live: &self.live, telemetry: &self.telemetry }, f)
    }

    /// What the database has now, as one moment of it.
    pub fn read<T>(&self, f: impl FnOnce(&Tx<'_>) -> Res<T>) -> Res<T> {
        self.db.read(f)
    }

    pub async fn lock(&self, kind: Lock, id: &str) -> OwnedMutexGuard<()> {
        self.locks.hold(kind, id).await
    }

    pub fn port(&self) -> u16 {
        self.port.load(Ordering::Relaxed)
    }
    pub fn listening(&self, port: u16) {
        self.port.store(port, Ordering::Relaxed);
    }
}

/// Runs something on its own: what goes wrong is logged, as nobody waits for it.
pub fn spawn(module: &'static str, work: impl Future<Output = Res<()>> + Send + 'static) {
    tokio::spawn(async move {
        if let Err(e) = work.await {
            crate::error!(module, "{e}");
        }
    });
}
