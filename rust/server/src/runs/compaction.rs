//! Summing up a conversation that was left alone, before its cache goes cold.

use std::time::Duration;

use super::{launch, run};
use crate::app::App;
use crate::contract::types::Agent;
use crate::error::Res;
use crate::platform::time;
use crate::tasks::repo;

const AFTER_MINUTES: i64 = 50;
const UNTIL_MINUTES: i64 = 60;

async fn compact_idle(app: &App) -> Res<()> {
    let ago = |minutes: i64| time::iso(time::now_ms() - minutes * 60_000);
    for id in app.read(|t| run::idle_sessions(t, &ago(AFTER_MINUTES), &ago(UNTIL_MINUTES)))? {
        let config = app.read(|t| repo::get(t, &id)?.map(|task| launch::config_of(t, &task)).transpose())?;
        if config.is_none_or(|c| c.is_some_and(|c| c.agent != Agent::Claude)) {
            continue;
        }
        if let Err(e) = super::compact(app, &id, &format!("Compacting the conversation after {AFTER_MINUTES} minutes idle")).await {
            crate::warn!("runs", "task={id} auto-compact failed: {e}");
        }
    }
    Ok(())
}
pub async fn compacting(app: App) -> Res<()> {
    if app.config.no_agents {
        return Ok(());
    }
    loop {
        if let Err(e) = compact_idle(&app).await {
            crate::warn!("runs", "finding idle sessions failed: {e}");
        }
        tokio::time::sleep(Duration::from_secs(60)).await;
    }
}
