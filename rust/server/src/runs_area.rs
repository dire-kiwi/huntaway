//! The runs area as the composition root builds it (`Main.ts`'s `Runs`, `RunInput`, `RunFollower`, `ClaudeOutput`,
//! `AgentRequests`, `LaunchFacts`, `RunEnds` and `TurnHooks` layers), over the server's database, threads, git area and
//! the MCP area: the MCP area answers the runs' `mcp_message` requests (`McpControlRegistered`) and describes the
//! board's servers to their launches. The permission prompts (`huntaway_runs::permissions`, R4.2) take the runs'
//! `can_use_tool` requests, their cancellations, resumes and ends; the runs area registers its [`RunLink`] with them
//! and with the questions, and the user's messages go through `UserMessages`.

use std::sync::Arc;
use std::sync::atomic::AtomicU16;

use huntaway_agents::claude::launch::ServedServers;
use huntaway_agents::claude::lines::{ControlRequest, ControlRequestLine};
use huntaway_agents::prompts::Prompts;
use huntaway_mcp::Mcp;
use huntaway_mcp::tool::Audience;
use huntaway_mcp::transport::control::{McpControl, McpMessage};
use huntaway_platform::config::VERSION;
use huntaway_runs::Run;
use huntaway_agents::codex::queries::{CodexQueries, QueriesConfig};
use huntaway_agents::codex::requests::{Classified, CodexRequest, prompt_answer};
use huntaway_runs::claude::ClaudeOutput;
use huntaway_runs::codex::{AgentOutput, CodexOutput};
use huntaway_runs::dir::RunDir;
use huntaway_runs::ends::RunEnds;
use huntaway_runs::follower::RunFollower;
use huntaway_runs::hooks::{Background, NoBackground, TurnHooks};
use huntaway_runs::input::RunInput;
use huntaway_runs::launch::{LaunchConfig, LaunchFacts, LaunchRules};
use huntaway_runs::permissions::user_messages::UserMessages;
use huntaway_runs::permissions::{Permissions, RunLink};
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

/// Codex's approvals and questions (R6.1), asked as the permission prompts Claude's `can_use_tool` are
/// (`Permissions.onCodex`): in the background, as `stdio:<run>:codex:<id>`.
struct CodexPrompts {
    permissions: Arc<Permissions>,
}

impl CodexRequestHandler for CodexPrompts {
    fn handle(&self, run: Run, request: CodexRequest, classified: Classified) -> BoxFuture {
        let permissions = self.permissions.clone();
        Box::pin(async move {
            let Classified::Prompt {
                tool_name,
                input,
                tool_use_id,
                ask,
            } = classified
            else {
                return;
            };
            let u = huntaway_runs::permissions::ToolUse {
                tool_name,
                input,
                tool_use_id,
                codex: Some(ask),
                acp: false,
            };
            let id = huntaway_agents::codex::requests::request_id(&request.id);
            if let Err(e) = permissions.on_codex(&run, &id, u).await {
                tracing::error!(
                    module = "permissions",
                    "run={} a Codex prompt failed: {e:?}",
                    run.id
                );
            }
        })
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
            let updated = match decision {
                huntaway_runs::permissions::Decision::Allow { updated_input, .. } => {
                    Some(updated_input)
                }
                huntaway_runs::permissions::Decision::Deny { .. } => None,
            };
            let mut answer = serde_json::Map::new();
            answer.insert(
                "result".into(),
                prompt_answer(ask, decision.is_allow(), updated),
            );
            let id = ask.get("id").cloned().unwrap_or(Value::Null);
            self.requests.respond_codex(&run.id, &id, &answer)
        })
    }

    fn is_acp(&self, run: &Run) -> bool {
        self.dir.folder(&run.id).is_acp()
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
/// served always, the desktop's, the Spaces' and the browser's while their gates say so (no plugins' yet, R7.13).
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
                plugins: vec![],
            }
        })
    }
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
    pub facts: Arc<LaunchFacts>,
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
        let background: Arc<dyn Background> = Arc::new(NoBackground);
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
            Arc::new(CodexPrompts {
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
        });
        let claude = Arc::new(ClaudeOutput::new(
            db.clone(),
            dir.clone(),
            server.threads.clone(),
            crate::rpc::threads::task_events(db.clone(), server.events.clone()),
            hooks.clone(),
        ));
        // A Codex config's models and usage, from a short-lived `codex app-server` (CodexQueries.registered: `Usage`
        // reads a Codex config's plan and limits through it).
        let codex_queries = Arc::new(CodexQueries::new(QueriesConfig {
            program: config.codex_bin.clone(),
            tmp_dir: config.tmp_dir.clone(),
            home: config.home.clone(),
            version: VERSION.to_owned(),
            env_remove: config.agent_env().into_iter().map(|(k, _)| k).collect(),
        }));
        let reader = codex_queries.clone();
        server
            .board
            .usage
            .provide_codex(Arc::new(move |row| {
                let reader = reader.clone();
                Box::pin(async move { reader.rate_limits(&row).await })
            }));
        let codex = Arc::new(CodexOutput::new(
            db.clone(),
            server.threads.clone(),
            crate::rpc::threads::task_events(db.clone(), server.events.clone()),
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
        let facts = Arc::new(
            LaunchFacts::new(
            db.clone(),
            dir.clone(),
            server.threads.clone(),
            prompts,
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
        });
        let ends = Arc::new(RunEnds {
            areas: server.areas.clone(),
            runs: runs.clone(),
            threads: server.threads.clone(),
            readers: Arc::new(ThreadReaders::new(db)),
            requests: requests.clone(),
            background,
            turn_hooks: turn_hooks.clone(),
            checkpoints: Some(git.checkpoints.clone()),
            task_base: Some(git.base.clone()),
            // Reviews come with R5.4.
            reviews: false,
        });
        let link: Arc<dyn RunLink> = Arc::new(ServerRunLink {
            requests: requests.clone(),
            runs: runs.clone(),
            dir: dir.clone(),
        });
        server.permissions.register(link.clone());
        server.questions.register(link.clone());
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
            facts,
        }
    }
}
