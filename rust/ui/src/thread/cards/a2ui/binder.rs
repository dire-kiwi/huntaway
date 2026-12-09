//! Works out what a surface's components say (`@a2ui/web_core`'s binder, as far as the catalog's components use it): a
//! value bound to the data (`{"@path"}`, relative inside a template), a function call (`{"@call"}`: the basic catalog's
//! checks, `and`, `or`, `not`, `@index`, and the formatting ones, huntaway-a2ui's [`functions`]), a component's `checks`
//! (whether it's valid, and the first message) and a template's children (`{componentId, path}`).

use std::iter::Peekable;
use std::str::Chars;

use huntaway_a2ui::express::processor::Surface;
use huntaway_a2ui::functions;
use serde_json::{Map, Value, json};

use super::{MAX_CHILDREN, MAX_DEPTH};

/// Whether `v` is a value to work out: a data binding or a function call.
fn is_dynamic(v: &Value) -> bool {
    v.as_object().is_some_and(|o| {
        o.contains_key("@path")
            || o.contains_key("path")
            || o.contains_key("@call")
            || o.contains_key("call")
    })
}

/// A data path, `path` relative to `base` unless it starts at the root.
pub(super) fn abs_path(path: &str, base: &str) -> String {
    if path.starts_with('/') {
        return path.to_owned();
    }
    let base = base.trim_end_matches('/');
    match path {
        "" | "." => {
            if base.is_empty() {
                "/".into()
            } else {
                base.to_owned()
            }
        }
        p => format!("{base}/{p}"),
    }
}

/// The surface and the template base its values are worked out in.
pub(super) struct Scope<'a> {
    pub surface: &'a Surface,
    pub base: &'a str,
}

