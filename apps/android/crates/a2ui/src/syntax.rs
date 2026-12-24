//! Express's grammar: a source as its statements, or where and why it isn't one. The words of an error are those of the
//! parser it is ported from, which ANTLR generated: agents have the rules for that one.

use std::sync::LazyLock;

use indexmap::{IndexMap, IndexSet};
use regex::{Captures, Regex};
use serde_json::{Number, Value};

/// A value as it is written.
#[derive(Clone, Debug, PartialEq)]
pub enum Node {
    Null,
    Bool(bool),
    Number(f64),
    Text(String),
    List(Vec<Node>),
    Map(IndexMap<String, Node>),
    /// `$/a/b`, without the dollar.
    Path(String),
    /// `?name(…)`.
    Check {
        name: String,
        args: Vec<Node>,
    },
    Call(Call),
    Variable(String),
    /// `_`: an argument left out.
    Skipped,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Call {
    pub name: String,
    pub args: Vec<Node>,
    pub named: IndexMap<String, Node>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Statement {
    Value(Node),
    /// `name = value` or `$/path = value` (the target with its dollar).
    Assign(String, Node),
}

/// A whole number as an integer, as JavaScript writes it.
pub fn number(n: f64) -> Value {
    if n.fract() == 0.0 && n.abs() < 9_007_199_254_740_992.0 {
        return Value::from(n as i64);
    }
    Number::from_f64(n).map_or(Value::Null, Value::Number)
}

pub struct Fault {
    pub line: usize,
    pub column: usize,
    pub message: String,
    /// The characters make no token, rather than the tokens no statement.
    pub lexer: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Equals,
    Open,
    Comma,
    Close,
    MapOpen,
    MapClose,
    Colon,
    CallOpen,
    CallClose,
    Skip,
    Null,
    RawTriple,
    Triple,
    Raw,
    Standard,
    Path,
    Check,
    Number,
    Boolean,
    Name,
    End,
}

struct Token {
    kind: Kind,
    text: String,
    line: usize,
    column: usize,
}

const VALUES: &str = "'[', '{', '_', 'null', RAW_TRIPLE_STRING, TRIPLE_STRING, RAW_STRING, STANDARD_STRING, PATH, CHECK, NUMBER, BOOLEAN, IDENTIFIER";
/// What a value can start with and a closing bracket, in the order the tokens are declared in.
const IN_LIST: &str = "'[', ']', '{', '_', 'null', RAW_TRIPLE_STRING, TRIPLE_STRING, RAW_STRING, STANDARD_STRING, PATH, CHECK, NUMBER, BOOLEAN, IDENTIFIER";
const IN_CALL: &str = "'[', '{', ')', '_', 'null', RAW_TRIPLE_STRING, TRIPLE_STRING, RAW_STRING, STANDARD_STRING, PATH, CHECK, NUMBER, BOOLEAN, IDENTIFIER";
const IN_MAP: &str = "'}', RAW_TRIPLE_STRING, TRIPLE_STRING, RAW_STRING, STANDARD_STRING, IDENTIFIER";
const KEYS: &str = "RAW_TRIPLE_STRING, TRIPLE_STRING, RAW_STRING, STANDARD_STRING, IDENTIFIER";

impl Kind {
    fn is_string(self) -> bool {
        matches!(self, Kind::RawTriple | Kind::Triple | Kind::Raw | Kind::Standard)
    }

    fn starts_value(self) -> bool {
        self.is_string()
            || matches!(self, Kind::Open | Kind::MapOpen | Kind::Skip | Kind::Null | Kind::Path | Kind::Check | Kind::Number | Kind::Boolean | Kind::Name)
    }
}

/// The statements of a source.
pub fn parse(source: &str) -> Result<Vec<Statement>, Fault> {
    let source = normalize(source);
    let (tokens, faults) = lex(&source);
    let mut parser = Parser { tokens, at: 0, depth: 0 };
    let first = |faults: Vec<(usize, Fault)>| faults.into_iter().next().map(|(_, f)| f);
    match parser.program() {
        // The tokens are read as the parser asks for them, one ahead: a fault among those it had read came first.
        Err(fault) => {
            let read = parser.at + 1;
            Err(first(faults.into_iter().filter(|(before, _)| *before <= read).collect()).unwrap_or(fault))
        }
        Ok(statements) => first(faults).map_or(Ok(statements), Err),
    }
}

/// The tokens of a source, and what made none, each with the number of tokens before it.
fn lex(source: &str) -> (Vec<Token>, Vec<(usize, Fault)>) {
    let chars: Vec<char> = source.chars().collect();
    let (mut tokens, mut faults): (Vec<Token>, Vec<(usize, Fault)>) = (Vec::new(), Vec::new());
    let (mut line, mut column, mut i) = (1, 0, 0);
    while i < chars.len() {
        let (kind, end) = scan(&chars, i);
        let text: String = chars[i..end].iter().collect();
        match kind {
            Scanned::Token(kind) => tokens.push(Token { kind, text: text.clone(), line, column }),
            Scanned::Nothing => {}
            Scanned::Fault => faults.push((tokens.len(), Fault { line, column, message: format!("token recognition error at: '{text}'"), lexer: true })),
        }
        match text.rfind('\n') {
            Some(n) => {
                line += text.matches('\n').count();
                column = text[n + 1..].chars().count();
            }
            None => column += end - i,
        }
        i = end;
    }
    tokens.push(Token { kind: Kind::End, text: "<EOF>".to_string(), line, column });
    (tokens, faults)
}

enum Scanned {
    Token(Kind),
    Nothing,
    Fault,
}

/// The token at `i`, and where it ends.
fn scan(c: &[char], i: usize) -> (Scanned, usize) {
    let at = |j: usize| c.get(j).copied().unwrap_or('\0');
    let word = |mut j: usize| {
        while j < c.len() && (c[j].is_alphanumeric() || c[j] == '_') {
            j += 1;
        }
        j
    };
    // What didn't come to anything, with the character it stopped at.
    let fault = |j: usize| (Scanned::Fault, (j + 1).min(c.len()));
    let one = |kind: Kind| (Scanned::Token(kind), i + 1);
    match c[i] {
        ' ' | '\t' | '\r' | '\n' | ';' => (Scanned::Nothing, i + 1),
        '=' => one(Kind::Equals),
        '[' => one(Kind::Open),
        ',' => one(Kind::Comma),
        ']' => one(Kind::Close),
        '{' => one(Kind::MapOpen),
        '}' => one(Kind::MapClose),
        ':' => one(Kind::Colon),
        '(' => one(Kind::CallOpen),
        ')' => one(Kind::CallClose),
        '#' => (Scanned::Nothing, line_end(c, i)),
        '/' if at(i + 1) == '/' => (Scanned::Nothing, line_end(c, i)),
        '/' if at(i + 1) == '*' => match (i + 2..c.len()).find(|j| c[*j] == '*' && at(j + 1) == '/') {
            Some(j) => (Scanned::Nothing, j + 2),
            None => (Scanned::Fault, c.len()),
        },
        '"' => string(c, i, false).unwrap_or((Scanned::Fault, c.len())),
        'r' | 'R' if at(i + 1) == '"' && string(c, i + 1, true).is_some() => string(c, i + 1, true).unwrap_or(one(Kind::Name)),
        '$' => {
            let mut j = i + 1;
            while j < c.len() && (c[j].is_ascii_alphanumeric() || matches!(c[j], '_' | '/')) {
                j += 1;
            }
            (Scanned::Token(Kind::Path), j)
        }
        '?' if at(i + 1).is_alphabetic() || at(i + 1) == '_' => (Scanned::Token(Kind::Check), word(i + 1)),
        '+' | '-' | '.' | '0'..='9' => {
            let start = if matches!(c[i], '+' | '-') { i + 1 } else { i };
            let digits = |mut j: usize| {
                while at(j).is_ascii_digit() {
                    j += 1;
                }
                j
            };
            let mut j = digits(start);
            if at(j) == '.' {
                let after = digits(j + 1);
                if j == start && after == j + 1 {
                    return fault(j + 1);
                }
                j = after;
            } else if j == start {
                return fault(j);
            }
            if matches!(at(j), 'e' | 'E') {
                let from = if matches!(at(j + 1), '+' | '-') { j + 2 } else { j + 1 };
                let after = digits(from);
                if after > from {
                    j = after;
                }
            }
            (Scanned::Token(Kind::Number), j)
        }
        '/' | '?' => fault(i + 1),
        ch if ch.is_alphabetic() || ch == '_' => {
            let end = word(i);
            let text: String = c[i..end].iter().collect();
            let kind = match text.as_str() {
                "_" => Kind::Skip,
                "null" => Kind::Null,
                "true" | "false" => Kind::Boolean,
                _ => Kind::Name,
            };
            (Scanned::Token(kind), end)
        }
        _ => (Scanned::Fault, i + 1),
    }
}

fn line_end(c: &[char], i: usize) -> usize {
    (i..c.len()).find(|j| matches!(c[*j], '\n' | '\r')).unwrap_or(c.len())
}

/// The string whose first quote is at `i`, or `None` when it doesn't end.
fn string(c: &[char], i: usize, raw: bool) -> Option<(Scanned, usize)> {
    let quotes = |j: usize| c[j.min(c.len())..].starts_with(&['"', '"', '"']);
    if quotes(i) {
        let mut j = i + 3;
        while j < c.len() {
            if !raw && c[j] == '\\' {
                j += 2;
            } else if quotes(j) {
                return Some((Scanned::Token(if raw { Kind::RawTriple } else { Kind::Triple }), j + 3));
            } else {
                j += 1;
            }
        }
    }
    let mut j = i + 1;
    while j < c.len() {
        match c[j] {
            '"' => return Some((Scanned::Token(if raw { Kind::Raw } else { Kind::Standard }), j + 1)),
            '\\' if !raw => j += 2,
            '\n' | '\r' if raw => return None,
            _ => j += 1,
        }
    }
    None
}

/// How many values may stand in each other: they are walked with a call for each, and the stack has an end. A drawing has
/// at most 50 components in each other, each a call, in a list, in a map at most.
pub const DEEPEST: usize = 160;

struct Parser {
    tokens: Vec<Token>,
    at: usize,
    /// How many values are around the one at hand.
    depth: usize,
}

/// A statement whose number is out of range is left out, as the original does with one its visitor throws on.
#[derive(Default)]
struct Seen {
    out_of_range: bool,
}

impl Parser {
    fn kind(&self, ahead: usize) -> Kind {
        self.tokens.get(self.at + ahead).map_or(Kind::End, |t| t.kind)
    }

    fn take(&mut self) -> String {
        let text = self.tokens[self.at].text.clone();
        if self.kind(0) != Kind::End {
            self.at += 1;
        }
        text
    }

    fn fault<T>(&self, ahead: usize, message: String) -> Result<T, Fault> {
        let token = &self.tokens[(self.at + ahead).min(self.tokens.len() - 1)];
        Err(Fault { line: token.line, column: token.column, message, lexer: false })
    }

    fn shown(&self) -> String {
        self.tokens[self.at].text.replace('\n', "\\n").replace('\r', "\\r").replace('\t', "\\t")
    }

    /// The token isn't one of `expecting`. Taken alone, it is one too many: when what follows it would do.
    fn unexpected<T>(&self, extra: bool, expecting: &str) -> Result<T, Fault> {
        let set = if expecting.contains(", ") { format!("{{{expecting}}}") } else { expecting.to_string() };
        self.fault(0, format!("{} input '{}' expecting {set}", if extra { "extraneous" } else { "mismatched" }, self.shown()))
    }

    fn program(&mut self) -> Result<Vec<Statement>, Fault> {
        let mut out = Vec::new();
        let mut any = false;
        while self.kind(0) != Kind::End {
            if !self.kind(0).starts_value() {
                let extra = any || self.kind(1) == Kind::End || self.kind(1).starts_value();
                return self.unexpected(extra, &format!("<EOF>, {VALUES}"));
            }
            any = true;
            let mut seen = Seen::default();
            let assigns = matches!(self.kind(0), Kind::Name | Kind::Path) && self.kind(1) == Kind::Equals;
            let statement = if assigns {
                let target = self.take();
                self.take();
                Statement::Assign(target, self.value(&mut seen)?)
            } else {
                Statement::Value(self.value(&mut seen)?)
            };
            if !seen.out_of_range {
                out.push(statement);
            }
        }
        Ok(out)
    }

    fn value(&mut self, seen: &mut Seen) -> Result<Node, Fault> {
        if self.depth >= DEEPEST {
            return self.fault(0, format!("values are nested more than {DEEPEST} deep"));
        }
        self.depth += 1;
        let value = self.one(seen);
        self.depth -= 1;
        value
    }

    fn one(&mut self, seen: &mut Seen) -> Result<Node, Fault> {
        let kind = self.kind(0);
        Ok(match kind {
            Kind::Open => {
                self.take();
                Node::List(self.list(Kind::Close, "']'", IN_LIST, seen, |p, seen| p.value(seen))?)
            }
            Kind::MapOpen => {
                self.take();
                let entries = self.list(Kind::MapClose, "'}'", IN_MAP, seen, Parser::entry)?;
                Node::Map(entries.into_iter().fold(IndexMap::new(), |mut map, (k, v)| {
                    map.insert(k, v);
                    map
                }))
            }
            Kind::Path => Node::Path(self.take()[1..].to_string()),
            Kind::Check => {
                let name = self.take()[1..].to_string();
                let mut args = Vec::new();
                if self.kind(0) == Kind::CallOpen {
                    self.take();
                    args = self.list(Kind::CallClose, "')'", IN_CALL, seen, |p, seen| p.value(seen))?;
                }
                Node::Check { name, args }
            }
            Kind::Name if self.kind(1) == Kind::CallOpen => {
                let name = self.take();
                self.take();
                let mut call = Call { name, args: Vec::new(), named: IndexMap::new() };
                for (key, value) in self.list(Kind::CallClose, "')'", IN_CALL, seen, Parser::argument)? {
                    match key {
                        Some(key) => _ = call.named.insert(key, value),
                        None => call.args.push(value),
                    }
                }
                Node::Call(call)
            }
            Kind::Name => Node::Variable(self.take()),
            Kind::Skip => {
                self.take();
                Node::Skipped
            }
            Kind::Null => {
                self.take();
                Node::Null
            }
            Kind::Boolean => Node::Bool(self.take() == "true"),
            Kind::Number => {
                let n: f64 = self.take().trim_start_matches('+').parse().unwrap_or(f64::INFINITY);
                seen.out_of_range |= !n.is_finite();
                Node::Number(n)
            }
            _ if kind.is_string() => Node::Text(self.string(kind)),
            _ => return self.unexpected(self.kind(1).starts_value(), VALUES),
        })
    }

    fn string(&mut self, kind: Kind) -> String {
        let text = self.take();
        match kind {
            Kind::RawTriple => text[4..text.len() - 3].to_string(),
            Kind::Raw => text[2..text.len() - 1].to_string(),
            Kind::Triple => unescape(&text[3..text.len() - 3]),
            _ => unescape(text[1..text.len() - 1].trim_matches(['\n', '\r'])),
        }
    }

    fn entry(&mut self, seen: &mut Seen) -> Result<(String, Node), Fault> {
        let kind = self.kind(0);
        let key = match kind {
            Kind::Name => self.take(),
            _ if kind.is_string() => self.string(kind),
            _ => return self.unexpected(false, KEYS),
        };
        if self.kind(0) != Kind::Colon {
            if self.kind(1) != Kind::Colon && self.kind(0).starts_value() {
                return self.fault(0, format!("missing ':' at '{}'", self.shown()));
            }
            return self.unexpected(self.kind(1) == Kind::Colon, "':'");
        }
        self.take();
        Ok((key, self.value(seen)?))
    }

    fn argument(&mut self, seen: &mut Seen) -> Result<(Option<String>, Node), Fault> {
        if self.kind(0) == Kind::Name && self.kind(1) == Kind::Equals {
            let name = self.take();
            self.take();
            return Ok((Some(name), self.value(seen)?));
        }
        Ok((None, self.value(seen)?))
    }

    /// What is between a bracket (taken already) and its `close`, which it takes: items with commas between them, and
    /// one after the last if they like.
    fn list<T>(
        &mut self,
        close: Kind,
        shown: &str,
        first: &str,
        seen: &mut Seen,
        item: fn(&mut Parser, &mut Seen) -> Result<T, Fault>,
    ) -> Result<Vec<T>, Fault> {
        let starts = |kind: Kind| if close == Kind::MapClose { kind == Kind::Name || kind.is_string() } else { kind.starts_value() };
        let mut out = Vec::new();
        if self.kind(0) == close {
            self.take();
            return Ok(out);
        }
        if !starts(self.kind(0)) {
            let next = self.kind(1);
            return self.unexpected(starts(next) || next == close, first);
        }
        out.push(item(self, seen)?);
        loop {
            match self.kind(0) {
                kind if kind == close => {
                    self.take();
                    return Ok(out);
                }
                Kind::Comma if starts(self.kind(1)) => {
                    self.take();
                    out.push(item(self, seen)?);
                }
                Kind::Comma if self.kind(1) == close => _ = self.take(),
                Kind::Comma => {
                    let next = self.tokens.get(self.at + 1).map_or("", |t| &t.text);
                    return self.fault(1, format!("no viable alternative at input ',{next}'"));
                }
                _ => {
                    let extra = out.len() > 1 || self.kind(1) == Kind::Comma || self.kind(1) == close;
                    return self.unexpected(extra, &format!("',', {shown}"));
                }
            }
        }
    }
}

fn unescape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some('t') => out.push('\t'),
            Some(c @ ('\\' | '"')) => out.push(c),
            Some(c) => out.extend(['\\', c]),
            None => out.push('\\'),
        }
    }
    out
}

