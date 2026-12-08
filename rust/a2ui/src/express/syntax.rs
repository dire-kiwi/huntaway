//! A2UI Express's syntax (`@a2ui/agent` 0.1, inference-formats/express/visitor.js and the ANTLR grammar it runs):
//! the source normalisation, the lexer, and a recursive-descent parser in place of the ANTLR one, which reports the
//! first syntax error with ANTLR's words (`mismatched input … expecting …`, `extraneous input …`, `missing … at …`,
//! `no viable alternative at input …`, `token recognition error at: …`), at its line and column. Only the first error
//! matters: the compiler stops at it.
//!
//! The grammar (reconstructed from the generated parser):
//!
//! ```text
//! program:    statement* EOF
//! statement:  assignment | expression
//! assignment: (IDENTIFIER | PATH) '=' expression
//! expression: array | map | PATH | check | call | variable | literal
//! array:      '[' (expression (',' expression)* ','?)? ']'
//! map:        '{' (map_entry (',' map_entry)* ','?)? '}'
//! map_entry:  (IDENTIFIER | string) ':' expression
//! check:      CHECK ('(' (expression (',' expression)* ','?)? ')')?
//! call:       IDENTIFIER '(' (arg (',' arg)* ','?)? ')'
//! arg:        IDENTIFIER '=' expression | expression
//! variable:   IDENTIFIER | '_'
//! literal:    string | NUMBER | BOOLEAN | 'null'
//! ```

/// A value of the Express AST, as the TypeScript visitor builds it.
#[derive(Debug, Clone, PartialEq)]
pub enum Node {
    Null,
    Bool(bool),
    Number(f64),
    String(String),
    Array(Vec<Node>),
    /// `{k: v}`, in the order a JavaScript object keeps its keys (see [`js_insert`]).
    Map(Vec<(String, Node)>),
    /// `$/a/b`, without the `$`.
    Path(String),
    Check {
        name: String,
        args: Vec<Node>,
    },
    Call {
        name: String,
        args: Vec<Node>,
        kwargs: Vec<(String, Node)>,
    },
    Variable(String),
    /// `_`.
    Skipped,
}

/// A statement: `target = value`, or an expression on its own.
#[derive(Debug, Clone, PartialEq)]
pub enum Statement {
    Assign(String, Node),
    Expr(Node),
}

/// The first syntax error: its line (from 1), column (code points, from 0), ANTLR's message, and whether the lexer
/// reported it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyntaxError {
    pub line: usize,
    pub column: usize,
    pub message: String,
    pub lexer: bool,
}

/// Whether `key` is a JavaScript array index ("0", "17"), which an object keeps before its other keys.
pub fn is_array_index(key: &str) -> bool {
    !key.is_empty()
        && key.bytes().all(|b| b.is_ascii_digit())
        && (key == "0" || !key.starts_with('0'))
        && key.parse::<u64>().is_ok_and(|n| n < u32::MAX as u64)
}

/// Sets `key` in an ordered list of entries as a JavaScript object does: an existing key keeps its place, an array
/// index goes among the others in numeric order before the rest, any other key goes last.
pub fn js_insert<V>(entries: &mut Vec<(String, V)>, key: String, value: V) {
    if let Some(slot) = entries.iter_mut().find(|(k, _)| *k == key) {
        slot.1 = value;
        return;
    }
    if is_array_index(&key) {
        let n: u64 = key.parse().unwrap_or(0);
        let at = entries
            .iter()
            .position(|(k, _)| !is_array_index(k) || k.parse::<u64>().unwrap_or(0) > n)
            .unwrap_or(entries.len());
        entries.insert(at, (key, value));
    } else {
        entries.push((key, value));
    }
}

// The source normalisation (`normalizeExpressSource`): `--` comments become `//`, and an identifier or a data path
// that a model split across a line break is joined again. Strings and comments are left alone.

