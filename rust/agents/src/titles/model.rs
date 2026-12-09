//! The model call behind task and stack titles (agents/TitleModel.ts; huntaway's agent/title.ts `call_model`): Haiku
//! through `claude -p`, with the task's config, away from its repository. A trait, so tests never call a model
//! ([`ScriptedTitleModel`], the TypeScript's `TitleScript`).

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::Duration;

use huntaway_platform::proc::{Proc, RunOptions};
use huntaway_store::rows::agent_config::AgentConfigRow;
use huntaway_store::rows::json::Agent;
use serde_json::Value;
use tokio::sync::oneshot;

use super::BoxFuture;
use crate::config_env::claude_call_env;
use crate::tokens::calls::{Spent, spent_from_claude};

/// How long a title may take.
pub const TITLE_TIMEOUT: Duration = Duration::from_secs(60);

/// What a call gave: its reply as it is (not yet cleaned to a title), or why it failed; and what it used, when it
/// says, failed or not.
#[derive(Debug, Clone, PartialEq)]
pub struct TitleAnswer {
    pub reply: Result<String, String>,
    pub spent: Option<Spent>,
}

pub trait TitleModel: Send + Sync + 'static {
    /// Ask the model of `config` (None: Claude Code's default folder) for a reply to `input` under `system`.
    fn ask<'a>(
        &'a self,
        config: Option<&'a AgentConfigRow>,
        system: &'a str,
        input: &'a str,
    ) -> BoxFuture<'a, TitleAnswer>;
}

/// `claude -p --model haiku --output-format json` with no tools, no MCP servers, no session kept and no slash
/// commands, the input on stdin, in the data folder, with the config's folder and proxy; killed after 60 seconds. An
/// ACP config's title is asked as with no config (HE-69). A Codex config's is its cheapest model's, in an ephemeral
/// thread (`CodexQueries::title`, R6.1, given with [`ClaudeTitleModel::with_codex`]).
pub struct ClaudeTitleModel {
    proc: Proc,
    claude_bin: String,
    data_dir: PathBuf,
    home: PathBuf,
    agent_env: Vec<(String, Option<String>)>,
    codex: Option<std::sync::Arc<crate::codex::queries::CodexQueries>>,
}

impl ClaudeTitleModel {
    /// `claude_bin` is `ServerConfig.claude_bin`; `agent_env` is `ServerConfig::agent_env()` (what the server's own
    /// environment loses for the agents it starts).
    pub fn new(
        claude_bin: impl Into<String>,
        data_dir: PathBuf,
        home: PathBuf,
        agent_env: Vec<(String, Option<String>)>,
    ) -> ClaudeTitleModel {
        ClaudeTitleModel {
            proc: Proc::new(),
            claude_bin: claude_bin.into(),
            data_dir,
            home,
            agent_env,
            codex: None,
        }
    }

    /// A Codex config's titles from Codex (`CodexQueries.title`).
    pub fn with_codex(
        mut self,
        codex: std::sync::Arc<crate::codex::queries::CodexQueries>,
    ) -> ClaudeTitleModel {
        self.codex = Some(codex);
        self
    }

    async fn ask_claude(
        &self,
        given: Option<&AgentConfigRow>,
        system: &str,
        input: &str,
    ) -> TitleAnswer {
        if let Some(c) = given.filter(|c| c.agent == Agent::Codex) {
            // A Codex config's title comes from its own cheapest model.
            return match &self.codex {
                Some(codex) => {
                    codex
                        .title(c, &self.data_dir.display().to_string(), system, input)
                        .await
                }
                None => TitleAnswer {
                    reply: Err("this server asks Codex nothing".into()),
                    spent: None,
                },
            };
        }
        // An ACP agent has no one-off calls the board can make: its title is Claude Code's, as without a config.
        let cfg = given.filter(|c| c.agent != Agent::Acp);
        let mut env = self.agent_env.clone();
        if let Some(cfg) = cfg {
            env.extend(
                claude_call_env(cfg, &self.home)
                    .into_iter()
                    .map(|(k, v)| (k, Some(v))),
            );
        }
        let args = [
            "-p",
            "--model",
            "haiku",
            "--output-format",
            "json",
            "--tools",
            "",
            "--strict-mcp-config",
            "--no-session-persistence",
            "--disable-slash-commands",
            "--system-prompt",
            system,
        ];
        let run = self
            .proc
            .run(
                &self.claude_bin,
                &args,
                RunOptions {
                    cwd: Some(self.data_dir.clone()),
                    timeout: Some(TITLE_TIMEOUT),
                    env,
                    stdin: Some(input.to_owned()),
                },
            )
            .await;
        let out = match run {
            Ok(out) => out,
            Err(e) => {
                return TitleAnswer {
                    reply: Err(e.reason),
                    spent: None,
                };
            }
        };
        // Its `result`, with the title and the tokens it took.
        let result = huntaway_store::json_text::from_str::<Value>(&out.stdout)
            .ok()
            .filter(|v| v.get("type").and_then(Value::as_str) == Some("result"));
        let spent = result.as_ref().map(spent_from_claude);
        let failed = |reason: String| TitleAnswer {
            reply: Err(reason),
            spent: spent.clone(),
        };
        if out.code != 0 {
            return failed(format!(
                "claude exited with exit status: {}: {}",
                out.code,
                crate::json::js_trim(&out.stderr)
            ));
        }
        let Some(result) = result else {
            return failed("claude's reply isn't a result".into());
        };
        let text = result.get("result").and_then(Value::as_str);
        if result.get("is_error") == Some(&Value::Bool(true)) {
            return failed(format!("claude failed: {}", text.unwrap_or("")));
        }
        TitleAnswer {
            reply: Ok(text.unwrap_or("").to_owned()),
            spent,
        }
    }
}