fn regex(pattern: &str) -> Regex {
    Regex::new(pattern).expect("a pattern of the crate's own")
}

/// Strings and comments, which are kept as they are, and `--` comments (the second group), which become `//` ones.
static KEPT: LazyLock<Regex> =
    LazyLock::new(|| regex(r#"([rR]"""(?s:.*?)"""|[rR]"[^\r\n"]*"|"""(?s:\\.|[^\\])*?"""|"(?s:\\.|[^\\])*?"|(?:#|//)[^\r\n]*|/\*(?s:.*?)\*/)|--([^\r\n]*)"#));
static DECLARED: LazyLock<Regex> = LazyLock::new(|| regex(r"(?m)^[ \t]*([a-zA-Z_][a-zA-Z0-9_]*)[ \t]*="));
static SPLIT_NAME: LazyLock<Regex> = LazyLock::new(|| regex(r"(?m)^([ \t]*[a-zA-Z_][a-zA-Z0-9_]*)[ \t]*(\r?\n)[ \t]*([a-zA-Z0-9_]+)"));
static SPLIT_PATH: LazyLock<Regex> = LazyLock::new(|| regex(r"(\$[a-zA-Z0-9_/]*/)[ \t]*(\r?\n)[ \t]*([a-zA-Z0-9_/]+)"));
static SPLIT_ARGUMENT: LazyLock<Regex> = LazyLock::new(|| regex(r"([(\[,:=][ \t]*\r?\n?[ \t]*)([a-zA-Z_][a-zA-Z0-9_]*)[ \t]*(\r?\n)[ \t]*([a-zA-Z0-9_]+)"));

/// Whether `text` goes on with a single `=`.
fn assigned(text: &str) -> bool {
    text.trim_start_matches([' ', '\t']).strip_prefix('=').is_some_and(|rest| !rest.starts_with('='))
}

/// The matches of `pattern` after which `ahead` holds of the rest of the text.
fn matches<'t>(pattern: &Regex, text: &'t str, ahead: impl Fn(&str) -> bool) -> Vec<Captures<'t>> {
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(found) = pattern.captures_at(text, from) {
        let whole = found.get(0).expect("a match");
        if ahead(&text[whole.end()..]) {
            from = whole.end();
            out.push(found);
        } else {
            from = whole.start() + text[whole.start()..].chars().next().map_or(1, char::len_utf8);
        }
    }
    out
}

