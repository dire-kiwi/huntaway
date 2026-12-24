//! What a run of an ACP agent's is started with.

use super::launch::{Prepared, common, own, start_row};
use super::run::{self, Run};
use crate::agents::acp;
use crate::app::App;
use crate::contract::types::Agent;
use crate::error::Res;
use crate::platform::row::Cols;

pub async fn prepare(app: &App, run: &Run, text: &str) -> Res<Prepared> {
    let (c, mut l) = common(app, run, text, true, true).await?;
    // The board's and the projects' models are of Claude's and Codex's, so only the thread's own is given.
    l.model = own(c.task.model.as_ref());
    l.effort = c.task.effort.map(|e| e.as_str().to_owned());
    let cols = Cols::new().set("config_dir", l.config_dir.as_deref().unwrap_or_default()).set("effort", l.effort.as_deref().unwrap_or_default());
    let command = c.config.as_ref().and_then(|c| c.command.as_deref());
    let told = start_row(Agent::Acp, run, &c.task, &l);
    let spec = acp::launch::launch(&c.task, l, command)?;
    app.tx(|t| run::update(t, &run.id, &cols))?;
    Ok(Prepared { told, spec, writes_documents: c.docs.is_some(), rewind: None, started: c.started })
}
