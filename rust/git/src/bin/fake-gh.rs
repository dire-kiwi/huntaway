//! A stand-in `gh` over a fake GitHub (docs/plan/10-testing.md): the port of `packages/testing/bin/fake-gh.ts` and
//! `fake-gh-repos.ts`, answering what the board and its agents run of the GitHub CLI from a JSON file instead of
//! GitHub, so that the gh tools, `gh-run`, pull requests' reads, merges and stacks are tested without the network or a
//! real repository on GitHub. It answers as the TypeScript one does, byte for byte: the same state file, lock, write
//! back, arguments, output and exit codes.
//!
//! The state is the JSON file named by $HUNTAWAY_FAKE_GH_STATE (`FakeGitHubState` in packages/testing/src/fakeGitHub.ts
//! has its types). It is read and written as plain JSON (`serde_json::Value`, key order kept), so what this file
//! doesn't know round-trips:
//!
//!   accounts     the logins gh has: { host, login, token, active? }. `auth token --hostname=H --user=U` prints U's
//!                token; a call made with a GH_CONFIG_DIR (the board's private config, its hosts.yml) acts as the
//!                account whose token is in it, and is refused (HTTP 401) for a token no account has; one without
//!                acts as the host's active account.
//!   repos        by `OWNER/REPO` (github.com) or `HOST/OWNER/REPO`: its default branch, pull requests (`pulls`: number,
//!                title, body, state OPEN|CLOSED|MERGED, head, base, headOid, mergeable, checks, reviews, comments,
//!                stack, mergeAsync…), issues, workflow runs, failed jobs' logs (`jobs`) and GitHub stacks (`stacks`:
//!                number → its pull requests, bottom first); for adding a project from GitHub its `description`,
//!                `private`, `fork`, `archived`, `pushed_at`, `collaborators`, `contributors`, the `source` folder a
//!                clone comes from, `cloneFails` and `cloneBreaks` (`checkout` or `after`).
//!   orgs, gitProtocol, createFails, pushFails
//!                an account's organizations by login, gh's clone protocol by host, why a `repo create` or its push
//!                fails.
//!   defaultRepo  the repository a call goes to when neither `--repo`, GH_REPO nor the working directory's `origin`
//!                remote names one.
//!   help         `gh <command> [sub] --help` texts by "command sub" (none: gh has no help, exit 1).
//!   routes       answers by the call's exact arguments joined with spaces ({ stdout, stderr, code } or { json }),
//!                taken before anything else: what a test needs that the rest doesn't do.
//!   calls        every call, appended: its arguments, working directory, the account it acted as (`as`), GH_HOST
//!                and GH_REPO, whether it had a token in its environment (`envToken`), its GH_CONFIG_DIR and the
//!                modes of that folder and its hosts.yml (`configModes`, octal), and the keyring's bus (`dbus`).
//!
//! What it answers: `--version`; `auth token|status`; `pr create|view|list|checks|diff|comment|edit|merge|close`;
//! `issue view|list|create|comment`; `run list|view` (and `view --job N --log-failed`); `repo view|clone|create`;
//! `config get git_protocol`; `api` for `user`, `user/repos`, `user/orgs`, `search/repositories`, `repos/O/R`,
//! `repos/O/R/pulls/N` (GET, PATCH), `.../pulls/N/merge` (PUT), `.../pulls/N/merge-async` (PUT, then GET of its id),
//! `repos/O/R/stacks/N`, GitHub stacks (POST `repos/O/R/stacks`, `…/stacks/N/add`, `…/stacks/N/unstack`), and
//! `graphql` for a pull request (paged review threads), many pull requests' states at once (aliased `pr0`…) and the
//! repositories an account contributed to. `--json` picks fields, and `--jq` takes a path (`.url`, `.a.b`). Calls
//! change the file under a lock (a folder beside it), so concurrent ones don't lose each other's changes; a SIGTERM
//! doesn't stop one holding it (it finishes, and exits with its own code, as the TypeScript one does).
//!
//! JavaScript's semantics are kept where the answers show them: `JSON.stringify(v, null, 2)` (integer keys first,
//! numbers as JavaScript writes them), `Number(x)`, `String(x)`, `??` against `undefined` (absent keys are left out of
//! what is written). `localeCompare` (`user/repos`' order by `pushed_at`) is a plain comparison, which is the same for
//! the timestamps it compares.

use std::collections::HashMap;
use std::fs;
use std::io::Write;
use std::process::{Command, Stdio};

use huntaway_protocol::json::js_number;
use serde_json::{Map, Number, Value};

const NOW: &str = "2026-11-12T00:00:00Z";
const ZERO_OID: &str = "0000000000000000000000000000000000000000";
const BAD_CREDENTIALS: &str = "HTTP 401: Bad credentials (https://api.github.com/graphql)\nTry authenticating with:  gh auth login";

// ---- Failing

/// How a call fails: as gh does (a message on stderr, or stdout for exit 8, and what it prints on stdout first), or
/// as the TypeScript fake's own errors do (`fake gh: <message>`, exit 1).
enum Fail {
    Gh {
        message: String,
        code: i32,
        stdout: String,
    },
    Other(String),
}

type R<T> = Result<T, Fail>;

fn fail<T>(message: impl Into<String>) -> R<T> {
    Err(Fail::Gh {
        message: message.into(),
        code: 1,
        stdout: String::new(),
    })
}

/// A GraphQL query that fails as gh does: its errors on stdout, `gh: <message>` on stderr, exit 1.
fn graphql_fail<T>(message: Value) -> R<T> {
    let text = js_str(Some(&message));
    let errors = obj()
        .set(
            "errors",
            Value::Array(vec![obj().set("message", message).done()]),
        )
        .done();
    Err(Fail::Gh {
        message: format!("gh: {text}"),
        code: 1,
        stdout: format!("{}\n", stringify(&errors, false)),
    })
}

fn other<T>(message: impl Into<String>) -> R<T> {
    Err(Fail::Other(message.into()))
}

// ---- JavaScript's values

fn env(k: &str) -> Option<String> {
    std::env::var_os(k).map(|v| v.to_string_lossy().into_owned())
}

/// `v[k]` of an object (undefined for anything else).
fn g<'a>(v: &'a Value, k: &str) -> Option<&'a Value> {
    v.as_object().and_then(|o| o.get(k))
}

/// `v?.[k]`.
fn go<'a>(v: Option<&'a Value>, k: &str) -> Option<&'a Value> {
    v.and_then(|v| g(v, k))
}

/// `v[k]`, neither undefined nor null (what `??` keeps).
fn nn<'a>(v: &'a Value, k: &str) -> Option<&'a Value> {
    g(v, k).filter(|x| !x.is_null())
}

/// `v[k] ?? d`.
fn or(v: &Value, k: &str, d: impl Into<Value>) -> Value {
    nn(v, k).cloned().unwrap_or_else(|| d.into())
}

/// `v ?? []` as a list (anything but an array is none).
fn arr(v: Option<&Value>) -> &[Value] {
    match v {
        Some(Value::Array(a)) => a,
        _ => &[],
    }
}

/// `a === b`, `None` being undefined (objects and arrays are never the same: they are copies here).
fn same(a: Option<&Value>, b: Option<&Value>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(Value::Null), Some(Value::Null)) => true,
        (Some(Value::Bool(x)), Some(Value::Bool(y))) => x == y,
        (Some(Value::String(x)), Some(Value::String(y))) => x == y,
        (Some(Value::Number(x)), Some(Value::Number(y))) => x.as_f64() == y.as_f64(),
        _ => false,
    }
}

/// `v === s`.
fn is_str(v: Option<&Value>, s: &str) -> bool {
    matches!(v, Some(Value::String(x)) if x == s)
}

/// `v === n`.
fn is_num(v: Option<&Value>, n: f64) -> bool {
    matches!(v, Some(Value::Number(x)) if x.as_f64() == Some(n))
}

/// `v === true`.
fn is_true(v: Option<&Value>) -> bool {
    matches!(v, Some(Value::Bool(true)))
}

/// A number as JavaScript writes it (`String(n)`).
fn fmt_f64(x: f64) -> String {
    if x.is_nan() {
        "NaN".into()
    } else if x.is_infinite() {
        if x > 0.0 { "Infinity" } else { "-Infinity" }.into()
    } else {
        js_number::text(x)
    }
}

fn num_text(n: &Number) -> String {
    const SAFE: u64 = 1 << 53;
    match (n.as_i64(), n.as_u64()) {
        (Some(i), _) if i.unsigned_abs() <= SAFE => i.to_string(),
        (_, Some(u)) if u <= SAFE => u.to_string(),
        _ => fmt_f64(n.as_f64().unwrap_or(f64::NAN)),
    }
}

/// A JavaScript number as JSON keeps it (NaN and the infinities as null, as `JSON.stringify` writes them).
fn num_val(x: f64) -> Value {
    if !x.is_finite() {
        Value::Null
    } else if x.fract() == 0.0 && x.abs() < 9.0e15 {
        Value::from(x as i64)
    } else {
        Number::from_f64(x).map_or(Value::Null, Value::Number)
    }
}

/// `String(v)` (and what a template literal makes of it), `None` being undefined.
fn js_str(v: Option<&Value>) -> String {
    match v {
        None => "undefined".into(),
        Some(Value::Null) => "null".into(),
        Some(Value::Bool(b)) => b.to_string(),
        Some(Value::Number(n)) => num_text(n),
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(a)) => a
            .iter()
            .map(|x| {
                if x.is_null() {
                    String::new()
                } else {
                    js_str(Some(x))
                }
            })
            .collect::<Vec<_>>()
            .join(","),
        Some(Value::Object(_)) => "[object Object]".into(),
    }
}

/// JavaScript's white space (`\s`, and what `trim` takes off).
fn js_space(c: char) -> bool {
    matches!(
        c,
        '\t' | '\n' | '\u{b}' | '\u{c}' | '\r' | ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'
            ..='\u{200a}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202f}'
                | '\u{205f}'
                | '\u{3000}'
                | '\u{feff}'
    )
}

/// `Number(s)` of a string.
fn str_number(s: &str) -> f64 {
    let t = s.trim_matches(js_space);
    if t.is_empty() {
        return 0.0;
    }
    for (prefix, radix) in [
        ("0x", 16),
        ("0X", 16),
        ("0o", 8),
        ("0O", 8),
        ("0b", 2),
        ("0B", 2),
    ] {
        if let Some(digits) = t.strip_prefix(prefix) {
            if digits.is_empty() || !digits.chars().all(|c| c.is_digit(radix)) {
                return f64::NAN;
            }
            return digits.chars().fold(0.0, |n, c| {
                n * f64::from(radix) + f64::from(c.to_digit(radix).unwrap_or(0))
            });
        }
    }
    let unsigned = t.strip_prefix(['+', '-']).unwrap_or(t);
    if unsigned == "Infinity" {
        return if t.starts_with('-') {
            f64::NEG_INFINITY
        } else {
            f64::INFINITY
        };
    }
    // StrDecimalLiteral: digits [. digits] or . digits, then an exponent.
    let b = unsigned.as_bytes();
    let mut i = 0;
    let int = b.iter().take_while(|c| c.is_ascii_digit()).count();
    i += int;
    let mut frac = 0;
    if b.get(i) == Some(&b'.') {
        i += 1;
        frac = b[i..].iter().take_while(|c| c.is_ascii_digit()).count();
        i += frac;
    }
    if int == 0 && frac == 0 {
        return f64::NAN;
    }
    if matches!(b.get(i), Some(b'e' | b'E')) {
        i += 1;
        if matches!(b.get(i), Some(b'+' | b'-')) {
            i += 1;
        }
        let exp = b[i..].iter().take_while(|c| c.is_ascii_digit()).count();
        if exp == 0 {
            return f64::NAN;
        }
        i += exp;
    }
    if i != b.len() {
        return f64::NAN;
    }
    t.parse::<f64>().unwrap_or(f64::NAN)
}

/// `Number(v)`, `None` being undefined.
fn to_number(v: Option<&Value>) -> f64 {
    match v {
        None => f64::NAN,
        Some(Value::Null) => 0.0,
        Some(Value::Bool(b)) => f64::from(u8::from(*b)),
        Some(Value::Number(n)) => n.as_f64().unwrap_or(f64::NAN),
        Some(Value::String(s)) => str_number(s),
        Some(a @ Value::Array(_)) => str_number(&js_str(Some(a))),
        Some(Value::Object(_)) => f64::NAN,
    }
}

/// `Math.max(0, ...xs)`.
fn js_max(xs: impl IntoIterator<Item = f64>) -> f64 {
    let mut m = 0.0f64;
    for x in xs {
        if x.is_nan() {
            return f64::NAN;
        }
        m = m.max(x);
    }
    m
}