fn replace(pattern: &Regex, text: &str, ahead: impl Fn(&str) -> bool, with: impl Fn(&Captures, &str) -> Option<String>) -> String {
    let mut out = String::with_capacity(text.len());
    let mut from = 0;
    for found in matches(pattern, text, ahead) {
        let whole = found.get(0).expect("a match");
        out.push_str(&text[from..whole.start()]);
        match with(&found, &text[whole.end()..]) {
            Some(new) => out.push_str(&new),
            None => out.push_str(whole.as_str()),
        }
        from = whole.end();
    }
    out + &text[from..]
}

/// The source with its `--` comments as `//` ones, and with a name or a path that a model broke over two lines put back
/// together where it can only be that.
fn normalize(source: &str) -> String {
    let mut parts: Vec<(bool, String)> = Vec::new();
    let mut from = 0;
    for found in KEPT.captures_iter(source) {
        let whole = found.get(0).expect("a match");
        if whole.start() > from {
            parts.push((false, source[from..whole.start()].to_string()));
        }
        parts.push((true, found.get(1).map_or_else(|| format!("//{}", &found[2]), |kept| kept.as_str().to_string())));
        from = whole.end();
    }
    if from < source.len() {
        parts.push((false, source[from..].to_string()));
    }
    if !parts.iter().any(|(kept, text)| !kept && (SPLIT_NAME.is_match(text) || SPLIT_PATH.is_match(text) || SPLIT_ARGUMENT.is_match(text))) {
        return parts.into_iter().map(|(_, text)| text).collect();
    }

    // How deep in brackets each byte of the code is.
    let mut depth = 0usize;
    let depths: Vec<Vec<usize>> = parts
        .iter()
        .map(|(kept, text)| {
            let code: &[u8] = if *kept { b"" } else { text.as_bytes() };
            let each = |b: &u8| {
                let at = depth;
                match b {
                    b'(' | b'[' | b'{' => depth += 1,
                    b')' | b']' | b'}' => depth = depth.saturating_sub(1),
                    _ => {}
                }
                at
            };
            code.iter().map(each).collect()
        })
        .collect();
    let split = |part: usize| {
        let found = matches(&SPLIT_NAME, &parts[part].1, assigned);
        found.into_iter().filter(|m| depths[part][m.get(0).map_or(0, |w| w.start())] == 0).collect::<Vec<_>>()
    };
    let code: Vec<usize> = (0..parts.len()).filter(|i| !parts[*i].0).collect();
    let mut direct: IndexSet<String> = IndexSet::new();
    for &part in &code {
        let second: Vec<usize> = split(part).iter().filter_map(|m| m.get(3).map(|g| g.start())).collect();
        for found in matches(&DECLARED, &parts[part].1, |rest| !rest.starts_with('=')) {
            let name = found.get(1).expect("a name");
            if depths[part][name.start()] == 0 && !second.contains(&name.start()) {
                direct.insert(name.as_str().to_string());
            }
        }
    }
    let mut declared = direct.clone();
    for &part in &code {
        for found in split(part) {
            if !direct.contains(found[1].trim()) && !direct.contains(&found[3]) {
                declared.insert(format!("{}{}", found[1].trim(), &found[3]));
            }
        }
    }
    let name = |text: &str| !text.starts_with(|c: char| c.is_ascii_digit()) && !text.contains('/');
    parts
        .iter()
        .map(|(kept, text)| {
            if *kept {
                return text.clone();
            }
            let text = replace(&SPLIT_PATH, text, |_| true, |m, rest| (!(name(&m[3]) && assigned(rest))).then(|| format!("{}{}{}", &m[1], &m[3], &m[2])));
            let text = replace(&SPLIT_NAME, &text, assigned, |m, _| {
                (!direct.contains(m[1].trim()) && !direct.contains(&m[3])).then(|| format!("{}{}{}", &m[1], &m[3], &m[2]))
            });
            let ends = |rest: &str| {
                rest.trim_start_matches([' ', '\t']).starts_with([',', ')', ']', '}']) || rest[..rest.len() - rest.trim_start().len()].contains('\n')
            };
            replace(&SPLIT_ARGUMENT, &text, ends, |m, _| {
                let joined = format!("{}{}", &m[2], &m[4]);
                (declared.contains(&joined) && !declared.contains(&m[2]) && !declared.contains(&m[4])).then(|| format!("{}{joined}{}", &m[1], &m[3]))
            })
        })
        .collect()
}
