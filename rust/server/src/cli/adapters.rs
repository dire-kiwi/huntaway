//! The programs that runs are, for the agents that don't speak as Claude Code does.

use crate::agents::acp;
use crate::agents::acp::queries::SIGNED_OUT;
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

/// `acp-run [--list-models] <spec.json>`: ends with a code of its own when someone must sign in first.
pub async fn acp(args: &[String]) -> u8 {
    let out = Out::standard();
    let exe = std::env::current_exe().map(|e| e.to_string_lossy().into_owned()).unwrap_or_default();
    let own = std::env::var("GEMINI_HOME").ok().filter(|h| !h.is_empty());
    let homes = own.into_iter().chain(Some(home()).filter(|h| !h.is_empty()).map(|h| format!("{h}/.gemini"))).collect();
    let (code, why) = match args {
        [flag, spec, ..] if flag == "--list-models" => match acp::run::list_models(spec, VERSION, out.clone()).await {
            Ok(()) => return 0,
            Err(why) => (if why.is_sign_in() { SIGNED_OUT } else { 1 }, why.text()),
        },
        [spec, ..] if spec != "--list-models" => {
            let place = acp::run::Place { exe, version: VERSION, homes };
            match acp::run::run(spec, &place, tokio::io::stdin(), out.clone()).await {
                Ok(()) => return 0,
                Err(why) => (1, why),
            }
        }
        _ => (1, "usage: huntaway acp-run [--list-models] <spec.json>".into()),
    };
    out.warn(&format!("huntaway acp-run: {why}"));
    code
}
