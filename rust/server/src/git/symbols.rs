//! Whether a line of code defines a name, by how languages write definitions (packages/shared/src/symbols.ts).

use regex::Regex;

const MAX: usize = 200;
const BEFORE: &str = r"(?:^|[^\p{L}\p{N}_$])";
const AFTER: &str = r"(?:$|[^\p{L}\p{N}_$])";
const LEADS: &str = r"function\*?|class|interface|type|enum|namespace|module|struct|trait|union|def|fn|func|fun|object|record|protocol|typealias|macro_rules!|defmodule|defp|defmacro|sub|proc|mod|let|const|var|val|#\s*define";
const MODIFIERS: &str = r"public|private|protected|internal|static|async|readonly|override|abstract|virtual|final|get|set|export|default|declare|unsafe|extern|inline|pub(?:\([^)]*\))?";
const STATEMENTS: &str = "return|new|throw|else|await|yield|case|if|while|for|switch|catch|sizeof|delete|typeof|goto|do|echo|print|not|and|or|in|of";
const IMPORT: &str = r"^\s*(?:import|from|use|using|#\s*include|require|package|export\s*\{|export\s+\*|export\s+type\s*\{)";
const C_LIKE: [&str; 14] = ["c", "h", "cc", "cpp", "cxx", "hpp", "hh", "hxx", "m", "mm", "java", "cs", "ino", "cu"];

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '$'
}
pub fn is_name(s: &str) -> bool {
    !s.is_empty() && s.encode_utf16().count() <= MAX && !s.starts_with(char::is_numeric) && s.chars().all(is_word)
}

/// Where a name first stands on its own in a line, in bytes.
pub fn find(line: &str, name: &str) -> Option<usize> {
    line.match_indices(name).map(|(at, _)| at).find(|at| {
        let (before, after) = (line[..*at].chars().next_back(), line[at + name.len()..].chars().next());
        !before.is_some_and(is_word) && !after.is_some_and(is_word)
    })
}

/// Tells the lines that define one name from those that use it.
pub struct Definitions {
    any: Regex,
    c_like: Regex,
    not: Regex,
    statement: Regex,
    macro_: Regex,
}
impl Definitions {
    pub fn of(name: &str) -> Option<Self> {
        let n = regex::escape(name);
        let any = [
            format!(r"{BEFORE}(?:{LEADS})\s+(?:mut\s+|self\.)?{n}{AFTER}"),
            format!(r"^\s*func\s*\([^)]*\)\s*{n}\s*[\[(]"),
            format!(r"^\s*(?:(?:{MODIFIERS})\s+)*\*?{n}\s*(?:<[^>]*>)?\s*\((?:[^()]|\([^()]*\))*\)\s*(?::\s*[^=;{{}}]+)?\{{\s*$"),
            format!(r"^{n}\s*(?::[^=]*)?[:?]?=(?:[^=]|$)"),
            format!(r"^\s*(?:(?:{MODIFIERS})\s+)+{n}\s*[?!]?\s*[:=]"),
        ];
        Some(Self {
            any: Regex::new(&any.join("|")).ok()?,
            c_like: Regex::new(&format!(r"^\s*(?:[\p{{L}}\p{{N}}_$:<>\[\],.*&?]+\s+)+[*&]*(?:[\p{{L}}\p{{N}}_]+::)*{n}\s*\([^;]*$")).ok()?,
            not: Regex::new(&format!(r"{IMPORT}{AFTER}|^\s*(?://|/\*|\*|--|;|#)")).ok()?,
            statement: Regex::new(&format!(r"^\s*(?:{STATEMENTS}){AFTER}")).ok()?,
            macro_: Regex::new(r"^\s*#\s*define\b").ok()?,
        })
    }

    pub fn on(&self, line: &str, path: &str) -> bool {
        if self.not.is_match(line) && !self.macro_.is_match(line) {
            return false;
        }
        let ext = std::path::Path::new(path).extension().map(|e| e.to_string_lossy().to_lowercase());
        let c_like = ext.is_some_and(|e| C_LIKE.contains(&e.as_str()));
        self.any.is_match(line) || (c_like && !self.statement.is_match(line) && self.c_like.is_match(line))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn definitions_are_told_from_uses() {
        let d = Definitions::of("run").unwrap();
        for (line, path) in [
            ("export const run = () => {", "a.ts"),
            ("  async run(a: string): Promise<void> {", "a.ts"),
            ("pub async fn run(app: &App) {", "a.rs"),
            ("func (s *Server) run(x int) {", "a.go"),
            ("run = 1", "a.py"),
            ("#define run(x) x", "a.h"),
            ("static int run(int a)", "a.c"),
        ] {
            assert!(d.on(line, path), "{line}");
        }
        for (line, path) in [
            ("import { run } from './a'", "a.ts"),
            ("  run()", "a.ts"),
            ("if (run == 1) {", "a.ts"),
            ("run == 1", "a.py"),
            ("// function run", "a.ts"),
            ("return run(1)", "a.c"),
            ("static int run(int a)", "a.ts"),
            ("function runs() {", "a.ts"),
        ] {
            assert!(!d.on(line, path), "{line}");
        }
        assert_eq!((find("runs run", "run"), find("a$run", "run")), (Some(5), None));
        assert!(is_name("é_1$") && !is_name("1a") && !is_name("a b"));
    }
}
