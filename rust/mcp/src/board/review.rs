//! What a reviewer reports (mcp/tools/review.ts): `submit_review`, offered to review threads only. Its verdict is the
//! reviews area's (`Reviews.submit`, R5.4) or a workflow step's (R7.4), through [`super::links::Links`].

use std::sync::Arc;

use serde_json::{Map, Value, json};

use super::{Board, tool_with};
use crate::servers::RegisteredTool;

/// A list given as one string is a list of one, as the old tool took it (an empty one is none).
fn as_list(v: Value) -> Value {
    match v {
        Value::String(s) if huntaway_prompts::js::trim(&s).is_empty() => json!([]),
        Value::String(s) => json!([s]),
        other => other,
    }
}

pub fn prepare(mut args: Map<String, Value>) -> Map<String, Value> {
    args = super::common::drop_nulls(args);
    for k in ["serious_issues", "minor_issues"] {
        if let Some(v) = args.remove(k) {
            args.insert(k.into(), as_list(v));
        }
    }
    args
}

pub fn tools(board: &Arc<Board>) -> Vec<RegisteredTool> {
    vec![tool_with(
        board,
        "submit_review",
        prepare,
        |b, args, caller| async move {
            let (run, task) = b.own_thread(&caller, "submit_review")?;
            b.links
                .submit_review(&task, &run, &Value::Object(args))
                .await
        },
    )]
}