impl Scope<'_> {
    fn get(&self, path: &str) -> Value {
        self.surface
            .get(&abs_path(path, self.base))
            .cloned()
            .unwrap_or(Value::Null)
    }

    /// `v` worked out: a binding's data, a call's answer, an object's or list's members in turn; else `v`.
    pub(super) fn resolve(&self, v: &Value) -> Value {
        self.resolve_at(v, 0)
    }

    fn resolve_at(&self, v: &Value, depth: usize) -> Value {
        if depth > MAX_DEPTH {
            return Value::Null;
        }
        match v {
            Value::Object(o) if is_dynamic(v) => {
                if let Some(p) = o
                    .get("@path")
                    .or_else(|| o.get("path"))
                    .and_then(Value::as_str)
                {
                    return self.get(p);
                }
                let name = o
                    .get("@call")
                    .or_else(|| o.get("call"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                // An argument bound to nothing isn't given.
                let args = o.get("args").and_then(Value::as_object).map(|args| {
                    let mut given = Map::new();
                    for (k, v) in args {
                        let got = self.resolve_at(v, depth + 1);
                        if !(got.is_null() && is_dynamic(v)) {
                            given.insert(k.clone(), got);
                        }
                    }
                    given
                });
                self.call(name, &Value::Object(args.unwrap_or_default()), depth)
            }
            Value::Object(o) => Value::Object(
                o.iter()
                    .map(|(k, v)| (k.clone(), self.resolve_at(v, depth + 1)))
                    .collect(),
            ),
            Value::Array(a) => {
                Value::Array(a.iter().map(|v| self.resolve_at(v, depth + 1)).collect())
            }
            _ => v.clone(),
        }
    }

    /// The basic catalog's functions (and `@index`).
    fn call(&self, name: &str, args: &Value, depth: usize) -> Value {
        let said = |text: Option<String>| text.map_or(Value::Null, Value::String);
        let arg = |k: &str| args.get(k).cloned().unwrap_or(Value::Null);
        let num = |k: &str| args.get(k).and_then(Value::as_f64);
        let valid = |ok: bool, message: &str| {
            if ok {
                json!({ "valid": true })
            } else {
                json!({ "valid": false, "message": message })
            }
        };
        match name {
            "required" => {
                let v = arg("value");
                let ok = !(v.is_null()
                    || v.as_str() == Some("")
                    || v.as_array().is_some_and(Vec::is_empty));
                valid(ok, "This field is required.")
            }
            "regex" => {
                let pattern = args.get("pattern").and_then(Value::as_str).unwrap_or("");
                let text = text_of(&arg("value"));
                // One that can't be read, or that takes more backtracking than fancy_regex allows, gives nothing, as it does
                // in the library (which refuses those at risk of it outright).
                js_pattern(pattern)
                    .and_then(|p| fancy_regex::Regex::new(&p).ok())
                    .and_then(|re| re.is_match(&text).ok())
                    .map_or(Value::Null, |ok| {
                        valid(ok, "Value does not match required pattern.")
                    })
            }
            "length" => {
                let v = arg("value");
                let len = v
                    .as_str()
                    .map(|s| s.encode_utf16().count())
                    .or_else(|| v.as_array().map(Vec::len))
                    .unwrap_or(0) as f64;
                match (num("min"), num("max")) {
                    (Some(min), _) if len < min => {
                        json!({ "valid": false, "message": format!("Minimum length is {}.", js_num(min)) })
                    }
                    (_, Some(max)) if len > max => {
                        json!({ "valid": false, "message": format!("Maximum length is {}.", js_num(max)) })
                    }
                    _ => json!({ "valid": true }),
                }
            }
            "numeric" => {
                let v = arg("value");
                let n = v
                    .as_f64()
                    .or_else(|| v.as_str().and_then(|s| s.trim().parse().ok()));
                match (n, num("min"), num("max")) {
                    (None, _, _) => {
                        json!({ "valid": false, "message": "Value must be a valid number." })
                    }
                    (Some(n), Some(min), _) if n < min => {
                        json!({ "valid": false, "message": format!("Minimum value is {}.", js_num(min)) })
                    }
                    (Some(n), _, Some(max)) if n > max => {
                        json!({ "valid": false, "message": format!("Maximum value is {}.", js_num(max)) })
                    }
                    _ => json!({ "valid": true }),
                }
            }
            "email" => {
                let ok = arg("value").as_str().is_some_and(is_email);
                valid(
                    ok,
                    "Please enter a valid email address (e.g. user@example.com).",
                )
            }
            "and" => Value::Bool(list(&arg("values")).iter().all(truthy)),
            "or" => Value::Bool(list(&arg("values")).iter().any(truthy)),
            "not" => Value::Bool(!truthy(&arg("value"))),
            "formatString" => said(self.format_string(&arg("value"), depth)),
            "formatNumber" => said(functions::format_number(args)),
            "formatCurrency" => said(functions::format_currency(args)),
            "formatDate" => said(functions::format_date(args)),
            "pluralize" => said(functions::pluralize(args)),
            "@index" | "index" => {
                let last = self.base.rsplit('/').next().unwrap_or("");
                last.parse::<f64>().map_or(Value::Null, |n| json!(n))
            }
            _ => Value::Null,
        }
    }

    /// `formatString`: a template's text, with what each `${…}` in it works out to. A call in one gives nothing, as in
    /// the React app: it names no catalog, and the board's surfaces have no default one (the library refuses it).
    fn format_string(&self, template: &Value, depth: usize) -> Option<String> {
        let parts = functions::parse_template(template.as_str()?)?;
        let says = |p: &Value| match p.get("@call").and_then(Value::as_str) {
            Some(name) if !name.starts_with('@') => String::new(),
            _ => text_of(&self.resolve_at(p, depth + 1)),
        };
        Some(parts.iter().map(says).collect())
    }

    /// A component's checks: whether it's valid, and the messages of the checks it fails.
    pub(super) fn checks(&self, props: &Map<String, Value>) -> (bool, Vec<String>) {
        let mut errors = vec![];
        for rule in list(props.get("checks").unwrap_or(&Value::Null)) {
            let condition = rule.get("condition").unwrap_or(&rule);
            let message = rule
                .get("message")
                .and_then(Value::as_str)
                .map(str::to_owned);
            let path_bound = condition.get("@path").is_some() && condition.get("@call").is_none();
            let got = self.resolve(condition);
            let (ok, said) = match got.as_object().filter(|o| o.contains_key("valid")) {
                Some(o) => (
                    truthy(o.get("valid").unwrap_or(&Value::Null)),
                    o.get("message").and_then(Value::as_str).map(str::to_owned),
                ),
                None => (truthy(&got), None),
            };
            if !ok {
                let msg = if path_bound {
                    said.or(message)
                } else {
                    message.or(said)
                };
                errors.push(msg.unwrap_or_else(|| "Validation failed".into()));
            }
        }
        (errors.is_empty(), errors)
    }

    /// A component's children: ids, or a template's (`{componentId, path}`), each with the data path it's drawn at.
    pub(super) fn children(&self, v: Option<&Value>) -> Vec<(String, String)> {
        match v {
            Some(Value::Array(ids)) => ids
                .iter()
                .filter_map(|c| match c {
                    Value::String(s) => Some((s.clone(), self.base.to_owned())),
                    Value::Object(o) => Some((
                        o.get("id")?.as_str()?.to_owned(),
                        o.get("basePath")
                            .and_then(Value::as_str)
                            .unwrap_or(self.base)
                            .to_owned(),
                    )),
                    _ => None,
                })
                .collect(),
            Some(Value::Object(o)) => {
                let (Some(cid), Some(path)) = (
                    o.get("componentId").and_then(Value::as_str),
                    o.get("path").and_then(Value::as_str),
                ) else {
                    return vec![];
                };
                let at = abs_path(path, self.base);
                let n = self
                    .surface
                    .get(&at)
                    .and_then(Value::as_array)
                    .map_or(0, |a| a.len().min(MAX_CHILDREN));
                (0..n)
                    .map(|i| (cid.to_owned(), format!("{}/{i}", at.trim_end_matches('/'))))
                    .collect()
            }
            _ => vec![],
        }
    }
}

pub(super) fn list(v: &Value) -> Vec<Value> {
    v.as_array().cloned().unwrap_or_default()
}

/// JavaScript's truthiness, and a check's result by its `valid`.
pub(super) fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|n| n != 0. && !n.is_nan()),
        Value::String(s) => !s.is_empty(),
        Value::Object(o) if o.contains_key("valid") => {
            truthy(o.get("valid").unwrap_or(&Value::Null))
        }
        _ => true,
    }
}

