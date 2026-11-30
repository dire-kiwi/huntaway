//! The hook commands an agent CLI runs for a tool call (apps/server/src/hooks; docs/plan/06-server.md, Hook commands;
//! HE-141, R4.5): `approval-hook '<rules json>'` and `gh-hook`, Claude Code's PreToolUse hooks, and `gh-run <args>`, gh
//! in a wait's command as the task's GitHub account. Claude Code starts the first two for every call their matcher
//! matches, so they are std and `huntaway-shared` only: no tokio, no server, a few milliseconds to start.
//!
//! Their protocol is the TypeScript's, byte for byte, so a run either host launched works with either host's hooks:
//! the same arguments, environment, stdin, stdout, stderr and exit codes. They come three ways: as `huntaway
//! <hook> …` (the TypeScript launcher, `apps/server/bin/huntaway`), as `huntaway-rs <hook> …` (the Rust server's
//! binary hands them to [`run`] before it parses its own arguments), and as this crate's binaries of the same names.
//!
//! - [`approval`]: the approval rules' hook. It fails closed: with rules that ask or refuse (or that it can't read), a
//!   call it can't decide is refused with exit code 2, which is how a PreToolUse hook blocks a call.
//! - [`gh`]: turns away gh in Bash, for runs that have the board's gh MCP server.
//! - [`gh_run`]: runs gh as the account, with its token in a config folder of its own that goes after.
//!
//! A panic fails closed too (it can't unwind in a Cranelift build, and an abort's exit code would let the call
//! through): the panic hook says why and exits 2 (1 for gh-run, which then didn't run gh).

pub mod approval;
pub mod gh;
pub mod gh_run;

use std::io::{Read, Write};

/// The hooks, by the name they are run as.
pub const HOOKS: &[&str] = &["approval-hook", "gh-hook", "gh-run"];

/// All of stdin, as Node reads it as UTF-8 (a byte sequence that isn't is replaced, not refused).
pub fn read_stdin() -> std::io::Result<String> {
    let mut bytes = vec![];
    std::io::stdin().lock().read_to_end(&mut bytes)?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// What a panic says, and the exit code it ends with, for hook `name`.
fn on_panic(name: &str) -> (String, i32) {
    match name {
        "gh-hook" => (gh::FAILED.to_owned(), 2),
        "gh-run" => ("huntaway gh-run failed: it panicked".to_owned(), 1),
        _ => (huntaway_shared::approval_rules::HOOK_FAILED.to_owned(), 2),
    }
}

/// Runs hook `name` with `args` (what follows its name on the command line): its exit code, having written its answer
/// to stdout and why it refused to stderr. None for a name that isn't a hook.
pub fn run(name: &str, args: &[String]) -> Option<i32> {
    if !HOOKS.contains(&name) {
        return None;
    }
    let (message, code) = on_panic(name);
    std::panic::set_hook(Box::new(move |_| {
        let _ = writeln!(std::io::stderr(), "{message}");
        std::process::exit(code);
    }));
    let mut out = std::io::stdout().lock();
    let mut err = std::io::stderr().lock();
    let code = match name {
        "approval-hook" => approval::hook(
            args.first().map(String::as_str),
            read_stdin,
            &mut out,
            &mut err,
        ),
        "gh-hook" => gh::bash_hook(read_stdin, &mut out, &mut err),
        _ => gh_run::main(args, &mut err),
    };
    let _ = out.flush();
    let _ = err.flush();
    Some(code)
}

/// A binary's `main`: hook `name` with the process's arguments after the program's, then its exit code.
pub fn main(name: &str) -> ! {
    let args: Vec<String> = std::env::args_os()
        .skip(1)
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    let code = run(name, &args).unwrap_or(2);
    std::process::exit(code)
}