/// Where `list.slice(start, end)` starts and ends.
fn slice_range(len: usize, start: f64, end: Option<f64>) -> (usize, usize) {
    let at = |x: f64| -> usize {
        let x = if x.is_nan() { 0.0 } else { x.trunc() };
        let len = len as f64;
        (if x < 0.0 {
            (len + x).max(0.0)
        } else {
            x.min(len)
        }) as usize
    };
    let (s, e) = (at(start), end.map_or(len, at));
    (s, e.max(s))
}

fn slice(list: &[Value], start: f64, end: Option<f64>) -> &[Value] {
    let (s, e) = slice_range(list.len(), start, end);
    &list[s..e]
}

/// An object made as a literal is: `opt` leaves an undefined value out, as `JSON.stringify` does.
struct Obj(Map<String, Value>);

fn obj() -> Obj {
    Obj(Map::new())
}

impl Obj {
    fn set(mut self, k: &str, v: impl Into<Value>) -> Self {
        self.0.insert(k.into(), v.into());
        self
    }
    fn opt(mut self, k: &str, v: Option<&Value>) -> Self {
        if let Some(v) = v {
            self.0.insert(k.into(), v.clone());
        }
        self
    }
    fn done(self) -> Value {
        Value::Object(self.0)
    }
}

/// `o[k] = v`, `None` being undefined (which `JSON.stringify` leaves out).
fn set_opt(o: &mut Value, k: &str, v: Option<Value>) {
    if let Some(m) = o.as_object_mut() {
        match v {
            Some(v) => {
                m.insert(k.into(), v);
            }
            None => {
                m.shift_remove(k);
            }
        }
    }
}

fn set(o: &mut Value, k: &str, v: impl Into<Value>) {
    set_opt(o, k, Some(v.into()));
}

/// `o[k] ??= d`, and what it is then.
fn ensure<'a>(o: &'a mut Value, k: &str, d: Value) -> R<&'a mut Value> {
    let Some(m) = o.as_object_mut() else {
        return other(format!(
            "Cannot create property '{k}' on {}",
            js_str(Some(o))
        ));
    };
    let slot = m.entry(k).or_insert(Value::Null);
    if slot.is_null() {
        *slot = d;
    }
    Ok(slot)
}

/// `o[k] ??= []`, as a list.
fn ensure_list<'a>(o: &'a mut Value, k: &str) -> R<&'a mut Vec<Value>> {
    match ensure(o, k, Value::Array(vec![]))? {
        Value::Array(a) => Ok(a),
        _ => other(format!("{k}.push is not a function")),
    }
}

// ---- JSON as JavaScript writes it

/// A key that is an array index, which JavaScript's objects keep first, in numeric order.
fn index_key(k: &str) -> Option<u32> {
    let n: u32 = k.parse().ok()?;
    (n != u32::MAX && n.to_string() == k).then_some(n)
}

/// An object's keys in JavaScript's order.
fn js_keys(o: &Map<String, Value>) -> Vec<&String> {
    let mut ints: Vec<(&String, u32)> = o
        .keys()
        .filter_map(|k| index_key(k).map(|n| (k, n)))
        .collect();
    ints.sort_by_key(|(_, n)| *n);
    let mut out: Vec<&String> = ints.into_iter().map(|(k, _)| k).collect();
    out.extend(o.keys().filter(|k| index_key(k).is_none()));
    out
}

fn quote(s: &str, out: &mut String) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
}

fn newline(indent: bool, depth: usize, out: &mut String) {
    if indent {
        out.push('\n');
        out.extend(std::iter::repeat_n(' ', 2 * depth));
    }
}

fn write_json(v: &Value, indent: bool, depth: usize, out: &mut String) {
    match v {
        Value::Null => out.push_str("null"),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Number(n) => out.push_str(&num_text(n)),
        Value::String(s) => quote(s, out),
        Value::Array(items) => {
            if items.is_empty() {
                out.push_str("[]");
                return;
            }
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                newline(indent, depth + 1, out);
                write_json(item, indent, depth + 1, out);
            }
            newline(indent, depth, out);
            out.push(']');
        }
        Value::Object(o) => {
            if o.is_empty() {
                out.push_str("{}");
                return;
            }
            out.push('{');
            for (i, k) in js_keys(o).into_iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                newline(indent, depth + 1, out);
                quote(k, out);
                out.push(':');
                if indent {
                    out.push(' ');
                }
                write_json(&o[k.as_str()], indent, depth + 1, out);
            }
            newline(indent, depth, out);
            out.push('}');
        }
    }
}

/// `JSON.stringify(v)`, or `JSON.stringify(v, null, 2)` with `indent`.
fn stringify(v: &Value, indent: bool) -> String {
    let mut out = String::new();
    write_json(v, indent, 0, &mut out);
    out
}

fn json(v: &Value) -> String {
    format!("{}\n", stringify(v, true))
}

// ---- The state

extern "C" fn on_sigterm(_: libc::c_int) {}

/// Runs `f` over the state, holding the lock (a folder beside the file), and writes it back (renamed into place).
fn with_state(f: impl FnOnce(&mut Value) -> R<String>) -> R<String> {
    let Some(path) = env("HUNTAWAY_FAKE_GH_STATE") else {
        return fail("fake gh: HUNTAWAY_FAKE_GH_STATE isn't set");
    };
    let lock = format!("{path}.lock");
    let mut held = false;
    for _ in 0..1000 {
        if fs::create_dir(&lock).is_ok() {
            held = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    if !held {
        return fail(format!("fake gh: {lock} is held"));
    }
    let result = (|| {
        let bytes = fs::read(&path).map_err(|e| {
            Fail::Other(if e.kind() == std::io::ErrorKind::NotFound {
                format!("ENOENT: no such file or directory, open '{path}'")
            } else {
                e.to_string()
            })
        })?;
        let mut state: Value = serde_json::from_str(&String::from_utf8_lossy(&bytes))
            .map_err(|e| Fail::Other(e.to_string()))?;
        if !state.is_object() {
            return other("Cannot read properties of the state: it isn't an object");
        }
        let out = f(&mut state);
        let tmp = format!("{path}.{}.tmp", std::process::id());
        fs::write(&tmp, json(&state)).map_err(|e| Fail::Other(e.to_string()))?;
        fs::rename(&tmp, &path).map_err(|e| Fail::Other(e.to_string()))?;
        out
    })();
    let _ = fs::remove_dir(&lock);
    result
}

// ---- Arguments

/// Flags that take no value.
const BOOLEAN: &[&str] = &[
    "draft",
    "fill",
    "comments",
    "name-only",
    "merge",
    "squash",
    "rebase",
    "auto",
    "delete-branch",
    "paginate",
    "log-failed",
    "web",
    "include",
    "help",
    "version",
    "admin",
    "force",
    "silent",
    // 6.11: repo create's.
    "private",
    "public",
    "internal",
    "push",
];

fn short(letter: &str) -> Option<&'static str> {
    Some(match letter {
        "R" => "repo",
        "X" => "method",
        "f" => "raw-field",
        "F" => "field",
        "q" => "jq",
        "b" => "body",
        "t" => "title",
        "B" => "base",
        "s" => "state",
        "L" => "limit",
        _ => return None,
    })
}

struct Parsed {
    positional: Vec<String>,
    flags: HashMap<String, Vec<String>>,
}

fn parse_args(args: &[String], api: bool) -> Parsed {
    let mut positional = Vec::new();
    let mut flags: HashMap<String, Vec<String>> = HashMap::new();
    let mut add = |k: &str, v: String| flags.entry(k.to_string()).or_default().push(v);
    let mut i = 0;
    while i < args.len() {
        let a = &args[i];
        if a == "--" {
            positional.extend(args[i + 1..].iter().cloned());
            break;
        }
        if let Some(flag) = a.strip_prefix("--") {
            if let Some((name, value)) = flag.split_once('=') {
                add(name, value.to_string());
            } else if BOOLEAN.contains(&flag) {
                add(flag, "true".into());
            } else {
                i += 1;
                add(flag, args.get(i).cloned().unwrap_or_default());
            }
        } else if a.starts_with('-') && a.chars().count() > 1 {
            let mut cs = a.chars();
            cs.next();
            let letter = cs.next().map(String::from).unwrap_or_default();
            let rest = cs.as_str();
            let name = if api && letter == "H" {
                "header".to_string()
            } else {
                short(&letter).map_or(letter, String::from)
            };
            if BOOLEAN.contains(&name.as_str()) {
                add(&name, "true".into());
            } else if !rest.is_empty() {
                add(&name, rest.strip_prefix('=').unwrap_or(rest).to_string());
            } else {
                i += 1;
                add(&name, args.get(i).cloned().unwrap_or_default());
            }
        } else {
            positional.push(a.clone());
        }
        i += 1;
    }
    Parsed { positional, flags }
}

fn one<'a>(p: &'a Parsed, k: &str) -> Option<&'a str> {
    p.flags.get(k).and_then(|v| v.first()).map(String::as_str)
}

fn yes(p: &Parsed, k: &str) -> bool {
    p.flags.contains_key(k)
}

fn pos(p: &Parsed, i: usize) -> Option<&str> {
    p.positional.get(i).map(String::as_str)
}

// ---- Who and where

/// The account a call acts as: the one whose token is in GH_CONFIG_DIR's hosts.yml, else the host's active one.
fn acting_as(state: &Value) -> R<Option<Value>> {
    let accounts = arr(nn(state, "accounts"));
    if let Some(dir) = env("GH_CONFIG_DIR").filter(|d| !d.is_empty()) {
        let Ok(bytes) = fs::read(format!("{dir}/hosts.yml")) else {
            return fail(BAD_CREDENTIALS);
        };
        let hosts = String::from_utf8_lossy(&bytes);
        // /oauth_token: "([^"]*)"/
        let token = hosts.find("oauth_token: \"").and_then(|at| {
            let rest = &hosts[at + "oauth_token: \"".len()..];
            rest.find('"')
                .map(|end| Value::String(rest[..end].to_string()))
        });
        return match accounts
            .iter()
            .find(|a| same(g(a, "token"), token.as_ref()))
        {
            Some(a) => Ok(Some(a.clone())),
            None => fail(BAD_CREDENTIALS),
        };
    }
    let host = env("GH_HOST").unwrap_or_else(|| "github.com".into());
    Ok(accounts
        .iter()
        .find(|a| is_str(g(a, "host"), &host) && is_true(g(a, "active")))
        .or_else(|| accounts.iter().find(|a| is_str(g(a, "host"), &host)))
        .cloned())
}

/// `as?.login`.
fn login_of(account: Option<&Value>) -> Option<&Value> {
    go(account, "login")
}

/// `as?.login ?? ""`.
fn login_or_empty(account: Option<&Value>) -> Value {
    login_of(account)
        .filter(|v| !v.is_null())
        .cloned()
        .unwrap_or_else(|| "".into())
}

fn git(args: &[&str]) -> Option<String> {
    let out = Command::new("git")
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    out.status.success().then(|| {
        String::from_utf8_lossy(&out.stdout)
            .trim_matches(js_space)
            .to_string()
    })
}

/// `/^[a-z+]+:\/\/(?:[^@/]*@)?([^/:]+)(?::\d+)?\/([^/]+)\/([^/]+)\/?$/i`: the host, owner and name of a URL.
fn url_parts(s: &str) -> Option<(String, String, String)> {
    let (scheme, rest) = s.split_once("://")?;
    if scheme.is_empty() || !scheme.chars().all(|c| c.is_ascii_alphabetic() || c == '+') {
        return None;
    }
    let tail = |t: &str| -> Option<(String, String, String)> {
        let host_end = t.find([':', '/'])?;
        let host = &t[..host_end];
        if host.is_empty() {
            return None;
        }
        let mut after = &t[host_end..];
        if let Some(port) = after.strip_prefix(':') {
            let digits = port.chars().take_while(char::is_ascii_digit).count();
            if digits == 0 {
                return None;
            }
            after = &port[digits..];
        }
        let path = after.strip_prefix('/')?;
        let path = path.strip_suffix('/').unwrap_or(path);
        let (owner, name) = path.split_once('/')?;
        (!owner.is_empty() && !name.is_empty() && !name.contains('/'))
            .then(|| (host.to_string(), owner.to_string(), name.to_string()))
    };
    // The user part, if there is one before any `/`; else none (the regex backtracks to that).
    let with_user = match (rest.find('@'), rest.find('/')) {
        (Some(at), slash) if slash.is_none_or(|s| at < s) => tail(&rest[at + 1..]),
        _ => None,
    };
    with_user.or_else(|| tail(rest))
}

