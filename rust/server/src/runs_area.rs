//! The runs area as the composition root builds it (`Main.ts`'s `Runs`, `RunInput`, `RunFollower`, `ClaudeOutput`,
//! `AgentRequests`, `LaunchFacts`, `RunEnds` and `TurnHooks` layers), over the server's database, threads, git area and
//! the MCP area: the MCP area answers the runs' `mcp_message` requests (`McpControlRegistered`) and describes the
//! board's servers to their launches. The permission prompts (`huntaway_runs::permissions`, R4.2) take the runs'
//! `can_use_tool` requests, their cancellations, resumes and ends; the runs area registers its [`RunLink`] with them
//! and with the questions, and the user's messages go through `UserMessages`.
//!
//! R3.6 and R3.7: the run's background work (`BackgroundWork`, the runs area's `Background`), the context meter, the
//! configs' usage from the lines (`board.usage`), the tokens counted as runs end, task and stack titles over the
//! model behind `TitleModel` (`claude -p` with the server's `claude`, never called in tests), the dev servers, the
//! port forwards (tailcat) and the 5-hour window's restarts (`UsageWindow`).

use std::sync::Arc;
use std::sync::atomic::AtomicU16;

use huntaway_agents::claude::launch::ServedServers;
use huntaway_agents::claude::lines::{ControlRequest, ControlRequestLine};
use huntaway_agents::codex::queries::{CodexQueries, QueriesConfig};
use huntaway_agents::codex::requests::{Classified, CodexRequest};
use huntaway_agents::context_meter::ContextMeter;
use huntaway_agents::prompts::Prompts;
use huntaway_agents::titles::Titles;
use huntaway_agents::titles::model::{ClaudeTitleModel, TitleModel};
use huntaway_agents::titles::stack::StackTitles;
use huntaway_agents::tokens::Tokens;
use huntaway_agents::usage_window::{ClaudeWindowPrompt, UsageWindow};
use huntaway_mcp::Mcp;
use huntaway_mcp::tool::Audience;
use huntaway_mcp::transport::control::{McpControl, McpMessage};
use huntaway_platform::config::VERSION;
use huntaway_runs::Run;
use huntaway_runs::background::BackgroundWork;
use huntaway_runs::claude::ClaudeOutput;
use huntaway_runs::codex::{AgentOutput, CodexOutput};
use huntaway_runs::dev_servers::DevServers;
use huntaway_runs::dir::RunDir;
use huntaway_runs::ends::RunEnds;
use huntaway_runs::follower::RunFollower;
use huntaway_runs::hooks::{Background, TurnHooks};
use huntaway_runs::input::RunInput;
use huntaway_runs::launch::{LaunchConfig, LaunchFacts, LaunchRules};
use huntaway_runs::leftovers::Leftovers;
use huntaway_runs::permissions::user_messages::UserMessages;
use huntaway_runs::permissions::{Permissions, RunLink};
use huntaway_runs::port_forwards::PortForwards;
use huntaway_runs::queue::Outgoing;
use huntaway_runs::recovery::Recovery;
use huntaway_runs::repo::RunRepo;
use huntaway_runs::requests::{
    AgentRequestHandler, AgentRequests, BoardServers, BoxFuture, CodexKind, CodexRequestHandler,
};
use huntaway_runs::run_hooks::RunHooks;
use huntaway_runs::service::RunsError;
use huntaway_runs::service::{Runs, RunsParts};
use huntaway_runs::shim::{Shim, ShimConfig};
use huntaway_store::datadir::DataDir;
use huntaway_store::rows::json::Agent;
use huntaway_store::rows::task::TaskRow;
use huntaway_threads::readers::ThreadReaders;
use serde_json::Value;

use crate::rpc::Server;

/// The MCP area's in-process transport, as the runs area hands it a run's `mcp_message` requests.
struct McpRequests {
    control: Arc<McpControl>,
}

