//! The board tools' links to the server's other areas (HE-141, R4.3/R4.4; `huntaway_mcp::board::links`): the runs
//! (`Runs.send`, `isRunning`, a task's deletion stopping its runs, `RunInput.queuedForTurnEnd`, `TaskTmp`), the
//! permission prompts and questions (`Permissions.approve`/`asked`/`ask`, `Questions.card`/`ask`), the approval rules
//! (a wait's command is a Bash call), GitHub (`PrWatch`, `Gh.shellEnv`) and the workflows' latest runs (R7.4,
//! `WorkflowEngine.latestRuns` for `get_task`).
//!
//! Still missing, each for its area: `Reviews.submit` (R5.4; `submit_review` says it isn't available), `BackgroundWork.sync` (the background work isn't ported: `background_wait` records the run's
//! file, and the task's card follows on the run's next line).

use std::sync::Arc;

use futures_util::future::BoxFuture;
use huntaway_board::{Areas, Fail};
use huntaway_mcp::Run;
use huntaway_mcp::board::common::told;
use huntaway_mcp::board::links::{ApprovalKind, CommandAnswer, Links, NoLinks, SendFail};
use huntaway_mcp::tool::{Caller, ToolError};
use huntaway_platform::changes::Actor;
use huntaway_protocol::contracts::{AgentWait, PermissionMode, Task, TaskKind, TaskType};
use huntaway_protocol::errors::RpcError;
use huntaway_runs::permissions::prompts::PromptKind;
use huntaway_runs::permissions::questions::{QuestionArgs, card};
use huntaway_runs::permissions::rules::Ruled;
use huntaway_runs::permissions::{Asker, Decision, ToolUse};
use huntaway_runs::queue::Outgoing;
use huntaway_runs::service::RunsError;
use huntaway_shared::approval_rules::Decision as RuleDecision;
use huntaway_store::rows::task::{self as task_rows, MessageSource, TaskRow};
use serde_json::{Value, json};

use crate::rpc::Server;

pub struct ServerLinks {
    server: Arc<Server>,
}

impl ServerLinks {
    pub fn new(server: Arc<Server>) -> ServerLinks {
        ServerLinks { server }
    }

    fn row(&self, id: &str) -> Option<TaskRow> {
        self.server
            .db
            .read(|c| task_rows::get(c, id))
            .ok()
            .flatten()
    }
}

fn defect(e: impl std::fmt::Debug) -> ToolError {
    ToolError::defect(format!("Error: {e:?}"))
}

/// `request_user_input`'s arguments as the questions' card reads them.
fn question_args(args: &Value) -> QuestionArgs {
    QuestionArgs {
        question: args["question"].as_str().unwrap_or("").to_owned(),
        options: args["options"]
            .as_array()
            .map(|o| {
                o.iter()
                    .map(|o| {
                        (
                            o["label"].as_str().unwrap_or("").to_owned(),
                            o.get("description")
                                .and_then(Value::as_str)
                                .map(str::to_owned),
                        )
                    })
                    .collect()
            })
            .unwrap_or_default(),
        multi_select: args.get("multi_select").and_then(Value::as_bool),
        allow_other: args.get("allow_other").and_then(Value::as_bool),
    }
}

