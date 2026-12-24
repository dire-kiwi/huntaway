//! The templates of `formatString`: text with `${…}` holes for paths, literals and calls.

use serde_json::{Map, Value, json};

use crate::syntax::number;

const LONGEST: usize = 10_000;
const MOST: usize = 1_000;
const DEEPEST: usize = 100;

struct Scanner {
    chars: Vec<char>,
    at: usize,
}

impl Scanner {
    fn new(text: &str) -> Self {
        Scanner { chars: text.chars().collect(), at: 0 }
    }

    fn end(&self) -> bool {
        self.at >= self.chars.len()
    }

    fn peek(&self, by: usize) -> Option<char> {
        self.chars.get(self.at + by).copied()
    }

    fn next(&mut self) -> Option<char> {
        let c = self.peek(0);
        self.at += 1;
        c
    }

    fn sees(&self, text: &str) -> bool {
        text.chars().enumerate().all(|(i, c)| self.peek(i) == Some(c))
    }

    fn escapes(&self) -> bool {
        self.sees("\\${")
    }

    fn from(&self, start: usize) -> String {
        self.chars[start.min(self.chars.len())..self.at.min(self.chars.len())].iter().collect()
    }

    fn space(&mut self) {
        while self.peek(0).is_some_and(char::is_whitespace) {
            self.at += 1;
        }
    }

    fn run(&mut self, of: impl Fn(char) -> bool) -> String {
        let start = self.at;
        while self.peek(0).is_some_and(&of) {
            self.at += 1;
        }
        self.from(start)
    }

    fn keyword(&mut self, word: &str) -> bool {
        let is = self.sees(word) && !self.peek(word.len()).is_some_and(continues);
        if is {
            self.at += word.len();
        }
        is
    }

    /// What is between `${` (already read) and its brace, with the braces and quoted text inside it.
    fn hole(&mut self) -> Option<String> {
        let (start, mut open) = (self.at, 1);
        while open > 0 {
            match self.next()? {
                '{' => open += 1,
                '}' => open -= 1,
                quote @ ('\'' | '"') => {
                    while let Some(c) = self.next() {
                        if c == '\\' {
                            self.next();
                        } else if c == quote {
                            break;
                        }
                    }
                }
                _ => {}
            }
        }
        Some(self.chars[start..self.at - 1].iter().collect())
    }
}

fn continues(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// A template as the values it is made of, or nothing for one that can't be read.
pub fn template(text: &str) -> Option<Vec<Value>> {
    if text.encode_utf16().count() > LONGEST {
        return None;
    }
    let mut parts = Vec::new();
    let mut s = Scanner::new(text);
    while !s.end() {
        if parts.len() >= MOST {
            return None;
        }
        if s.sees("${") {
            s.at += 2;
            let inner = s.hole()?;
            parts.push(expression(&inner, 1)?);
        } else if s.escapes() {
            s.at += 3;
            parts.push(json!("${"));
        } else {
            let start = s.at;
            while !s.end() && !s.sees("${") && !s.escapes() {
                s.at += 1;
            }
            parts.push(json!(s.from(start)));
        }
    }
    Some(parts)
}

fn expression(text: &str, depth: usize) -> Option<Value> {
    let mut s = Scanner::new(text.trim());
    let value = one(&mut s, depth)?;
    s.end().then_some(value)
}

fn one(s: &mut Scanner, depth: usize) -> Option<Value> {
    if depth > DEEPEST {
        return None;
    }
    s.space();
    let Some(first) = s.peek(0) else { return Some(json!("")) };
    if s.sees("${") {
        s.at += 2;
        let inner = s.hole()?;
        return expression(&inner, depth + 1);
    }
    if first == '\'' || first == '"' {
        return string(s);
    }
    let signed = usize::from(first == '-' || first == '+');
    let digit = |c: Option<char>| c.is_some_and(|c| c.is_ascii_digit());
    if digit(s.peek(signed)) || (s.peek(signed) == Some('.') && digit(s.peek(signed + 1))) {
        return literal(s);
    }
    for (word, value) in [("true", json!(true)), ("false", json!(false)), ("null", json!(""))] {
        if s.keyword(word) {
            return Some(value);
        }
    }
    let name = if first == '@' {
        s.at += 1;
        let name = s.run(|c| c.is_ascii_alphanumeric() || c == '_');
        if name.is_empty() || name.starts_with(|c: char| c.is_ascii_digit()) {
            return None;
        }
        format!("@{name}")
    } else {
        s.run(|c| continues(c) || matches!(c, '/' | '.' | '-'))
    };
    s.space();
    if s.peek(0) == Some('(') {
        return call(&name, s, depth);
    }
    match name.as_str() {
        "" => Some(json!("")),
        name if name.starts_with('@') => None,
        name => Some(json!({ "@path": name })),
    }
}

fn call(name: &str, s: &mut Scanner, depth: usize) -> Option<Value> {
    s.at += 1;
    s.space();
    let mut args = Map::new();
    while s.peek(0).is_some_and(|c| c != ')') {
        let arg = s.run(continues);
        s.space();
        if s.next() != Some(':') {
            return None;
        }
        s.space();
        args.insert(arg, one(s, depth + 1)?);
        s.space();
        if s.peek(0) == Some(',') {
            s.at += 1;
            s.space();
        }
    }
    (s.next() == Some(')')).then(|| json!({ "@call": name, "args": args }))
}

fn string(s: &mut Scanner) -> Option<Value> {
    let quote = s.next()?;
    let mut out = String::new();
    loop {
        match s.next()? {
            '\\' => out.push(match s.next()? {
                'n' => '\n',
                't' => '\t',
                'r' => '\r',
                other => other,
            }),
            c if c == quote => return Some(json!(out)),
            c => out.push(c),
        }
    }
}

fn literal(s: &mut Scanner) -> Option<Value> {
    let start = s.at;
    if matches!(s.peek(0), Some('-' | '+')) {
        s.at += 1;
    }
    let whole = s.run(|c| c.is_ascii_digit() || c == '.');
    if matches!(s.peek(0), Some('e' | 'E')) {
        s.at += 1;
        if matches!(s.peek(0), Some('-' | '+')) {
            s.at += 1;
        }
        if s.run(|c| c.is_ascii_digit()).is_empty() {
            return None;
        }
    }
    if whole.matches('.').count() > 1 {
        return None;
    }
    s.from(start).parse::<f64>().ok().filter(|n| n.is_finite()).map(|n| number(if n == 0.0 { 0.0 } else { n }))
}
