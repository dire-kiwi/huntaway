//! HE-79: the Code tab's symbols, found by search as GitHub's search-based code navigation does: a name's uses are the
//! lines a word search (`git grep -w`) finds, and the ones that define it are those a definition pattern below matches
//! (`function N`, `class N`, `def N`, `fn N`, a method's `N(…) {`, a top-level `N = …`, a C function's `int N(…)`…).
//! They know no scopes and no types, so a local `const x` is a definition of every `x`, and a call that looks like a
//! definition is taken for one; what they gain is that they need no index, no parser and no grammar per language. Used
//! by the server (which of `git.symbol`'s hits define the name) and the UI (a file's outline, the word clicked).
//!
//! Offsets in a line (`word_at`'s, `occurrences`') are UTF-8 byte offsets, where the TypeScript's are UTF-16.

use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex, PoisonError};

use fancy_regex::Regex;
use serde::{Deserialize, Serialize};

use crate::js::{self, with_ws};

/// A name a symbol can have: letters, digits, `_` and `$`, not starting with a digit.
const NAME: &str = r"[\p{L}_$][\p{L}\p{N}_$]*";
/// Not a name's character, before it.
const BEFORE: &str = r"(?<![\p{L}\p{N}_$])";
/// Not a name's character, after it.
const AFTER: &str = r"(?![\p{L}\p{N}_$])";

static NAME_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(&format!("^{NAME}$")).expect("NAME"));
static WORD_CHAR: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[\p{L}\p{N}_$]$").expect("WORD_CHAR"));

/// Whether `c` is a name's character (a letter, a digit, `_` or `$`).
fn word_char(c: char) -> bool {
    c.is_ascii_alphanumeric()
        || c == '_'
        || c == '$'
        || (!c.is_ascii()
            && WORD_CHAR
                .is_match(c.encode_utf8(&mut [0; 4]))
                .unwrap_or(false))
}

/// Longer names than this (in UTF-16 code units) aren't looked up.
pub const MAX_SYMBOL_LENGTH: usize = 200;

/// Words reserved in nearly every language that has them, not symbols: clicking one looks nothing up (but after a `.`
/// or `::`, where it's a member's name: `Effect.catch`), and none is in an outline. A word that's a keyword in only some
/// languages (`type`, `match`, `of`, `from`, `register`, `delete`…) is a name like any other.
pub const KEYWORDS: &[&str] = &[
    "if",
    "else",
    "elif",
    "elsif",
    "for",
    "foreach",
    "while",
    "do",
    "switch",
    "case",
    "break",
    "continue",
    "return",
    "yield",
    "await",
    "async",
    "new",
    "typeof",
    "instanceof",
    "try",
    "catch",
    "except",
    "finally",
    "throw",
    "throws",
    "raise",
    "function",
    "class",
    "struct",
    "enum",
    "interface",
    "let",
    "const",
    "var",
    "static",
    "public",
    "private",
    "protected",
    "extends",
    "implements",
    "import",
    "export",
    "package",
    "namespace",
    "this",
    "super",
    "true",
    "false",
    "null",
    "nil",
    "None",
    "True",
    "False",
    "undefined",
    "void",
    "int",
    "char",
    "float",
    "double",
    "long",
    "short",
    "unsigned",
    "signed",
    "bool",
    "sizeof",
    "goto",
];

/// Whether `s` is one of `KEYWORDS`.
pub fn is_keyword(s: &str) -> bool {
    KEYWORDS.contains(&s)
}

/// Whether `s` is a name `git.symbol` looks up: a name's characters, not too long (a keyword too: the client decides).
pub fn is_name(s: &str) -> bool {
    !s.is_empty() && js::utf16_len(s) <= MAX_SYMBOL_LENGTH && NAME_RE.is_match(s).unwrap_or(false)
}

/// Whether `s` is a name worth looking up: a name, and not a keyword.
pub fn is_symbol_name(s: &str) -> bool {
    is_name(s) && !is_keyword(s)
}

/// The word `word_at` finds: its name, and where it starts (a byte offset in its line).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WordAt {
    pub name: String,
    pub start: usize,
}