/// `/^(?:[^@]*@)?([^:/]+):([^/]+)\/([^/]+)$/`: an scp-like remote's host, owner and name.
fn scp_parts(s: &str) -> Option<(String, String, String)> {
    let tail = |t: &str| -> Option<(String, String, String)> {
        let host_end = t.find([':', '/'])?;
        let host = &t[..host_end];
        let path = t[host_end..].strip_prefix(':')?;
        let (owner, name) = path.split_once('/')?;
        (!host.is_empty() && !owner.is_empty() && !name.is_empty() && !name.contains('/'))
            .then(|| (host.to_string(), owner.to_string(), name.to_string()))
    };
    let with_user = s.find('@').and_then(|at| tail(&s[at + 1..]));
    with_user.or_else(|| tail(s))
}

/// `OWNER/REPO` (github.com) or `HOST/OWNER/REPO` from a remote URL or a `[HOST/]OWNER/REPO`.
fn repo_key(given: &str) -> Option<String> {
    let trimmed = given.trim_matches(js_space);
    let mut s = trimmed.strip_suffix(".git").unwrap_or(trimmed);
    if let Some((host, owner, name)) = url_parts(s) {
        let host = host.to_lowercase();
        return Some(if host == "github.com" {
            format!("{owner}/{name}")
        } else {
            format!("{host}/{owner}/{name}")
        });
    }
    if let Some((host, owner, name)) = scp_parts(s) {
        return Some(if host == "github.com" {
            format!("{owner}/{name}")
        } else {
            format!("{host}/{owner}/{name}")
        });
    }
    s = s.strip_prefix("github.com/").unwrap_or(s);
    let parts: Vec<&str> = s.split('/').collect();
    ((parts.len() == 2 || parts.len() == 3) && parts.iter().all(|p| !p.is_empty()))
        .then(|| s.to_string())
}

fn repo_of(state: &Value, p: &Parsed) -> R<String> {
    let given = one(p, "repo")
        .map(String::from)
        .or_else(|| env("GH_REPO").filter(|r| !r.is_empty()));
    if let Some(given) = given {
        return match repo_key(&given) {
            Some(k) => Ok(k),
            None => fail(format!(
                "expected the \"[HOST/]OWNER/REPO\" format, got \"{given}\""
            )),
        };
    }
    if let Some(k) = git(&["remote", "get-url", "origin"]).and_then(|o| repo_key(&o)) {
        return Ok(k);
    }
    match nn(state, "defaultRepo") {
        Some(d) => Ok(js_str(Some(d))),
        None => fail("could not determine base repo: no git remotes found"),
    }
}

/// `state.repos ??= {}`, then the repository `key` or a failure.
fn repo_in(state: &mut Value, key: &str) -> R<()> {
    let repos = ensure(state, "repos", Value::Object(Map::new()))?;
    if nn(repos, key).is_none() {
        return fail(format!(
            "GraphQL: Could not resolve to a Repository with the name '{key}'. (repository)"
        ));
    }
    Ok(())
}

/// The repository `key`, which `repo_in` found.
fn repo_mut<'a>(state: &'a mut Value, key: &str) -> &'a mut Value {
    state
        .get_mut("repos")
        .and_then(|r| r.get_mut(key))
        .expect("repo_in found the repository")
}

fn repo_ref<'a>(state: &'a Value, key: &str) -> &'a Value {
    state
        .get("repos")
        .and_then(|r| r.get(key))
        .expect("repo_in found the repository")
}

fn web_host(key: &str) -> &str {
    let parts: Vec<&str> = key.split('/').collect();
    if parts.len() == 3 {
        parts[0]
    } else {
        "github.com"
    }
}

fn owner_name(key: &str) -> String {
    let parts: Vec<&str> = key.split('/').collect();
    parts[parts.len().saturating_sub(2)..].join("/")
}

fn pr_url(key: &str, n: &str) -> String {
    format!("https://{}/{}/pull/{n}", web_host(key), owner_name(key))
}

// ---- Output

/// `--json fields` of `value` (all of it with none), then `--jq`'s path.
fn shown(fields: Option<&str>, jq: Option<&str>, value: Value) -> String {
    let mut out = match fields {
        None => Some(value),
        Some(f) => Some(pick_fields(
            &value,
            &f.split(',').filter(|x| !x.is_empty()).collect::<Vec<_>>(),
        )),
    };
    if let Some(jq) = jq {
        for k in jq.split('.').filter(|x| !x.is_empty()) {
            out = match out {
                Some(Value::Object(o)) => o.get(k).cloned(),
                Some(Value::Array(a)) => {
                    if k == "length" {
                        Some(Value::from(a.len()))
                    } else {
                        index_key(k).and_then(|i| a.get(i as usize).cloned())
                    }
                }
                _ => None,
            };
        }
        return match out {
            Some(Value::String(s)) => format!("{s}\n"),
            other => json(&other.unwrap_or(Value::Null)),
        };
    }
    json(&out.unwrap_or(Value::Null))
}

fn shown_p(p: &Parsed, value: Value) -> String {
    shown(one(p, "json"), one(p, "jq"), value)
}

fn pick_fields(v: &Value, fields: &[&str]) -> Value {
    if let Value::Array(a) = v {
        return Value::Array(a.iter().map(|x| pick_fields(x, fields)).collect());
    }
    let mut o = Map::new();
    for f in fields {
        o.insert((*f).into(), nn(v, f).cloned().unwrap_or(Value::Null));
    }
    Value::Object(o)
}

fn check_run(c: &Value) -> Value {
    let bucket = g(c, "bucket");
    let pending = is_str(bucket, "pending");
    let conclusion = if is_str(bucket, "pass") {
        "SUCCESS"
    } else if is_str(bucket, "fail") {
        "FAILURE"
    } else if is_str(bucket, "skipping") {
        "SKIPPED"
    } else {
        ""
    };
    obj()
        .set("__typename", "CheckRun")
        .opt("name", g(c, "name"))
        .set("status", if pending { "IN_PROGRESS" } else { "COMPLETED" })
        .set("conclusion", conclusion)
        .set("workflowName", or(c, "workflow", ""))
        .set("detailsUrl", or(c, "link", ""))
        .set("startedAt", or(c, "startedAt", NOW))
        .set(
            "completedAt",
            or(
                c,
                "completedAt",
                if pending { Value::Null } else { NOW.into() },
            ),
        )
        .done()
}

/// A pull request as `gh pr view --json` has it.
fn pr_view(key: &str, pr: &Value) -> Value {
    let comments: Vec<Value> = arr(nn(pr, "comments"))
        .iter()
        .map(|c| {
            obj()
                .set("author", obj().opt("login", g(c, "author")).done())
                .opt("body", g(c, "body"))
                .set("createdAt", or(c, "createdAt", NOW))
                .set("authorAssociation", or(c, "authorAssociation", "NONE"))
                .done()
        })
        .collect();
    let reviews: Vec<Value> = arr(nn(pr, "reviews"))
        .iter()
        .map(|r| {
            obj()
                .set("author", obj().opt("login", g(r, "author")).done())
                .opt("state", g(r, "state"))
                .set("body", or(r, "body", ""))
                .set("submittedAt", or(r, "submittedAt", NOW))
                .set("authorAssociation", or(r, "authorAssociation", "NONE"))
                .done()
        })
        .collect();
    let conflicting = is_str(g(pr, "mergeable"), "CONFLICTING");
    obj()
        .opt("number", g(pr, "number"))
        .opt("title", g(pr, "title"))
        .opt("body", g(pr, "body"))
        .opt("state", g(pr, "state"))
        .set("isDraft", or(pr, "isDraft", false))
        .set("url", pr_url(key, &js_str(g(pr, "number"))))
        .set("author", obj().set("login", or(pr, "author", "")).done())
        .opt("headRefName", g(pr, "head"))
        .opt("baseRefName", g(pr, "base"))
        .set("headRefOid", or(pr, "headOid", ZERO_OID))
        .set("isCrossRepository", or(pr, "isCrossRepository", false))
        .set("mergeable", or(pr, "mergeable", "MERGEABLE"))
        .set(
            "mergeStateStatus",
            or(
                pr,
                "mergeStateStatus",
                if conflicting { "DIRTY" } else { "CLEAN" },
            ),
        )
        .set("reviewDecision", or(pr, "reviewDecision", ""))
        .set(
            "statusCheckRollup",
            Value::Array(arr(nn(pr, "checks")).iter().map(check_run).collect()),
        )
        .set("comments", Value::Array(comments))
        .set("reviews", Value::Array(reviews))
        .set("updatedAt", NOW)
        .set("mergedAt", or(pr, "merged_at", Value::Null))
        .set("closed", !is_str(g(pr, "state"), "OPEN"))
        .done()
}

/// Where a pull request is in its repository's GitHub stack, as the REST API says: its number, place (1 the bottom)
/// and size.
fn stack_place(repo: &Value, pr: &Value) -> Value {
    let Some(stack) = nn(pr, "stack") else {
        return Value::Null;
    };
    let list = arr(go(nn(repo, "stacks"), &js_str(Some(stack))).filter(|v| !v.is_null()));
    let position = list
        .iter()
        .position(|x| same(Some(x), g(pr, "number")))
        .map_or(0, |i| i + 1);
    obj()
        .set("number", stack.clone())
        .set("position", position)
        .set("size", list.len())
        .done()
}

/// A pull request as GitHub's REST API has it.
fn pr_rest(key: &str, pr: &Value, repo: &Value) -> Value {
    let state = g(pr, "state");
    let conflicting = is_str(g(pr, "mergeable"), "CONFLICTING");
    obj()
        .opt("number", g(pr, "number"))
        .opt("title", g(pr, "title"))
        .opt("body", g(pr, "body"))
        .set(
            "state",
            if is_str(state, "OPEN") {
                "open"
            } else {
                "closed"
            },
        )
        .set("merged", is_str(state, "MERGED"))
        .set("merged_at", or(pr, "merged_at", Value::Null))
        .set("html_url", pr_url(key, &js_str(g(pr, "number"))))
        .set(
            "head",
            obj()
                .opt("ref", g(pr, "head"))
                .set("sha", or(pr, "headOid", ZERO_OID))
                .done(),
        )
        .set("base", obj().opt("ref", g(pr, "base")).done())
        .set("draft", or(pr, "isDraft", false))
        .set("stack", stack_place(repo, pr))
        .set(
            "mergeable_state",
            or(
                pr,
                "mergeableState",
                if conflicting { "dirty" } else { "clean" },
            ),
        )
        .done()
}

// ---- Pull requests

fn pulls(repo: &mut Value) -> R<&mut Vec<Value>> {
    ensure_list(repo, "pulls")
}

fn pull_mut<'a>(state: &'a mut Value, key: &str, i: usize) -> &'a mut Value {
    &mut repo_mut(state, key)["pulls"][i]
}

fn pull_ref<'a>(state: &'a Value, key: &str, i: usize) -> &'a Value {
    &repo_ref(state, key)["pulls"][i]
}

fn current_branch() -> Option<String> {
    git(&["symbolic-ref", "--short", "HEAD"])
}

/// `/^https?:\/\/([^/]+)\/([^/]+)\/([^/]+)\/pull\/(\d+)/`: a pull request URL's key and number.
fn pr_url_parts(s: &str) -> Option<(String, String)> {
    let rest = s
        .strip_prefix("https://")
        .or_else(|| s.strip_prefix("http://"))?;
    let parts: Vec<&str> = rest.splitn(5, '/').collect();
    if parts.len() < 5 || parts[..3].iter().any(|p| p.is_empty()) || parts[3] != "pull" {
        return None;
    }
    let digits: String = parts[4].chars().take_while(char::is_ascii_digit).collect();
    if digits.is_empty() {
        return None;
    }
    let key = if parts[0] == "github.com" {
        format!("{}/{}", parts[1], parts[2])
    } else {
        format!("{}/{}/{}", parts[0], parts[1], parts[2])
    };
    Some((key, digits))
}

fn all_digits(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|c| c.is_ascii_digit())
}

/// The pull request a `pr` command names (number, URL or branch; the current branch's with none): its repository's key
/// and its place in `pulls`.
fn find_pr(state: &mut Value, p: &Parsed, target: Option<&str>) -> R<(String, usize)> {
    let mut reference = target.map(String::from);
    let url = target.and_then(pr_url_parts);
    // A pull request's URL names its repository: no other is looked for.
    let key = match url {
        None => repo_of(state, p)?,
        Some((key, n)) => {
            reference = Some(n);
            key
        }
    };
    repo_in(state, &key)?;
    if let Some(r) = reference.as_deref().filter(|r| all_digits(r)) {
        let n = str_number(r);
        let list = pulls(repo_mut(state, &key))?;
        return match list.iter().position(|x| is_num(g(x, "number"), n)) {
            Some(i) => Ok((key, i)),
            None => fail(format!(
                "GraphQL: Could not resolve to a PullRequest with the number of {}. (repository.pullRequest)",
                fmt_f64(n)
            )),
        };
    }
    let branch = match reference.or_else(current_branch) {
        Some(b) => b,
        None => return fail("could not determine the current branch"),
    };
    let list = pulls(repo_mut(state, &key))?;
    let all: Vec<usize> = (0..list.len())
        .filter(|&i| is_str(g(&list[i], "head"), &branch))
        .collect();
    let found = all
        .iter()
        .find(|&&i| is_str(g(&list[i], "state"), "OPEN"))
        .or(all.last());
    match found {
        Some(&i) => Ok((key, i)),
        None => fail(format!("no pull requests found for branch \"{branch}\"")),
    }
}