/// A number as JavaScript writes it.
pub(super) fn js_num(n: f64) -> String {
    if n.fract() == 0. && n.abs() < 1e21 {
        format!("{}", n as i64)
    } else {
        format!("{n}")
    }
}

/// A value as text (`String(v)`; nothing for none).
pub(super) fn text_of(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        Value::Number(n) => js_num(n.as_f64().unwrap_or(0.)),
        Value::Bool(b) => b.to_string(),
        other => other.to_string(),
    }
}

/// `^[a-zA-Z0-9._%+-]+@[a-zA-Z0-9.-]+\.[a-zA-Z]{2,}$`.
fn is_email(s: &str) -> bool {
    let Some((user, domain)) = s.split_once('@') else {
        return false;
    };
    let user_ok = !user.is_empty()
        && user
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "._%+-".contains(c));
    let Some((host, tld)) = domain.rsplit_once('.') else {
        return false;
    };
    user_ok
        && !host.is_empty()
        && host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || ".-".contains(c))
        && tld.len() >= 2
        && tld.chars().all(|c| c.is_ascii_alphabetic())
}

/// What `\d`, `\w` and `\s` are in JavaScript: ASCII's digits and word characters, and its own white space.
const DIGIT: &str = "0-9";
const WORD: &str = "0-9A-Za-z_";
const SPACE: &str = r"\x{9}-\x{d}\x{20}\x{a0}\x{1680}\x{2000}-\x{200a}\x{2028}\x{2029}\x{202f}\x{205f}\x{3000}\x{feff}";