impl TitleModel for ClaudeTitleModel {
    fn ask<'a>(
        &'a self,
        config: Option<&'a AgentConfigRow>,
        system: &'a str,
        input: &'a str,
    ) -> BoxFuture<'a, TitleAnswer> {
        Box::pin(self.ask_claude(config, system, input))
    }
}

/// A reply for a coming call: given once `gate` (if any) opens (or its sender goes); `took` (if any) is told as a
/// call takes it.
struct Queued {
    reply: String,
    gate: Option<oneshot::Receiver<()>>,
    took: Option<oneshot::Sender<()>>,
}

#[derive(Default)]
struct Script {
    reply: Option<String>,
    queued: VecDeque<Queued>,
    asked: Vec<String>,
    runtimes: Vec<String>,
    spent: Option<Spent>,
}

/// Stands in for the model in tests (`TitleScript`, the old `title.TEST`): what it is asked, and what it replies.
#[derive(Default)]
pub struct ScriptedTitleModel {
    state: Mutex<Script>,
}

impl ScriptedTitleModel {
    pub fn new() -> ScriptedTitleModel {
        ScriptedTitleModel::default()
    }

    fn state(&self) -> std::sync::MutexGuard<'_, Script> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The reply once the queued ones are used up; None makes calls fail ("no title in tests").
    pub fn set_reply(&self, reply: Option<&str>) {
        self.state().reply = reply.map(str::to_owned);
    }

    /// A reply for a coming call, given once `gate` (if any) opens; `took` (if any) is told as a call takes it.
    pub fn push(
        &self,
        reply: &str,
        gate: Option<oneshot::Receiver<()>>,
        took: Option<oneshot::Sender<()>>,
    ) {
        self.state().queued.push_back(Queued {
            reply: reply.into(),
            gate,
            took,
        });
    }

    /// What each call says it used.
    pub fn set_spent(&self, spent: Option<Spent>) {
        self.state().spent = spent;
    }

    /// What each call was asked (its input).
    pub fn asked(&self) -> Vec<String> {
        self.state().asked.clone()
    }

    /// The agent each call would have gone to.
    pub fn runtimes(&self) -> Vec<String> {
        self.state().runtimes.clone()
    }
}

impl TitleModel for ScriptedTitleModel {
    fn ask<'a>(
        &'a self,
        config: Option<&'a AgentConfigRow>,
        _system: &'a str,
        input: &'a str,
    ) -> BoxFuture<'a, TitleAnswer> {
        Box::pin(async move {
            let (queued, reply, spent) = {
                let mut s = self.state();
                s.asked.push(input.to_owned());
                s.runtimes.push(
                    config
                        .map(|c| c.agent.as_str())
                        .unwrap_or("claude")
                        .to_owned(),
                );
                (s.queued.pop_front(), s.reply.clone(), s.spent.clone())
            };
            if let Some(q) = queued {
                if let Some(took) = q.took {
                    let _ = took.send(());
                }
                if let Some(gate) = q.gate {
                    let _ = gate.await;
                }
                return TitleAnswer {
                    reply: Ok(q.reply),
                    spent,
                };
            }
            TitleAnswer {
                reply: reply.ok_or_else(|| "no title in tests".to_owned()),
                spent,
            }
        })
    }
}