fn is_ident_ascii(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

fn is_ident_ascii_start(c: char) -> bool {
    c.is_ascii_alphabetic() || c == '_'
}

/// The token of `SQL_COMMENT_OR_TOKEN_REGEX` at `p` (in chars): its end, and for a `--` comment its text after `--`.
fn token_at(s: &[char], p: usize) -> Option<(usize, Option<String>)> {
    let n = s.len();
    let at = |i: usize, t: &str| t.chars().enumerate().all(|(k, c)| s.get(i + k) == Some(&c));
    let raw = matches!(s[p], 'r' | 'R');
    // [rR]"""[\s\S]*?"""
    if raw && at(p + 1, "\"\"\"") {
        let mut i = p + 4;
        while i + 3 <= n {
            if at(i, "\"\"\"") {
                return Some((i + 3, None));
            }
            i += 1;
        }
    }
    // [rR]"[^\r\n"]*"
    if raw && s.get(p + 1) == Some(&'"') {
        let mut i = p + 2;
        while i < n && !matches!(s[i], '\r' | '\n' | '"') {
            i += 1;
        }
        if i < n && s[i] == '"' {
            return Some((i + 1, None));
        }
    }
    // """(?:\\[\s\S]|[^\\])*?"""
    if at(p, "\"\"\"") {
        let mut i = p + 3;
        while i < n {
            if at(i, "\"\"\"") {
                return Some((i + 3, None));
            }
            i += if s[i] == '\\' {
                if i + 1 < n { 2 } else { n }
            } else {
                1
            };
        }
    }
    // "(?:\\[\s\S]|[^\\])*?"
    if s[p] == '"' {
        let mut i = p + 1;
        while i < n {
            if s[i] == '"' {
                return Some((i + 1, None));
            }
            if s[i] == '\\' {
                if i + 1 >= n {
                    break;
                }
                i += 2;
            } else {
                i += 1;
            }
        }
    }
    // (?:#|\/\/)[^\r\n]*
    if s[p] == '#' || at(p, "//") {
        let mut i = p + 1;
        while i < n && !matches!(s[i], '\r' | '\n') {
            i += 1;
        }
        return Some((i, None));
    }
    // \/\*[\s\S]*?\*\/
    if at(p, "/*") {
        let mut i = p + 2;
        while i + 2 <= n {
            if at(i, "*/") {
                return Some((i + 2, None));
            }
            i += 1;
        }
    }
    // --([^\r\n]*)
    if at(p, "--") {
        let mut i = p + 2;
        while i < n && !matches!(s[i], '\r' | '\n') {
            i += 1;
        }
        return Some((i, Some(s[p + 2..i].iter().collect())));
    }
    None
}

/// `^` of a multiline JavaScript regex: the text's start or just after a line terminator.
fn line_start(s: &[char], i: usize) -> bool {
    i == 0 || matches!(s[i - 1], '\n' | '\r' | '\u{2028}' | '\u{2029}')
}

fn skip_blanks(s: &[char], mut i: usize) -> usize {
    while i < s.len() && matches!(s[i], ' ' | '\t') {
        i += 1;
    }
    i
}

fn ident_end(s: &[char], i: usize) -> Option<usize> {
    if i < s.len() && is_ident_ascii_start(s[i]) {
        let mut j = i + 1;
        while j < s.len() && is_ident_ascii(s[j]) {
            j += 1;
        }
        Some(j)
    } else {
        None
    }
}

fn newline_end(s: &[char], i: usize) -> Option<usize> {
    if s.get(i) == Some(&'\r') && s.get(i + 1) == Some(&'\n') {
        Some(i + 2)
    } else if s.get(i) == Some(&'\n') {
        Some(i + 1)
    } else {
        None
    }
}

/// `[ \t]*=(?!=)` at `i`.
fn assign_follows(s: &[char], i: usize) -> bool {
    let j = skip_blanks(s, i);
    s.get(j) == Some(&'=') && s.get(j + 1) != Some(&'=')
}

/// A match of `SPLIT_LHS_REGEX` (`^([ \t]*IDENT)[ \t]*(\r?\n)[ \t]*([IDENT_CHARS]+)(?=[ \t]*=(?!=))`) at `i`: the
/// end of group 1, group 1, the newline, group 3 and the match's end.
struct SplitLhs {
    p1_end: usize,
    nl: (usize, usize),
    p2: (usize, usize),
}

fn split_lhs_at(s: &[char], i: usize) -> Option<SplitLhs> {
    if !line_start(s, i) {
        return None;
    }
    let id_start = skip_blanks(s, i);
    let p1_end = ident_end(s, id_start)?;
    let nl_start = skip_blanks(s, p1_end);
    let nl_end = newline_end(s, nl_start)?;
    let p2_start = skip_blanks(s, nl_end);
    let mut p2_end = p2_start;
    while p2_end < s.len() && is_ident_ascii(s[p2_end]) {
        p2_end += 1;
    }
    (p2_end > p2_start && assign_follows(s, p2_end)).then_some(SplitLhs {
        p1_end,
        nl: (nl_start, nl_end),
        p2: (p2_start, p2_end),
    })
}

fn text(s: &[char], range: (usize, usize)) -> String {
    s[range.0..range.1].iter().collect()
}

/// `normalizeExpressSource`.
pub fn normalize_source(source: &str) -> String {
    let s: Vec<char> = source.chars().collect();
    // The segments: tokens (strings, comments) and the text between them.
    let mut segments: Vec<(bool, Vec<char>)> = Vec::new();
    let (mut pos, mut i) = (0, 0);
    while i < s.len() {
        match token_at(&s, i) {
            Some((end, dashed)) => {
                if i > pos {
                    segments.push((false, s[pos..i].to_vec()));
                }
                match dashed {
                    Some(rest) => segments.push((true, format!("//{rest}").chars().collect())),
                    None => segments.push((true, s[i..end].to_vec())),
                }
                pos = end;
                i = end.max(i + 1);
            }
            None => i += 1,
        }
    }
    if pos < s.len() {
        segments.push((false, s[pos..].to_vec()));
    }
    // The bracket depth at each character of the text between tokens.
    let mut depth = 0usize;
    let depths: Vec<Vec<usize>> = segments
        .iter()
        .map(|(tok, seg)| {
            if *tok {
                return Vec::new();
            }
            seg.iter()
                .map(|c| {
                    let d = depth;
                    match c {
                        '(' | '[' | '{' => depth += 1,
                        ')' | ']' | '}' => depth = depth.saturating_sub(1),
                        _ => {}
                    }
                    d
                })
                .collect()
        })
        .collect();
    let mut split_p2_starts = std::collections::HashSet::new();
    let mut direct_declared = std::collections::HashSet::new();
    for (idx, (tok, seg)) in segments.iter().enumerate() {
        if *tok {
            continue;
        }
        let mut k = 0;
        while k < seg.len() {
            if let Some(m) = split_lhs_at(seg, k) {
                if depths[idx][k] == 0 {
                    split_p2_starts.insert((idx, m.p2.0));
                }
                k = m.p2.1;
            } else {
                k += 1;
            }
        }
    }
    for (idx, (tok, seg)) in segments.iter().enumerate() {
        if *tok {
            continue;
        }
        let mut k = 0;
        while k < seg.len() {
            if line_start(seg, k) {
                let id_start = skip_blanks(seg, k);
                if let Some(id_end) = ident_end(seg, id_start)
                    && assign_follows(seg, id_end)
                {
                    if depths[idx][id_start] == 0 && !split_p2_starts.contains(&(idx, id_start)) {
                        direct_declared.insert(text(seg, (id_start, id_end)));
                    }
                    k = skip_blanks(seg, id_end) + 1;
                    continue;
                }
            }
            k += 1;
        }
    }
    let mut declared = direct_declared.clone();
    for (idx, (tok, seg)) in segments.iter().enumerate() {
        if *tok {
            continue;
        }
        let mut k = 0;
        while k < seg.len() {
            if let Some(m) = split_lhs_at(seg, k) {
                if depths[idx][k] == 0 {
                    let p1 = text(seg, (k, m.p1_end))
                        .trim_matches([' ', '\t'])
                        .to_string();
                    let p2 = text(seg, m.p2);
                    if !direct_declared.contains(&p1) && !direct_declared.contains(&p2) {
                        declared.insert(format!("{p1}{p2}"));
                    }
                }
                k = m.p2.1;
            } else {
                k += 1;
            }
        }
    }
    let mut out = String::new();
    for (tok, seg) in &segments {
        if *tok {
            out.extend(seg.iter());
            continue;
        }
        let seg = join_split_paths(seg);
        let seg = join_split_lhs(&seg, &direct_declared);
        let seg = join_split_args(&seg, &declared);
        out.extend(seg.iter());
    }
    out
}

/// `SPLIT_DATA_PATH_REGEX`: `(\$[IDENT_CHARS/]*\/)[ \t]*(\r?\n)[ \t]*([IDENT_CHARS/]+)`, joined unless the second
/// part is an identifier being assigned.
fn join_split_paths(s: &[char]) -> Vec<char> {
    let is_path = |c: char| is_ident_ascii(c) || c == '/';
    let mut out = Vec::new();
    let mut i = 0;
    while i < s.len() {
        if s[i] != '$' {
            out.push(s[i]);
            i += 1;
            continue;
        }
        let mut j = i + 1;
        while j < s.len() && is_path(s[j]) {
            j += 1;
        }
        // Group 1 must end in '/', and only the run's last character can be it: blanks or a newline follow.
        let matched = (j > i + 1 && s[j - 1] == '/')
            .then(|| newline_end(s, skip_blanks(s, j)).map(|nl_end| (skip_blanks(s, j), nl_end)))
            .flatten()
            .and_then(|(nl_start, nl_end)| {
                let p2_start = skip_blanks(s, nl_end);
                let mut p2_end = p2_start;
                while p2_end < s.len() && is_path(s[p2_end]) {
                    p2_end += 1;
                }
                (p2_end > p2_start).then_some((nl_start, nl_end, p2_start, p2_end))
            });
        let Some((nl_start, nl_end, p2_start, p2_end)) = matched else {
            out.extend(&s[i..j]);
            i = j;
            continue;
        };
        let ident_only = ident_end(s, p2_start) == Some(p2_end);
        if ident_only && assign_follows(s, p2_end) {
            out.extend(&s[i..p2_end]);
        } else {
            out.extend(&s[i..j]);
            out.extend(&s[p2_start..p2_end]);
            out.extend(&s[nl_start..nl_end]);
        }
        i = p2_end;
    }
    out
}

/// `SPLIT_LHS_REGEX` replaced: `p1\np2 =` becomes `p1p2\n =` unless either part is declared on its own.
fn join_split_lhs(s: &[char], direct_declared: &std::collections::HashSet<String>) -> Vec<char> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < s.len() {
        if let Some(m) = split_lhs_at(s, i) {
            let p1 = text(s, (i, m.p1_end));
            let p2 = text(s, m.p2);
            if !direct_declared.contains(p1.trim_matches([' ', '\t']))
                && !direct_declared.contains(&p2)
            {
                out.extend(p1.chars());
                out.extend(p2.chars());
                out.extend(&s[m.nl.0..m.nl.1]);
            } else {
                out.extend(&s[i..m.p2.1]);
            }
            i = m.p2.1;
            continue;
        }
        out.push(s[i]);
        i += 1;
    }
    out
}