impl AgentRequestHandler for McpRequests {
    fn handle(&self, run: Run, request: ControlRequestLine) -> BoxFuture {
        let control = self.control.clone();
        Box::pin(async move {
            if let ControlRequest::McpMessage(m) = request.request {
                control
                    .handle(
                        &run,
                        McpMessage {
                            request_id: request.request_id,
                            server_name: Value::String(m.server_name),
                            message: m.message,
                        },
                    )
                    .await;
            }
        })
    }

    fn cancel(&self, run: Run, request_id: String) -> BoxFuture {
        let control = self.control.clone();
        Box::pin(async move { control.cancel(&run, &request_id).await })
    }
}

/// The permission prompts as the runs area hands them a run's `can_use_tool` requests (R4.2): each in the background
/// (a request read twice finds its prompt), its cancellation, a re-attached run's open ones, a run's end.
struct PermissionRequests {
    permissions: Arc<Permissions>,
}

impl AgentRequestHandler for PermissionRequests {
    fn handle(&self, run: Run, request: ControlRequestLine) -> BoxFuture {
        let line = serde_json::to_value(&request).unwrap_or(Value::Null);
        self.permissions.spawn_control(run, line);
        Box::pin(async {})
    }

    fn cancel(&self, run: Run, request_id: String) -> BoxFuture {
        if let Err(e) = self.permissions.on_cancel(&run, &request_id) {
            tracing::error!(module = "runs", "run={} cancelling a prompt: {e:?}", run.id);
        }
        Box::pin(async {})
    }

    fn resume(&self, run: Run) -> BoxFuture {
        if let Err(e) = self.permissions.resume(&run) {
            tracing::error!(
                module = "runs",
                "run={} taking its prompts up again: {e:?}",
                run.id
            );
        }
        Box::pin(async {})
    }

    fn ended(&self, run: Run, idle: bool) -> BoxFuture {
        if let Err(e) = self.permissions.ended(&run, idle) {
            tracing::error!(
                module = "runs",
                "run={} letting its prompts go: {e:?}",
                run.id
            );
        }
        Box::pin(async {})
    }
}

/// The board's tools as a Codex thread's dynamic tools (`McpCodexRegistered`): each `item/tool/call` a board call.
struct CodexTools {
    calls: Arc<huntaway_mcp::calls::ToolCalls>,
}

impl CodexRequestHandler for CodexTools {
    fn handle(&self, run: Run, request: CodexRequest, classified: Classified) -> BoxFuture {
        let calls = self.calls.clone();
        Box::pin(async move {
            if let Classified::Tool { tool, args } = classified {
                huntaway_mcp::transport::codex::handle(&calls, &run.id, &request.id, &tool, args)
                    .await;
            }
        })
    }
}

/// What the permission prompts and the questions need of the runs area: a decision written on a run's input, and the
/// user's message sent (a late answer's).
struct ServerRunLink {
    requests: Arc<AgentRequests>,
    runs: Arc<Runs>,
    dir: Arc<RunDir>,
}

impl RunLink for ServerRunLink {
    fn respond<'a>(
        &'a self,
        run: &'a Run,
        response: Value,
    ) -> huntaway_runs::output::BoxFuture<'a, bool> {
        Box::pin(async move { self.requests.respond(&run.id, &response) })
    }

    fn respond_codex<'a>(
        &'a self,
        run: &'a Run,
        ask: &'a Value,
        decision: &'a huntaway_runs::permissions::Decision,
    ) -> huntaway_runs::output::BoxFuture<'a, bool> {
        Box::pin(async move {
            let (id, answer) = huntaway_runs::permissions::codex::codex_answer(ask, decision);
            self.requests.respond_codex(&run.id, &id, &answer)
        })
    }

    fn is_acp(&self, run: &Run) -> bool {
        self.dir.folder(&run.id).is_acp()
    }

    fn acp_spec(&self, run: &Run) -> Option<huntaway_agents::acp::spec::AcpSpec> {
        huntaway_agents::acp::spec::spec_from_json(&self.dir.folder(&run.id).acp()?)
    }

    fn send<'a>(
        &'a self,
        task: &'a str,
        text: &'a str,
        queue: bool,
    ) -> huntaway_runs::output::BoxFuture<
        'a,
        Result<huntaway_protocol::contracts::Task, huntaway_board::Fail>,
    > {
        Box::pin(async move {
            self.runs
                .send(
                    task,
                    Outgoing {
                        queue,
                        ..Outgoing::user(text)
                    },
                )
                .await
                .map_err(|e| match e {
                    RunsError::Board(f) => f,
                    refused => match refused.to_rpc() {
                        Ok(rpc) => huntaway_board::Fail::Error(rpc),
                        Err(defect) => huntaway_board::Fail::Defect(defect),
                    },
                })
        })
    }
}

