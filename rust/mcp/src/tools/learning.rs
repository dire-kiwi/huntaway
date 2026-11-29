//! The board's learning tools (apps/server/src/mcp/tools/learning.ts; HE-128, docs/plan/16-learning.md, "The board
//! tools"): `learning_get`, `learning_set`, `quiz_ask`, `quiz_prepare`, `quiz_hint`, `quiz_mark`, `learning_finish`,
//! and HE-137's `guide_publish` and `guide_answer`. What each does is `huntaway-assistant`'s learning area's; their
//! definitions are the TypeScript's (huntaway-prompts' `tools.json`), so `tools/list` is unchanged. Each acts for the
//! caller's own thread: an agent on another host is refused.

use std::sync::Arc;

use huntaway_assistant::learning::quiz::{AskInput, FinishInput, MarkInput, SetInput};
use huntaway_assistant::learning::{Caller as LearningCaller, Learning, ToolFail};
use huntaway_platform::db::Db;
use huntaway_runs::RunColumns;
use huntaway_runs::repo::RunRepo;
use huntaway_store::rows::json::TaskType;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value, json};

use crate::servers::{RegisteredTool, ToolDef};
use crate::tool::{BOARD_SERVER, Caller, ToolError, own_thread};

/// What `guide_answer` tells the agent when a quiz question's card was opened again.
pub fn quiz_reopened(question: &str) -> String {
    format!(
        "{question} was waiting for the user's answer: its card is open again under this. End your turn now, without its answer or a hint to it."
    )
}

/// What `quiz_hint` tells the agent.
pub const QUIZ_HINTED: &str = "The user is shown the question's card again, with your hint. End your turn now, without the answer; their answer comes as their next message.";

/// What `quiz_prepare` tells the agent (the builder).
pub const QUIZ_PREPARED: &str = "The board has the question, with its answer. Return this id to the thread, which asks it with quiz_ask's prepared; don't return the answer or a hint to it.";

/// What `quiz_ask` tells the agent.
pub const QUIZ_ASKED: &str = "The user is shown the question card. End your turn now, without the answer or a hint to it; their answer comes as their next message.";

fn told(e: ToolFail) -> ToolError {
    match e {
        ToolFail::Refused(m) => ToolError::other(m),
        ToolFail::Defect(d) => ToolError::defect(d),
    }
}

fn input<A: DeserializeOwned>(args: &Map<String, Value>) -> Result<A, ToolError> {
    serde_json::from_value(Value::Object(args.clone()))
        .map_err(|e| ToolError::defect(format!("Error: {e}")))
}

/// What the tools share: the learning area, and the runs' rows (a card's run ends waiting on it).
#[derive(Clone)]
struct Tools {
    learning: Arc<Learning>,
    runs: Arc<RunRepo>,
}

impl Tools {
    /// The caller's thread as the learning area reads it, and its run; refused for an agent on another host.
    fn caller(caller: &Caller, tool: &str) -> Result<(LearningCaller, String), ToolError> {
        let (run, task) = own_thread(caller, tool)?;
        Ok((
            LearningCaller {
                id: task.id.clone(),
                learning: task.task_type == Some(TaskType::Learning),
                profile_id: task.profile_id.clone(),
                project_id: task.project_id.clone(),
            },
            run.id.clone(),
        ))
    }

    /// The run ends in Needs attention, waiting on the card (read when it ends).
    fn attention(&self, run: &str, attention: String) -> Result<(), ToolError> {
        self.runs
            .update(
                run,
                &RunColumns {
                    attention: Some(Some(attention)),
                    ..Default::default()
                },
            )
            .map_err(|e| ToolError::defect(format!("Error: {e}")))
    }

    fn run(
        &self,
        name: &str,
        args: Map<String, Value>,
        caller: Caller,
    ) -> Result<Value, ToolError> {
        let (who, run) = Self::caller(&caller, name)?;
        let l = &self.learning;
        match name {
            "learning_get" => {
                let mut record = l.brief(&who).map_err(told)?;
                record.extend(l.guide_brief(&who).map_err(told)?);
                Ok(Value::Object(record))
            }
            "learning_set" => l.set(&who, &input::<SetInput>(&args)?).map_err(told),
            "quiz_ask" => {
                let asked = l
                    .ask(&who, &caller.call_id, &input::<AskInput>(&args)?)
                    .map_err(told)?;
                self.attention(&run, asked.attention)?;
                Ok(json!({ "ok": true, "question": asked.id, "note": QUIZ_ASKED }))
            }
            "quiz_prepare" => {
                let made = l.prepare(&who, &input::<AskInput>(&args)?).map_err(told)?;
                Ok(json!({ "ok": true, "prepared": made, "note": QUIZ_PREPARED }))
            }
            "quiz_hint" => {
                let hint = args.get("hint").and_then(Value::as_str).unwrap_or("");
                let hinted = l.hint(&who, &caller.call_id, hint).map_err(told)?;
                self.attention(&run, hinted.attention)?;
                Ok(json!({ "ok": true, "question": hinted.id, "note": QUIZ_HINTED }))
            }
            "quiz_mark" => l.mark(&who, &input::<MarkInput>(&args)?).map_err(told),
            "learning_finish" => l.finish(&who, &input::<FinishInput>(&args)?).map_err(told),
            "guide_publish" => {
                let pages: Option<Vec<String>> = args
                    .get("pages")
                    .and_then(|p| serde_json::from_value(p.clone()).ok());
                l.publish(&who, pages.as_deref()).map_err(told)
            }
            "guide_answer" => {
                let comment = args.get("comment").and_then(Value::as_str).unwrap_or("");
                let answer = args.get("answer").and_then(Value::as_str).unwrap_or("");
                let mut answered = l.answer(&who, comment, answer).map_err(told)?;
                // The message that asked moved the conversation past an open question's card: it's opened again,
                // and the run ends waiting on it, as after quiz_ask.
                if let Some(again) = l.reopen(&who, &caller.call_id).map_err(told)? {
                    self.attention(&run, again.attention)?;
                    if let Value::Object(m) = &mut answered {
                        m.insert("quiz".into(), json!(quiz_reopened(&again.id)));
                    }
                }
                Ok(answered)
            }
            other => Err(ToolError::defect(format!(
                "Error: no learning tool {other}"
            ))),
        }
    }
}

/// The learning tools, in the board server's order, to add with `McpServers::add` (they take their stubs' places).
pub fn tools(learning: Arc<Learning>, db: Arc<Db>) -> Vec<RegisteredTool> {
    let shared = Tools {
        learning,
        runs: Arc::new(RunRepo::new(db)),
    };
    [
        "learning_get",
        "learning_set",
        "quiz_ask",
        "quiz_prepare",
        "quiz_hint",
        "quiz_mark",
        "learning_finish",
        "guide_publish",
        "guide_answer",
    ]
    .into_iter()
    .filter_map(|name| {
        let def = ToolDef::built_in(BOARD_SERVER, name)?;
        let t = shared.clone();
        Some(RegisteredTool::new(def, move |args, caller| {
            let t = t.clone();
            async move {
                // The area's work is the database's and the thread's: no await inside, so it runs here.
                t.run(name, args, caller)
            }
        }))
    })
    .collect()
}