/// What an escape stands for: one character, or one of the sets above (or all but it).
enum Escaped {
    One(char),
    Set { of: &'static str, not: bool },
}

/// `c`, as fancy_regex reads it anywhere.
fn literal(c: char) -> String {
    format!(r"\x{{{:x}}}", c as u32)
}

/// What follows a `\`, in a class or out of one; a letter that means nothing is itself.
fn escaped(chars: &mut Peekable<Chars>) -> Option<Escaped> {
    let set = |of, not| Some(Escaped::Set { of, not });
    // `n` hex digits, if they're there; else the escape is its own letter.
    let hex = |chars: &mut Peekable<Chars>, n: usize| {
        let digits: String = chars.clone().take(n).collect();
        let v =
            (digits.len() == n && digits.chars().all(|c| c.is_ascii_hexdigit())).then(|| {
                u32::from_str_radix(&digits, 16)
                    .ok()
                    .and_then(char::from_u32)
            })??;
        chars.nth(n - 1);
        Some(v)
    };
    Some(Escaped::One(match chars.next()? {
        'd' => return set(DIGIT, false),
        'D' => return set(DIGIT, true),
        'w' => return set(WORD, false),
        'W' => return set(WORD, true),
        's' => return set(SPACE, false),
        'S' => return set(SPACE, true),
        'n' => '\n',
        'r' => '\r',
        't' => '\t',
        'v' => '\x0b',
        'f' => '\x0c',
        '0' => '\0',
        'x' => hex(chars, 2).unwrap_or('x'),
        'u' => hex(chars, 4).unwrap_or('u'),
        c => c,
    }))
}

/// A class, from after its `[`: each character written so that it's only itself, so a `-` is a range between two single
/// characters and nowhere else, and there are no classes or operators inside. None for one that isn't closed.
fn js_class(chars: &mut Peekable<Chars>) -> Option<String> {
    let not = chars.next_if_eq(&'^').is_some();
    let atom = |chars: &mut Peekable<Chars>| match chars.next()? {
        // A backspace, in a class.
        '\\' if chars.next_if_eq(&'b').is_some() => Some(Escaped::One('\x08')),
        '\\' => escaped(chars),
        c => Some(Escaped::One(c)),
    };
    let write = |out: &mut String, a: &Escaped| match a {
        Escaped::One(c) => out.push_str(&literal(*c)),
        Escaped::Set { of, not: false } => out.push_str(of),
        Escaped::Set { of, not: true } => out.push_str(&format!("[^{of}]")),
    };
    let mut out = String::new();
    while chars.next_if_eq(&']').is_none() {
        let from = atom(chars)?;
        write(&mut out, &from);
        let mut ahead = chars.clone();
        if ahead.next() != Some('-') || ahead.peek().is_none_or(|c| *c == ']') {
            continue;
        }
        chars.next();
        let to = atom(chars)?;
        match (&from, &to) {
            (Escaped::One(_), Escaped::One(_)) => out.push('-'),
            _ => out.push_str(&literal('-')),
        }
        write(&mut out, &to);
    }
    Some(match (out.is_empty(), not) {
        (false, false) => format!("[{out}]"),
        (false, true) => format!("[^{out}]"),
        // `[]` is nothing, and `[^]` anything.
        (true, false) => "(?:(?!)a)".into(),
        (true, true) => r"[\x{0}-\x{10ffff}]".into(),
    })
}

/// A JavaScript pattern (without flags) as fancy_regex reads it. None for one that isn't a pattern.
fn js_pattern(pattern: &str) -> Option<String> {
    let mut out = String::with_capacity(pattern.len());
    let mut chars = pattern.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' => match chars.peek()? {
                'b' | 'B' => {
                    let (here, there) = if chars.next() == Some('b') {
                        ("?=", "?!")
                    } else {
                        ("?!", "?=")
                    };
                    out.push_str(&format!(
                        "(?:(?<![{WORD}])({here}[{WORD}])|(?<=[{WORD}])({there}[{WORD}]))"
                    ));
                }
                // A group matched before, by its number or its name.
                '1'..='9' | 'k' => out.push('\\'),
                _ => match escaped(&mut chars)? {
                    Escaped::One(c) => out.push_str(&literal(c)),
                    Escaped::Set { of, not } => {
                        out.push_str(&format!("[{}{of}]", if not { "^" } else { "" }))
                    }
                },
            },
            '[' => out.push_str(&js_class(&mut chars)?),
            '.' => out.push_str(r"[^\n\r\x{2028}\x{2029}]"),
            // A brace that counts nothing is itself.
            '{' if !counts(chars.clone()) => out.push_str(&literal(c)),
            '{' => {
                out.push(c);
                out.extend(chars.by_ref().take_while(|c| *c != '}'));
                out.push('}');
            }
            '}' | ']' => out.push_str(&literal(c)),
            _ => out.push(c),
        }
    }
    Some(out)
}

