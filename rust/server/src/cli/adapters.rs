//! The programs that runs are, for the agents that don't speak as Claude Code does.

use crate::agents::adapter::Out;
use crate::agents::codex::run::{Place, run};
use crate::platform::config::VERSION;

fn home() -> String {
    std::env::var("HOME").unwrap_or_default()
}

pub async fn codex(spec: Option<&String>) -> u8 {
    let out = Out::standard();
    let program = std::env::var("HUNTAWAY_CODEX_BIN").ok().filter(|p| !p.is_empty()).unwrap_or_else(|| "codex".into());
    let done = match spec {
        Some(spec) => run(spec, &Place { program: &program, home: &home(), version: VERSION }, tokio::io::stdin(), out.clone()).await,
        None => Err("usage: huntaway codex-run <run dir>/codex.json".into()),
    };
    match done {
        Ok(()) => 0,
        Err(why) => {
            out.warn(&format!("huntaway codex-run: {why}"));
            1
        }
    }
}
