//! What a Claude run's lines set off beyond its thread and its row ([`ClaudeHooks`] for the runs area, the rest of
//! runs/claude/output.ts `follow`): a steer taken in, a turn's checkpoint, the agent's control requests and their
//! cancellations ([`AgentRequests`]), the turn hooks (a tool call done, a turn's end), and the end of a turn closing the
//! input ([`RunInput::turn_ended`]), after everything else the line set off.

use std::sync::Arc;

use huntaway_agents::claude::lines::{ClaudeLine, UserBlock, UserContent};
use huntaway_agents::claude::translate::LineEffect;
use huntaway_git::checkpoints::{Checkpoints, TurnRun};
use huntaway_platform::db::Tx;
use huntaway_store::rows::checkpoint::TurnStatus;

use huntaway_agents::codex::requests::CodexRequest;
use huntaway_agents::codex::translate::CodexEffect;

use crate::claude::ClaudeHooks;
use crate::codex::CodexHooks;
use crate::hooks::TurnHooks;
use crate::input::RunInput;
use crate::output::BoxFuture;
use crate::requests::AgentRequests;
use crate::{Run, RunKind};

pub struct RunHooks {
    pub input: Arc<RunInput>,
    pub requests: Arc<AgentRequests>,
    pub turn_hooks: Arc<TurnHooks>,
    pub checkpoints: Option<Arc<Checkpoints>>,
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
        _effects: &'a [LineEffect],
        turn_ended: bool,
    ) -> BoxFuture<'a, ()> {
        Box::pin(async move {
            // 6.2: a tool call may have changed the task's documents, and a turn's end closes their versions.
            if let ClaudeLine::User(u) = line
                && let UserContent::Blocks(blocks) = &u.message.content
                && blocks.iter().any(|b| matches!(b, UserBlock::ToolResult(_)))
            {
                self.turn_hooks.tool_done(&run.task_id).await;
            }
            if matches!(line, ClaudeLine::Result(_)) && turn_ended {
                self.turn_hooks
                    .turn_ended(&run.task_id, Some(run.kind == RunKind::Compact))
                    .await;
            }
            match line {
                ClaudeLine::ControlRequest(r) => self.requests.handle(run, r),
                ClaudeLine::ControlCancel(c) => self.requests.cancel(run, &c.request_id).await,
                _ => {}
            }
            if turn_ended {
                self.input.turn_ended(run);
            }
        })
    }
}

/// What a Codex run's lines set off (runs/codex/output.ts `follow`): the same steers and checkpoints as a Claude run's,
/// its requests handed to `AgentRequests` (`handleCodex`, and a resolution's `cancel`), the turn hooks, and the end of a
/// turn closing the input.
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
                    // 6.2: a tool call may have changed the task's documents, and a turn's end closes their versions.
                    CodexEffect::ToolDone => self.turn_hooks.tool_done(&run.task_id).await,
                    CodexEffect::TurnEnded { .. } => {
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