fn pr_command(
    state: &mut Value,
    account: Option<&Value>,
    sub: Option<&str>,
    p: &Parsed,
) -> R<String> {
    let target = pos(p, 2);
    match sub.unwrap_or("") {
        "create" => {
            let key = repo_of(state, p)?;
            repo_in(state, &key)?;
            let head = match one(p, "head").map(String::from).or_else(current_branch) {
                Some(h) => h,
                None => return fail("could not determine the current branch"),
            };
            let repo = repo_mut(state, &key);
            let base = match one(p, "base") {
                Some(b) => Value::String(b.into()),
                None => or(repo, "default_branch", "main"),
            };
            let list = pulls(repo)?;
            if let Some(open) = list.iter().find(|x| {
                is_str(g(x, "head"), &head)
                    && same(g(x, "base"), Some(&base))
                    && is_str(g(x, "state"), "OPEN")
            }) {
                return fail(format!(
                    "a pull request for branch \"{head}\" into branch \"{}\" already exists:\n{}",
                    js_str(Some(&base)),
                    pr_url(&key, &js_str(g(open, "number")))
                ));
            }
            let title = match one(p, "title") {
                Some(t) => t.to_string(),
                None if yes(p, "fill") => head.clone(),
                None => {
                    return fail(
                        "must provide `--title` and `--body` (or `--fill`) when not running interactively",
                    );
                }
            };
            let repo = repo_mut(state, &key);
            let numbers: Vec<f64> = arr(g(repo, "pulls"))
                .iter()
                .chain(arr(nn(repo, "issues")))
                .map(|x| to_number(g(x, "number")))
                .collect();
            let number = js_max(numbers) + 1.0;
            let head_oid = git(&["rev-parse", &head]);
            let pr = obj()
                .set("number", num_val(number))
                .set("title", title)
                .set("body", one(p, "body").unwrap_or(""))
                .set("state", "OPEN")
                .set("isDraft", yes(p, "draft"))
                .set("head", head.as_str())
                .set("base", base)
                .opt("headOid", head_oid.map(Value::String).as_ref())
                .set("author", login_or_empty(account))
                .set("checks", Value::Array(vec![]))
                .set("comments", Value::Array(vec![]))
                .set("reviews", Value::Array(vec![]))
                .set("stack", Value::Null)
                .set("merged_at", Value::Null)
                .done();
            pulls(repo)?.push(pr);
            Ok(format!("{}\n", pr_url(&key, &fmt_f64(number))))
        }
        "view" => {
            let (key, i) = find_pr(state, p, target)?;
            Ok(shown_p(p, pr_view(&key, pull_ref(state, &key, i))))
        }
        "list" => {
            let key = repo_of(state, p)?;
            let want = one(p, "state").unwrap_or("open").to_uppercase();
            repo_in(state, &key)?;
            let list = pulls(repo_mut(state, &key))?;
            let author = one(p, "author");
            let mut chosen: Vec<&Value> = list
                .iter()
                .filter(|x| want == "ALL" || is_str(g(x, "state"), &want))
                .filter(|x| {
                    one(p, "head").is_none_or(|h| is_str(g(x, "head"), h))
                        && one(p, "base").is_none_or(|b| is_str(g(x, "base"), b))
                })
                .filter(|x| match author {
                    None => true,
                    Some("@me") => same(g(x, "author"), login_of(account)),
                    Some(a) => is_str(g(x, "author"), a),
                })
                .collect();
            chosen.reverse();
            let limit = one(p, "limit").map_or(30.0, str_number);
            let (s, e) = slice_range(chosen.len(), 0.0, Some(limit));
            let out: Vec<Value> = chosen[s..e].iter().map(|x| pr_view(&key, x)).collect();
            Ok(shown_p(p, Value::Array(out)))
        }
        "checks" => {
            let (key, i) = find_pr(state, p, target)?;
            let pr = pull_ref(state, &key, i);
            let checks = arr(nn(pr, "checks"));
            if checks.is_empty() {
                return fail(format!(
                    "no checks reported on the '{}' branch",
                    js_str(g(pr, "head"))
                ));
            }
            let out = shown_p(p, Value::Array(checks.to_vec()));
            if checks.iter().any(|c| is_str(g(c, "bucket"), "pending")) {
                return Err(Fail::Gh {
                    message: out,
                    code: 8,
                    stdout: String::new(),
                });
            }
            Ok(out)
        }
        "diff" => {
            let (key, i) = find_pr(state, p, target)?;
            let diff =
                nn(pull_ref(state, &key, i), "diff").map_or(String::new(), |d| js_str(Some(d)));
            if !yes(p, "name-only") {
                return Ok(diff);
            }
            Ok(diff_names(&diff))
        }
        "comment" => {
            let (key, i) = find_pr(state, p, target)?;
            let login = login_or_empty(account);
            let pr = pull_mut(state, &key, i);
            let comments = ensure_list(pr, "comments")?;
            let Some(body) = one(p, "body") else {
                return fail("--body required when not running interactively");
            };
            comments.push(
                obj()
                    .set("author", login)
                    .set("body", body)
                    .set("createdAt", NOW)
                    .done(),
            );
            let n = comments.len();
            Ok(format!(
                "{}#issuecomment-{n}\n",
                pr_url(&key, &js_str(g(pr, "number")))
            ))
        }
        "edit" => {
            let (key, i) = find_pr(state, p, target)?;
            let pr = pull_mut(state, &key, i);
            if let Some(t) = one(p, "title") {
                set(pr, "title", t);
            }
            if let Some(b) = one(p, "body") {
                set(pr, "body", b);
            }
            let base = one(p, "base");
            // GitHub doesn't change the base of a pull request in a stack (4.8).
            if let Some(b) = base
                && !is_str(g(pr, "base"), b)
                && nn(pr, "stack").is_some()
            {
                return fail(
                    "GraphQL: Cannot change the base branch of a pull request in a stack (updatePullRequest)",
                );
            }
            if let Some(b) = base {
                set(pr, "base", b);
            }
            Ok(format!("{}\n", pr_url(&key, &js_str(g(pr, "number")))))
        }
        "merge" => {
            let (key, i) = find_pr(state, p, target)?;
            let pr = pull_mut(state, &key, i);
            let n = js_str(g(pr, "number"));
            if !is_str(g(pr, "state"), "OPEN") {
                return fail(format!(
                    "Pull request #{n} ({}) can't be merged: it is {}",
                    js_str(g(pr, "title")),
                    js_str(g(pr, "state")).to_lowercase()
                ));
            }
            if nn(pr, "stack").is_some() {
                return fail(format!(
                    "GraphQL: Pull request #{n} is in a stack: merge it with the merge-async API (mergePullRequest)"
                ));
            }
            if is_str(g(pr, "mergeable"), "CONFLICTING") {
                return fail(format!(
                    "Pull request #{n} is not mergeable: the merge commit cannot be cleanly created."
                ));
            }
            let method = if yes(p, "squash") {
                "squash"
            } else if yes(p, "rebase") {
                "rebase"
            } else {
                "merge"
            };
            if yes(p, "auto") {
                set(pr, "autoMerge", true);
                set(pr, "mergeMethod", method);
                return Ok(format!(
                    "✓ Pull request #{n} will be automatically merged via {method} when all requirements are met\n"
                ));
            }
            set(pr, "state", "MERGED");
            set(pr, "merged_at", NOW);
            set(pr, "mergeMethod", method);
            if yes(p, "delete-branch") {
                set(pr, "deletedBranch", true);
            }
            Ok(format!(
                "✓ Merged pull request #{n} ({})\n",
                js_str(g(pr, "title"))
            ))
        }
        "close" => {
            let (key, i) = find_pr(state, p, target)?;
            let pr = pull_mut(state, &key, i);
            set(pr, "state", "CLOSED");
            Ok(format!(
                "✓ Closed pull request #{} ({})\n",
                js_str(g(pr, "number")),
                js_str(g(pr, "title"))
            ))
        }
        other => fail(format!("unknown command \"{other}\" for \"gh pr\"")),
    }
}

/// `[...diff.matchAll(/^diff --git a\/(\S+) b\//gm)]`'s files, a line each.
fn diff_names(diff: &str) -> String {
    let mut out = String::new();
    let mut at_start = true;
    for (i, c) in diff.char_indices() {
        if at_start && let Some(rest) = diff[i..].strip_prefix("diff --git a/") {
            let end = rest.find(js_space).unwrap_or(rest.len());
            if end > 0 && rest[end..].starts_with(" b/") {
                out.push_str(&rest[..end]);
                out.push('\n');
            }
        }
        at_start = matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}');
    }
    out
}

// ---- Issues and runs

fn issue_command(
    state: &mut Value,
    account: Option<&Value>,
    sub: Option<&str>,
    p: &Parsed,
) -> R<String> {
    let key = repo_of(state, p)?;
    repo_in(state, &key)?;
    ensure_list(repo_mut(state, &key), "issues")?;
    let issue_url = |n: &str| format!("https://{}/{}/issues/{n}", web_host(&key), owner_name(&key));
    let find = |state: &Value, reference: Option<&str>| -> R<usize> {
        let r = reference.unwrap_or("");
        let digits = r.len() - r.bytes().rev().take_while(u8::is_ascii_digit).count();
        let n = if digits < r.len() {
            str_number(&r[digits..])
        } else {
            f64::NAN
        };
        match arr(g(repo_ref(state, &key), "issues"))
            .iter()
            .position(|x| is_num(g(x, "number"), n))
        {
            Some(i) => Ok(i),
            None => fail(format!(
                "GraphQL: Could not resolve to an issue or pull request with the number of {r}. (repository.issue)"
            )),
        }
    };
    let view = |x: &Value| -> Value {
        let labels: Vec<Value> = arr(nn(x, "labels"))
            .iter()
            .map(|name| obj().set("name", name.clone()).done())
            .collect();
        let comments: Vec<Value> = arr(nn(x, "comments"))
            .iter()
            .map(|c| {
                obj()
                    .set("author", obj().opt("login", g(c, "author")).done())
                    .opt("body", g(c, "body"))
                    .done()
            })
            .collect();
        obj()
            .opt("number", g(x, "number"))
            .opt("title", g(x, "title"))
            .opt("body", g(x, "body"))
            .opt("state", g(x, "state"))
            .set("url", issue_url(&js_str(g(x, "number"))))
            .set("author", obj().set("login", or(x, "author", "")).done())
            .set("assignees", Value::Array(vec![]))
            .set("labels", Value::Array(labels))
            .set("comments", Value::Array(comments))
            .set("createdAt", NOW)
            .set("updatedAt", NOW)
            .done()
    };
    match sub.unwrap_or("") {
        "view" => {
            let i = find(state, pos(p, 2))?;
            Ok(shown_p(p, view(&repo_ref(state, &key)["issues"][i])))
        }
        "list" => {
            let want = one(p, "state").unwrap_or("open").to_uppercase();
            let list: Vec<Value> = arr(g(repo_ref(state, &key), "issues"))
                .iter()
                .filter(|x| want == "ALL" || is_str(g(x, "state"), &want))
                .map(view)
                .collect();
            Ok(shown_p(p, Value::Array(list)))
        }
        "create" => {
            let repo = repo_mut(state, &key);
            let mut numbers: Vec<f64> = arr(g(repo, "issues"))
                .iter()
                .map(|x| to_number(g(x, "number")))
                .collect();
            numbers.extend(pulls(repo)?.iter().map(|x| to_number(g(x, "number"))));
            let number = js_max(numbers) + 1.0;
            let Some(title) = one(p, "title") else {
                return fail("must provide `--title`");
            };
            let labels: Vec<Value> = p
                .flags
                .get("label")
                .map(|l| l.iter().map(|x| Value::String(x.clone())).collect())
                .unwrap_or_default();
            let issue = obj()
                .set("number", num_val(number))
                .set("title", title)
                .set("body", one(p, "body").unwrap_or(""))
                .set("state", "OPEN")
                .set("author", login_or_empty(account))
                .set("labels", Value::Array(labels))
                .done();
            ensure_list(repo, "issues")?.push(issue);
            Ok(format!("{}\n", issue_url(&fmt_f64(number))))
        }
        "comment" => {
            let i = find(state, pos(p, 2))?;
            let login = login_or_empty(account);
            let issue = &mut repo_mut(state, &key)["issues"][i];
            let comments = ensure_list(issue, "comments")?;
            let Some(body) = one(p, "body") else {
                return fail("--body required");
            };
            comments.push(obj().set("author", login).set("body", body).done());
            let n = comments.len();
            Ok(format!(
                "{}#issuecomment-{n}\n",
                issue_url(&js_str(g(issue, "number")))
            ))
        }
        other => fail(format!("unknown command \"{other}\" for \"gh issue\"")),
    }
}