/// The symbol name `offset` (a byte offset in `line`, moved back to a character's start) is in, and where it starts;
/// none for one that isn't. A keyword is one only as a member's name, after `.` or `::`.
pub fn word_at(line: &str, offset: usize) -> Option<WordAt> {
    let mut start = offset.min(line.len());
    while !line.is_char_boundary(start) {
        start -= 1;
    }
    let mut end = start;
    while let Some(c) = line[..start].chars().next_back().filter(|&c| word_char(c)) {
        start -= c.len_utf8();
    }
    while let Some(c) = line[end..].chars().next().filter(|&c| word_char(c)) {
        end += c.len_utf8();
    }
    let name = &line[start..end];
    let before = line[..start].trim_end_matches(js::is_ws);
    let member = before.ends_with('.') || before.ends_with("::");
    let ok = if member {
        is_name(name) && !name.starts_with(|c: char| c.is_ascii_digit())
    } else {
        is_symbol_name(name)
    };
    ok.then(|| WordAt {
        name: name.to_owned(),
        start,
    })
}

/// Where `name` is in `line` as a whole word (each start, a byte offset); `name` is a symbol name.
pub fn occurrences(line: &str, name: &str) -> Vec<usize> {
    if name.is_empty() {
        return Vec::new();
    }
    // A name is all a name's characters, so a match that isn't a whole word can't hide one that is.
    line.match_indices(name)
        .map(|(i, _)| i)
        .filter(|&i| {
            !line[..i].chars().next_back().is_some_and(word_char)
                && !line[i + name.len()..].chars().next().is_some_and(word_char)
        })
        .collect()
}

// A definition's keyword, then the name: `function`, `class`, `def`, `fn`, `type`, `const`, `let`… (Rust's `let mut`,
// Ruby's `def self.`), or C's `#define`.
const LEADS: &str = concat!(
    r"function\*?|class|interface|type|enum|namespace|module|struct|trait|union|def|fn|func|fun|object|record|protocol|typealias|",
    r"macro_rules!|defmodule|defp|defmacro|sub|proc|mod|let|const|var|val|#\s*define"
);
// What may come before a method's or field's name.
const MODIFIERS: &str = concat!(
    r"public|private|protected|internal|static|async|readonly|override|abstract|virtual|final|get|set|export|default|",
    r"declare|unsafe|extern|inline|pub(?:\([^)]*\))?"
);
// The words a C-like statement starts with: never a function's type.
const STATEMENTS: &str = concat!(
    "return|new|throw|else|await|yield|case|if|while|for|switch|catch|sizeof|delete|typeof|goto|do|echo|print|not|and|",
    "or|in|of"
);
/// C, C++, Objective-C, Java, C#: functions are their type, then their name.
const C_LIKE: &[&str] = &[
    "c", "h", "cc", "cpp", "cxx", "hpp", "hh", "hxx", "m", "mm", "java", "cs", "ino", "cu",
];

/// Lines that bring a name in from elsewhere rather than define it.
static IMPORT: LazyLock<Regex> = LazyLock::new(|| {
    let pattern = [
        r"^\s*(?:import|from|use|using|#\s*include|require|package|export\s*\{|export\s+\*|export\s+type\s*\{)",
        AFTER,
    ]
    .concat();
    Regex::new(&with_ws(&pattern)).expect("IMPORT")
});

/// Lines that are comments (but C's `#define`, `#if`…): what they name isn't defined there.
static COMMENT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&with_ws(
        r"^\s*(?://|/\*|\*|--|;|#(?!\s*define(?![A-Za-z0-9_])))",
    ))
    .expect("COMMENT")
});

/// A function's locals: `let`, `const`, `var` and `val`.
static LOCAL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&with_ws(r"^\s*(?:export\s+)?(?:let|const|var|val)\s")).expect("LOCAL")
});

struct Pattern {
    /// `@N` stands for the name.
    re: String,
    /// Only for C-like files (by extension); for every file when false.
    c_like: bool,
    /// Only on a line that isn't indented, in an outline (a function's locals aren't the file's symbols).
    outline_top: bool,
}

