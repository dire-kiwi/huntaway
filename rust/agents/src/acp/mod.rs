//! ACP agents (apps/server/src/agents/acp; docs/plan/07-agents.md, ACP agents; HE-141, R6.2).

/// `huntaway-rs acp-run [--list-models] <spec.json>`: the exit code.
pub fn main(_args: &[String]) -> i32 {
    eprintln!("huntaway acp-run: ACP agents aren't on the Rust host yet");
    1
}