fn run_command(state: &mut Value, sub: Option<&str>, p: &Parsed) -> R<String> {
    let key = repo_of(state, p)?;
    repo_in(state, &key)?;
    let runs = arr(nn(repo_ref(state, &key), "runs")).to_vec();
    if sub == Some("list") {
        let list: Vec<Value> = runs
            .into_iter()
            .filter(|r| {
                one(p, "branch").is_none_or(|b| is_str(g(r, "headBranch"), b))
                    && one(p, "workflow").is_none_or(|w| is_str(g(r, "workflowName"), w))
            })
            .collect();
        let limit = one(p, "limit").map_or(20.0, str_number);
        return Ok(shown_p(
            p,
            Value::Array(slice(&list, 0.0, Some(limit)).to_vec()),
        ));
    }
    if sub == Some("view") && one(p, "job").is_some() {
        let job = one(p, "job").unwrap_or("");
        let key = repo_of(state, p)?;
        repo_in(state, &key)?;
        return match go(nn(repo_ref(state, &key), "jobs"), job).filter(|v| !v.is_null()) {
            Some(log) => Ok(js_str(Some(log))),
            None => fail(format!(
                "HTTP 404: Not Found (https://api.github.com/repos/jobs/{job})"
            )),
        };
    }
    if sub == Some("view") {
        let id = pos(p, 2).map_or(f64::NAN, str_number);
        let Some(run) = runs.iter().find(|r| is_num(g(r, "databaseId"), id)) else {
            return fail(format!(
                "HTTP 404: Not Found (https://api.github.com/repos/run/{})",
                fmt_f64(id)
            ));
        };
        if yes(p, "log-failed") {
            return Ok(nn(run, "log").map_or(String::new(), |l| js_str(Some(l))));
        }
        let s = |k: &str| nn(run, k).map_or(String::new(), |v| js_str(Some(v)));
        return Ok(format!(
            "{} · {}\n{} {}\n",
            s("workflowName"),
            js_str(g(run, "databaseId")),
            s("status"),
            s("conclusion")
        ));
    }
    fail(format!(
        "unknown command \"{}\" for \"gh run\"",
        sub.unwrap_or("")
    ))
}

// ---- The REST and GraphQL API

/// `--raw-field`/`-f` and `--field`/`-F` as a request's parameters (`-F` values parsed as JSON scalars).
fn fields_of(p: &Parsed) -> Map<String, Value> {
    /// `f.slice(0, f.indexOf("="))` and `f.slice(f.indexOf("=") + 1)`.
    fn split(f: &str) -> (String, String) {
        match f.find('=') {
            Some(i) => (f[..i].to_string(), f[i + 1..].to_string()),
            None => {
                let mut name = f.to_string();
                name.pop();
                (name, f.to_string())
            }
        }
    }
    let mut out = Map::new();
    for f in p.flags.get("raw-field").into_iter().flatten() {
        let (name, v) = split(f);
        out.insert(name, Value::String(v));
    }
    for f in p.flags.get("field").into_iter().flatten() {
        let (name, v) = split(f);
        let parsed = serde_json::from_str::<Value>(&v).unwrap_or(Value::String(v));
        // `name[]=v`, as gh sends an array, once for each of its values.
        if let Some(base) = name.strip_suffix("[]") {
            let mut list = match out.get(base) {
                Some(Value::Array(a)) => a.clone(),
                _ => vec![],
            };
            list.push(parsed);
            out.insert(base.to_string(), Value::Array(list));
        } else {
            out.insert(name, parsed);
        }
    }
    out
}

/// A string as it is, a number or boolean as text, anything else "".
fn str_(v: Option<&Value>) -> String {
    match v {
        Some(v @ (Value::String(_) | Value::Number(_) | Value::Bool(_))) => js_str(Some(v)),
        _ => String::new(),
    }
}

/// Merges pull request `i` of repository `key` by `method`. In a GitHub stack: it leaves it, and GitHub retargets the
/// level above to where it went and rebases it (`rebasedTo`).
fn merge(state: &mut Value, key: &str, i: usize, method: Value) -> R<()> {
    let repo = repo_mut(state, key);
    let pr = &mut repo["pulls"][i];
    set(pr, "state", "MERGED");
    set(pr, "merged_at", NOW);
    set(pr, "mergeMethod", method);
    set(pr, "mergeAsyncPending", false);
    let pr = pr.clone();
    let Some(stack) = nn(&pr, "stack") else {
        return Ok(());
    };
    let sk = js_str(Some(stack));
    let list = arr(go(nn(repo, "stacks"), &sk).filter(|v| !v.is_null())).to_vec();
    let at = list
        .iter()
        .position(|x| same(Some(x), g(&pr, "number")))
        .map_or(0, |i| i + 1);
    let above = pulls(repo)?
        .iter()
        .position(|x| same(g(x, "number"), list.get(at)));
    if let Some(stacks) = repo.get_mut("stacks").filter(|s| s.is_object()) {
        let left: Vec<Value> = list
            .into_iter()
            .filter(|n| !same(Some(n), g(&pr, "number")))
            .collect();
        set(stacks, &sk, Value::Array(left));
    }
    if let Some(a) = above {
        let above = &mut repo["pulls"][a];
        set_opt(above, "base", g(&pr, "base").cloned());
        match g(above, "rebasedTo").cloned() {
            Some(to) => set(above, "headOid", to),
            None => set(above, "mergeableState", "dirty"),
        }
    }
    Ok(())
}

/// A check as GraphQL's `statusCheckRollup.contexts` has it: a check run (of a workflow's job, with its suite), or a
/// status.
fn context_node(c: &Value, i: usize) -> Value {
    let bucket = g(c, "bucket");
    if is_str(g(c, "kind"), "status") {
        let state = if is_str(bucket, "pass") {
            "SUCCESS"
        } else if is_str(bucket, "fail") {
            "FAILURE"
        } else {
            "PENDING"
        };
        return obj()
            .set("__typename", "StatusContext")
            .opt("context", g(c, "name"))
            .set("state", state)
            .set("targetUrl", or(c, "link", Value::Null))
            .set("createdAt", or(c, "startedAt", NOW))
            .set("isRequired", or(c, "required", false))
            .done();
    }
    let pending = is_str(bucket, "pending");
    let conclusion = nn(c, "conclusion").cloned().unwrap_or_else(|| {
        if is_str(bucket, "pass") {
            "SUCCESS".into()
        } else if is_str(bucket, "fail") {
            "FAILURE".into()
        } else if is_str(bucket, "skipping") {
            "SKIPPED".into()
        } else {
            Value::Null
        }
    });
    let suite = match g(c, "workflow") {
        None => Value::Null,
        Some(workflow) => {
            let s = nn(c, "suite");
            obj()
                .set(
                    "databaseId",
                    go(s, "id")
                        .filter(|v| !v.is_null())
                        .cloned()
                        .unwrap_or(Value::from(1)),
                )
                .set(
                    "status",
                    go(s, "status")
                        .filter(|v| !v.is_null())
                        .cloned()
                        .unwrap_or_else(|| {
                            if pending { "IN_PROGRESS" } else { "COMPLETED" }.into()
                        }),
                )
                .set(
                    "workflowRun",
                    obj()
                        .set("workflow", obj().set("name", workflow.clone()).done())
                        .done(),
                )
                .done()
        }
    };
    obj()
        .set("__typename", "CheckRun")
        .set("databaseId", or(c, "id", 1000 + i))
        .opt("name", g(c, "name"))
        .set("status", if pending { "IN_PROGRESS" } else { "COMPLETED" })
        .set("conclusion", if pending { Value::Null } else { conclusion })
        .set("detailsUrl", or(c, "link", Value::Null))
        .set("isRequired", or(c, "required", false))
        .set("checkSuite", suite)
        .done()
}

fn author_node(login: Option<&Value>, bot: Option<&Value>) -> Value {
    obj()
        .set("__typename", if is_true(bot) { "Bot" } else { "User" })
        .opt("login", login)
        .done()
}

/// A pull request's review threads from `after` (a page's cursor: the index of its first), `page` at a time.
fn threads_of(key: &str, pr: &Value, after: Option<&str>) -> Value {
    let all = arr(nn(pr, "reviewThreads"));
    let size = nn(pr, "threadsPage").map_or(100.0, |v| to_number(Some(v)));
    let start = after.map_or(0.0, str_number);
    let url = pr_url(key, &js_str(g(pr, "number")));
    let nodes: Vec<Value> = slice(all, start, Some(start + size))
        .iter()
        .enumerate()
        .map(|(i, t)| {
            let at = fmt_f64(start + i as f64);
            let comments: Vec<Value> = arr(g(t, "comments"))
                .iter()
                .enumerate()
                .map(|(j, c)| {
                    obj()
                        .set("id", or(c, "id", format!("t{at}c{j}")))
                        .set("author", author_node(g(c, "author"), g(c, "bot")))
                        .set("authorAssociation", or(c, "authorAssociation", "NONE"))
                        .opt("body", g(c, "body"))
                        .set("url", or(c, "url", format!("{url}#discussion_t{at}c{j}")))
                        .set("createdAt", or(c, "createdAt", NOW))
                        .opt("path", g(t, "path"))
                        .set("line", or(c, "line", Value::Null))
                        .set("originalLine", or(c, "line", Value::Null))
                        .done()
                })
                .collect();
            obj()
                .opt("path", g(t, "path"))
                .set(
                    "comments",
                    obj().set("nodes", Value::Array(comments)).done(),
                )
                .done()
        })
        .collect();
    let next = start + size;
    let more = next < all.len() as f64;
    obj()
        .set(
            "pageInfo",
            obj()
                .set("hasNextPage", more)
                .set(
                    "endCursor",
                    if more {
                        Value::String(fmt_f64(next))
                    } else {
                        Value::Null
                    },
                )
                .done(),
        )
        .set("nodes", Value::Array(nodes))
        .done()
}

/// A pull request as `PrWatch`'s query has it (huntaway-server's github/prWatch/pr.ts `QUERY`).
fn pr_node(key: &str, pr: &Value) -> Value {
    let view = pr_view(key, pr);
    let url = js_str(g(&view, "url"));
    let contexts: Vec<Value> = arr(nn(pr, "checks"))
        .iter()
        .enumerate()
        .map(|(i, c)| context_node(c, i))
        .collect();
    let commit = obj()
        .opt("oid", g(&view, "headRefOid"))
        .set(
            "statusCheckRollup",
            obj()
                .set(
                    "contexts",
                    obj().set("nodes", Value::Array(contexts)).done(),
                )
                .done(),
        )
        .done();
    let comments: Vec<Value> = arr(nn(pr, "comments"))
        .iter()
        .enumerate()
        .map(|(i, c)| {
            obj()
                .set("id", or(c, "id", format!("c{i}")))
                .set("author", author_node(g(c, "author"), g(c, "bot")))
                .set("authorAssociation", or(c, "authorAssociation", "NONE"))
                .opt("body", g(c, "body"))
                .set("url", or(c, "url", format!("{url}#issuecomment-{}", i + 1)))
                .set("createdAt", or(c, "createdAt", NOW))
                .done()
        })
        .collect();
    let reviews: Vec<Value> = arr(nn(pr, "reviews"))
        .iter()
        .enumerate()
        .map(|(i, r)| {
            obj()
                .set("id", or(r, "id", format!("r{i}")))
                .set("author", author_node(g(r, "author"), g(r, "bot")))
                .set("authorAssociation", or(r, "authorAssociation", "NONE"))
                .opt("state", g(r, "state"))
                .set("body", or(r, "body", ""))
                .set(
                    "url",
                    or(r, "url", format!("{url}#pullrequestreview-{}", i + 1)),
                )
                .set("submittedAt", or(r, "submittedAt", NOW))
                .done()
        })
        .collect();
    obj()
        .opt("url", g(&view, "url"))
        .opt("number", g(pr, "number"))
        .opt("title", g(pr, "title"))
        .opt("state", g(pr, "state"))
        .opt("isDraft", g(&view, "isDraft"))
        .opt("baseRefName", g(pr, "base"))
        .opt("headRefOid", g(&view, "headRefOid"))
        .opt("mergeable", g(&view, "mergeable"))
        .opt("mergeStateStatus", g(&view, "mergeStateStatus"))
        .set("reviewDecision", or(pr, "reviewDecision", Value::Null))
        .set(
            "commits",
            obj()
                .set(
                    "nodes",
                    Value::Array(vec![obj().set("commit", commit).done()]),
                )
                .done(),
        )
        .set(
            "comments",
            obj().set("nodes", Value::Array(comments)).done(),
        )
        .set("reviews", obj().set("nodes", Value::Array(reviews)).done())
        .set("reviewThreads", threads_of(key, pr, None))
        .done()
}

