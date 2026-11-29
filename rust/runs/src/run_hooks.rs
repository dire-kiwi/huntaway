//! What a Claude run's lines set off beyond its thread and its row ([`ClaudeHooks`] for the runs area, the rest of
//! runs/claude/output.ts `follow`): a steer taken in, a turn's checkpoint, the config's usage (a rate limit, a turn
//! refused for the usage limit), the context meter (each reply's context, the breakdown asked for at a turn's end), the
//! run's background work (the calls that start shells, Claude Code's list, the banner's Stop answered), the agent's
//! control requests and their cancellations ([`AgentRequests`]), the turn hooks (a tool call done, a turn's end), and
//! the end of a turn closing the input ([`RunInput::turn_ended`]), after everything else the line set off.

use std::sync::Arc;

use huntaway_agents::claude::lines::{ClaudeLine, UserBlock, UserContent};
use huntaway_agents::claude::translate::LineEffect;
use huntaway_agents::context_meter::ContextMeter;
use huntaway_agents::json::flat;
use huntaway_board::tasks::columns::TaskColumns;
use huntaway_board::usage::Usages;
use huntaway_git::checkpoints::{Checkpoints, TurnRun};
use huntaway_platform::db::{Db, Tx};
use huntaway_store::rows::checkpoint::TurnStatus;
use serde_json::Value;

use huntaway_agents::claude::lines::CompactMetadata;
use huntaway_agents::codex::requests::CodexRequest;
use huntaway_agents::codex::translate::CodexEffect;

use crate::claude::{ClaudeHooks, LineDone};
use crate::codex::CodexHooks;
use crate::dir::RunDir;
use crate::hooks::{Background, TurnHooks};
use crate::input::RunInput;
use crate::output::BoxFuture;
use crate::requests::AgentRequests;
use crate::{Run, RunKind};

pub struct RunHooks {
    pub input: Arc<RunInput>,
    pub requests: Arc<AgentRequests>,
    pub turn_hooks: Arc<TurnHooks>,
    pub checkpoints: Option<Arc<Checkpoints>>,
    /// What the lines say of the runs' configs' usage (`Usage`): none in tests that leave it out.
    pub usage: Option<Arc<Usages>>,
    /// How full each thread's context is: none in tests that leave it out.
    pub meter: Option<Arc<ContextMeter>>,
    pub background: Arc<dyn Background>,
    pub db: Arc<Db>,
    pub dir: Arc<RunDir>,
}

impl RunHooks {
    /// The config the run's task runs on, if it has one.
    fn config_of(&self, run: &Run) -> Option<String> {
        self.db
            .read(|c| huntaway_board::tasks::repo::get(c, &run.task_id))
            .ok()
            .flatten()
            .and_then(|t| t.claude_config_id)
    }

    /// The run's config is out of usage: the task notes when it resets (the old `usage::ran_out`).
    fn ran_out(&self, usage: &Usages, run: &Run) {
        let Some(config) = self.config_of(run) else {
            return;
        };
        let Some(until) = usage.out_until(&config) else {
            return;
        };
        let r = self
            .db
            .tx(|tx: &mut Tx<'_>| -> Result<(), huntaway_board::Fail> {
                if huntaway_board::tasks::repo::get(tx, &run.task_id)?.is_none() {
                    return Ok(());
                }
                huntaway_board::tasks::repo::write(
                    tx,
                    &run.task_id,
                    &TaskColumns {
                        limit_reset_at: Some(Some(until.clone())),
                        ..TaskColumns::default()
                    },
                    &huntaway_board::now(),
                )?;
                crate::input::publish_in(tx, &run.task_id)?;
                Ok(())
            });
        if let Err(e) = r {
            tracing::error!(
                module = "runs",
                "run={} noting its usage limit's reset: {e:?}",
                run.id
            );
        }
    }

    fn meter_failed(run: &Run, what: &str, e: impl std::fmt::Debug) {
        tracing::warn!(
            module = "runs",
            "run={} the context meter {what}: {e:?}",
            run.id
        );
    }
}

