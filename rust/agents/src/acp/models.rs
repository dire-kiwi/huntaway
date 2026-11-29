//! `huntaway-rs acp-run --list-models <spec.json>` (apps/server/src/agents/acp/adapter/models.ts): the models an ACP
//! agent offers, for the server's model pickers. It starts the agent with the spec's program and folder, opens a
//! session there with no MCP servers, and writes one line: `{"models": [{"id", "name", "description"}], "current",
//! "efforts", "default_effort"}` ([`super::session::model_list`]). A signed-out agent is [`Failure::SignIn`] (the
//! entry exits 3 for it).

use std::sync::Arc;

use super::js::stringify;
use super::rpc::{AcpAgent, AcpAgentOptions};
use super::run::{AdapterIo, agent_env, read_spec};
use super::session::model_list;
use super::setup::{Failure, initialize, new_session};

pub async fn list_models(spec_path: &str, io: &AdapterIo) -> Result<(), Failure> {
    let spec = read_spec(
        spec_path,
        spec_path,
        &format!("{spec_path} isn't an ACP spec"),
    )
    .await?;
    let warn = io.warn.clone();
    let mut agent = AcpAgent::start(AcpAgentOptions {
        program: spec.program.clone(),
        args: spec.args.clone(),
        cwd: spec.cwd.clone(),
        env: agent_env(&io.agent_env),
        on_stderr: Arc::new(move |line: &str| warn(line)),
    })?;
    let r = async {
        initialize(&mut agent, &io.version).await?;
        let session = new_session(&mut agent, &spec.program, &spec.cwd, &[]).await?;
        let listing = serde_json::to_value(model_list(&session)).unwrap_or_default();
        (io.write_line)(&stringify(&listing));
        Ok(())
    }
    .await;
    agent.close().await;
    r
}
