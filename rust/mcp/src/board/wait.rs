//! The waiting tools (mcp/tools/wait.ts; docs/plan/inventory/03-mcp.md 2.5, 2.8): `wait`, which blocks until
//! something happens ([`super::waits::Wait`]), and `background_wait`, which says the agent waits on a background shell
//! of its own.

use std::sync::Arc;

use huntaway_protocol::contracts::{Task, WaitTask};
use huntaway_store::datadir::run::RunFolder;
use serde_json::{Map, Value, json};

use super::common::{bool_arg, quoted, str_arg, strings_arg, told};
use super::links::CommandAnswer;
use super::waits::{
    COMMAND_STOPPED, Ended, WaitRequest, ended_name, last_seen_of, note, watched_of,
};
use super::{Board, object, tool};
use crate::servers::RegisteredTool;
use crate::tool::{Caller, ToolError};

pub const BACKGROUND_WAITING: &str = "The board shows this task as working while it runs. You're told when it ends; call background_wait with waiting=false if you stop waiting on it.";
pub const BACKGROUND_NOT_WAITING: &str = "The board no longer counts it as work you wait on: once your turn ends, the task shows as idle while it runs.";

impl Board {
    /// Whether the agent's own reviewer has reviewed its wait calls: Claude's classifier in auto mode, or Codex's
    /// reviewer on the board's MCP server (`codex.json`'s `review_waits`).
    fn reviews_own_waits(&self, run: &str) -> bool {
        let folder: RunFolder = self.dirs.folder(run);
        if folder.is_codex() {
            return std::fs::read_to_string(folder.file("codex.json"))
                .ok()
                .and_then(|t| huntaway_protocol::json_text::from_str::<Value>(&t).ok())
                .and_then(|v| v.get("review_waits").and_then(Value::as_bool))
                .unwrap_or(false);
        }
        // HE-69: an ACP agent has no reviewer of its own: its waits are the board's to ask about.
        if folder.is_acp() {
            return false;
        }
        folder
            .spec()
            .is_some_and(|s| huntaway_agents::claude::access::approves_own_waits(&s.args))
    }

    /// The tasks to watch, as they are now, and from how the agent last saw them (HA-389).
    fn watched_tasks(
        &self,
        caller: &Caller,
        refs: &[String],
        last_seen: &Map<String, Value>,
    ) -> Result<Vec<WaitTask>, ToolError> {
        let mut found: Vec<Task> = vec![];
        for r in refs {
            let t = self.reach.task(caller, r, None).map_err(|e| {
                if e.not_found {
                    ToolError::other(format!(
                        "task {r} not found on this host (wait can only watch tasks on the host it runs on)"
                    ))
                } else {
                    e
                }
            })?;
            found.push(t);
        }
        let mut watched: Vec<WaitTask> = found.iter().map(watched_of).collect();
        for (r, seen) in last_seen {
            let id = self.reach.task(caller, r, None).ok().map(|t| t.id);
            let Some(at) = watched.iter().position(|x| Some(&x.id) == id.as_ref()) else {
                return Err(ToolError::other(format!(
                    "last_seen has {r}, which isn't in tasks"
                )));
            };
            let (status, review) = last_seen_of(seen);
            if let Some(s) = status {
                watched[at].status = s;
            }
            if let Some(review) = review
                && review != found[at].review.as_ref().map(|r| r.state)
            {
                watched[at].review_at = Some(None);
            }
        }
        Ok(watched)
    }

