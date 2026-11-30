//! The board's `gh` server (apps/server/src/mcp/tools/gh.ts; docs/plan/inventory/03-mcp.md 2.10): GitHub through the
//! gh CLI, run outside the agent's sandbox as the run's GitHub account (`huntaway_git::github::gh::Gh`). Its 17 tools'
//! definitions are huntaway-prompts' `tools.json`; [`register`] puts their handlers in the stubs' places. Each runs
//! `Gh::run` for the caller's run, as the account its launch recorded (`mcp-run.json`), in its directory. A result is
//! gh's output as text, `isError` when gh failed; a refusal is the tool's error.

use std::sync::Arc;

use huntaway_git::board::Reads;
use huntaway_git::github::gh::{Gh, GhRun};
use huntaway_git::github::merge_gate;
use huntaway_runs::dir::RunDir;
use huntaway_shared::gh::parse_account;
use serde_json::{Map, Value, json};

use crate::servers::{McpServers, RegisteredTool, ToolDef};
use crate::tool::{Caller, ToolError, own_thread};

/// The gh server's tools, in `tools/list`'s order.
pub const GH_TOOLS: [&str; 17] = [
    "pr_create",
    "pr_view",
    "pr_list",
    "pr_checks",
    "pr_diff",
    "pr_comment",
    "pr_edit",
    "pr_merge",
    "issue_view",
    "issue_list",
    "issue_create",
    "issue_comment",
    "run_list",
    "run_view",
    "api",
    "gh",
    "git_push",
];

/// What a gh tool's handler needs.
#[derive(Clone)]
pub struct GhTools {
    pub gh: Arc<Gh>,
    pub dirs: Arc<RunDir>,
    /// The board's rows, for the merge gate.
    pub reads: Reads,
}

impl GhTools {
    /// Where the caller's calls run and as whom (the run's `mcp-run.json`), and the board's say on its merges.
    fn run_of(&self, caller: &Caller, tool: &str) -> Result<GhRun, ToolError> {
        let (run, task) = own_thread(caller, tool)?;
        let settings = self.dirs.folder(&run.id).mcp_run();
        let name = settings.as_ref().and_then(|s| s.github_account.clone());
        let account = name.as_deref().and_then(parse_account);
        if let (Some(name), None) = (&name, &account) {
            return Err(ToolError::other(format!(
                "the GitHub account {name} isn't one gh can use"
            )));
        }
        let cwd = settings.map(|s| s.cwd).filter(|c| !c.is_empty());
        let reads = self.reads.clone();
        let id = task.id.clone();
        Ok(GhRun {
            cwd,
            account,
            merge_gate: Arc::new(move || {
                let reads = reads.clone();
                let id = id.clone();
                Box::pin(async move { merge_gate::blocked(&reads, &id).map(str::to_owned) })
            }),
        })
    }

    /// A call to `tool`: gh's output as its result.
    pub async fn call(
        &self,
        tool: &str,
        args: Map<String, Value>,
        caller: &Caller,
    ) -> Result<Value, ToolError> {
        let run = self.run_of(caller, tool)?;
        // As the board's tools are given them: an argument given as null is left out.
        let args: Map<String, Value> = args.into_iter().filter(|(_, v)| !v.is_null()).collect();
        match self.gh.run(tool, &args, &run).await {
            Ok(out) => Ok(
                json!({ "content": [{ "type": "text", "text": out.text }], "isError": out.failed }),
            ),
            Err(e) => Err(ToolError::other(e.message)),
        }
    }
}

/// The gh server's tools with their handlers, in their stubs' places.
pub fn register(servers: &McpServers, tools: GhTools) {
    let registered = GH_TOOLS
        .iter()
        .filter_map(|name| {
            let def = ToolDef::built_in("gh", name)?;
            let tools = tools.clone();
            let tool = (*name).to_owned();
            Some(RegisteredTool::new(def, move |args, caller| {
                let tools = tools.clone();
                let tool = tool.clone();
                async move { tools.call(&tool, args, &caller).await }
            }))
        })
        .collect();
    servers.add("gh", registered);
}
