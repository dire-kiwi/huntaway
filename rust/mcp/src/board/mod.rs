//! The board's own tools on the `huntaway` server (mcp/tools/*.ts; docs/plan/07-agents.md, Board tools; HE-141, R4.3
//! and R4.4): each area's handlers, registered with [`McpServers::add`] in their stubs' places, so `tools/list` keeps
//! the TypeScript's order.
//!
//! - [`reach`]: finding what an agent names (resolve.ts, TaskRefs.ts). [`task_json`]: a task as the tools show it.
//! - [`projects`], [`tasks`], [`pens`], [`questions`], [`tracking`], [`suggestions`], [`connections`], [`review`],
//!   [`wait`]: the tools of each file of mcp/tools.
//! - [`approvals`]: the board's changes that always ask the user (permissions/Approvals.ts).
//! - [`waits`]: the `wait` tool's waiting (mcp/Wait.ts, mcp/wait/).
//! - [`links`]: what the tools need of areas not in this crate's reach ([`links::NoLinks`] without them).
//!
//! The server's other tools are registered over their stubs (`builtin::unavailable`) by their own areas: the automations'
//! ([`crate::automations`]), the workflows' ([`crate::workflows`]), learning's ([`crate::tools::learning`]), the
//! reviewers' `submit_review` (huntaway-server's `flow_area`) and the HTML previews (huntaway-machine's `browser::html`).

pub mod approvals;
pub mod common;
pub mod connections;
pub mod links;
pub mod pens;
pub mod projects;
pub mod questions;
pub mod reach;
pub mod review;
pub mod suggestions;
pub mod task_json;
pub mod tasks;
pub mod tracking;
pub mod wait;
pub mod waits;

use std::future::Future;
use std::sync::Arc;

use huntaway_board::Areas;
use huntaway_platform::db::Db;
use huntaway_runs::dir::RunDir;
use huntaway_runs::repo::RunRepo;
use huntaway_store::datadir::DataDir;
use huntaway_threads::readers::ThreadReaders;
use huntaway_threads::threads::Threads;
use serde_json::{Map, Value};

use crate::servers::{McpServers, RegisteredTool, ToolDef};
use crate::tool::{BOARD_SERVER, Caller, ToolError};

pub use links::{Links, NoLinks};
pub use reach::Reach;

/// What the board's tools are built over: the board's areas and database, its threads, the runs' rows and folders,
/// and the links to what isn't here.
pub struct Board {
    pub areas: Arc<Areas>,
    pub db: Arc<Db>,
    pub data: DataDir,
    pub threads: Arc<Threads>,
    pub readers: ThreadReaders,
    pub runs: RunRepo,
    pub dirs: Arc<RunDir>,
    pub reach: Reach,
    pub links: Arc<dyn Links>,
    pub waits: Arc<waits::Wait>,
    /// The dispatcher's calls across hosts, once the composition root gives them (R8.2): what `track_work` asks of
    /// the other hosts for a task that isn't here.
    pub across: std::sync::OnceLock<Arc<crate::across::Across>>,
    /// R7.14: changing a project's folder (`update_project` with a `repo_path`), once the composition root gives it.
    pub relocation: std::sync::OnceLock<Arc<huntaway_git::relocation::Relocation>>,
}

/// What [`Board::new`] takes.
pub struct BoardParts {
    pub areas: Arc<Areas>,
    pub threads: Arc<Threads>,
    pub dirs: Arc<RunDir>,
    pub host_name: String,
    pub links: Arc<dyn Links>,
    /// The environment of what the server starts for agents (`ServerConfig.agentEnv`): a wait's command's.
    pub agent_env: Vec<(String, Option<String>)>,
}