/// `SPLIT_ARG_IDENT_REGEX` replaced: an argument identifier split across a line break is joined when the joined name
/// is declared and neither part is.
fn join_split_args(s: &[char], declared: &std::collections::HashSet<String>) -> Vec<char> {
    let mut out = Vec::new();
    let mut i = 0;
    'scan: while i < s.len() {
        if matches!(s[i], '(' | '[' | ',' | ':' | '=') {
            // The prefix: the opener, blanks, an optional line break and blanks (the first alternative), then the
            // identifier, blanks, the line break and the second part.
            let after_blanks = skip_blanks(s, i + 1);
            let mut starts = Vec::new();
            if let Some(nl) = newline_end(s, after_blanks) {
                starts.push(skip_blanks(s, nl));
            } else if s.get(after_blanks) == Some(&'\r') {
                // `\r?\n?` takes a lone '\r' too.
                starts.push(skip_blanks(s, after_blanks + 1));
            }
            starts.push(after_blanks);
            for id_start in starts {
                let Some(p1_end) = ident_end(s, id_start) else {
                    continue;
                };
                let nl_start = skip_blanks(s, p1_end);
                let Some(nl_end) = newline_end(s, nl_start) else {
                    continue;
                };
                let p2_start = skip_blanks(s, nl_end);
                let mut p2_end = p2_start;
                while p2_end < s.len() && is_ident_ascii(s[p2_end]) {
                    p2_end += 1;
                }
                if p2_end == p2_start {
                    continue;
                }
                let after = skip_blanks(s, p2_end);
                let ahead_ok = s
                    .get(after)
                    .is_some_and(|c| matches!(c, ',' | ')' | ']' | '}'))
                    || {
                        let mut k = p2_end;
                        while k < s.len() && s[k].is_whitespace() && s[k] != '\n' && s[k] != '\r' {
                            k += 1;
                        }
                        // `\s*\r?\n`: whitespace (newlines included) ending in a newline.
                        let mut k2 = p2_end;
                        let mut ok = false;
                        while k2 < s.len() && s[k2].is_whitespace() {
                            if s[k2] == '\n' {
                                ok = true;
                            }
                            k2 += 1;
                        }
                        let _ = k;
                        ok
                    };
                if !ahead_ok {
                    continue;
                }
                let p1 = text(s, (id_start, p1_end));
                let p2 = text(s, (p2_start, p2_end));
                let joined = format!("{p1}{p2}");
                if declared.contains(&joined) && !declared.contains(&p1) && !declared.contains(&p2)
                {
                    out.extend(&s[i..id_start]);
                    out.extend(joined.chars());
                    out.extend(&s[nl_start..nl_end]);
                } else {
                    out.extend(&s[i..p2_end]);
                }
                i = p2_end;
                continue 'scan;
            }
        }
        out.push(s[i]);
        i += 1;
    }
    out
}