/// A run's approval rules (R4.5's `ApprovalRules.forTask`): the assistant's and its threads', none for the others.
struct RulesOf {
    rules: Arc<huntaway_runs::permissions::rules::ApprovalRules>,
}

impl LaunchRules for RulesOf {
    fn for_task(
        &self,
        task: &huntaway_protocol::contracts::Task,
    ) -> Option<huntaway_shared::approval_rules::Rules> {
        match self.rules.for_task(task.into()) {
            Ok(r) => r,
            Err(e) => {
                tracing::error!(
                    module = "runs",
                    "task={} reading its approval rules: {e:?}",
                    task.id
                );
                None
            }
        }
    }
}

/// What the launch is told of the board's MCP servers: the board server's manifest for the thread, and gh's server
/// served always, the desktop's, the Spaces' and the browser's while their gates say so, and the defined ones.
struct McpServed {
    control: Arc<McpControl>,
    mcp: Arc<huntaway_mcp::servers::McpServers>,
}

impl BoardServers for McpServed {
    fn manifest(&self, task: &TaskRow) -> Value {
        self.control.manifest(Audience::of(task))
    }

    fn served(&self) -> BoxFuture<ServedServers> {
        let servers = self.mcp.clone();
        Box::pin(async move {
            ServedServers {
                gh: true,
                desktop: servers.serves("desktop").await,
                spaces: servers.serves("spaces").await,
                browser: servers.serves("browser").await,
                // R7.13: the plugins' servers that have tools (and HE-148's `images` where there is an Antigravity
                // account to make them with), in the order they were defined.
                plugins: servers
                    .defined()
                    .await
                    .into_iter()
                    .map(|d| huntaway_agents::claude::launch::PluginServer {
                        name: d.name,
                        pre_approved: d.pre_approved,
                        tools: d.tools,
                    })
                    .collect(),
            }
        })
    }
}

/// R7.2: a deleted task's documents folder and its threads' own skills folders go with it, and a deleted project's
/// tasks' documents by a sweep (`TaskDocuments.registered`; `TaskDeletion`'s `removeThreadSkills`). The thread's
/// profile isn't on the event: the folder is looked for under every profile's.
pub fn spawn_folder_cleanup(server: &Server) -> tokio::task::JoinHandle<()> {
    use huntaway_agents::agent_tools::ThreadSkillsOwner;
    let docs = server.documents.clone();
    let tools = server.agent_tools.clone();
    let data = DataDir::at(&server.config.data_dir);
    let mut watch = server.events.watch(None);
    tokio::spawn(async move {
        while let Some(e) = watch.live.recv().await {
            match e.kind() {
                "task_deleted" => {
                    let Some(id) = e.0.get("id").and_then(Value::as_str) else {
                        continue;
                    };
                    docs.removed(id);
                    if let Some(project) = e.0.get("project_id").and_then(Value::as_str) {
                        tools.remove_thread_skills(&ThreadSkillsOwner::Project(project.into()), id);
                    }
                    if let Ok(profiles) = std::fs::read_dir(data.file("profiles")) {
                        for p in profiles.flatten() {
                            let name = p.file_name().to_string_lossy().into_owned();
                            tools.remove_thread_skills(&ThreadSkillsOwner::Profile(name), id);
                        }
                    }
                }
                "project_deleted" => docs.sweep(),
                _ => {}
            }
        }
    })
}