static PATTERNS: LazyLock<Vec<Pattern>> = LazyLock::new(|| {
    let any = |re: String| Pattern {
        re: with_ws(&re),
        c_like: false,
        outline_top: false,
    };
    vec![
        // `function N`, `class N`, `def N`, `fn N`, `type N`, `let mut N`, `def self.N`, `#define N`…
        any([BEFORE, "(?:", LEADS, r")\s+(?:mut\s+|self\.)?@N", AFTER].concat()),
        // Go's methods: `func (r *T) N(`.
        any(r"^\s*func\s*\([^)]*\)\s*@N\s*[\[(]".to_owned()),
        // A method: `N(…) {`, `async N<T>(a: A): B {`, with the parameters closed on the line (a call with a callback,
        // `N(() => {`, isn't).
        any([
            r"^\s*(?:(?:",
            MODIFIERS,
            r")\s+)*\*?@N\s*(?:<[^>]*>)?\s*\((?:[^()]|\([^()]*\))*\)\s*(?::\s*[^=;{}]+)?\{\s*$",
        ]
        .concat()),
        // A top-level assignment: Python's and the shell's globals, Make's variables.
        any(r"^@N\s*(?::[^=]*)?[:?]?=(?!=)".to_owned()),
        // A field with a modifier: `readonly N: …`, `private N = …`.
        any([r"^\s*(?:(?:", MODIFIERS, r")\s+)+@N\s*[?!]?\s*[:=]"].concat()),
        // C's (and Java's, C#'s) functions: `static int N(…`, `void Foo::N(…`, not a statement and not a prototype
        // (`;`).
        Pattern {
            re: with_ws(
                &[
                    r"^\s*(?!(?:",
                    STATEMENTS,
                    ")",
                    AFTER,
                    r")(?:[\p{L}\p{N}_$:<>\[\],.*&?]+\s+)+[*&]*(?:[\p{L}\p{N}_]+::)*@N\s*\([^;]*$",
                ]
                .concat(),
            ),
            c_like: true,
            outline_top: true,
        },
    ]
});

/// A file's extension (lowercase), or none.
fn ext_of(path: &str) -> String {
    let name = path.rfind('/').map_or(path, |i| &path[i + 1..]);
    match name.rfind('.') {
        Some(dot) if dot > 0 => name[dot + 1..].to_lowercase(),
        _ => String::new(),
    }
}

/// The patterns for the file at `path`, with their indexes in `PATTERNS`.
fn for_file(path: &str) -> impl Iterator<Item = (usize, &'static Pattern)> {
    let c_like = C_LIKE.contains(&ext_of(path).as_str());
    PATTERNS
        .iter()
        .enumerate()
        .filter(move |(_, p)| !p.c_like || c_like)
}

fn test(re: &Regex, line: &str) -> bool {
    re.is_match(line).unwrap_or(false)
}

/// `PATTERNS` for the names looked up lately (a name's hits are checked one line after another), so each is compiled
/// once: a few milliseconds each.
type Named = Arc<[Option<Regex>]>;
static NAMED_PATTERNS: LazyLock<Mutex<HashMap<String, Named>>> = LazyLock::new(Default::default);

fn named_patterns(name: &str) -> Named {
    let mut cache = NAMED_PATTERNS
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    if let Some(patterns) = cache.get(name) {
        return patterns.clone();
    }
    let n = fancy_regex::escape(name);
    let patterns: Named = PATTERNS
        .iter()
        .map(|p| Regex::new(&p.re.replacen("@N", &n, 1)).ok())
        .collect();
    if cache.len() >= 64 {
        cache.clear();
    }
    cache.insert(name.to_owned(), patterns.clone());
    patterns
}

/// Whether `line` (of the file at `path`) defines `name`, a symbol name.
pub fn defines_name(line: &str, name: &str, path: &str) -> bool {
    if test(&IMPORT, line) || test(&COMMENT, line) {
        return false;
    }
    let patterns = named_patterns(name);
    for_file(path).any(|(k, _)| patterns[k].as_ref().is_some_and(|re| test(re, line)))
}

/// A name a file defines: on which line (from 1), and how far in its line is (its indent, in characters).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutlineEntry {
    pub name: String,
    pub line: usize,
    pub depth: usize,
}

/// Files with more lines than this have no outline.
pub const MAX_OUTLINE_LINES: usize = 50_000;

/// `PATTERNS` with any name, the name captured.
static OUTLINE_PATTERNS: LazyLock<Vec<Regex>> = LazyLock::new(|| {
    PATTERNS
        .iter()
        .map(|p| {
            Regex::new(&p.re.replacen("@N", &format!("({NAME})"), 1)).expect("an outline pattern")
        })
        .collect()
});

