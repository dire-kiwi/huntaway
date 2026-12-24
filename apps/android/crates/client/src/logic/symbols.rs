//! Names in code, and the lines of a file that define one (packages/shared/src/symbols.ts).

use std::sync::LazyLock;

use regex::Regex;

const NAME: &str = r"[\p{L}_$][\p{L}\p{N}_$]*";
/// Not in the middle of a name: Rust's regular expressions can't look behind, so what is before it is taken in.
const BEFORE: &str = r"(?:^|[^\p{L}\p{N}_$])";
const AFTER: &str = r"(?:$|[^\p{L}\p{N}_$])";
const LONGEST: usize = 200;
const OUTLINE_LINES: usize = 50_000;

const KEYWORDS: &str = "if else elif elsif for foreach while do switch case break continue return yield await async new typeof instanceof \
    try catch except finally throw throws raise function class struct enum interface let const var static public private \
    protected extends implements import export package namespace this super true false null nil None True False \
    undefined void int char float double long short unsigned signed bool sizeof goto";
const LEADS: &str = r"function\*?|class|interface|type|enum|namespace|module|struct|trait|union|def|fn|func|fun|object|record|protocol|typealias|macro_rules!|defmodule|defp|defmacro|sub|proc|mod|let|const|var|val|#\s*define";
const MODIFIERS: &str = r"public|private|protected|internal|static|async|readonly|override|abstract|virtual|final|get|set|export|default|declare|unsafe|extern|inline|pub(?:\([^)]*\))?";
const STATEMENTS: &str = "return new throw else await yield case if while for switch catch sizeof delete typeof goto do echo print not and or in of";
const C_LIKE: &str = "c h cc cpp cxx hpp hh hxx m mm java cs ino cu";

fn regex(of: &str) -> Regex {
    Regex::new(of).unwrap_or_else(|why| panic!("a pattern of this file: {why}"))
}

static IMPORT: LazyLock<Regex> =
    LazyLock::new(|| regex(&format!(r"^\s*(?:import|from|use|using|#\s*include|require|package|export\s*\{{|export\s+\*|export\s+type\s*\{{){AFTER}")));
static COMMENT: LazyLock<Regex> = LazyLock::new(|| regex(r"^\s*(?://|/\*|\*|--|;|#)"));
static DEFINE: LazyLock<Regex> = LazyLock::new(|| regex(r"^\s*#\s*define\b"));
static LOCAL: LazyLock<Regex> = LazyLock::new(|| regex(r"^\s*(?:export\s+)?(?:let|const|var|val)\s"));
static MEMBER: LazyLock<Regex> = LazyLock::new(|| regex(r"(?:\.|::)\s*$"));

/// How a line defines the name in its group.
struct Pattern {
    is: Regex,
    /// A line of C or the like, whose first word isn't a statement's; its outline has only the ones at the margin.
    c_like: bool,
}

static PATTERNS: LazyLock<Vec<Pattern>> = LazyLock::new(|| {
    let name = format!("({NAME})");
    let all = [
        (format!(r"{BEFORE}(?:{LEADS})\s+(?:mut\s+|self\.)?{name}{AFTER}"), false),
        (format!(r"^\s*func\s*\([^)]*\)\s*{name}\s*[\[(]"), false),
        (format!(r"^\s*(?:(?:{MODIFIERS})\s+)*\*?{name}\s*(?:<[^>]*>)?\s*\((?:[^()]|\([^()]*\))*\)\s*(?::\s*[^=;{{}}]+)?\{{\s*$"), false),
        (format!(r"^{name}\s*(?::[^=]*)?[:?]?=(?:[^=]|$)"), false),
        (format!(r"^\s*(?:(?:{MODIFIERS})\s+)+{name}\s*[?!]?\s*[:=]"), false),
        (format!(r"^\s*(?:[\p{{L}}\p{{N}}_$:<>\[\],.*&?]+\s+)+[*&]*(?:[\p{{L}}\p{{N}}_]+::)*{name}\s*\([^;]*$"), true),
    ];
    all.into_iter().map(|(of, c_like)| Pattern { is: regex(&of), c_like }).collect()
});

fn in_name(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '$'
}

fn is_name(s: &str) -> bool {
    !s.is_empty() && s.chars().count() <= LONGEST && s.chars().all(in_name) && !s.starts_with(char::is_numeric)
}

/// Whether `s` can be looked up: a name, and not a word of the language.
pub fn is_symbol(s: &str) -> bool {
    is_name(s) && !KEYWORDS.split_whitespace().any(|word| word == s)
}

/// The name around byte `at` of `line`, and where it begins.
pub fn word_at(line: &str, at: usize) -> Option<(&str, usize)> {
    let at = line.floor_char_boundary(at);
    let start = line[..at].char_indices().rev().take_while(|(_, c)| in_name(*c)).last().map_or(at, |(i, _)| i);
    let end = at + line[at..].find(|c| !in_name(c)).unwrap_or(line.len() - at);
    let name = &line[start..end];
    let member = MEMBER.is_match(&line[..start]);
    (if member { is_name(name) } else { is_symbol(name) }).then_some((name, start))
}

/// Where `name` is in `line` as a word.
pub fn occurrences(line: &str, name: &str) -> Vec<usize> {
    if name.is_empty() {
        return Vec::new();
    }
    let alone = |at: usize| !line[..at].ends_with(in_name) && !line[at + name.len()..].starts_with(in_name);
    line.match_indices(name).map(|(at, _)| at).filter(|at| alone(*at)).collect()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    /// Counted from 1.
    pub line: usize,
    /// How far in it is.
    pub depth: usize,
}