/// What `background_wait` tells the agent.
pub const BACKGROUND_WAITING: &str = "The board shows this task as working while it runs. You're told when it ends; call background_wait with waiting=false if you stop waiting on it.";
pub const BACKGROUND_NOT_WAITING: &str = "The board no longer counts it as work you wait on: once your turn ends, the task shows as idle while it runs.";

/// `background_wait` (mcp/tools/wait.ts' `backgroundWait`): the agent says it waits on (or no longer waits on) one of
/// its background shells, which keeps its task shown as working while it runs (`background-waited`).
fn background_wait(
    db: Arc<huntaway_platform::db::Db>,
    dir: Arc<RunDir>,
    background: Arc<BackgroundWork>,
) -> Option<huntaway_mcp::servers::RegisteredTool> {
    use huntaway_mcp::tool::{ToolError, own_thread};
    let def = huntaway_mcp::servers::ToolDef::built_in("huntaway", "background_wait")?;
    Some(huntaway_mcp::servers::RegisteredTool::new(
        def,
        move |args, caller| {
            let (db, dir, background) = (db.clone(), dir.clone(), background.clone());
            async move {
                let (run, task) = own_thread(&caller, "background_wait")?;
                let id = huntaway_agents::json::js_trim(
                    args.get("task_id").and_then(Value::as_str).unwrap_or(""),
                )
                .to_owned();
                let waiting = args.get("waiting") != Some(&Value::Bool(false));
                // What the run has going, as its task shows it.
                let now = db
                    .read(|c| huntaway_board::tasks::repo::get(c, &task.id))
                    .ok()
                    .flatten();
                let list = now
                    .and_then(|t| t.background_work)
                    .filter(|w| w.run_id == run.id)
                    .map(|w| w.tasks)
                    .unwrap_or_default();
                if !list.iter().any(|t| t.id.as_deref() == Some(id.as_str())) {
                    let going: Vec<String> = list
                        .iter()
                        .filter_map(|t| {
                            let id = t.id.as_ref()?;
                            let what = t
                                .description
                                .clone()
                                .or_else(|| t.command.clone())
                                .unwrap_or_else(|| {
                                    serde_json::to_value(t.kind)
                                        .ok()
                                        .and_then(|v| v.as_str().map(str::to_owned))
                                        .unwrap_or_default()
                                });
                            Some(format!("{id} ({what})"))
                        })
                        .collect();
                    let tail = if going.is_empty() {
                        "; you have none going.".to_owned()
                    } else {
                        format!("; yours are {}.", going.join(", "))
                    };
                    return Err(ToolError::other(format!(
                        "You have no background task {} going. Pass the ID the Bash tool gave back when it started the command in the background{tail}",
                        huntaway_mcp::js::stringify(&Value::String(id.clone()))
                    )));
                }
                let folder = dir.folder(&run.id);
                let mut waited: Vec<String> = folder
                    .background_waited()
                    .into_iter()
                    .filter(|w| {
                        *w != id && list.iter().any(|t| t.id.as_deref() == Some(w.as_str()))
                    })
                    .collect();
                if waiting {
                    waited.push(id.clone());
                }
                if let Err(e) = folder.set_background_waited(&waited) {
                    tracing::error!(
                        module = "mcp",
                        "run={} recording the background tasks the agent waits on: {e}",
                        run.id
                    );
                }
                // The task's background work is shown again from it.
                background.sync(&run.id);
                Ok(serde_json::json!({
                    "ok": true,
                    "note": if waiting { BACKGROUND_WAITING } else { BACKGROUND_NOT_WAITING },
                }))
            }
        },
    ))
}