    async fn wait_tool(
        &self,
        args: Map<String, Value>,
        caller: Caller,
    ) -> Result<Value, ToolError> {
        let (run, own) = self.own_thread(&caller, "wait")?;
        let task = self
            .db
            .read(|c| huntaway_board::tasks::repo::get(c, &own.id))
            .map_err(told)?
            .unwrap_or(own);
        let resumed = super::waits::resuming(&task, &caller.call_id).is_some();
        let tasks = if resumed {
            vec![]
        } else {
            self.watched_tasks(
                &caller,
                &strings_arg(&args, "tasks").unwrap_or_default(),
                args.get("last_seen")
                    .and_then(Value::as_object)
                    .unwrap_or(&Map::new()),
            )?
        };
        let reason = str_arg(&args, "reason").unwrap_or("").to_owned();
        let command = str_arg(&args, "command")
            .map(|c| huntaway_prompts::js::trim(c).to_owned())
            .filter(|c| !c.is_empty());
        // The command runs as the agent's own Bash calls would, so it's approved like them.
        if let Some(c) = &command
            && !resumed
            && (!self.reviews_own_waits(&run.id) || self.links.bash_ruled(&caller))
        {
            let cwd = self.waits.work_dir(&task);
            let description = if reason.is_empty() {
                "Run while waiting".to_owned()
            } else {
                format!("Run while waiting: {reason}")
            };
            let input = json!({ "command": c, "cwd": cwd, "description": description });
            if let CommandAnswer::Denied(message) = self.links.ask_command(&caller, &input).await {
                return Err(ToolError::other(format!(
                    "The command wasn't approved, so the wait didn't start: {}",
                    message.as_deref().unwrap_or("denied")
                )));
            }
        }
        let given = args.get("pull_request");
        let given_text = match given {
            Some(Value::String(s)) => huntaway_prompts::js::trim(s).to_owned(),
            Some(Value::Number(n)) => crate::js::number(n),
            _ => String::new(),
        };
        let pull_request = if resumed || given_text.is_empty() {
            None
        } else {
            Some(
                self.links
                    .pull_request(
                        &task,
                        &caller.call_id,
                        given.unwrap_or(&Value::Null),
                        args.get("pull_request_events"),
                    )
                    .await?,
            )
        };
        let started = self.waits.now_ms();
        let out = self
            .waits
            .wait(
                &caller,
                WaitRequest {
                    reason: Some(reason),
                    seconds: args.get("seconds").and_then(Value::as_f64),
                    tasks,
                    command,
                    pull_request,
                },
            )
            .await?;
        let mut watched = vec![];
        for x in &out.wait.tasks {
            let now = self
                .db
                .read(|c| huntaway_board::tasks::repo::get(c, &x.id))
                .map_err(told)?;
            watched.push(match now {
                None => json!({ "id": x.id, "key": x.key, "deleted": true }),
                Some(t) => {
                    // Only its review's state: its summary and issues run to thousands of characters (HA-390).
                    let mut v = self.summary(&t)?;
                    if let Some(r) = &t.review {
                        v.insert("review".into(), json!({ "state": r.state }));
                    }
                    object(v)
                }
            });
        }
        let ended = &out.ended;
        let mut result = Map::new();
        result.insert("ended".into(), json!(ended_name(ended)));
        result.insert(
            "waited_seconds".into(),
            json!((self.waits.now_ms() - started).div_euclid(1000)),
        );
        let mut said = note(ended, &out.wait.tasks);
        result.insert("note".into(), json!(said));
        result.insert("tasks".into(), Value::Array(watched));
        if let Ended::Command { code, output } = ended {
            result.insert(
                "command".into(),
                json!({ "exit_code": code, "output": output }),
            );
        } else if let Some(output) = &out.output {
            result.insert(
                "command".into(),
                json!({ "stopped": true, "output": output }),
            );
            said = format!("{said} {COMMAND_STOPPED}");
            result.insert("note".into(), json!(said));
        }
        if let Ended::Subagent(agent) = ended {
            result.insert("subagent".into(), agent.clone());
        }
        // Its news, whatever ended the wait, or else how it was when last read.
        if let Some(pr) = &out.wait.pull_request {
            match &pr.news {
                Some(news) => {
                    if !matches!(ended, Ended::PullRequest(_)) {
                        result.insert(
                            "note".into(),
                            json!(format!("{said} {}", super::waits::pr_note(news))),
                        );
                    }
                    result.insert("pull_request".into(), news.clone());
                }
                None => {
                    let last = self.links.pr_last(&task.id, &pr.repo, pr.number);
                    result.insert(
                        "pull_request".into(),
                        if last.is_null() {
                            json!({ "url": pr.url, "number": pr.number })
                        } else {
                            last
                        },
                    );
                }
            }
        }
        Ok(object(result))
    }

    fn background_wait(
        &self,
        args: Map<String, Value>,
        caller: Caller,
    ) -> Result<Value, ToolError> {
        let (run, own) = self.own_thread(&caller, "background_wait")?;
        let id = huntaway_prompts::js::trim(str_arg(&args, "task_id").unwrap_or("")).to_owned();
        let waiting = bool_arg(&args, "waiting") != Some(false);
        let task = self
            .db
            .read(|c| huntaway_board::tasks::repo::get(c, &own.id))
            .map_err(told)?
            .unwrap_or(own);
        let list = match &task.background_work {
            Some(w) if w.run_id == run.id => w.tasks.clone(),
            _ => vec![],
        };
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
            return Err(ToolError::other(format!(
                "You have no background task {} going. Pass the ID the Bash tool gave back when it started the command in the background{}",
                quoted(&id),
                if going.is_empty() {
                    "; you have none going.".to_owned()
                } else {
                    format!("; yours are {}.", going.join(", "))
                }
            )));
        }
        let folder = self.dirs.folder(&run.id);
        let mut waited: Vec<String> = folder
            .background_waited()
            .into_iter()
            .filter(|w| *w != id && list.iter().any(|t| t.id.as_deref() == Some(w.as_str())))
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
        self.links.background_sync(&run.id);
        Ok(
            json!({ "ok": true, "note": if waiting { BACKGROUND_WAITING } else { BACKGROUND_NOT_WAITING } }),
        )
    }
}

/// The waiting tools' handlers, in the order runs are shown them.
pub fn tools(board: &Arc<Board>) -> Vec<RegisteredTool> {
    vec![
        tool(board, "wait", false, |b, args, caller| async move {
            b.wait_tool(args, caller).await
        }),
        tool(
            board,
            "background_wait",
            false,
            |b, args, caller| async move { b.background_wait(args, caller) },
        ),
    ]
}