/// The names a file defines, in order (a file's outline): the definition patterns with any name.
pub fn outline(text: &str, path: &str) -> Vec<OutlineEntry> {
    let lines: Vec<&str> = text.split('\n').collect();
    if lines.len() > MAX_OUTLINE_LINES {
        return Vec::new();
    }
    let patterns: Vec<(usize, &Pattern)> = for_file(path).collect();
    let mut out = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        let length = js::utf16_len(line);
        if length > 1000 || test(&IMPORT, line) || test(&COMMENT, line) {
            continue;
        }
        let depth = length - js::utf16_len(js::trim_start(line));
        for (k, p) in &patterns {
            if p.outline_top && depth > 0 {
                continue;
            }
            let Ok(Some(m)) = OUTLINE_PATTERNS[*k].captures(line) else {
                continue;
            };
            let Some(name) = m.get(1).map(|g| g.as_str()).filter(|n| is_symbol_name(n)) else {
                continue;
            };
            // A function's locals aren't the file's: `let`, `const`, `var` and `val` count at the top only.
            if depth > 0 && test(&LOCAL, line) {
                break;
            }
            out.push(OutlineEntry {
                name: name.to_owned(),
                line: i + 1,
                depth,
            });
            break;
        }
    }
    out
}

// HE-79: the Code tab's search-based symbols (packages/shared's symbols.test.ts).
#[cfg(test)]
mod tests {
    use super::*;

    fn word(name: &str, start: usize) -> Option<WordAt> {
        Some(WordAt {
            name: name.to_owned(),
            start,
        })
    }

    #[test]
    fn a_symbols_name_a_names_characters_not_a_keyword() {
        for s in ["foo", "Foo_bar", "$el", "_", "naïve", "x1"] {
            assert!(is_symbol_name(s), "{s}");
        }
        let long = "x".repeat(201);
        for s in [
            "",
            "1x",
            "a-b",
            "if",
            "return",
            "const",
            "a.b",
            long.as_str(),
        ] {
            assert!(!is_symbol_name(s), "{s}");
        }
        // Keywords of only some languages are names.
        for s in [
            "type", "match", "of", "from", "register", "delete", "select", "module", "default",
            "self",
        ] {
            assert!(is_symbol_name(s), "{s}");
        }
        // The server looks any name up; the client decides what's a keyword.
        assert!(is_name("if"));
        assert!(!is_name("a b"));
    }

    #[test]
    fn the_word_clicked_and_where_a_name_is_in_a_line() {
        let line = "  const fooBar = baz(fooBar.$x) // if";
        assert_eq!(word_at(line, 10), word("fooBar", 8));
        assert_eq!(word_at(line, 8), word("fooBar", 8));
        assert_eq!(word_at(line, 14), word("fooBar", 8));
        assert_eq!(word_at(line, 29), word("$x", 28));
        assert_eq!(word_at(line, 15), None);
        assert_eq!(word_at(line, 4), None, "a keyword");
        assert_eq!(word_at(line, line.len()), None, "a keyword at the end");
        assert_eq!(occurrences(line, "fooBar"), [8, 21]);
        // A member's name, a keyword elsewhere: `Option.match`, `Effect.catch`, `Foo::new`.
        assert_eq!(word_at("Option.match(x)", 9), word("match", 7));
        assert_eq!(word_at("  Effect.catch((e) => e)", 11), word("catch", 9));
        assert_eq!(word_at("Foo::new()", 6), word("new", 5));
        assert_eq!(word_at("} catch (e) {", 4), None);
        assert_eq!(
            occurrences("fooBarX fooBar_ $fooBar fooBar", "fooBar"),
            [24]
        );
        assert_eq!(occurrences("a $x b$x", "$x"), [2]);
        // Not in the TypeScript's tests: byte offsets past other scripts' letters.
        assert_eq!(word_at("é naïve", 5), word("naïve", 3));
        assert_eq!(occurrences("é naïve", "naïve"), [3]);
    }