impl ClaudeHooks for RunHooks {
    fn steered(&self, tx: &mut Tx<'_>, run: &Run, id: &str) -> Result<bool, String> {
        self.input.steered(tx, run, id)
    }

    fn turn_recorded(&self, run: Run, status: TurnStatus) {
        if let Some(c) = &self.checkpoints {
            c.after_turn(
                &TurnRun {
                    id: run.id.clone(),
                    task_id: run.task_id.clone(),
                    kind: run.kind.as_str().to_owned(),
                    write_no: run.write_no,
                    agent_at: run.agent_at.clone(),
                },
                status,
            );
        }
    }

    fn after_line<'a>(
        &'a self,
        run: &'a Run,
        line: &'a ClaudeLine,
        done: &'a LineDone<'a>,
    ) -> BoxFuture<'a, ()> {
        Box::pin(async move {
            if done.recorded {
                self.follow(run, line, done);
                // 6.2: a tool call may have changed the task's documents, and a turn's end closes their versions.
                if let ClaudeLine::User(u) = line
                    && let UserContent::Blocks(blocks) = &u.message.content
                    && blocks.iter().any(|b| matches!(b, UserBlock::ToolResult(_)))
                {
                    self.turn_hooks.tool_done(&run.task_id).await;
                }
                if matches!(line, ClaudeLine::Result(_)) && done.turn_ended {
                    self.turn_hooks
                        .turn_ended(&run.task_id, Some(run.kind == RunKind::Compact))
                        .await;
                }
                match line {
                    ClaudeLine::ControlRequest(r) => self.requests.handle(run, r),
                    ClaudeLine::ControlCancel(c) => self.requests.cancel(run, &c.request_id).await,
                    _ => {}
                }
            }
            if done.turn_ended {
                self.input.turn_ended(run);
            }
        })
    }
}

impl RunHooks {
    /// `follow`'s usage, background work and context meter, in the TypeScript's order.
    fn follow(&self, run: &Run, line: &ClaudeLine, done: &LineDone<'_>) {
        for effect in done.effects {
            match effect {
                // How much of a usage window is left: the config's usage (a `rate_limit_event`, or a turn refused).
                LineEffect::RateLimit { info } => {
                    if let (Some(usage), Some(config)) = (&self.usage, self.config_of(run)) {
                        let given = match line {
                            ClaudeLine::RateLimit(l) => {
                                serde_json::to_value(l).unwrap_or(Value::Null)
                            }
                            _ => info.clone(),
                        };
                        usage.on_rate_limit(&config, &given);
                    }
                }
                LineEffect::Compacted { metadata } => {
                    if let Some(m) = &self.meter
                        && let Err(e) = m.on_compacted(run, metadata.as_ref())
                    {
                        Self::meter_failed(run, "noting a compaction", e);
                    }
                }
                // A background task's outcome given to the agent: no turn of its own after this one.
                LineEffect::Echoed {
                    task_notification: Some(id),
                    ..
                } => self.input.took_in(run, id),
                _ => {}
            }
        }
        // Its background work: the calls that start shells, their start, the list Claude Code keeps, and the task's
        // banner as its turns start and end.
        match line {
            ClaudeLine::Assistant(a) => self.background.on_assistant(run, a),
            ClaudeLine::Task(t) if t.subtype == "task_started" => self.background.started(run, t),
            ClaudeLine::BackgroundTasks(b) => {
                let tasks = flat(&b.tasks).cloned().unwrap_or_default();
                self.input.background_changed(run, &tasks);
            }
            _ => {}
        }
        if done.turn_started
            || done
                .effects
                .iter()
                .any(|e| matches!(e, LineEffect::TurnEnded { .. } | LineEffect::Echoed { .. }))
        {
            self.background.sync(&run.id);
        }
        if let ClaudeLine::ControlResponse(r) = line {
            self.input.on_stop_response(
                run,
                r.response.request_id.as_deref(),
                r.response.subtype == "success",
            );
        }
        // The context meter: each request's context, and the breakdown asked for at a turn's end (before the input
        // closes).
        if let Some(meter) = &self.meter {
            match line {
                ClaudeLine::Assistant(a) => {
                    if let Err(e) = meter.on_assistant(run, a) {
                        Self::meter_failed(run, "reading a reply's usage", e);
                    }
                }
                ClaudeLine::ControlResponse(r) => {
                    if let Err(e) = meter.on_control_response(&run.task_id, r) {
                        Self::meter_failed(run, "reading the context's breakdown", e);
                    }
                }
                _ => {}
            }
        }
        if let ClaudeLine::Result(r) = line
            && done.turn_ended
        {
            if let Some(meter) = &self.meter {
                if let Err(e) = meter.on_result(&run.task_id, r) {
                    Self::meter_failed(run, "reading the turn's window", e);
                }
                if let Err(e) = self.dir.folder(&run.id).append_input(&meter.request_line()) {
                    tracing::warn!(
                        module = "runs",
                        "run={} asking for its context: {e}",
                        run.id
                    );
                }
                if let Err(e) = meter.record_turn(run, Some(done.cost)) {
                    Self::meter_failed(run, "recording the turn", e);
                }
            }
            // Refused for the usage limit: the config is out until it resets, which the run's end reads.
            if r.api_error.as_ref().and_then(Value::as_str) == Some("usage_limit_reached")
                && let Some(usage) = &self.usage
            {
                self.ran_out(usage, run);
            }
        }
    }
}

