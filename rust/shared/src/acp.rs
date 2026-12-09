//! packages/shared/src/acp.ts: an ACP agent config's command line (HE-69), as the server runs it and the board reads it.

/// The default ACP agent: Google's Antigravity CLI.
pub const DEFAULT_ACP_PROGRAM: &str = "agy";
pub const DEFAULT_ACP_ARGS: [&str; 1] = ["acp"];

/// JavaScript's `/\s/u`.
fn js_space(c: char) -> bool {
    c == '\u{FEFF}' || (c.is_whitespace() && c != '\u{85}')
}

/// A command line's words, as a shell splits a simple one (no shell runs it): at blanks, but not inside single or
/// double quotes (which are taken off), and a backslash keeps the next character as it is (but in single quotes). An
/// unclosed quote goes to the end.
pub fn command_words(line: &str) -> Vec<String> {
    let mut out = vec![];
    let mut word = String::new();
    let mut in_word = false;
    let mut quote: Option<char> = None;
    let mut escaped = false;
    for c in line.chars() {
        if escaped {
            word.push(c);
            escaped = false;
        } else if c == '\\' && quote != Some('\'') {
            escaped = true;
            in_word = true;
        } else if let Some(q) = quote {
            if c == q {
                quote = None;
            } else {
                word.push(c);
            }
        } else if c == '\'' || c == '"' {
            quote = Some(c);
            in_word = true;
        } else if js_space(c) {
            if in_word {
                out.push(std::mem::take(&mut word));
            }
            word.clear();
            in_word = false;
        } else {
            word.push(c);
            in_word = true;
        }
    }
    if in_word {
        out.push(word);
    }
    out
}

/// A config's command line (`AgentConfig.command`) as a program and its arguments; None or blank is the default.
pub fn command_line(command: Option<&str>) -> (String, Vec<String>) {
    let mut words = command_words(command.unwrap_or_default()).into_iter();
    match words.next() {
        None => (
            DEFAULT_ACP_PROGRAM.into(),
            DEFAULT_ACP_ARGS.iter().map(|s| (*s).to_owned()).collect(),
        ),
        Some(program) => (program, words.collect()),
    }
}

/// Whether a config runs Antigravity: the ACP agent whose plan limits (HE-150) and images (HE-148) the board can ask
/// for. `agent` is the config's, "claude" when it has none.
pub fn is_antigravity(agent: &str, command: Option<&str>) -> bool {
    let (program, _) = command_line(command);
    agent == "acp" && matches!(program.rsplit('/').next(), Some("agy" | "antigravity"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_an_antigravity_config_by_its_program() {
        for command in [
            None,
            Some("agy acp"),
            Some("/opt/google/agy acp --verbose"),
            Some("antigravity acp"),
        ] {
            assert!(is_antigravity("acp", command), "{command:?}");
        }
        assert!(!is_antigravity("acp", Some("my-agent --acp")));
        assert!(!is_antigravity("claude", None));
    }
}