pub struct RunsArea {
    pub runs: Arc<Runs>,
    pub ends: Arc<RunEnds>,
    pub input: Arc<RunInput>,
    pub requests: Arc<AgentRequests>,
    pub turn_hooks: Arc<TurnHooks>,
    pub follower: Arc<RunFollower>,
    pub repo: Arc<RunRepo>,
    pub dir: Arc<RunDir>,
    /// The user's messages to agents (`tasks.send`): sent, then the agent's questions answered and prompts skipped.
    pub user_messages: UserMessages,
    /// The port this server listens on, once it does: the runs' MCP URLs (`Listening.port`).
    pub port: Arc<AtomicU16>,
    /// One-off questions to Codex (`CodexQueries`: `configs.models`, a Codex config's usage).
    pub codex_queries: Arc<CodexQueries>,
    /// An ACP config's models (`AcpQueries`, `configs.models`).
    pub acp_queries: Arc<huntaway_agents::acp::queries::AcpQueries>,
    /// What a launch reads (the board tools' `wait` takes the task's temp folder from it, `TaskTmp.ensure`).
    /// What a run is told; the flow area gives it the stack threads (HE-105).
    pub prompts: Arc<Prompts>,
    pub facts: Arc<LaunchFacts>,
    pub background: Arc<BackgroundWork>,
    pub meter: Arc<ContextMeter>,
    pub tokens: Arc<Tokens>,
    pub titles: Arc<Titles>,
    pub stack_titles: Arc<StackTitles>,
    pub dev_servers: Arc<DevServers>,
    pub port_forwards: Arc<PortForwards>,
    pub usage_window: Arc<UsageWindow>,
}