/// What a file defines, without the locals of its functions.
pub fn outline(text: &str, path: &str) -> Vec<Entry> {
    let file = path.rsplit('/').next().unwrap_or(path);
    let ext = file.rsplit_once('.').filter(|(name, _)| !name.is_empty()).map(|(_, ext)| ext.to_lowercase());
    let c_like = ext.is_some_and(|ext| C_LIKE.split(' ').any(|c| c == ext));
    if text.split('\n').count() > OUTLINE_LINES {
        return Vec::new();
    }
    text.split('\n').enumerate().filter_map(|(i, line)| defined(line, c_like).map(|(name, depth)| Entry { name, line: i + 1, depth })).collect()
}

fn defined(line: &str, c_like: bool) -> Option<(String, usize)> {
    if line.len() > 1000 || IMPORT.is_match(line) || COMMENT.is_match(line) && !DEFINE.is_match(line) {
        return None;
    }
    let depth = line.chars().take_while(|c| c.is_whitespace()).count();
    let first = line.trim_start().split(|c: char| !in_name(c)).next().unwrap_or("");
    let states = STATEMENTS.split(' ').any(|word| word == first);
    let mut found = PATTERNS.iter().filter(|p| !p.c_like || c_like && depth == 0 && !states);
    let name = found.find_map(|p| p.is.captures(line)?.get(1).map(|m| m.as_str()).filter(|name| is_symbol(name)))?;
    (depth == 0 || !LOCAL.is_match(line)).then(|| (name.to_owned(), depth))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_word_is_a_name_and_not_one_of_the_languages_own() {
        for s in ["foo", "Foo_bar", "$el", "_", "naïve", "x1", "type", "match", "of", "select", "default", "self"] {
            assert!(is_symbol(s), "{s}");
        }
        for s in ["", "1x", "a-b", "if", "return", "const", "a.b", &"x".repeat(201)] {
            assert!(!is_symbol(s), "{s}");
        }
        let line = "  const fooBar = baz(fooBar.$x) // if";
        for at in [8, 10, 14] {
            assert_eq!(word_at(line, at), Some(("fooBar", 8)));
        }
        assert_eq!(word_at(line, 29), Some(("$x", 28)));
        for at in [4, 15, line.len(), 999] {
            assert_eq!(word_at(line, at), None);
        }
        assert_eq!(word_at("  Effect.catch((e) => e)", 11), Some(("catch", 9)));
        assert_eq!(word_at("Foo::new()", 6), Some(("new", 5)));
        assert_eq!(word_at("} catch (e) {", 4), None);
        assert_eq!(word_at("é naïve", 7), Some(("naïve", 3)));
        assert_eq!(occurrences(line, "fooBar"), [8, 21]);
        assert_eq!(occurrences("fooBarX fooBar_ $fooBar fooBar", "fooBar"), [24]);
        assert_eq!(occurrences("a $x b$x", "$x"), [2]);
        assert!(occurrences("a", "").is_empty());
    }

    #[test]
    fn a_files_outline_has_no_locals() {
        let text = "import { x } from \"y\"\n// const notThis = 1\nexport const LIMIT = 5\nexport class Parser {\n  private readonly depth = 0\n  parse(text: string): Ast {\n    const ast = make()\n    if (ast) {\n      return ast\n    }\n  }\n}\nfunction helper() {}\nexport function register(a) {\nexport const match = 1";
        let got: Vec<_> = outline(text, "a.ts").into_iter().map(|e| (e.name, e.line, e.depth)).collect();
        let want = [("LIMIT", 3, 0), ("Parser", 4, 0), ("depth", 5, 2), ("parse", 6, 2), ("helper", 13, 0), ("register", 14, 0), ("match", 15, 0)];
        assert_eq!(got, want.map(|(name, line, depth)| (name.to_owned(), line, depth)));
    }

    #[test]
    fn each_languages_definitions_are_found() {
        let defines = |path: &str, line: &str| outline(line, path).first().map(|e| e.name.clone());
        for (path, line, name) in [
            ("a.ts", "export async function* parse() {", "parse"),
            ("a.ts", "  async parse<T>(text: string): Promise<T> {", "parse"),
            ("a.ts", "  readonly parse: (s: string) => number", "parse"),
            ("a.py", "def parse(text):", "parse"),
            ("a.py", "PARSER = Parser()", "PARSER"),
            ("a.rb", "  def self.parse(text)", "parse"),
            ("a.rs", "pub(crate) struct Parser {", "Parser"),
            ("a.rs", "static LIMIT: usize = 5;", "LIMIT"),
            ("a.go", "func (p *Parser) Parse(text string) error {", "Parse"),
            ("a.c", "static int parse(const char *text)", "parse"),
            ("a.c", "#define LIMIT 5", "LIMIT"),
            ("a.cpp", "void Parser::parse(int n) {", "parse"),
            ("Makefile", "CFLAGS := -O2", "CFLAGS"),
        ] {
            assert_eq!(defines(path, line).as_deref(), Some(name), "{path}: {line}");
        }
        for (path, line) in [
            ("a.ts", "export { parse } from \"./parse\""),
            ("a.ts", "  parse(text)"),
            ("a.ts", "if (parse(text)) {"),
            ("a.ts", "  if (x === parse) {"),
            ("a.py", "    return parse(text)"),
            ("a.rs", "use crate::parser::parse;"),
            ("a.c", "  return parse(text);"),
            ("a.c", "int parse(const char *text);"),
            ("a.ts", "int parse(text)"),
            ("a.py", "# def parse(text):"),
        ] {
            assert_eq!(defines(path, line), None, "{path}: {line}");
        }
    }
}