/// `api graphql`: a pull request by `owner`, `name` and `number` (its review threads after `after`, for a page past
/// the first), or many pull requests' states at once (`o0`, `n0`, `p0`…, aliased `pr0`…), as the board asks. A pull
/// request with `unreadable` fails the query with that message.
fn graphql(state: &mut Value, account: Option<&Value>, p: &Parsed) -> R<Value> {
    let vars = fields_of(p);
    let host = one(p, "hostname")
        .map(String::from)
        .or_else(|| env("GH_HOST"))
        .unwrap_or_else(|| "github.com".into());
    let key_of = |owner: &str, name: &str| {
        if host == "github.com" {
            format!("{owner}/{name}")
        } else {
            format!("{host}/{owner}/{name}")
        }
    };
    if vars.contains_key("o0") {
        let mut data = Map::new();
        let mut errors = Vec::new();
        let mut i = 0;
        while vars.contains_key(&format!("o{i}")) {
            let key = key_of(
                &str_(vars.get(&format!("o{i}"))),
                &str_(vars.get(&format!("n{i}"))),
            );
            let n = to_number(vars.get(&format!("p{i}")));
            let pr = arr(go(
                go(nn(state, "repos"), &key).filter(|v| !v.is_null()),
                "pulls",
            )
            .filter(|v| !v.is_null()))
            .iter()
            .find(|x| is_num(g(x, "number"), n));
            if let Some(unreadable) = pr.and_then(|pr| g(pr, "unreadable")) {
                return graphql_fail(unreadable.clone());
            }
            let Some(pr) = pr else {
                errors.push(
                    obj()
                        .set(
                            "message",
                            format!(
                                "Could not resolve to a PullRequest with the number of {}.",
                                fmt_f64(n)
                            ),
                        )
                        .done(),
                );
                data.insert(
                    format!("pr{i}"),
                    obj().set("pullRequest", Value::Null).done(),
                );
                i += 1;
                continue;
            };
            let node = pr_node(&key, pr);
            data.insert(
                format!("pr{i}"),
                obj()
                    .set(
                        "pullRequest",
                        obj()
                            .opt("state", g(&node, "state"))
                            .opt("headRefOid", g(&node, "headRefOid"))
                            .opt("commits", g(&node, "commits"))
                            .done(),
                    )
                    .done(),
            );
            i += 1;
        }
        let out = obj().set("data", Value::Object(data));
        return Ok(if errors.is_empty() {
            out.done()
        } else {
            out.set("errors", Value::Array(errors)).done()
        });
    }
    let owner = str_(vars.get("owner"));
    let name = str_(
        vars.get("name")
            .filter(|v| !v.is_null())
            .or_else(|| vars.get("repo")),
    );
    let named = format!("{owner}/{name}");
    let key = key_of(&owner, &name);
    if go(nn(state, "repos"), &key)
        .filter(|v| !v.is_null())
        .is_none()
    {
        return graphql_fail(
            format!("Could not resolve to a Repository with the name '{named}'.").into(),
        );
    }
    let n = to_number(vars.get("number"));
    let list = pulls(repo_mut(state, &key))?;
    let Some(pr) = list.iter().find(|x| is_num(g(x, "number"), n)) else {
        return graphql_fail(
            format!(
                "Could not resolve to a PullRequest with the number of {}.",
                fmt_f64(n)
            )
            .into(),
        );
    };
    if let Some(unreadable) = g(pr, "unreadable") {
        return graphql_fail(unreadable.clone());
    }
    if let Some(after) = vars.get("after") {
        let threads = threads_of(&key, pr, Some(&str_(Some(after))));
        return Ok(obj()
            .set(
                "data",
                obj()
                    .set(
                        "repository",
                        obj()
                            .set("pullRequest", obj().set("reviewThreads", threads).done())
                            .done(),
                    )
                    .done(),
            )
            .done());
    }
    Ok(obj()
        .set(
            "data",
            obj()
                .set("viewer", obj().set("login", login_or_empty(account)).done())
                .set(
                    "repository",
                    obj().set("pullRequest", pr_node(&key, pr)).done(),
                )
                .done(),
        )
        .done())
}

/// `^repos/([^/]+)/([^/]+)/stacks(?:/(\d+)/(add|unstack))?$`: the owner, name, stack and what to do with it.
fn stacks_route(e: &str) -> Option<(&str, &str, Option<&str>, Option<&str>)> {
    let parts: Vec<&str> = e.split('/').collect();
    if parts.iter().any(|p| p.is_empty()) || parts[0] != "repos" || parts.get(3) != Some(&"stacks")
    {
        return None;
    }
    match parts.len() {
        4 => Some((parts[1], parts[2], None, None)),
        6 if all_digits(parts[4]) && matches!(parts[5], "add" | "unstack") => {
            Some((parts[1], parts[2], Some(parts[4]), Some(parts[5])))
        }
        _ => None,
    }
}

/// `^repos/([^/]+)/([^/]+)(?:/(pulls|stacks)/(\d+)(?:/(merge|merge-async)(?:/([^/]+))?)?)?$`.
struct Rest<'a> {
    owner: &'a str,
    name: &'a str,
    kind: Option<&'a str>,
    number: &'a str,
    action: Option<&'a str>,
    id: Option<&'a str>,
}

fn rest_route(e: &str) -> Option<Rest<'_>> {
    let parts: Vec<&str> = e.split('/').collect();
    if parts.iter().any(|p| p.is_empty())
        || parts[0] != "repos"
        || !matches!(parts.len(), 3 | 5..=7)
    {
        return None;
    }
    let mut r = Rest {
        owner: parts[1],
        name: parts[2],
        kind: None,
        number: "",
        action: None,
        id: None,
    };
    if parts.len() >= 5 {
        if !matches!(parts[3], "pulls" | "stacks") || !all_digits(parts[4]) {
            return None;
        }
        r.kind = Some(parts[3]);
        r.number = parts[4];
    }
    if parts.len() >= 6 {
        if !matches!(parts[5], "merge" | "merge-async") {
            return None;
        }
        r.action = Some(parts[5]);
    }
    r.id = parts.get(6).copied();
    Some(r)
}

fn api_command(state: &mut Value, account: Option<&Value>, p: &Parsed) -> R<String> {
    let Some(endpoint_given) = pos(p, 1) else {
        return fail("must pass an endpoint");
    };
    let fields = fields_of(p);
    let method = one(p, "method")
        .unwrap_or(if fields.is_empty() { "GET" } else { "POST" })
        .to_uppercase();
    let jq = one(p, "jq");
    let out = |v: Value| shown(None, jq, v);
    if endpoint_given == "graphql" {
        if let Some(v) = contributed_query(state, account, &str_(fields.get("query"))) {
            return Ok(out(v));
        }
        return Ok(out(graphql(state, account, p)?));
    }
    let mut endpoint = endpoint_given
        .strip_prefix('/')
        .unwrap_or(endpoint_given)
        .to_string();
    if endpoint.contains("{owner}") || endpoint.contains("{repo}") {
        let on = owner_name(&repo_of(state, p)?);
        let mut parts = on.split('/');
        let (owner, name) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
        endpoint = endpoint.replace("{owner}", owner).replace("{repo}", name);
    }
    let host = one(p, "hostname");
    let key_of = |o: &str, r: &str| match host {
        None | Some("github.com") => format!("{o}/{r}"),
        Some(h) => format!("{h}/{o}/{r}"),
    };
    if endpoint == "user" {
        return Ok(out(obj().set("login", login_or_empty(account)).done()));
    }
    // 6.11: the repositories an account can clone, its organizations, a search.
    if let Some(listed) = repos_api(state, account, &endpoint, &fields) {
        return Ok(out(listed));
    }
    // GitHub stacks (4.8): POST `repos/O/R/stacks` makes one of `pull_requests` (bottom first); POST `…/stacks/N/add`
    // puts more on its top; POST `…/stacks/N/unstack` takes every pull request out of it.
    if let Some((o, r, st_n, st_op)) = stacks_route(&endpoint)
        && method == "POST"
    {
        let key = key_of(o, r);
        repo_in(state, &key)?;
        let given: Vec<f64> = match fields.get("pull_requests") {
            Some(Value::Array(a)) => a.iter().map(|v| to_number(Some(v))).collect(),
            _ => vec![],
        };
        let repo = repo_mut(state, &key);
        ensure(repo, "stacks", Value::Object(Map::new()))?;
        /// `pulls(repo).find((x) => x.number === k) ?? fail(…)`, by `k` as JSON (`None`: a number JSON can't hold).
        fn pr_of(repo: &mut Value, k: &Value, n: Option<f64>) -> R<usize> {
            let found = pulls(repo)?.iter().position(|x| match n {
                Some(n) => is_num(g(x, "number"), n),
                None => same(g(x, "number"), Some(k)),
            });
            match found {
                Some(i) => Ok(i),
                None => fail(format!(
                    "gh: Pull request #{} not found (HTTP 422)",
                    n.map_or_else(|| js_str(Some(k)), fmt_f64)
                )),
            }
        }
        let by_num = |n: f64| (num_val(n), Some(n));
        if st_op == Some("unstack") {
            let sn = st_n.unwrap_or("");
            let Some(list) = nn(&repo["stacks"], sn).cloned() else {
                return fail("gh: Not Found (HTTP 404)");
            };
            for k in arr(Some(&list)) {
                let i = pr_of(repo, k, None)?;
                set(&mut repo["pulls"][i], "stack", Value::Null);
            }
            if let Some(s) = repo["stacks"].as_object_mut() {
                s.shift_remove(sn);
            }
            return Ok(out(obj()
                .set("number", num_val(str_number(sn)))
                .set("pull_requests", Value::Array(vec![]))
                .done()));
        }
        for &k in &given {
            let (kv, kn) = by_num(k);
            let i = pr_of(repo, &kv, kn)?;
            let pr = &repo["pulls"][i];
            if !is_str(g(pr, "state"), "OPEN") {
                return fail(format!(
                    "gh: Pull request #{} isn't open (HTTP 422)",
                    fmt_f64(k)
                ));
            }
            if nn(pr, "stack").is_some() && st_op != Some("add") {
                return fail(format!(
                    "gh: Pull request #{} is in a stack already (HTTP 422)",
                    fmt_f64(k)
                ));
            }
        }
        let n = match st_n {
            Some(s) => str_number(s),
            None => {
                let keys: Vec<f64> = repo["stacks"]
                    .as_object()
                    .map(|o| js_keys(o).into_iter().map(|k| str_number(k)).collect())
                    .unwrap_or_default();
                js_max(keys) + 1.0
            }
        };
        let mut list: Vec<Value> = match st_n {
            Some(s) => match nn(&repo["stacks"], s) {
                Some(l) => arr(Some(l)).to_vec(),
                None => return fail("gh: Not Found (HTTP 404)"),
            },
            None => vec![],
        };
        // Each on the one below: its base is the head of the one below it.
        let mut stack_each = || -> R<()> {
            for &k in &given {
                if let Some(last) = list.last().cloned() {
                    let below = pr_of(repo, &last, None)?;
                    let (kv, kn) = by_num(k);
                    let i = pr_of(repo, &kv, kn)?;
                    let below = &repo["pulls"][below];
                    if !same(g(&repo["pulls"][i], "base"), g(below, "head")) {
                        return fail(format!(
                            "gh: Pull request #{} isn't based on #{}'s branch (HTTP 422)",
                            fmt_f64(k),
                            js_str(g(below, "number"))
                        ));
                    }
                }
                let (kv, kn) = by_num(k);
                let i = pr_of(repo, &kv, kn)?;
                set(&mut repo["pulls"][i], "stack", num_val(n));
                list.push(num_val(k));
            }
            Ok(())
        };
        let stacked = stack_each();
        if let Some(s) = st_n {
            // `list` is the stack's own array: what was put on it stays, failing or not.
            set(&mut repo["stacks"], s, Value::Array(list.clone()));
        }
        stacked?;
        set(&mut repo["stacks"], &fmt_f64(n), Value::Array(list.clone()));
        let prs: Vec<Value> = list
            .into_iter()
            .map(|k| obj().set("number", k).done())
            .collect();
        return Ok(out(obj()
            .set("number", num_val(n))
            .set("pull_requests", Value::Array(prs))
            .done()));
    }
    let Some(m) = rest_route(&endpoint) else {
        return fail("gh: Not Found (HTTP 404)");
    };
    let key = key_of(m.owner, m.name);
    repo_in(state, &key)?;
    let repo = repo_mut(state, &key);
    let Some(kind) = m.kind else {
        return Ok(out(obj()
            .set("full_name", owner_name(&key))
            .set("default_branch", or(repo, "default_branch", "main"))
            .done()));
    };
    let n = str_number(m.number);
    if kind == "stacks" {
        let Some(list) = go(nn(repo, "stacks"), &fmt_f64(n))
            .filter(|v| !v.is_null())
            .cloned()
        else {
            return fail("gh: Not Found (HTTP 404)");
        };
        let mut prs = Vec::new();
        for k in arr(Some(&list)) {
            let found = pulls(repo)?.iter().find(|x| same(g(x, "number"), Some(k)));
            prs.push(
                obj()
                    .set("number", k.clone())
                    .set(
                        "state",
                        if is_str(go(found, "state"), "OPEN") {
                            "open"
                        } else {
                            "closed"
                        },
                    )
                    .set(
                        "merged_at",
                        go(found, "merged_at")
                            .filter(|v| !v.is_null())
                            .cloned()
                            .unwrap_or(Value::Null),
                    )
                    .done(),
            );
        }
        return Ok(out(obj()
            .set("number", num_val(n))
            .set("pull_requests", Value::Array(prs))
            .done()));
    }
    let Some(i) = pulls(repo)?.iter().position(|x| is_num(g(x, "number"), n)) else {
        return fail("gh: Not Found (HTTP 404)");
    };
    let Some(action) = m.action else {
        if method == "PATCH" {
            let pr = &mut repo["pulls"][i];
            if let Some(Value::String(t)) = fields.get("title") {
                set(pr, "title", t.as_str());
            }
            if let Some(Value::String(b)) = fields.get("body") {
                set(pr, "body", b.as_str());
            }
            if let Some(Value::String(b)) = fields.get("base") {
                if nn(pr, "stack").is_some() {
                    return fail(
                        "gh: Cannot change the base branch of a pull request in a stack (HTTP 422)",
                    );
                }
                set(pr, "base", b.as_str());
            }
            if is_str(fields.get("state"), "closed") {
                set(pr, "state", "CLOSED");
            }
        }
        let repo = repo_ref(state, &key);
        return Ok(out(pr_rest(&key, &repo["pulls"][i], repo)));
    };
    let merge_method = || {
        let m = str_(fields.get("merge_method"));
        if m.is_empty() { "merge".to_string() } else { m }
    };
    if action == "merge" {
        if method != "PUT" {
            return fail("gh: Not Found (HTTP 404)");
        }
        if !is_str(g(&repo["pulls"][i], "state"), "OPEN") {
            return fail("gh: Pull Request is not mergeable (HTTP 405)");
        }
        merge(state, &key, i, merge_method().into())?;
        return Ok(out(obj()
            .set("merged", true)
            .set("message", "Pull Request successfully merged")
            .done()));
    }
    // merge-async: PUT starts it, GET of its id says how it went.
    if m.id.is_some() {
        let pr = &repo["pulls"][i];
        if is_true(g(pr, "mergeAsyncPending")) {
            let method = or(pr, "mergeMethod", "merge");
            merge(state, &key, i, method)?;
        }
        let pr = pull_ref(state, &key, i);
        let merged = is_str(g(pr, "state"), "MERGED");
        return Ok(out(obj()
            .set("status", if merged { "merged" } else { "failed" })
            .set(
                "details",
                if merged {
                    obj().set("sha", or(pr, "headOid", "")).done()
                } else {
                    obj().set("message", "not merged").done()
                },
            )
            .done()));
    }
    if method != "PUT" {
        return fail("gh: Not Found (HTTP 404)");
    }
    let pr = &mut repo["pulls"][i];
    let how = or(pr, "mergeAsync", "merged");
    let mm = merge_method();
    if is_str(Some(&how), "failed") {
        return Ok(out(obj()
            .set("status", "failed")
            .set("details", obj().set("message", "Merge conflict").done())
            .done()));
    }
    if is_str(Some(&how), "pending") {
        set(pr, "mergeAsyncPending", true);
        set(pr, "mergeMethod", mm);
        return Ok(out(obj()
            .set("status", "pending")
            .set(
                "details",
                obj()
                    .set("uuid", format!("u{}", js_str(g(pr, "number"))))
                    .done(),
            )
            .done()));
    }
    merge(state, &key, i, mm.into())?;
    let pr = pull_ref(state, &key, i);
    Ok(out(obj()
        .set("status", "merged")
        .set("details", obj().set("sha", or(pr, "headOid", "")).done())
        .done()))
}

