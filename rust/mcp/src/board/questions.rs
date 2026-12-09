//! The board's tools for asking the user and finishing a column's work (mcp/tools/questions.ts;
//! docs/plan/inventory/03-mcp.md 2.5 and 2.7): `request_user_input` and `finish_work`. Both record what the run said
//! (`runs.attention`, `runs.finished`) for the end of the run to read. The question's card is the permissions'
//! (`Questions`, R4.2), through [`super::links::Links`].

use std::sync::Arc;

use huntaway_runs::RunColumns;
use serde_json::{Map, Value, json};

use super::{Board, tool, tool_with};
use crate::servers::RegisteredTool;
use crate::tool::{ToolError, own_thread};

pub const ASKED_WITH_OPTIONS: &str = "The user will be notified and shown your question with its options. End your turn now; their answer (the options they picked, or what they wrote) comes as their next message.";
pub const ASKED: &str = "The user will be notified. End your turn now with your question.";
pub const FINISHED: &str =
    "Recorded that the work is done. End your turn now with a summary of what you did.";

/// An option given as a plain string is taken as its label (`labelsAsOptions`).
pub fn labels_as_options(mut args: Map<String, Value>) -> Map<String, Value> {
    if let Some(Value::Array(options)) = args.get_mut("options") {
        for o in options.iter_mut() {
            if let Value::String(s) = o {
                *o = json!({ "label": s.clone() });
            }
        }
    }
    args
}

/// The asking tools' handlers, in the order runs are shown them.
pub fn tools(board: &Arc<Board>) -> Vec<RegisteredTool> {
    vec![
        tool_with(
            board,
            "request_user_input",
            |args| labels_as_options(super::common::drop_nulls(args)),
            |b, args, caller| async move {
                let (run, task) = own_thread(&caller, "request_user_input")?;
                let card = b
                    .links
                    .question_card(&Value::Object(args))
                    .map_err(ToolError::other)?;
                // Read when the run ends: it ends in Needs attention with the question.
                let question = card
                    .get("question")
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                b.runs
                    .update(
                        &run.id,
                        &RunColumns {
                            attention: Some(question),
                            ..RunColumns::default()
                        },
                    )
                    .map_err(super::common::store_told)?;
                b.links
                    .ask_question(&task.id, &caller.call_id, &card)
                    .await?;
                let options = card
                    .get("options")
                    .and_then(Value::as_array)
                    .is_some_and(|o| !o.is_empty());
                Ok(json!({ "ok": true, "note": if options { ASKED_WITH_OPTIONS } else { ASKED } }))
            },
        ),
        tool(board, "finish_work", false, |b, _args, caller| async move {
            let (run, _) = own_thread(&caller, "finish_work")?;
            // Read when the run ends, and cleared when another turn starts in it.
            b.runs
                .update(
                    &run.id,
                    &RunColumns {
                        finished: Some(true),
                        ..RunColumns::default()
                    },
                )
                .map_err(super::common::store_told)?;
            Ok(json!({ "ok": true, "note": FINISHED }))
        }),
    ]
}