// The lexer.

/// A token type, numbered as the generated parser numbers them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Tok {
    Eof = -1,
    Assign = 1,
    LBracket = 2,
    Comma = 3,
    RBracket = 4,
    LBrace = 5,
    RBrace = 6,
    Colon = 7,
    LParen = 8,
    RParen = 9,
    Underscore = 10,
    Null = 11,
    RawTripleString = 12,
    TripleString = 13,
    RawString = 14,
    StandardString = 15,
    Path = 16,
    Check = 17,
    Number = 18,
    Boolean = 19,
    Identifier = 20,
}

impl Tok {
    /// The vocabulary's display name: the literal (`'='`), else the symbolic name, `<EOF>` for the end.
    fn display(self) -> &'static str {
        match self {
            Tok::Eof => "<EOF>",
            Tok::Assign => "'='",
            Tok::LBracket => "'['",
            Tok::Comma => "','",
            Tok::RBracket => "']'",
            Tok::LBrace => "'{'",
            Tok::RBrace => "'}'",
            Tok::Colon => "':'",
            Tok::LParen => "'('",
            Tok::RParen => "')'",
            Tok::Underscore => "'_'",
            Tok::Null => "'null'",
            Tok::RawTripleString => "RAW_TRIPLE_STRING",
            Tok::TripleString => "TRIPLE_STRING",
            Tok::RawString => "RAW_STRING",
            Tok::StandardString => "STANDARD_STRING",
            Tok::Path => "PATH",
            Tok::Check => "CHECK",
            Tok::Number => "NUMBER",
            Tok::Boolean => "BOOLEAN",
            Tok::Identifier => "IDENTIFIER",
        }
    }
}

#[derive(Debug, Clone)]
struct Token {
    kind: Tok,
    text: String,
    line: usize,
    column: usize,
}

/// What the lexer made: its tokens (the last one EOF) and its errors, each with the index of the token it was
/// lexing when it found it (the parser has seen the error once it has looked at that token).
struct Lexed {
    tokens: Vec<Token>,
    errors: Vec<(usize, SyntaxError)>,
}

fn is_ident_start(c: char) -> bool {
    c == '_' || unicode_ident::is_xid_start(c)
}

fn is_ident_continue(c: char) -> bool {
    unicode_ident::is_xid_continue(c)
}

/// How far a rule gets from `p`: its longest accepted length, and how many characters it consumed before it could go
/// no further.
#[derive(Default, Clone, Copy)]
struct Reach {
    accept: Option<usize>,
    progress: usize,
}

fn reach_literal(s: &[char], p: usize, lit: &str) -> Reach {
    let mut k = 0;
    for c in lit.chars() {
        if s.get(p + k) != Some(&c) {
            return Reach {
                accept: None,
                progress: k,
            };
        }
        k += 1;
    }
    Reach {
        accept: Some(k),
        progress: k,
    }
}

/// Scans to the first `close` after `from`: (accepted end, or none and how far it got).
fn reach_until(s: &[char], p: usize, from: usize, close: &str, escapes: bool) -> Reach {
    let c: Vec<char> = close.chars().collect();
    let mut i = from;
    while i < s.len() {
        if s[i..].starts_with(&c) {
            return Reach {
                accept: Some(i + c.len() - p),
                progress: i + c.len() - p,
            };
        }
        if escapes && s[i] == '\\' {
            i += 1;
        }
        i += 1;
    }
    Reach {
        accept: None,
        progress: s.len().min(i) - p,
    }
}