impl Links for ServerLinks {
    fn send<'a>(
        &'a self,
        areas: &'a Areas,
        task: &'a str,
        text: &'a str,
        hops: i64,
    ) -> BoxFuture<'a, Result<Task, SendFail>> {
        Box::pin(async move {
            let Some(runs) = self.server.runs() else {
                return NoLinks.send(areas, task, text, hops).await;
            };
            let mut message = Outgoing::new(text, MessageSource::Agent);
            message.hops = hops;
            runs.runs.send(task, message).await.map_err(|e| match e {
                RunsError::Refused(r) => SendFail::Refused {
                    reason: r.reason.as_str().to_owned(),
                    detail: r.detail,
                },
                RunsError::Board(f) => SendFail::Failed(told(f)),
            })
        })
    }

    fn is_running(&self, task: &str) -> bool {
        self.server.runs().is_some_and(|r| r.runs.is_running(task))
    }

    /// As `tasks.delete` deletes it: its runs (and its review threads') stopped first; one with a worktree refused,
    /// which this host doesn't remove yet.
    fn delete_task<'a>(
        &'a self,
        areas: &'a Areas,
        task: &'a str,
        delete_branch: bool,
        by: &'a Actor,
    ) -> BoxFuture<'a, Result<(), Fail>> {
        Box::pin(async move {
            let t = areas.tasks_get_by_id(task)?;
            if t.worktree_path.is_some() {
                return Err(Fail::Error(RpcError::Unavailable {
                    what: "tasks.delete on the Rust host".into(),
                    reason: "removing a task's worktree comes with git worktrees (R5)".into(),
                }));
            }
            if let Some(runs) = self.server.runs()
                && !(t.kind == TaskKind::Task && t.task_type == Some(TaskType::Assistant))
            {
                let _ = runs.runs.abort(task).await;
                let reviews = self
                    .server
                    .db
                    .read(|c| huntaway_board::tasks::repo::review_threads(c, task))
                    .unwrap_or_default();
                for r in reviews {
                    let _ = runs.runs.abort(&r.id).await;
                }
            }
            areas.tasks_delete(task, delete_branch, by).await
        })
    }

    fn approve<'a>(
        &'a self,
        run: &'a Run,
        call_id: &'a str,
        kind: ApprovalKind,
        tool: &'a str,
        input: &'a Value,
    ) -> BoxFuture<'a, Result<Result<Value, String>, ToolError>> {
        Box::pin(async move {
            let kind = match kind {
                ApprovalKind::Project => PromptKind::Project,
                ApprovalKind::DeleteTask => PromptKind::DeleteTask,
            };
            self.server
                .permissions
                .approve(&Asker::new(run.clone(), call_id), kind, tool, input)
                .await
                .map_err(defect)
        })
    }

    fn asked(&self, call_id: &str) -> Result<Option<Value>, ToolError> {
        self.server.permissions.asked(call_id).map_err(defect)
    }

    /// The card is checked here; what is kept is the arguments, which `ask_question` makes the card of again.
    fn question_card(&self, args: &Value) -> Result<Value, String> {
        let c = card(&question_args(args))?;
        let labels: Vec<&str> = c.options.iter().map(|o| o.label.as_str()).collect();
        Ok(json!({ "question": c.question, "options": labels, "args": args }))
    }

    fn ask_question<'a>(
        &'a self,
        task: &'a str,
        call_id: &'a str,
        card_of: &'a Value,
    ) -> BoxFuture<'a, Result<(), ToolError>> {
        Box::pin(async move {
            let c = card(&question_args(&card_of["args"])).map_err(ToolError::other)?;
            self.server
                .questions
                .ask(task, call_id, &c)
                .map_err(|e| match e {
                    Fail::Error(RpcError::NotFound { .. }) => ToolError::other("unknown task"),
                    other => defect(other),
                })
        })
    }

    fn bash_ruled(&self, caller: &Caller) -> bool {
        let Some(task) = &caller.task else {
            return false;
        };
        let mode: PermissionMode =
            serde_json::from_value(json!(caller.mode)).unwrap_or(PermissionMode::Default);
        matches!(
            self.server
                .approval_rules
                .decide(Ruled::from(task), "Bash", mode),
            Ok(Some(rule)) if rule.decision != RuleDecision::Allow
        )
    }

    fn ask_command<'a>(
        &'a self,
        caller: &'a Caller,
        input: &'a Value,
    ) -> BoxFuture<'a, CommandAnswer> {
        Box::pin(async move {
            let Some(run) = caller.run.clone() else {
                return CommandAnswer::Denied(Some("this board can't ask the user yet".into()));
            };
            let asker = Asker::new(run, caller.call_id.clone());
            match self
                .server
                .permissions
                .ask(&asker, &ToolUse::new("Bash", input.clone()))
                .await
            {
                Ok(Decision::Allow { .. }) => CommandAnswer::Allowed,
                Ok(Decision::Deny { message }) => CommandAnswer::Denied(Some(message)),
                Err(e) => CommandAnswer::Denied(Some(format!("{e:?}"))),
            }
        })
    }

    fn submit_review<'a>(
        &'a self,
        task: &'a Task,
        run: &'a Run,
        args: &'a Value,
    ) -> BoxFuture<'a, Result<Value, ToolError>> {
        NoLinks.submit_review(task, run, args)
    }

    fn pull_request<'a>(
        &'a self,
        task: &'a Task,
        call_id: &'a str,
        given: &'a Value,
        events: Option<&'a Value>,
    ) -> BoxFuture<'a, Result<Value, ToolError>> {
        Box::pin(async move {
            let row = self
                .row(&task.id)
                .ok_or_else(|| ToolError::other("unknown task"))?;
            let prs = &self.server.git().github.prs;
            let asked: Option<Vec<String>> = events.and_then(Value::as_array).map(|a| {
                a.iter()
                    .filter_map(|e| e.as_str().map(str::to_owned))
                    .collect()
            });
            let request = prs
                .request(&row, given, asked.as_deref())
                .await
                .map_err(|e| ToolError::other(e.reason))?;
            // Read before the wait starts, so a pull request that can't be read doesn't start it.
            let reader = prs.reader_of(&row, request.target.clone());
            let news = prs
                .poll(&task.id, call_id, &request.events, &reader)
                .await
                .map_err(|e| {
                    // A host from the task's remote may be an SSH alias that couldn't be looked up.
                    let hint = if request.target.host == "github.com" {
                        String::new()
                    } else {
                        format!(
                            " (if {} isn't a GitHub host, give the pull request's URL)",
                            request.target.host
                        )
                    };
                    ToolError::other(format!(
                        "The wait didn't start: {} couldn't be read: {}{hint}",
                        request.target.label(),
                        e.reason
                    ))
                })?;
            Ok(huntaway_git::github::pr_watch::stored_pr(&request, news))
        })
    }

    fn watch_pull_request<'a>(
        &'a self,
        task: &'a Task,
        wait: &'a AgentWait,
        read_now: bool,
    ) -> BoxFuture<'a, ()> {
        Box::pin(async move {
            // The stored wait as the GitHub area reads it (the store's row of the same JSON).
            if let Some(row) = self.row(&task.id)
                && let Ok(stored) =
                    serde_json::from_value(serde_json::to_value(wait).unwrap_or_default())
            {
                self.server
                    .git()
                    .github
                    .prs
                    .watch(&row, &stored, read_now)
                    .await;
            }
            std::future::pending::<()>().await
        })
    }

    fn pr_delivered(&self, task: &str, call: &str, repo: &str, number: i64) {
        self.server
            .git()
            .github
            .prs
            .delivered(task, call, repo, number);
    }

    fn pr_last(&self, task: &str, repo: &str, number: i64) -> Value {
        self.server.git().github.prs.last(task, repo, number)
    }

    // 6.6: what its workflows' latest runs did: each agent step's state and output (taskJson.ts).
    fn workflow_runs(&self, task: &str) -> Vec<Value> {
        let Some(flow) = self.server.flow() else {
            return vec![];
        };
        let runs = flow.engine.latest_runs(task).unwrap_or_default();
        runs.iter()
            .map(|r| {
                let steps: Vec<Value> = r
                    .graph
                    .nodes
                    .iter()
                    .filter_map(|n| match n {
                        huntaway_protocol::contracts::WorkflowNode::Agent(a) => {
                            let nr = r.nodes.get(&a.id);
                            Some(serde_json::json!({
                                "name": a.name,
                                "state": nr.map_or(serde_json::json!("pending"), |x| serde_json::json!(x.state)),
                                "port": nr.and_then(|x| x.port.clone()),
                                "text": nr.and_then(|x| x.text.clone()),
                                "issues": nr.and_then(|x| x.issues.clone()).unwrap_or_default(),
                            }))
                        }
                        _ => None,
                    })
                    .collect();
                serde_json::json!({
                    "workflow": r.workflow_name,
                    "state": r.state,
                    "started_at": r.created_at,
                    "steps": steps,
                })
            })
            .collect()
    }

    fn background_sync(&self, _run: &str) {}

    fn queued_for_turn_end(&self, run: &Run, queued: &[String]) -> usize {
        self.server
            .runs()
            .map_or(0, |r| r.input.queued_for_turn_end(run, queued))
    }

    fn task_tmp(&self, task: &Task) -> Option<String> {
        self.server.runs().and_then(|r| r.facts.task_tmp(task))
    }

    fn gh_env<'a>(
        &'a self,
        task: &'a Task,
    ) -> BoxFuture<'a, Result<Vec<(String, String)>, ToolError>> {
        Box::pin(async move {
            let Some(row) = self.row(&task.id) else {
                return Ok(vec![]);
            };
            let account = self.server.git().base.account(&row);
            self.server
                .git()
                .github
                .gh
                .shell_env(account.as_deref())
                .await
                .map_err(|e| ToolError::other(e.message))
        })
    }
}
