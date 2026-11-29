//! The command line as effect/cli reads `bin.ts`'s commands: the refusals' words, captured from the TypeScript
//! launcher (`scripts/cli-diff.mjs` compares whole outputs, help included).

use super::parse::{CliError, parse};
use super::*;

fn args(s: &str) -> Vec<String> {
    s.split_whitespace().map(str::to_owned).collect()
}

/// The parse's errors, or the read's first, as their messages.
fn refusals(line: &str) -> Vec<String> {
    let spec = spec();
    let argv = args(line);
    let parsed = parse(&argv, &spec);
    if !parsed.errors.is_empty() {
        return parsed.errors.iter().map(CliError::message).collect();
    }
    match read(&spec, &parsed, &argv) {
        Ok(_) => vec![],
        Err(e) => vec![e.message()],
    }
}

#[test]
fn refusals_are_worded_as_effect_cli_words_them() {
    let cases: &[(&str, &str)] = &[
        ("bogus", "Unknown subcommand \"bogus\" for \"huntaway\""),
        (
            "srve",
            "Unknown subcommand \"srve\" for \"huntaway\"\n\n  Did you mean this?\n    serve",
        ),
        (
            "serve --bogus",
            "Unrecognized flag: --bogus in command huntaway serve",
        ),
        (
            "serve -x",
            "Unrecognized flag: -x in command huntaway serve",
        ),
        (
            "serve --porta 1",
            "Unrecognized flag: --porta in command huntaway serve\n\n  Did you mean this?\n    --port",
        ),
        (
            "serve --hub-tokn x",
            "Unrecognized flag: --hub-tokn in command huntaway serve\n\n  Did you mean this?\n    --hub-token",
        ),
        (
            "--port abc",
            "Invalid value for flag --port: \"abc\". Expected a string representing a finite number",
        ),
        (
            "serve --port 1.5",
            "Invalid value for flag --port: \"1.5\". Expected an integer",
        ),
        (
            "serve --port",
            "Missing value for flag --port. Expected: integer",
        ),
        (
            "serve --profile",
            "Missing value for flag --profile. Expected: string",
        ),
        (
            "token --data-dir",
            "Missing value for flag --data-dir. Expected: string",
        ),
        (
            "token --hub --hub",
            "Invalid value for flag --hub: \"2 occurrences\". Expected: at most 1 value",
        ),
        ("token foo", "Unexpected positional argument: \"foo\""),
        (
            "token foo bar",
            "Unexpected positional arguments: \"foo\", \"bar\"",
        ),
        ("rpc a b c", "Unexpected positional argument: \"c\""),
        (
            "serve --demo maybe",
            "Unexpected positional argument: \"maybe\"",
        ),
        (
            "serve --demo=maybe",
            "Invalid value for flag --demo: \"maybe\". Expected \"true\" | \"yes\" | \"on\" | \"1\" | \"y\" | \"false\" | \"no\" | \"off\" | \"0\" | \"n\"",
        ),
        (
            "token --no-hub=1",
            "Invalid value for flag --hub: \"1\". Expected: omit the value and use --no-hub=1 by itself to set --hub to false",
        ),
        (
            "--port 5 token",
            "Unrecognized flag: --port in command huntaway token",
        ),
        (
            "token --port 5",
            "Unrecognized flag: --port in command huntaway token",
        ),
        (
            "telemetry bogus",
            "Unknown subcommand \"bogus\" for \"huntaway telemetry\"",
        ),
        (
            "telemetry init foo",
            "Unexpected positional argument: \"foo\"",
        ),
        ("import-legacy", "Missing required flag: --from"),
        (
            "ssh-host --port x",
            "Invalid value for flag --port: \"x\". Expected a string representing a finite number",
        ),
        ("serve -- a", "Unexpected positional argument: \"a\""),
    ];
    for (line, want) in cases {
        assert_eq!(refusals(line), vec![(*want).to_owned()], "{line}");
    }
    for fine in [
        "token --hub no",
        "token --no-hub",
        "token --data-dir=",
        "serve --port 1e3",
        "serve --port +5",
        "rpc host.info {}",
    ] {
        assert_eq!(refusals(fine), Vec::<String>::new(), "{fine}");
    }
}

#[test]
fn the_help_is_effect_clis() {
    let spec = spec();
    let token = spec.sub("token").unwrap();
    assert_eq!(
        help::help(token, &["huntaway".into(), "token".into()], false),
        "DESCRIPTION
  Print the board token (or, with --hub, the hub token)

USAGE
  huntaway token [flags]

FLAGS
  --data-dir string    The board's data folder (default ~/.local/share/huntaway-effect)
  --hub                Print the hub token instead

GLOBAL FLAGS
  --help, -h                                                          Show help information
  --version, -v                                                       Show version information
  --wizard                                                            Start wizard mode for a command
  --completions <bash|zsh|fish|powershell|sh|pwsh>                    Print shell completion script (choices: bash, zsh, fish, powershell, sh, pwsh)
  --log-level <all|trace|debug|info|warn|warning|error|fatal|none>    Sets the minimum log level (choices: all, trace, debug, info, warn, warning, error, fatal, none)"
    );
    // The Rust server's own commands aren't listed.
    let root = help::help(&spec, &["huntaway".into()], false);
    assert!(root.ends_with(
        "  google-auth        Sign in to Google for the assistant's Google server (Gmail, Calendar, Drive), on a headless host"
    ));
    assert!(!root.contains("methods") && !root.contains("seed"));
}

#[test]
fn the_void_successes_are_the_contracts() {
    // Every `type Success = ();` of the generated groups, by the `TAG` before it.
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../protocol/src/rpc");
    let mut found = vec![];
    for entry in std::fs::read_dir(dir).unwrap() {
        let text = std::fs::read_to_string(entry.unwrap().path()).unwrap();
        let mut tag = None;
        for line in text.lines() {
            if let Some(rest) = line.trim().strip_prefix("const TAG: &'static str = \"") {
                tag = rest.split('"').next().map(str::to_owned);
            }
            if line.trim() == "type Success = ();" {
                found.push(tag.clone().unwrap());
            }
        }
    }
    found.sort();
    assert_eq!(found, rpc::VOID_SUCCESS);
}

#[test]
fn the_rpc_list_is_the_cli_rpcs() {
    let m = rpc::methods();
    assert_eq!(m.len(), 243);
    assert!(m.windows(2).all(|w| w[0] < w[1]));
    assert!(!m.iter().any(|t| t.starts_with("link.")));
}