impl RunsArea {
    pub fn new(server: &Server, mcp: &Mcp) -> RunsArea {
        let config = &server.config;
        let db = server.db.clone();
        let data = DataDir::at(&config.data_dir);
        let dir = Arc::new(RunDir::new(&data, VERSION));
        let repo = Arc::new(RunRepo::new(db.clone()));
        let shim = Arc::new(Shim::new(dir.clone(), ShimConfig::from_server(config)));
        let git = server.git();
        let prompts = Arc::new(Prompts::new(
            db.clone(),
            config.data_dir.clone(),
            config.home.clone(),
            Some(git.base.clone()),
        ));
        // R7.2: what a run is told of the board's servers follows its project's agent tools.
        prompts.set_agent_tools(server.agent_tools.clone());
        // R7.4: a project's workflows (the flow area registers their reader on the board) give a column's start text.
        prompts.set_areas(server.areas.clone());
        let work = BackgroundWork::new(db.clone(), dir.clone());
        let background: Arc<dyn Background> = work.clone();
        let readers = Arc::new(ThreadReaders::new(db.clone()));
        let meter = ContextMeter::new(db.clone(), readers.clone());
        let home = config.home.clone();
        // A Codex config's models and usage, from a short-lived `codex app-server` (CodexQueries.registered: `Usage`
        // reads a Codex config's plan and limits through it).
        let codex_queries = Arc::new(CodexQueries::new(QueriesConfig {
            program: config.codex_bin.clone(),
            tmp_dir: config.tmp_dir.clone(),
            home: config.home.clone(),
            version: VERSION.to_owned(),
            env_remove: config.agent_env().into_iter().map(|(k, _)| k).collect(),
        }));
        // A Codex task's `/` menu lists what its Codex finds where it runs, beside the board's skills.
        server.agent_tools.set_codex(codex_queries.clone());
        let reader = codex_queries.clone();
        server.board.usage.provide_limits(
            Agent::Codex,
            Arc::new(move |row| {
                let reader = reader.clone();
                Box::pin(async move { reader.rate_limits(&row).await })
            }),
        );
        let tokens = Tokens::new(db.clone(), config.data_dir.clone(), home.clone());
        // The board's own model calls: `claude -p` with the server's `claude` (a test server's fake-claude).
        let model: Arc<dyn TitleModel> = Arc::new(
            ClaudeTitleModel::new(
                config.claude_bin.clone(),
                config.data_dir.clone(),
                home.clone(),
                config.agent_env(),
            )
            .with_codex(codex_queries.clone()),
        );
        let titles = Titles::new(server.areas.clone(), model.clone());
        let stack_titles = StackTitles::new(server.areas.clone(), model);
        let usage_window = UsageWindow::new(
            db.clone(),
            server.board.usage.clone(),
            Arc::new(ClaudeWindowPrompt::new(
                config.claude_bin.clone(),
                config.data_dir.clone(),
                home.clone(),
                config.agent_env(),
            )),
        );
        // A Codex config's window is started by a turn of its cheapest model.
        usage_window.set_codex(codex_queries.clone(), config.data_dir.display().to_string());
        let dev_servers = DevServers::new(db.clone(), dir.clone(), Arc::new(Leftovers::new()));
        // `background_wait`, in its stub's place.
        if let Some(tool) = background_wait(db.clone(), dir.clone(), work.clone()) {
            mcp.servers.add("huntaway", vec![tool]);
        }
        let port_forwards = Arc::new(PortForwards::new(
            db.clone(),
            config.tailcat_bin.clone(),
            config.agent_env(),
            (*server.areas.locks).clone(),
        ));
        let changes = server.areas.changes.clone();
        let input = RunInput::new(
            db.clone(),
            dir.clone(),
            shim.clone(),
            server.threads.clone(),
            prompts.clone(),
            background.clone(),
            changes.clone(),
        );
        let requests = Arc::new(AgentRequests::new(dir.clone()));
        let control = Arc::new(McpControl::new(mcp.calls.clone()));
        requests.register_mcp(Arc::new(McpRequests {
            control: control.clone(),
        }));
        requests.set_permissions(Arc::new(PermissionRequests {
            permissions: server.permissions.clone(),
        }));
        requests.register_codex(
            CodexKind::Prompt,
            Arc::new(huntaway_runs::permissions::codex::CodexPrompts {
                permissions: server.permissions.clone(),
            }),
        );
        requests.register_codex(
            CodexKind::Tool,
            Arc::new(CodexTools {
                calls: mcp.calls.clone(),
            }),
        );
        requests.provide_servers(Arc::new(McpServed {
            control,
            mcp: mcp.servers.clone(),
        }));
        let turn_hooks = Arc::new(TurnHooks::default());
        let hooks = Arc::new(RunHooks {
            input: input.clone(),
            requests: requests.clone(),
            turn_hooks: turn_hooks.clone(),
            checkpoints: Some(git.checkpoints.clone()),
            usage: Some(server.board.usage.clone()),
            meter: Some(meter.clone()),
            background: background.clone(),
            db: db.clone(),
            dir: dir.clone(),
        });
        let claude = Arc::new(ClaudeOutput::new(
            db.clone(),
            dir.clone(),
            server.threads.clone(),
            crate::rpc::threads::task_events(),
            hooks.clone(),
        ));
        // R7.2: what a run's `init` lists, and its `initialize` answer's output styles.
        claude.set_agent_tools(server.agent_tools.clone());
        let codex = Arc::new(CodexOutput::new(
            db.clone(),
            server.threads.clone(),
            crate::rpc::threads::task_events(),
            hooks,
            Some(server.board.usage.clone()),
        ));
        let output = Arc::new(AgentOutput::new(claude, codex, dir.clone()));
        let follower = Arc::new(RunFollower::new(
            dir.clone(),
            repo.clone(),
            shim.clone(),
            changes.clone(),
            output,
        ));
        let recovery = Arc::new(Recovery::new(
            dir.clone(),
            repo.clone(),
            shim.clone(),
            follower.clone(),
            changes,
        ));
        let port = Arc::new(AtomicU16::new(config.port));
        // The launcher the adapters run as (`<exe> codex-run`, `<exe> acp-run`) and the hooks: `HUNTAWAY_EXE`, else
        // this server's own binary.
        let exe = config
            .exe
            .clone()
            .or_else(|| std::env::current_exe().ok())
            .map(|e| e.display().to_string());
        let acp_queries = Arc::new(huntaway_agents::acp::queries::AcpQueries::new(
            exe.clone(),
            config.tmp_dir.clone(),
            config.home.clone(),
            config.agent_env(),
        ));
        // HE-150: an Antigravity config's plan limits (AcpQueries.registered).
        let reader = acp_queries.clone();
        server.board.usage.provide_limits(
            Agent::Acp,
            Arc::new(move |row| {
                let reader = reader.clone();
                Box::pin(async move { Ok((None, reader.limits(&row).await?)) })
            }),
        );
        let facts = Arc::new(
            LaunchFacts::new(
                db.clone(),
                dir.clone(),
                server.threads.clone(),
                prompts.clone(),
                requests.clone(),
                background.clone(),
                Some(git.worktrees.clone()),
                Some(git.checkpoints.clone()),
                Arc::new(RulesOf {
                    rules: server.approval_rules.clone(),
                }),
                LaunchConfig {
                    claude_bin: config.claude_bin.clone(),
                    codex_bin: config.codex_bin.clone(),
                    exe,
                    home: config.home.clone(),
                    data_root: config.data_dir.clone(),
                    tmp_dir: config.tmp_dir.clone(),
                    task_tmp_root: config.task_tmp_root.clone(),
                    port: port.clone(),
                    token: server.identity.token.clone(),
                    host_name: server.identity.host_name.clone(),
                },
            )
            .with_codex(codex_queries.clone()),
        );
        // 4.8: a launch waits for a restack of its task's branch to settle first.
        facts.set_before_work(Arc::new({
            let restack = git.restack.clone();
            move |id: String| {
                let restack = restack.clone();
                Box::pin(async move { restack.settled(&id).await })
            }
        }));
        // R7.2: a run's skills (written to its folder) and MCP servers.
        facts.set_agent_tools(server.agent_tools.clone());
        // R7.14: a launch waits while its project's folder moves.
        facts.set_relocation(server.git().relocation.clone());
        // HE-118: a lead's grants take each follower's task lock.
        facts.set_locks(server.areas.locks.clone());
        let runs = Runs::new(RunsParts {
            areas: server.areas.clone(),
            repo: repo.clone(),
            dir: dir.clone(),
            shim,
            input: input.clone(),
            follower: follower.clone(),
            threads: server.threads.clone(),
            facts: facts.clone(),
            requests: requests.clone(),
            background: background.clone(),
            recovery,
            usage: Some(server.board.usage.clone()),
            titles: Some(titles.clone()),
            meter: Some(meter.clone()),
        });
        let ends = Arc::new(RunEnds {
            areas: server.areas.clone(),
            runs: runs.clone(),
            threads: server.threads.clone(),
            readers,
            requests: requests.clone(),
            background,
            turn_hooks: turn_hooks.clone(),
            checkpoints: Some(git.checkpoints.clone()),
            task_base: Some(git.base.clone()),
            // R5.4: the flow area's `Reviews` (built in `main.rs` right after this area) reviews a task its project
            // reviews, so it stays in In progress for its review (`ReviewDue`).
            reviews: true,
            tokens: Some(tokens.clone()),
            dev_servers: Some(dev_servers.clone()),
            find_pull_request: Some(Arc::new({
                let found = git.github.pull_requests.clone();
                move |task: &str| found.find_later(task)
            })),
        });
        let link: Arc<dyn RunLink> = Arc::new(ServerRunLink {
            requests: requests.clone(),
            runs: runs.clone(),
            dir: dir.clone(),
        });
        server.permissions.register(link.clone());
        server.questions.register(link.clone());
        // R7.6: learning threads are started and sent their guides' questions through the runs, and their quiz cards
        // are answered by the learning area (`Questions.onQuizAnswer`).
        server.learning.set_runs(runs.clone());
        server
            .questions
            .on_quiz_answer(Arc::new(huntaway_assistant::learning::quiz::QuizAnswers(
                server.learning.clone(),
            )));
        let user_messages = UserMessages {
            link,
            questions: server.questions.clone(),
            permissions: server.permissions.clone(),
        };
        RunsArea {
            user_messages,
            runs,
            ends,
            input,
            requests,
            turn_hooks,
            follower,
            repo,
            dir,
            port,
            codex_queries,
            acp_queries,
            prompts,
            facts,
            background: work,
            meter,
            tokens,
            titles,
            stack_titles,
            dev_servers,
            port_forwards,
            usage_window,
        }
    }
}