// ---- 6.11: repositories as an account sees them, cloning and creating them (fake-gh-repos.ts)
//
// A repository's `owner` is the first part of its key; `collaborators` and `contributors` list other logins that see
// it (`user/repos`) or contributed to it (the GraphQL query); `cloneFails` fails a clone before it starts, and
// `cloneBreaks` after it: its checkout (`checkout`, which git keeps), or gh once it's whole (`after`, a fork's parent
// it can't add). `orgs` (by login) are an account's organizations. A clone runs `git clone <source>` and points
// `origin` at the repository on GitHub; a repository made with `repo create` is added to `repos` (`created: true`,
// `private`, and `pushed` when it was pushed), unless `createFails` says why it can't be, and its push fails when
// `pushFails` says why (the repository and remote stay, as with gh).

fn owner_of(key: &str) -> &str {
    let parts: Vec<&str> = key.split('/').collect();
    if parts.len() >= 2 {
        parts[parts.len() - 2]
    } else {
        ""
    }
}

fn name_of(key: &str) -> &str {
    key.rsplit('/').next().unwrap_or("")
}

fn host_of(key: &str) -> &str {
    web_host(key)
}

/// The REST API's view of a repository.
fn rest(key: &str, r: &Value) -> Value {
    obj()
        .set("full_name", format!("{}/{}", owner_of(key), name_of(key)))
        .set("name", name_of(key))
        .set("description", or(r, "description", Value::Null))
        .set("private", or(r, "private", false))
        .set("fork", or(r, "fork", false))
        .set("archived", or(r, "archived", false))
        .set("pushed_at", or(r, "pushed_at", Value::Null))
        .set(
            "html_url",
            format!(
                "https://{}/{}/{}",
                host_of(key),
                owner_of(key),
                name_of(key)
            ),
        )
        .done()
}

/// git with the board's `GIT_CONFIG_*` settings left out, so a clone from a folder on this machine is allowed. Fails
/// with what Node's `execFileSync` says.
fn git_plain(args: &[&str], cwd: Option<&str>) -> Result<(), String> {
    let mut c = Command::new("git");
    c.args(args);
    for (k, _) in std::env::vars_os() {
        if k.to_string_lossy().starts_with("GIT_CONFIG_") {
            c.env_remove(&k);
        }
    }
    if let Some(d) = cwd {
        c.current_dir(d);
    }
    let out = c
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .map_err(|e| format!("spawnSync git {e}"))?;
    if out.status.success() {
        return Ok(());
    }
    let mut message = format!("Command failed: git {}", args.join(" "));
    if !out.stderr.is_empty() {
        message.push('\n');
        message.push_str(&String::from_utf8_lossy(&out.stderr));
    }
    Err(message)
}

/// The repositories of the state in JavaScript's order.
fn repos_all(state: &Value) -> Vec<(&String, &Value)> {
    match nn(state, "repos") {
        Some(Value::Object(o)) => js_keys(o)
            .into_iter()
            .map(|k| (k, &o[k.as_str()]))
            .collect(),
        _ => vec![],
    }
}

/// `new URLSearchParams(q).get(name)`.
fn search_param(q: &str, name: &str) -> Option<String> {
    let decode = |s: &str| -> String {
        let b = s.as_bytes();
        let mut out = Vec::with_capacity(b.len());
        let mut i = 0;
        while i < b.len() {
            match b[i] {
                b'+' => out.push(b' '),
                b'%' if i + 2 < b.len()
                    && b[i + 1].is_ascii_hexdigit()
                    && b[i + 2].is_ascii_hexdigit() =>
                {
                    let hex = std::str::from_utf8(&b[i + 1..i + 3]).unwrap_or("0");
                    out.push(u8::from_str_radix(hex, 16).unwrap_or(0));
                    i += 2;
                }
                c => out.push(c),
            }
            i += 1;
        }
        String::from_utf8_lossy(&out).into_owned()
    };
    q.split('&').filter(|s| !s.is_empty()).find_map(|pair| {
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        (decode(k) == name).then(|| decode(v))
    })
}

/// `gh api <endpoint>` for what fake-gh-repos.ts answers, or none for the rest.
fn repos_api(
    state: &Value,
    account: Option<&Value>,
    endpoint: &str,
    fields: &Map<String, Value>,
) -> Option<Value> {
    let login = login_or_empty(account);
    let all = repos_all(state);
    if endpoint.starts_with("user/repos") {
        let query = endpoint.find('?').map_or(endpoint, |i| &endpoint[i + 1..]);
        let page = str_number(&search_param(query, "page").unwrap_or_else(|| "1".into()));
        let mut mine: Vec<Value> = all
            .iter()
            .filter(|(k, r)| {
                is_str(Some(&login), owner_of(k))
                    || arr(nn(r, "collaborators"))
                        .iter()
                        .any(|c| same(Some(c), Some(&login)))
            })
            .map(|(k, r)| rest(k, r))
            .collect();
        let pushed = |v: &Value| nn(v, "pushed_at").map_or(String::new(), |p| js_str(Some(p)));
        mine.sort_by_key(|a| std::cmp::Reverse(pushed(a)));
        return Some(Value::Array(
            slice(&mine, (page - 1.0) * 100.0, Some(page * 100.0)).to_vec(),
        ));
    }
    if endpoint.starts_with("user/orgs") {
        let orgs = arr(go(nn(state, "orgs"), &js_str(Some(&login))).filter(|v| !v.is_null()));
        return Some(Value::Array(
            orgs.iter()
                .map(|o| obj().set("login", o.clone()).done())
                .collect(),
        ));
    }
    if endpoint.starts_with("search/repositories") {
        let q = match fields.get("q") {
            Some(Value::String(q)) => q.as_str(),
            _ => "",
        };
        let split: Vec<&str> = q.split(js_space).filter(|w| !w.is_empty()).collect();
        let words: Vec<&str> = split.iter().copied().filter(|w| !w.contains(':')).collect();
        let users: Vec<String> = split
            .iter()
            .filter_map(|w| w.strip_prefix("user:"))
            .map(str::to_lowercase)
            .collect();
        let items: Vec<Value> = all
            .iter()
            .filter(|(k, _)| {
                users.contains(&owner_of(k).to_lowercase())
                    && words
                        .iter()
                        .all(|w| name_of(k).to_lowercase().contains(&w.to_lowercase()))
            })
            .map(|(k, r)| rest(k, r))
            .collect();
        return Some(
            obj()
                .set("total_count", items.len())
                .set("items", Value::Array(items))
                .done(),
        );
    }
    None
}

/// The GraphQL query for the repositories `as` contributed to (others'), or none for another query.
fn contributed_query(state: &Value, account: Option<&Value>, query: &str) -> Option<Value> {
    if !query.contains("repositoriesContributedTo") {
        return None;
    }
    let login = login_or_empty(account);
    let nodes: Vec<Value> = repos_all(state)
        .into_iter()
        .filter(|(k, r)| {
            !is_str(Some(&login), owner_of(k))
                && arr(nn(r, "contributors"))
                    .iter()
                    .any(|c| same(Some(c), Some(&login)))
        })
        .map(|(k, r)| {
            let x = rest(k, r);
            obj()
                .set("nameWithOwner", x["full_name"].clone())
                .set("name", x["name"].clone())
                .set("description", x["description"].clone())
                .set("isPrivate", x["private"].clone())
                .set("isFork", x["fork"].clone())
                .set("isArchived", x["archived"].clone())
                .set("pushedAt", x["pushed_at"].clone())
                .set("url", x["html_url"].clone())
                .done()
        })
        .collect();
    Some(
        obj()
            .set(
                "data",
                obj()
                    .set(
                        "viewer",
                        obj()
                            .set(
                                "repositoriesContributedTo",
                                obj().set("nodes", Value::Array(nodes)).done(),
                            )
                            .done(),
                    )
                    .done(),
            )
            .done(),
    )
}