fn lex_rules(s: &[char], p: usize) -> [(Option<Tok>, Reach); 21] {
    let c = s[p];
    let none = Reach::default();
    let lit = |l: &str| reach_literal(s, p, l);
    let raw = matches!(c, 'r' | 'R');
    let quotes_at = |i: usize| (0..3).take_while(|k| s.get(i + k) == Some(&'"')).count();
    let raw_triple = if !raw {
        none
    } else if quotes_at(p + 1) == 3 {
        reach_until(s, p, p + 4, "\"\"\"", false)
    } else {
        Reach {
            accept: None,
            progress: 1 + quotes_at(p + 1),
        }
    };
    let triple = if quotes_at(p) == 3 {
        reach_until(s, p, p + 3, "\"\"\"", true)
    } else {
        Reach {
            accept: None,
            progress: quotes_at(p),
        }
    };
    let raw_string = if raw && s.get(p + 1) == Some(&'"') {
        let mut i = p + 2;
        while i < s.len() && !matches!(s[i], '"' | '\r' | '\n') {
            i += 1;
        }
        if i < s.len() && s[i] == '"' {
            Reach {
                accept: Some(i + 1 - p),
                progress: i + 1 - p,
            }
        } else {
            Reach {
                accept: None,
                progress: i - p,
            }
        }
    } else if raw {
        Reach {
            accept: None,
            progress: 1,
        }
    } else {
        none
    };
    let standard = if c == '"' {
        let mut i = p + 1;
        let mut closed = None;
        while i < s.len() {
            match s[i] {
                '"' => {
                    closed = Some(i + 1);
                    break;
                }
                '\\' => {
                    if i + 1 >= s.len() {
                        i += 1;
                        break;
                    }
                    i += 2;
                }
                _ => i += 1,
            }
        }
        match closed {
            Some(end) => Reach {
                accept: Some(end - p),
                progress: end - p,
            },
            None => Reach {
                accept: None,
                progress: i.min(s.len()) - p,
            },
        }
    } else {
        none
    };
    let path = if c == '$' {
        let mut i = p + 1;
        while i < s.len() && (s[i].is_ascii_alphanumeric() || s[i] == '_' || s[i] == '/') {
            i += 1;
        }
        Reach {
            accept: Some(i - p),
            progress: i - p,
        }
    } else {
        none
    };
    let check = if c == '?' {
        if s.get(p + 1).is_some_and(|&c| is_ident_start(c)) {
            let mut i = p + 2;
            while i < s.len() && is_ident_continue(s[i]) {
                i += 1;
            }
            Reach {
                accept: Some(i - p),
                progress: i - p,
            }
        } else {
            Reach {
                accept: None,
                progress: 1,
            }
        }
    } else {
        none
    };
    let number = reach_number(s, p);
    let boolean = {
        let t = lit("true");
        let f = lit("false");
        if t.accept.is_some() {
            t
        } else if f.accept.is_some() {
            f
        } else {
            Reach {
                accept: None,
                progress: t.progress.max(f.progress),
            }
        }
    };
    let identifier = if is_ident_start(c) {
        let mut i = p + 1;
        while i < s.len() && is_ident_continue(s[i]) {
            i += 1;
        }
        Reach {
            accept: Some(i - p),
            progress: i - p,
        }
    } else {
        none
    };
    let comment = if c == '#' || s[p..].starts_with(&['/', '/']) {
        let mut i = p + 1;
        while i < s.len() && !matches!(s[i], '\r' | '\n') {
            i += 1;
        }
        Reach {
            accept: Some(i - p),
            progress: i - p,
        }
    } else if c == '/' {
        Reach {
            accept: None,
            progress: 1,
        }
    } else {
        none
    };
    let block = if s[p..].starts_with(&['/', '*']) {
        reach_until(s, p, p + 2, "*/", false)
    } else {
        none
    };
    let semicolon = lit(";");
    let ws = if matches!(c, ' ' | '\t' | '\r' | '\n') {
        let n = s[p..]
            .iter()
            .take_while(|c| matches!(c, ' ' | '\t' | '\r' | '\n'))
            .count();
        Reach {
            accept: Some(n),
            progress: n,
        }
    } else {
        none
    };
    [
        (Some(Tok::Assign), lit("=")),
        (Some(Tok::LBracket), lit("[")),
        (Some(Tok::Comma), lit(",")),
        (Some(Tok::RBracket), lit("]")),
        (Some(Tok::LBrace), lit("{")),
        (Some(Tok::RBrace), lit("}")),
        (Some(Tok::Colon), lit(":")),
        (Some(Tok::LParen), lit("(")),
        (Some(Tok::RParen), lit(")")),
        (Some(Tok::Underscore), lit("_")),
        (Some(Tok::Null), lit("null")),
        (Some(Tok::RawTripleString), raw_triple),
        (Some(Tok::TripleString), triple),
        (Some(Tok::RawString), raw_string),
        (Some(Tok::StandardString), standard),
        (Some(Tok::Path), path),
        (Some(Tok::Check), check),
        (Some(Tok::Number), number),
        (Some(Tok::Boolean), boolean),
        (Some(Tok::Identifier), identifier),
        (
            None,
            Reach {
                accept: comment
                    .accept
                    .or(block.accept)
                    .or(semicolon.accept)
                    .or(ws.accept),
                progress: comment
                    .progress
                    .max(block.progress)
                    .max(semicolon.progress)
                    .max(ws.progress),
            },
        ),
    ]
}