    #[test]
    fn the_lines_that_define_a_name_in_each_language() {
        let defines = [
            ("a.ts", "export function parse(text: string) {", "parse"),
            ("a.ts", "export async function* parse() {", "parse"),
            ("a.ts", "export const parse = (s: string) => s", "parse"),
            ("a.ts", "  let parse = 1", "parse"),
            ("a.ts", "export class Parser extends Base {", "Parser"),
            ("a.ts", "export interface Parser {", "Parser"),
            ("a.ts", "export type Parser = string", "Parser"),
            ("a.ts", "enum Color {", "Color"),
            (
                "a.ts",
                "  async parse<T>(text: string): Promise<T> {",
                "parse",
            ),
            ("a.ts", "  private readonly parse = () => 1", "parse"),
            ("a.ts", "  readonly parse: (s: string) => number", "parse"),
            ("a.py", "def parse(text):", "parse"),
            ("a.py", "class Parser(Base):", "Parser"),
            ("a.py", "PARSER = Parser()", "PARSER"),
            ("a.rb", "  def self.parse(text)", "parse"),
            ("a.rs", "pub fn parse(text: &str) -> Ast {", "parse"),
            ("a.rs", "pub(crate) struct Parser {", "Parser"),
            ("a.rs", "    let mut parser = Parser::new();", "parser"),
            ("a.rs", "static LIMIT: usize = 5;", "LIMIT"),
            ("a.go", "func Parse(text string) (*Ast, error) {", "Parse"),
            (
                "a.go",
                "func (p *Parser) Parse(text string) error {",
                "Parse",
            ),
            ("a.go", "type Parser struct {", "Parser"),
            ("a.c", "static int parse(const char *text)", "parse"),
            ("a.c", "#define LIMIT 5", "LIMIT"),
            (
                "a.cpp",
                "void Parser::parse(const std::string& text) {",
                "parse",
            ),
            (
                "A.java",
                "  public static Ast parse(String text) {",
                "parse",
            ),
            ("Makefile", "CFLAGS := -O2", "CFLAGS"),
            ("a.sh", "LIMIT=5", "LIMIT"),
        ];
        for (path, line, name) in defines {
            assert!(defines_name(line, name, path), "{path}: {line}");
        }
        let uses = [
            ("a.ts", "import { parse } from \"./parse\"", "parse"),
            ("a.ts", "export { parse } from \"./parse\"", "parse"),
            ("a.ts", "  const ast = parse(text)", "parse"),
            ("a.ts", "  describe(\"parse\", () => {", "describe"),
            ("a.ts", "  parse(text)", "parse"),
            ("a.ts", "if (parse(text)) {", "parse"),
            ("a.ts", "  if (x === parse) {", "parse"),
            ("a.ts", "  parse = other", "parse"),
            ("a.py", "    return parse(text)", "parse"),
            ("a.py", "from parser import parse", "parse"),
            ("a.rs", "use crate::parser::parse;", "parse"),
            ("a.c", "  return parse(text);", "parse"),
            ("a.c", "int parse(const char *text);", "parse"),
            ("a.c", "#include \"parse.h\"", "parse"),
            ("a.ts", "int parse(text)", "parse"),
            ("a.ts", "// export function parse(text) {", "parse"),
            ("a.ts", " * class Parser {", "Parser"),
            ("a.py", "# def parse(text):", "parse"),
        ];
        for (path, line, name) in uses {
            assert!(!defines_name(line, name, path), "{path}: {line}");
        }
    }

    #[test]
    fn a_files_outline_its_definitions_but_not_a_functions_locals() {
        let text = [
            "import { x } from \"y\"",
            "// const notThis = 1",
            "export const LIMIT = 5",
            "export class Parser {",
            "  private readonly depth = 0",
            "  parse(text: string): Ast {",
            "    const ast = make()",
            "    if (ast) {",
            "      return ast",
            "    }",
            "  }",
            "}",
            "function helper() {}",
            "export function register(a) {",
            "export const match = 1",
        ]
        .join("\n");
        let entries: Vec<(String, usize, usize)> = outline(&text, "a.ts")
            .into_iter()
            .map(|e| (e.name, e.line, e.depth))
            .collect();
        let want = [
            ("LIMIT", 3, 0),
            ("Parser", 4, 0),
            ("depth", 5, 2),
            ("parse", 6, 2),
            ("helper", 13, 0),
            ("register", 14, 0),
            ("match", 15, 0),
        ]
        .map(|(n, l, d)| (n.to_owned(), l, d));
        assert_eq!(entries, want);
        let names: Vec<String> = outline(
            "static int parse(void)\n{\n  int n = 0;\n  return n;\n}\n",
            "a.c",
        )
        .into_iter()
        .map(|e| e.name)
        .collect();
        assert_eq!(names, ["parse"]);
    }
}
