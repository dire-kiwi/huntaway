//! The built-in servers' tools as the Rust host registers them: every tool the TypeScript's servers have, in their
//! order (so `tools/list` is the TypeScript's), each with the handler of the area that runs it. Until an area is
//! ported its tools answer that they aren't available on this host ([`unavailable`]); the ones that need nothing but
//! this crate are here: `a2ui_rules` and `a2ui_check` (mcp/tools/a2ui.ts).
//!
//! An area that ports its tools adds them with [`crate::servers::McpServers::add`], which puts each in its stub's
//! place.

use std::sync::Arc;

use huntaway_platform::db::Db;
use serde_json::Value;

use crate::servers::{McpServers, RegisteredTool, ToolDef};
use crate::tool::{Caller, ToolError, is_built_in};

/// What a tool the Rust host doesn't run yet answers.
pub fn unavailable_message(tool: &str) -> String {
    format!("{tool} isn't available on the Rust host yet")
}

/// A tool whose area isn't ported: it answers so, once its arguments have been checked.
pub fn unavailable(def: ToolDef) -> RegisteredTool {
    let name = def.name().to_owned();
    RegisteredTool::new(def, move |_args, _caller| {
        let message = unavailable_message(&name);
        async move { Err(ToolError::other(message)) }
    })
}

/// The closed blocks of the caller's thread's replies so far, in order (none for an agent on another host): the main
/// conversation's, as the board draws them.
fn earlier_blocks(db: &Db, caller: &Caller) -> Vec<String> {
    let Some((_, task)) = caller.local() else {
        return Vec::new();
    };
    let texts: Vec<String> = db
        .read(|c| {
            let mut s = c.prepare(
                "SELECT data FROM thread_items WHERE task_id = ?1 AND type = 'assistant_message' AND parent_id IS NULL ORDER BY pos",
            )?;
            let rows = s.query_map([&task.id], |r| r.get::<_, String>(0))?;
            rows.collect::<rusqlite::Result<Vec<_>>>()
        })
        .unwrap_or_default();
    texts
        .iter()
        .filter_map(|d| huntaway_protocol::json_text::from_str::<Value>(d).ok())
        .filter(|item| item.get("parent_id").is_none_or(Value::is_null))
        .flat_map(|item| {
            let text = item
                .get("text")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
            huntaway_a2ui::message::segments(&text)
                .into_iter()
                .filter_map(|s| match s {
                    huntaway_a2ui::message::Segment::A2ui {
                        source,
                        closed: true,
                        ..
                    } => Some(source),
                    _ => None,
                })
                .collect::<Vec<_>>()
        })
        .collect()
}

/// The interactive replies' tools.
fn a2ui(server: &str, name: &str, db: Arc<Db>) -> Option<RegisteredTool> {
    let def = ToolDef::built_in(server, name)?;
    match (server, name) {
        ("huntaway", "a2ui_rules") => Some(RegisteredTool::new(def, |_args, _caller| async {
            Ok(Value::String(huntaway_a2ui::rules::board_rules()))
        })),
        ("huntaway", "a2ui_check") => Some(RegisteredTool::new(def, move |args, caller| {
            let db = db.clone();
            async move {
                let text = args
                    .get("text")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned();
                let before = earlier_blocks(&db, &caller);
                let checked = huntaway_a2ui::thread::board_check(&text, &before);
                serde_json::to_value(checked).map_err(|e| ToolError::defect(format!("Error: {e}")))
            }
        })),
        _ => None,
    }
}

/// Every built-in server's tools, on `servers`.
pub fn register(servers: &McpServers, db: Arc<Db>) {
    for s in huntaway_prompts::tools::servers()
        .iter()
        .filter(|s| is_built_in(&s.server))
    {
        let tools = s
            .tools
            .iter()
            .filter_map(|t| {
                a2ui(&s.server, t.name(), db.clone())
                    .or_else(|| ToolDef::built_in(&s.server, t.name()).map(unavailable))
            })
            .collect();
        servers.add(&s.server, tools);
    }
    // Runs are given the desktop's, the Spaces' and the browser's servers only where the host runs them: huntaway-machine
    // gives each a gate of its own as it registers its tools.
    for server in ["desktop", "spaces", "browser"] {
        servers.serve_when(server, Arc::new(|| Box::pin(async { false })));
    }
}