/// `[+-]? (DIGITS ('.' DIGITS?)? | '.' DIGITS) ([eE] [+-]? DIGITS)?`.
fn reach_number(s: &[char], p: usize) -> Reach {
    let digit = |i: usize| s.get(i).is_some_and(char::is_ascii_digit);
    let mut i = p;
    if matches!(s[i], '+' | '-') {
        i += 1;
    }
    let mut accept;
    if digit(i) {
        while digit(i) {
            i += 1;
        }
        accept = Some(i);
        if s.get(i) == Some(&'.') {
            i += 1;
            accept = Some(i);
            while digit(i) {
                i += 1;
                accept = Some(i);
            }
        }
    } else if s.get(i) == Some(&'.') {
        i += 1;
        if !digit(i) {
            return Reach {
                accept: None,
                progress: i - p,
            };
        }
        while digit(i) {
            i += 1;
        }
        accept = Some(i);
    } else {
        return Reach {
            accept: None,
            progress: i - p,
        };
    }
    if matches!(s.get(i), Some('e' | 'E')) {
        let mut j = i + 1;
        if matches!(s.get(j), Some('+' | '-')) {
            j += 1;
        }
        if digit(j) {
            while digit(j) {
                j += 1;
            }
            return Reach {
                accept: Some(j - p),
                progress: j - p,
            };
        }
        return Reach {
            accept: accept.map(|a| a - p),
            progress: j - p,
        };
    }
    Reach {
        accept: accept.map(|a| a - p),
        progress: i - p,
    }
}

/// ANTLR's `getErrorDisplay`: newlines, returns and tabs written as escapes.
fn error_display(text: &str) -> String {
    text.replace('\n', "\\n")
        .replace('\r', "\\r")
        .replace('\t', "\\t")
}

fn lex(source: &str) -> Lexed {
    let s: Vec<char> = source.chars().collect();
    let mut tokens = Vec::new();
    let mut errors = Vec::new();
    let (mut line, mut column) = (1, 0);
    let mut p = 0;
    let advance = |line: &mut usize, column: &mut usize, chars: &[char]| {
        for &c in chars {
            if c == '\n' {
                *line += 1;
                *column = 0;
            } else {
                *column += 1;
            }
        }
    };
    while p < s.len() {
        let rules = lex_rules(&s, p);
        let mut best: Option<(usize, Option<Tok>)> = None;
        let mut progress = 0;
        for (kind, reach) in rules {
            progress = progress.max(reach.progress);
            if let Some(len) = reach.accept
                && len > 0
                && best.is_none_or(|(b, _)| len > b)
            {
                best = Some((len, kind));
            }
        }
        match best {
            Some((len, kind)) => {
                if let Some(kind) = kind {
                    tokens.push(Token {
                        kind,
                        text: s[p..p + len].iter().collect(),
                        line,
                        column,
                    });
                }
                advance(&mut line, &mut column, &s[p..p + len]);
                p += len;
            }
            None => {
                // The text up to and with the character it stopped at; then that character is skipped.
                let end = (p + progress + 1).min(s.len());
                let text: String = s[p..end].iter().collect();
                errors.push((
                    tokens.len(),
                    SyntaxError {
                        line,
                        column,
                        message: format!("token recognition error at: '{text}'"),
                        lexer: true,
                    },
                ));
                advance(&mut line, &mut column, &s[p..end]);
                p = end;
            }
        }
    }
    tokens.push(Token {
        kind: Tok::Eof,
        text: "<EOF>".into(),
        line,
        column,
    });
    Lexed { tokens, errors }
}

// The parser.

const EXPR_FIRST: &[Tok] = &[
    Tok::LBracket,
    Tok::LBrace,
    Tok::Underscore,
    Tok::Null,
    Tok::RawTripleString,
    Tok::TripleString,
    Tok::RawString,
    Tok::StandardString,
    Tok::Path,
    Tok::Check,
    Tok::Number,
    Tok::Boolean,
    Tok::Identifier,
];
const ENTRY_FIRST: &[Tok] = &[
    Tok::RawTripleString,
    Tok::TripleString,
    Tok::RawString,
    Tok::StandardString,
    Tok::Identifier,
];

fn expecting(set: &[Tok]) -> String {
    let mut set = set.to_vec();
    set.sort();
    set.dedup();
    if set.len() == 1 {
        return set[0].display().to_string();
    }
    format!(
        "{{{}}}",
        set.iter()
            .map(|t| t.display())
            .collect::<Vec<_>>()
            .join(", ")
    )
}

fn with(set: &[Tok], more: &[Tok]) -> Vec<Tok> {
    set.iter().chain(more).copied().collect()
}

struct Parser {
    tokens: Vec<Token>,
    lexer_errors: Vec<(usize, SyntaxError)>,
    p: usize,
    /// The furthest token the parser has looked at.
    seen: usize,
    /// The statement being parsed failed in the visitor (a number out of range), which drops it silently.
    dropped: bool,
    /// How many expressions the one being parsed is in.
    depth: usize,
}

/// The most levels an expression nests, as written or through its variables. The TypeScript compiler has no limit of
/// its own: JavaScript's stack runs out and the block fails. Here that would end the process. A2UI's processor takes
/// 50 levels, so nothing it would draw is refused.
pub const MAX_DEPTH: usize = 100;

/// Why a block nested deeper than [`MAX_DEPTH`] fails.
pub fn too_deep() -> String {
    format!("nested more than {MAX_DEPTH} levels deep")
}

type Parsed<T> = Result<T, SyntaxError>;

impl Parser {
    fn la(&mut self, k: usize) -> Tok {
        let i = (self.p + k - 1).min(self.tokens.len() - 1);
        self.seen = self.seen.max(i);
        self.tokens[i].kind
    }