impl Board {
    pub fn new(parts: BoardParts) -> Arc<Board> {
        let db = parts.areas.db.clone();
        let reach = Reach::new(db.clone(), parts.host_name);
        let waits = Arc::new(waits::Wait::new(waits::WaitParts {
            areas: parts.areas.clone(),
            links: parts.links.clone(),
            agent_env: parts.agent_env,
        }));
        Arc::new(Board {
            data: parts.areas.data.clone(),
            readers: ThreadReaders::new(db.clone()),
            runs: RunRepo::new(db.clone()),
            areas: parts.areas,
            db,
            threads: parts.threads,
            dirs: parts.dirs,
            reach,
            links: parts.links,
            waits,
            across: std::sync::OnceLock::new(),
            relocation: std::sync::OnceLock::new(),
        })
    }

    /// Gives the board's tools the dispatcher's calls across hosts (once).
    pub fn set_across(&self, across: Arc<crate::across::Across>) {
        let _ = self.across.set(across);
    }

    /// The hooks the dispatcher calls (`Wait.hooks`): a board call ends the run's wait, a call given up on ends its
    /// wait; asking is `inner`'s (the permissions', R4.2).
    pub fn hooks(&self, inner: Arc<dyn crate::hooks::McpHooks>) -> Arc<dyn crate::hooks::McpHooks> {
        Arc::new(waits::WaitHooks {
            wait: self.waits.clone(),
            inner,
        })
    }
}

/// A tool of the board's server with `handle` as its handler, given the board, the arguments and the caller. Before
/// they're decoded, the arguments given as null are dropped unless `keep_nulls` (`boardTool`).
pub fn tool<F, Fut>(board: &Arc<Board>, name: &str, keep_nulls: bool, handle: F) -> RegisteredTool
where
    F: Fn(Arc<Board>, Map<String, Value>, Caller) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = Result<Value, ToolError>> + Send + 'static,
{
    if keep_nulls {
        tool_with(board, name, |args| args, handle)
    } else {
        tool_with(board, name, common::drop_nulls, handle)
    }
}

/// [`tool`] with the arguments rewritten by `prepare` before they're decoded (a tool's `prepare`).
pub fn tool_with<F, Fut>(
    board: &Arc<Board>,
    name: &str,
    prepare: impl Fn(Map<String, Value>) -> Map<String, Value> + Send + Sync + 'static,
    handle: F,
) -> RegisteredTool
where
    F: Fn(Arc<Board>, Map<String, Value>, Caller) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = Result<Value, ToolError>> + Send + 'static,
{
    let def = ToolDef::built_in(BOARD_SERVER, name)
        .unwrap_or_else(|| panic!("{name} is a tool of the board's server"));
    let board = board.clone();
    let handle = Arc::new(handle);
    RegisteredTool::new(def, move |args, caller| handle(board.clone(), args, caller))
        .with_prepare(prepare)
}

impl Board {
    /// The caller's own thread as the wire has it, for a thread tool: its run and task, or the refusal an agent on
    /// another host gets (`ownThread`).
    pub fn own_thread(
        &self,
        caller: &Caller,
        tool: &str,
    ) -> Result<(huntaway_runs::Run, huntaway_protocol::contracts::Task), ToolError> {
        let (run, row) = crate::tool::own_thread(caller, tool)?;
        let task = self
            .db
            .read(|c| huntaway_board::wire::one_task(c, row.clone()))
            .map_err(common::told)?;
        Ok((run.clone(), task))
    }
}

/// A value as a tool returns it.
pub fn object(o: Map<String, Value>) -> Value {
    Value::Object(o)
}

/// Every ported tool of the board's server, on `servers`, each in its stub's place.
pub fn register(servers: &McpServers, board: &Arc<Board>) {
    let mut all = vec![];
    all.extend(questions::tools(board));
    all.extend(connections::tools(board));
    all.extend(tracking::tools(board));
    all.extend(wait::tools(board));
    all.extend(projects::tools(board));
    all.extend(tasks::tools(board));
    all.extend(pens::tools(board));
    all.extend(suggestions::tools(board));
    all.extend(review::tools(board));
    servers.add(BOARD_SERVER, all);
}