/// What a Codex run's lines set off (runs/codex/output.ts `follow`; R6.1): the same steers and turn records as a Claude
/// run's, its requests handed to `AgentRequests` (`handleCodex`, and a resolution's `cancel`), the context meter (the
/// thread's token usage, a compaction, a turn's end), the turn hooks, and the end of a turn closing the input. The
/// config's usage (rate limits, a turn refused for the limit) is `CodexOutput`'s own.
impl CodexHooks for RunHooks {
    fn steered(&self, tx: &mut Tx<'_>, run: &Run, id: &str) -> Result<bool, String> {
        self.input.steered(tx, run, id)
    }

    fn turn_recorded(&self, run: Run, status: TurnStatus) {
        ClaudeHooks::turn_recorded(self, run, status);
    }

    fn request(&self, run: &Run, request: &CodexRequest) {
        self.requests.handle_codex(run, request);
    }

    fn cancel<'a>(&'a self, run: &'a Run, request_id: &'a str) -> BoxFuture<'a, ()> {
        Box::pin(async move { self.requests.cancel(run, request_id).await })
    }

    fn after_line<'a>(
        &'a self,
        run: &'a Run,
        effects: &'a [CodexEffect],
        turn_ended: bool,
    ) -> BoxFuture<'a, ()> {
        Box::pin(async move {
            for effect in effects {
                match effect {
                    CodexEffect::TokenUsage { params } => {
                        if let Some(m) = &self.meter
                            && let Err(e) = m.on_codex_usage(run, params)
                        {
                            Self::meter_failed(run, "reading the thread's token usage", e);
                        }
                    }
                    CodexEffect::Compacted { manual } => {
                        if let Some(m) = &self.meter {
                            let meta = CompactMetadata {
                                trigger: Some(Some(if *manual { "manual" } else { "auto" }.into())),
                                ..CompactMetadata::default()
                            };
                            if let Err(e) = m.on_compacted(run, Some(&meta)) {
                                Self::meter_failed(run, "noting a compaction", e);
                            }
                        }
                    }
                    // 6.2: a tool call may have changed the task's documents, and a turn's end closes their versions.
                    CodexEffect::ToolDone => self.turn_hooks.tool_done(&run.task_id).await,
                    CodexEffect::TurnEnded { .. } => {
                        if let Some(m) = &self.meter
                            && let Err(e) = m.record_turn(run, None)
                        {
                            Self::meter_failed(run, "recording the turn", e);
                        }
                        self.turn_hooks
                            .turn_ended(&run.task_id, Some(run.kind == RunKind::Compact))
                            .await;
                    }
                    _ => {}
                }
            }
            if turn_ended {
                self.input.turn_ended(run);
            }
        })
    }
}