    fn token(&self, k: usize) -> &Token {
        &self.tokens[(self.p + k - 1).min(self.tokens.len() - 1)]
    }

    fn consume(&mut self) -> Token {
        let t = self.tokens[self.p].clone();
        if self.p + 1 < self.tokens.len() {
            self.p += 1;
        }
        self.la(1);
        t
    }

    /// The first error: a lexer error the parser had reached by then comes before its own.
    fn error(&self, at: &Token, message: String) -> SyntaxError {
        if let Some((_, e)) = self.lexer_errors.iter().find(|(i, _)| *i <= self.seen) {
            return e.clone();
        }
        SyntaxError {
            line: at.line,
            column: at.column,
            message,
            lexer: false,
        }
    }

    fn display(t: &Token) -> String {
        format!("'{}'", error_display(&t.text))
    }

    /// `sync` at a block start or a loop entry: a token outside `set` is extraneous when the next one is in it.
    fn sync_entry(&mut self, set: &[Tok]) -> Parsed<()> {
        let la = self.la(1);
        if set.contains(&la) {
            return Ok(());
        }
        let next = self.la(2);
        let t = self.token(1).clone();
        let word = if set.contains(&next) {
            "extraneous"
        } else {
            "mismatched"
        };
        Err(self.error(
            &t,
            format!(
                "{word} input {} expecting {}",
                Self::display(&t),
                expecting(set)
            ),
        ))
    }

    /// `sync` at a loop's back edge: a token outside `set` is extraneous.
    fn sync_back(&mut self, set: &[Tok]) -> Parsed<()> {
        if set.contains(&self.la(1)) {
            return Ok(());
        }
        let t = self.token(1).clone();
        Err(self.error(
            &t,
            format!(
                "extraneous input {} expecting {}",
                Self::display(&t),
                expecting(set)
            ),
        ))
    }

    /// `match` with ANTLR's single-token deletion and insertion: `follow` is what may come after `want`.
    fn expect(&mut self, want: Tok, follow: &[Tok]) -> Parsed<Token> {
        if self.la(1) == want {
            return Ok(self.consume());
        }
        let t = self.token(1).clone();
        if self.la(2) == want {
            return Err(self.error(
                &t,
                format!(
                    "extraneous input {} expecting {}",
                    Self::display(&t),
                    want.display()
                ),
            ));
        }
        if follow.contains(&self.la(1)) {
            return Err(self.error(
                &t,
                format!("missing {} at {}", want.display(), Self::display(&t)),
            ));
        }
        Err(self.error(
            &t,
            format!(
                "mismatched input {} expecting {}",
                Self::display(&t),
                want.display()
            ),
        ))
    }

    fn no_viable(&mut self, start: usize) -> SyntaxError {
        let end = self.p + 1;
        let t = self.token(2).clone();
        let input: String = self.tokens[start..=end.min(self.tokens.len() - 1)]
            .iter()
            .filter(|t| t.kind != Tok::Eof)
            .map(|t| t.text.as_str())
            .collect();
        self.error(
            &t,
            format!("no viable alternative at input '{}'", error_display(&input)),
        )
    }

    fn program(&mut self) -> Parsed<Vec<Statement>> {
        let set = with(&[Tok::Eof], EXPR_FIRST);
        let mut out = Vec::new();
        self.sync_entry(&set)?;
        while EXPR_FIRST.contains(&self.la(1)) {
            let statement = self.statement()?;
            if !std::mem::take(&mut self.dropped) {
                out.push(statement);
            }
            self.sync_back(&set)?;
        }
        Ok(out)
    }

    fn statement(&mut self) -> Parsed<Statement> {
        let la = self.la(1);
        if matches!(la, Tok::Identifier | Tok::Path) && self.la(2) == Tok::Assign {
            let target = self.consume().text;
            self.consume();
            return Ok(Statement::Assign(target, self.expression()?));
        }
        Ok(Statement::Expr(self.expression()?))
    }

    fn expression(&mut self) -> Parsed<Node> {
        if self.depth > MAX_DEPTH {
            let t = self.token(1).clone();
            return Err(self.error(&t, too_deep()));
        }
        // An error ends the parse, so the depth needn't be put back after one.
        self.depth += 1;
        let out = self.expression_within()?;
        self.depth -= 1;
        Ok(out)
    }

    fn expression_within(&mut self) -> Parsed<Node> {
        self.sync_entry(EXPR_FIRST)?;
        match self.la(1) {
            Tok::LBracket => self.array(),
            Tok::LBrace => self.map(),
            Tok::Path => Ok(Node::Path(self.consume().text[1..].to_string())),
            Tok::Check => self.check(),
            Tok::Identifier if self.la(2) == Tok::LParen => self.call(),
            Tok::Identifier => Ok(Node::Variable(self.consume().text)),
            Tok::Underscore => {
                self.consume();
                Ok(Node::Skipped)
            }
            Tok::Null => {
                self.consume();
                Ok(Node::Null)
            }
            Tok::Boolean => Ok(Node::Bool(self.consume().text == "true")),
            Tok::Number => {
                let t = self.consume();
                Ok(parse_number(&t.text).map(Node::Number).unwrap_or_else(|_| {
                    self.dropped = true;
                    Node::Null
                }))
            }
            _ => Ok(Node::String(string_value(&self.consume()))),
        }
    }

