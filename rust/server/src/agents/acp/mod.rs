//! Agents that speak the Agent Client Protocol, such as Antigravity. A run of one is a program of ours, which has the
//! agent do its turns and says what it does as Codex would.

mod diff;
pub mod launch;
mod map;
pub mod queries;
mod rpc;
pub mod run;
mod session;
mod setup;
mod subagents;
mod watcher;

use serde_json::{Value, json};

use crate::platform::text::words;

/// A config's command as a program and what it is given.
pub fn command_line(command: Option<&str>) -> (String, Vec<String>) {
    let mut words = words(command.unwrap_or_default()).into_iter();
    match words.next() {
        Some(program) => (program, words.collect()),
        None => ("agy".into(), vec!["acp".into()]),
    }
}

/// The file that says what a run is to do, for a session of its own that is only asked something.
fn asking(cwd: &str, (program, args): &(String, Vec<String>)) -> Value {
    json!({"cwd": cwd, "program": program, "args": args, "session_id": null, "model": null, "effort": null, "mode": "default",
        "system_prompt": "", "input": false, "requests_on_output": false, "mcp_servers": []})
}