/// Whether what follows a `{` makes it a count: `{2}`, `{2,}`, `{2,4}`.
fn counts(chars: Peekable<Chars>) -> bool {
    let inside: String = chars.take_while(|c| *c != '}').collect();
    let digits = |s: &str| s.chars().all(|c| c.is_ascii_digit());
    match inside.split_once(',') {
        None => !inside.is_empty() && digits(&inside),
        Some((min, max)) => !min.is_empty() && digits(min) && digits(max),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use huntaway_a2ui::{ThreadEntry, ThreadSurfaces};

    #[test]
    fn works_out_paths() {
        assert_eq!(abs_path("/a/b", "/items/0"), "/a/b");
        assert_eq!(abs_path("name", "/items/0"), "/items/0/name");
        assert_eq!(abs_path("", "/items/0"), "/items/0");
        assert_eq!(abs_path("x", ""), "/x");
        assert!(is_email("a.b@example.com"));
        assert!(!is_email("a@b"));
    }

    #[test]
    fn binds_a_surface_as_the_renderer_does() {
        let mut t = ThreadSurfaces::board();
        let src = "surface(\"f\")\n$/form/name = \"Ivan\"\nname = TextField(\"Name\", $/form/name, checks=[?required])\nsend = Button(Text(\"Go\"), action=Event(\"go\", {name: $/form/name}))\nroot = Column([name, send])\n";
        t.sync(&[ThreadEntry::Block {
            key: "m@0".into(),
            source: src.into(),
        }]);
        let s = t.surface("f").unwrap().clone();
        let scope = Scope {
            surface: &s,
            base: "",
        };
        let name = &s.components["name"].properties;
        assert_eq!(scope.resolve(&name["value"]), json!("Ivan"));
        assert_eq!(scope.checks(name), (true, vec![]));
        let ctx = scope.resolve(&s.components["send"].properties["action"]["event"]["context"]);
        assert_eq!(ctx, json!({ "name": "Ivan" }));
        let mut empty = s.clone();
        empty.set("/form/name", Some(json!(""))).unwrap();
        let scope = Scope {
            surface: &empty,
            base: "",
        };
        assert_eq!(
            scope.checks(name),
            (false, vec!["Required check failed".to_owned()])
        );
        assert_eq!(
            scope
                .children(Some(&s.components["root"].properties["children"]))
                .len(),
            2
        );
    }

    #[test]
    fn makes_a_templates_children() {
        let mut t = ThreadSurfaces::board();
        let src = "surface(\"l\")\n$/items = [{n: \"a\"}, {n: \"b\"}]\nitem = Text($n)\nroot = List(_template($/items, item))\n";
        t.sync(&[ThreadEntry::Block {
            key: "m@0".into(),
            source: src.into(),
        }]);
        let s = t.surface("l").unwrap().clone();
        let scope = Scope {
            surface: &s,
            base: "",
        };
        let kids = scope.children(s.components[&s.root_id].properties.get("children"));
        assert_eq!(
            kids,
            vec![
                ("item".to_owned(), "/items/0".to_owned()),
                ("item".to_owned(), "/items/1".to_owned())
            ]
        );
        let inner = Scope {
            surface: &s,
            base: "/items/1",
        };
        assert_eq!(
            inner.resolve(&s.components["item"].properties["text"]),
            json!("b")
        );
    }

    /// What `@a2ui/web_core` gives for the same calls (rust/a2ui/scripts/fixtures.mjs).
    #[test]
    fn formats_as_the_library_does() {
        let fixture: Value = serde_json::from_str(include_str!(
            "../../../../../a2ui/tests/fixtures/functions.json"
        ))
        .unwrap();
        let mut t = ThreadSurfaces::board();
        t.sync(&[ThreadEntry::Block {
            key: "m@0".into(),
            source: "surface(\"f\")\nroot = Text(\"x\")\n".into(),
        }]);
        let mut s = t.surface("f").unwrap().clone();
        for (k, v) in fixture["data"].as_object().unwrap() {
            s.set(&format!("/{k}"), Some(v.clone())).unwrap();
        }
        let scope = Scope {
            surface: &s,
            base: "",
        };
        let mut wrong = vec![];
        for c in fixture["calls"].as_array().unwrap() {
            let got = scope.resolve(&json!({ "@call": c["name"], "args": c["args"] }));
            if got != c["gives"] {
                wrong.push(format!(
                    "{} {}: {got}, not {}",
                    c["name"], c["args"], c["gives"]
                ));
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }
}