    /// `open (item (',' item)* ','?)? close`, with `first` the items' first set.
    fn list<T>(
        &mut self,
        first: &[Tok],
        close: Tok,
        mut item: impl FnMut(&mut Parser) -> Parsed<T>,
    ) -> Parsed<Vec<T>> {
        let start = self.p;
        self.consume();
        let mut out = Vec::new();
        self.sync_entry(&with(first, &[close]))?;
        let loop_set = [Tok::Comma, close];
        if first.contains(&self.la(1)) {
            out.push(item(self)?);
            self.sync_entry(&loop_set)?;
            loop {
                if self.la(1) != Tok::Comma {
                    break;
                }
                let next = self.la(2);
                if next == close {
                    break;
                }
                if !first.contains(&next) {
                    let _ = start;
                    let at = self.p;
                    return Err(self.no_viable(at));
                }
                self.consume();
                out.push(item(self)?);
                self.sync_back(&loop_set)?;
            }
            self.sync_entry(&loop_set)?;
            if self.la(1) == Tok::Comma {
                self.consume();
            }
        }
        self.expect(close, &[])?;
        Ok(out)
    }

    fn array(&mut self) -> Parsed<Node> {
        self.list(EXPR_FIRST, Tok::RBracket, |p| p.expression())
            .map(Node::Array)
    }

    fn map(&mut self) -> Parsed<Node> {
        let entries = self.list(ENTRY_FIRST, Tok::RBrace, |p| {
            let key = if p.la(1) == Tok::Identifier {
                p.consume().text
            } else {
                string_value(&p.consume())
            };
            p.expect(Tok::Colon, EXPR_FIRST)?;
            Ok((key, p.expression()?))
        })?;
        let mut out = Vec::new();
        for (k, v) in entries {
            js_insert(&mut out, k, v);
        }
        Ok(Node::Map(out))
    }

    fn check(&mut self) -> Parsed<Node> {
        let name = self.consume().text[1..].to_string();
        let args = if self.la(1) == Tok::LParen {
            self.list(EXPR_FIRST, Tok::RParen, |p| p.expression())?
        } else {
            Vec::new()
        };
        Ok(Node::Check { name, args })
    }

    fn call(&mut self) -> Parsed<Node> {
        let name = self.consume().text;
        let parts = self.list(EXPR_FIRST, Tok::RParen, |p| {
            if p.la(1) == Tok::Identifier && p.la(2) == Tok::Assign {
                let key = p.consume().text;
                p.consume();
                Ok((Some(key), p.expression()?))
            } else {
                Ok((None, p.expression()?))
            }
        })?;
        let mut args = Vec::new();
        let mut kwargs = Vec::new();
        for (key, value) in parts {
            match key {
                Some(k) => js_insert(&mut kwargs, k, value),
                None => args.push(value),
            }
        }
        Ok(Node::Call { name, args, kwargs })
    }
}

/// A number literal as JavaScript's `Number(text)` reads it.
fn parse_number(text: &str) -> Result<f64, String> {
    let t = text.strip_prefix('+').unwrap_or(text);
    let t = if t.starts_with('.') || t.starts_with("-.") {
        t.replacen('.', "0.", 1)
    } else {
        t.to_string()
    };
    let t = if t.ends_with('.') { format!("{t}0") } else { t };
    let t = t.replace(".e", ".0e").replace(".E", ".0E");
    match t.parse::<f64>() {
        Ok(v) if v.is_finite() => Ok(v),
        _ => Err(format!("Number literal {text} is out of range.")),
    }
}

/// `unescapeString`: `\n`, `\r`, `\t`, `\\` and `\"`; any other escape stays as written.
fn unescape(s: &str) -> String {
    let mut out = String::new();
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some('t') => out.push('\t'),
            Some('\\') => out.push('\\'),
            Some('"') => out.push('"'),
            Some(other) => {
                out.push('\\');
                out.push(other);
            }
            None => out.push('\\'),
        }
    }
    out
}

fn string_value(t: &Token) -> String {
    let chars: Vec<char> = t.text.chars().collect();
    let inner =
        |from: usize, back: usize| chars[from..chars.len() - back].iter().collect::<String>();
    match t.kind {
        Tok::RawTripleString => inner(4, 3),
        Tok::RawString => inner(2, 1),
        Tok::TripleString => unescape(&inner(3, 3)),
        _ => unescape(inner(1, 1).trim_matches(['\r', '\n'])),
    }
}

/// Parses Express (after [`normalize_source`]): its statements, or its first syntax error.
pub fn parse(source: &str) -> Result<Vec<Statement>, SyntaxError> {
    let normalized = normalize_source(source);
    let lexed = lex(&normalized);
    let mut parser = Parser {
        tokens: lexed.tokens,
        lexer_errors: lexed.errors,
        p: 0,
        seen: 0,
        dropped: false,
        depth: 0,
    };
    let statements = parser.program()?;
    parser.expect(Tok::Eof, &[])?;
    // A lexer error the parser didn't run into first still fails the block.
    if let Some((_, e)) = parser.lexer_errors.first() {
        return Err(e.clone());
    }
    Ok(statements)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn js_insert_puts_array_indexes_first() {
        let mut m = Vec::new();
        js_insert(&mut m, "b".to_string(), 1);
        js_insert(&mut m, "2".to_string(), 2);
        js_insert(&mut m, "1".to_string(), 3);
        js_insert(&mut m, "b".to_string(), 4);
        assert_eq!(
            m,
            vec![
                ("1".to_string(), 3),
                ("2".to_string(), 2),
                ("b".to_string(), 4)
            ]
        );
    }
}