/// `gh repo clone <repo> <dest>`: a clone of the repository's `source` folder, its `origin` the repository on GitHub.
fn repo_clone(state: &Value, positional: &[String]) -> R<String> {
    let Some(given) = positional.get(2) else {
        return fail("repo clone: a repository is required");
    };
    let dest = positional.get(3).map_or(name_of(given), String::as_str);
    let Some(key) = repo_key(given) else {
        return fail(format!(
            "expected the \"[HOST/]OWNER/REPO\" format, got \"{given}\""
        ));
    };
    let Some(repo) = go(nn(state, "repos"), &key).filter(|v| !v.is_null()) else {
        return fail(format!(
            "GraphQL: Could not resolve to a Repository with the name '{}/{}'. (repository)",
            owner_of(&key),
            name_of(&key)
        ));
    };
    if let Some(why) = g(repo, "cloneFails") {
        return fail(js_str(Some(why)));
    }
    let Some(source) = nn(repo, "source") else {
        return fail(format!("fake gh: {key} has no source folder to clone"));
    };
    let source = js_str(Some(source));
    let checkout = is_str(g(repo, "cloneBreaks"), "checkout");
    let mut args = vec!["clone", "-q"];
    if checkout {
        args.push("--no-checkout");
    }
    args.extend([source.as_str(), dest]);
    if let Err(e) = git_plain(&args, None) {
        return fail(format!("git clone failed: {e}"));
    }
    let url = if given.contains('@') {
        given.clone()
    } else {
        format!(
            "https://{}/{}/{}.git",
            host_of(&key),
            owner_of(&key),
            name_of(&key)
        )
    };
    git_plain(&["-C", dest, "remote", "set-url", "origin", &url], None).map_err(Fail::Other)?;
    // Git keeps a clone whose checkout failed; gh fails after a whole clone when it can't add a fork's parent.
    if checkout {
        return fail(
            "error: external filter 'false' failed\nfatal: README: smudge filter broken failed\nwarning: Clone succeeded, but checkout failed.",
        );
    }
    if is_str(g(repo, "cloneBreaks"), "after") {
        return fail("failed to run git: couldn't fetch upstream");
    }
    Ok(String::new())
}

/// `gh repo create [HOST/][OWNER/]NAME --private|--public --source DIR --remote origin [--push]`.
fn repo_create(state: &mut Value, account: Option<&Value>, p: &Parsed) -> R<String> {
    let Some(given) = pos(p, 2) else {
        return fail("repo create: a name is required");
    };
    let parts: Vec<&str> = given.split('/').collect();
    let host = if parts.len() == 3 {
        parts[0]
    } else {
        "github.com"
    };
    let owner = if parts.len() >= 2 {
        parts[parts.len() - 2].to_string()
    } else {
        match login_of(account).filter(|v| !v.is_null()) {
            Some(login) => js_str(Some(login)),
            None => return fail("fake gh: no account to own the repository"),
        }
    };
    let name = parts.last().copied().unwrap_or("");
    let key = if host == "github.com" {
        format!("{owner}/{name}")
    } else {
        format!("{host}/{owner}/{name}")
    };
    if let Some(why) = g(state, "createFails") {
        return fail(js_str(Some(why)));
    }
    if go(nn(state, "repos"), &key).is_some() {
        return fail("GraphQL: Name already exists on this account (createRepository)");
    }
    let Some(source) = one(p, "source") else {
        return fail("fake gh: --source is required");
    };
    let repo = obj()
        .set("private", yes(p, "private"))
        .set("created", true)
        .set("pushed", false)
        .set("pushed_at", Value::Null)
        .done();
    set(
        ensure(state, "repos", Value::Object(Map::new()))?,
        &key,
        repo,
    );
    let url = format!("https://{host}/{owner}/{name}.git");
    git_plain(
        &[
            "-C",
            source,
            "remote",
            "add",
            one(p, "remote").unwrap_or("origin"),
            &url,
        ],
        None,
    )
    .map_err(Fail::Other)?;
    if yes(p, "push") {
        if let Some(why) = g(state, "pushFails") {
            return fail(js_str(Some(why)));
        }
        set(repo_mut(state, &key), "pushed", true);
    }
    Ok(format!("https://{host}/{owner}/{name}\n"))
}

/// `gh config get git_protocol --host H`: the state's, else gh's default.
fn git_protocol(state: &Value, host: Option<&str>) -> String {
    let protocol =
        go(nn(state, "gitProtocol"), host.unwrap_or("github.com")).filter(|v| !v.is_null());
    format!("{}\n", protocol.map_or("https".into(), |v| js_str(Some(v))))
}

// ---- The rest

fn auth_command(state: &Value, sub: Option<&str>, p: &Parsed) -> R<String> {
    let accounts = arr(nn(state, "accounts"));
    if sub == Some("token") {
        let host = one(p, "hostname").unwrap_or("github.com");
        let user = one(p, "user");
        let found = accounts.iter().find(|a| {
            is_str(g(a, "host"), host)
                && match user {
                    None => is_true(g(a, "active")),
                    Some(u) => is_str(g(a, "login"), u),
                }
        });
        return match found {
            Some(a) => Ok(format!("{}\n", js_str(g(a, "token")))),
            None => fail(format!(
                "no oauth token found for {host}{}",
                user.map_or(String::new(), |u| format!(" account {u}"))
            )),
        };
    }
    if sub == Some("status") {
        let mut hosts = Map::new();
        for a in accounts {
            let entry = obj()
                .opt("login", g(a, "login"))
                .set("active", is_true(g(a, "active")))
                .set("state", "success")
                .opt("host", g(a, "host"))
                .done();
            let slot = hosts.entry(js_str(g(a, "host"))).or_insert(Value::Null);
            if slot.is_null() {
                *slot = Value::Array(vec![]);
            }
            if let Value::Array(list) = slot {
                list.push(entry);
            }
        }
        return Ok(json(&obj().set("hosts", Value::Object(hosts)).done()));
    }
    fail(format!(
        "unknown command \"{}\" for \"gh auth\"",
        sub.unwrap_or("")
    ))
}

fn repo_command(state: &mut Value, sub: Option<&str>, p: &Parsed) -> R<String> {
    // 6.11: cloning and creating a repository.
    if sub == Some("clone") {
        return repo_clone(state, &p.positional);
    }
    if sub == Some("create") {
        let account = acting_as(state)?;
        return repo_create(state, account.as_ref(), p);
    }
    if sub != Some("view") {
        return fail(format!(
            "unknown command \"{}\" for \"gh repo\"",
            sub.unwrap_or("")
        ));
    }
    let key = match pos(p, 2) {
        None => repo_of(state, p)?,
        Some(given) => match repo_key(given) {
            Some(k) => k,
            None => return fail("bad repository"),
        },
    };
    repo_in(state, &key)?;
    let repo = repo_ref(state, &key);
    Ok(shown_p(
        p,
        obj()
            .set("nameWithOwner", owner_name(&key))
            .set(
                "defaultBranchRef",
                obj().set("name", or(repo, "default_branch", "main")).done(),
            )
            .set(
                "url",
                format!("https://{}/{}", web_host(&key), owner_name(&key)),
            )
            .done(),
    ))
}

fn out_raw(s: &str) {
    let mut o = std::io::stdout().lock();
    let _ = o.write_all(s.as_bytes());
    let _ = o.flush();
}

fn err_raw(s: &str) {
    let mut e = std::io::stderr().lock();
    let _ = e.write_all(s.as_bytes());
    let _ = e.flush();
}

fn answer(state: &mut Value, argv: &[String]) -> R<String> {
    if let Some(route) = go(nn(state, "routes"), &argv.join(" ")) {
        if route.is_null() {
            return other("Cannot read properties of null (reading 'json')");
        }
        let stdout = match g(route, "json") {
            None => nn(route, "stdout").map_or(String::new(), |s| js_str(Some(s))),
            Some(v) => json(v),
        };
        let code = g(route, "code");
        if code.is_some() && !is_num(code, 0.0) {
            out_raw(&stdout);
            return Err(Fail::Gh {
                message: nn(route, "stderr").map_or(String::new(), |s| js_str(Some(s))),
                code: to_number(code) as i32,
                stdout: String::new(),
            });
        }
        if let Some(stderr) = g(route, "stderr") {
            err_raw(&js_str(Some(stderr)));
        }
        return Ok(stdout);
    }
    if argv.first().map(String::as_str) == Some("--version") {
        return Ok("gh version 2.0.0 (fake)\n".into());
    }
    if argv.iter().any(|a| a == "--help" || a == "-h") {
        let words: Vec<&str> = argv
            .iter()
            .map(String::as_str)
            .filter(|a| !a.starts_with('-'))
            .collect();
        let w0 = words.first().copied().unwrap_or("");
        let w1 = words.get(1).copied().unwrap_or("");
        let help = nn(state, "help");
        let text = go(help, &format!("{w0} {w1}"))
            .filter(|v| !v.is_null())
            .or_else(|| go(help, w0).filter(|v| !v.is_null()));
        return match text {
            Some(t) => Ok(js_str(Some(t))),
            None => fail(format!(
                "unknown command \"{}\" for \"gh\"",
                words.join(" ")
            )),
        };
    }
    let command = argv.first().map(String::as_str);
    let sub = argv.get(1).map(String::as_str);
    let p = parse_args(argv, command == Some("api"));
    if command == Some("auth") {
        return auth_command(state, sub, &p);
    }
    // 6.11: the protocol gh clones with.
    if command == Some("config") && sub == Some("get") && pos(&p, 2) == Some("git_protocol") {
        return Ok(git_protocol(state, one(&p, "host")));
    }
    let account = acting_as(state)?;
    let account = account.as_ref();
    match command.unwrap_or("") {
        "pr" => pr_command(state, account, sub, &p),
        "issue" => issue_command(state, account, sub, &p),
        "run" => run_command(state, sub, &p),
        "api" => api_command(state, account, &p),
        "repo" => repo_command(state, sub, &p),
        c => fail(format!("unknown command \"{c}\" for \"gh\"")),
    }
}

/// The modes of GH_CONFIG_DIR and its hosts.yml (octal), if it has one.
fn config_modes() -> Value {
    use std::os::unix::fs::PermissionsExt;
    let Some(dir) = env("GH_CONFIG_DIR").filter(|d| !d.is_empty()) else {
        return Value::Null;
    };
    let mut out = Vec::new();
    for path in [dir.clone(), format!("{dir}/hosts.yml")] {
        match fs::metadata(&path) {
            Ok(m) => out.push(Value::String(format!(
                "{:o}",
                m.permissions().mode() & 0o777
            ))),
            Err(_) => return Value::Null,
        }
    }
    Value::Array(out)
}

fn run() -> i32 {
    let argv: Vec<String> = std::env::args_os()
        .skip(1)
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    let result = with_state(|state| {
        // The account, read before answering: the token in its environment is what the board gave it.
        let login = if argv.first().map(String::as_str) == Some("auth") {
            Value::Null
        } else {
            match acting_as(state) {
                Ok(a) => login_of(a.as_ref()).cloned().unwrap_or(Value::Null),
                Err(_) => Value::Null,
            }
        };
        let opt_env = |k: &str| env(k).map_or(Value::Null, Value::String);
        let call = obj()
            .set(
                "args",
                Value::Array(argv.iter().map(|a| Value::String(a.clone())).collect()),
            )
            .set(
                "cwd",
                std::env::current_dir().map_or(String::new(), |d| d.to_string_lossy().into_owned()),
            )
            .set("as", login)
            .set("host", opt_env("GH_HOST"))
            .set("repo", opt_env("GH_REPO"))
            .set(
                "envToken",
                [
                    "GH_TOKEN",
                    "GITHUB_TOKEN",
                    "GH_ENTERPRISE_TOKEN",
                    "GITHUB_ENTERPRISE_TOKEN",
                ]
                .iter()
                .any(|v| env(v).is_some_and(|t| !t.is_empty())),
            )
            .set("configDir", opt_env("GH_CONFIG_DIR"))
            .set("configModes", config_modes())
            .set("dbus", opt_env("DBUS_SESSION_BUS_ADDRESS"))
            .done();
        ensure_list(state, "calls")?.push(call);
        answer(state, &argv)
    });
    match result {
        Ok(out) => {
            out_raw(&out);
            0
        }
        Err(Fail::Gh {
            message,
            code,
            stdout,
        }) => {
            out_raw(&stdout);
            if code == 8 {
                out_raw(&message);
            } else if message.ends_with('\n') || message.is_empty() {
                err_raw(&message);
            } else {
                err_raw(&format!("{message}\n"));
            }
            code
        }
        Err(Fail::Other(message)) => {
            err_raw(&format!("fake gh: {message}\n"));
            1
        }
    }
}

fn main() {
    // A call its caller stops (the board interrupting gh calls run together once one fails) is sent SIGTERM, whose
    // default would end it at once: one holding the state's lock would leave it held, and every later call would fail
    // on it (HE-121). Caught, the signal lets the call finish: it answers, writes the state, lets go of the lock and
    // exits with its own code, as the TypeScript fake does (its `process.on("SIGTERM", …)` listener never gets to run:
    // Node's signal handle doesn't keep the loop alive once the synchronous `main` has returned). A caught signal, unlike
    // an ignored one, is back to its default in the git this runs.
    // SAFETY: the handler does nothing, which is async-signal-safe.
    unsafe {
        libc::signal(libc::SIGTERM, on_sigterm as *const () as libc::sighandler_t);
    }
    std::process::exit(run());
}
