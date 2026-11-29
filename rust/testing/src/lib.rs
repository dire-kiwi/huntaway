//! Huntaway's test fakes in Rust (R9.5, docs/plan/rust/01-crates.md): packages/testing's Node fakes that the Rust
//! host's tests still needed Node for, ported so they run with no Node at all.
//!
//! - `fake-codex` (packages/testing/bin/fake-codex.ts): a stand-in `codex app-server`.
//! - `fake-acp` (packages/testing/bin/fake-acp.ts): a stand-in ACP agent, Google's Antigravity.
//! - `fake-app-server`: the fake app-server of apps/server/src/agents/codex/adapter/adapter.test.ts (the old test's,
//!   which rust/agents/tests/codex_adapter.rs used to write out as a `.cjs`).
//!
//! The other fakes already have Rust twins in the crates whose areas they stand in for: `fake-claude` (huntaway-runs),
//! `fake-gh` (huntaway-git), `fake-docker` and `fake-cua-driver` (huntaway-machine), `fake-asana` (huntaway-board).
//!
//! This library is what the fakes share (JSON as JavaScript writes it, the logs, the turn scheduler) and how a test
//! finds them: [`rust_fakes`] says whether to use these or the Node ones, [`bin`] where a built one is.

use std::io::Write;
use std::path::PathBuf;
use std::process::Command;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::Duration;

use serde_json::{Map, Value};

/// Whether a test uses these fakes rather than packages/testing's Node ones: `HUNTAWAY_FAKES=rust`, or no `node`
/// (`$HUNTAWAY_NODE`, else `node` on the PATH). `HUNTAWAY_FAKES=node` keeps the Node ones.
pub fn rust_fakes() -> bool {
    match std::env::var("HUNTAWAY_FAKES").as_deref() {
        Ok("rust") => true,
        Ok("node") => false,
        _ => !has_node(),
    }
}

/// Whether Node runs: `$HUNTAWAY_NODE`, else `node` on the PATH.
pub fn has_node() -> bool {
    let node = std::env::var("HUNTAWAY_NODE").unwrap_or_else(|_| "node".into());
    Command::new(node)
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success())
}

/// A built fake of this crate (`cargo build -p huntaway-testing`) for a test of another crate: in `target/<profile>/`,
/// a folder above the test's own binary (`target/<profile>/deps/`, or `target/<profile>/build/<crate>/<hash>/out/` in
/// cargo's newer layout). None (and a line saying how to build it) if it isn't built.
pub fn bin(name: &str) -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let found = exe
        .ancestors()
        .skip(1)
        .take(6)
        .map(|dir| dir.join(name))
        .find(|p| p.is_file());
    if found.is_none() {
        eprintln!(
            "no {name} built above {} (cargo build -p huntaway-testing)",
            exe.display()
        );
    }
    found
}

/// A random 12 hex digits, as the fakes' `randomUUID().replaceAll("-", "").slice(0, 12)`.
pub fn hex() -> String {
    uuid::Uuid::new_v4().simple().to_string()[..12].to_owned()
}

/// The value as `JSON.parse` would have it again: a whole number read as a float (`1.0`) is the integer, as
/// JavaScript writes it back.
pub fn js(v: Value) -> Value {
    match v {
        Value::Number(n) if !n.is_i64() && !n.is_u64() => match n.as_f64() {
            Some(f) if f.fract() == 0.0 && f.abs() < 9.007_199_254_740_992e15 => {
                Value::from(f as i64)
            }
            _ => Value::Number(n),
        },
        Value::Array(a) => Value::Array(a.into_iter().map(js).collect()),
        Value::Object(o) => Value::Object(o.into_iter().map(|(k, v)| (k, js(v))).collect()),
        v => v,
    }
}

/// A line of stdin as `JSON.parse` reads it, if it's an object (the fakes skip anything else).
pub fn parse_object(line: &str) -> Option<Map<String, Value>> {
    match serde_json::from_str::<Value>(line) {
        Ok(Value::Object(o)) => match js(Value::Object(o)) {
            Value::Object(o) => Some(o),
            _ => None,
        },
        _ => None,
    }
}

/// `JSON.parse(text)`, or None.
pub fn parse(text: &str) -> Option<Value> {
    serde_json::from_str::<Value>(text).ok().map(js)
}

/// `field(v, name)`: a member of an object, else None.
pub fn field<'a>(v: Option<&'a Value>, name: &str) -> Option<&'a Value> {
    v?.as_object()?.get(name)
}

/// `str(v)`: the string, else "".
pub fn str_of(v: Option<&Value>) -> String {
    v.and_then(Value::as_str).unwrap_or("").to_owned()
}

/// A line on stdout, written whole.
pub fn send(v: &Value) {
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{v}");
    let _ = out.flush();
}

/// A JSON line appended to the file `$var` names, if it's set.
pub fn log(var: &str, v: &Value) {
    let Ok(path) = std::env::var(var) else {
        return;
    };
    if path.is_empty() {
        return;
    }
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        let _ = writeln!(f, "{v}");
    }
}

/// `text.match(/.{1,8}/gsu) ?? []`: the text in pieces of up to eight characters.
pub fn pieces(text: &str) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    chars.chunks(8).map(|c| c.iter().collect()).collect()
}

/// `JavaScript's `Number(text)`: trimmed, "" is 0, anything else that isn't a number is NaN.
pub fn number(text: &str) -> f64 {
    let t = text.trim();
    if t.is_empty() {
        return 0.0;
    }
    t.parse().unwrap_or(f64::NAN)
}

/// Writes nothing more, then exits with `code` (`process.stdout.write("", () => process.exit(code))`).
pub fn exit(code: i32) -> ! {
    let _ = std::io::stdout().flush();
    std::process::exit(code)
}

/// The fakes' event loop as Node runs it, with a turn as an async function: the main thread handles one line of input
/// at a time, and a turn runs on a thread of its own, but never at the same time as the main thread. A turn started by
/// a line runs at once, before the next line is read, until it waits (for an answer, a cancel, a timer) or ends, as an
/// async function runs until its first `await`; an answer or a cancel the main thread hands it runs it again, at once,
/// as a promise's continuation runs before the next line is read; a timer runs it when it's due, between lines.
pub struct Loop<S> {
    inner: Mutex<Inner<S>>,
    cv: Condvar,
}

/// The fake's state, and whose turn it is.
pub struct Inner<S> {
    pub state: S,
    /// The turn's thread runs (the main thread waits for it).
    turn_runs: bool,
    /// The turn's thread waits for the main thread to wake it.
    blocked: bool,
}

impl<S> std::ops::Deref for Inner<S> {
    type Target = S;
    fn deref(&self) -> &S {
        &self.state
    }
}

impl<S> std::ops::DerefMut for Inner<S> {
    fn deref_mut(&mut self) -> &mut S {
        &mut self.state
    }
}

/// The loop held: by the main thread while it handles a line, by the turn while it runs.
pub type Held<'a, S> = MutexGuard<'a, Inner<S>>;

impl<S: Send + 'static> Loop<S> {
    pub fn new(state: S) -> Arc<Self> {
        Arc::new(Loop {
            inner: Mutex::new(Inner {
                state,
                turn_runs: false,
                blocked: false,
            }),
            cv: Condvar::new(),
        })
    }

    /// The loop, for the main thread to handle a line.
    pub fn hold(&self) -> Held<'_, S> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Starts a turn on a thread of its own and runs it until it waits or ends (the main thread holds the loop again
    /// then).
    pub fn start_turn<'a>(
        self: &'a Arc<Self>,
        mut held: Held<'a, S>,
        turn: impl for<'b> FnOnce(&'b Arc<Self>, Held<'b, S>) + Send + 'static,
    ) -> Held<'a, S> {
        held.turn_runs = true;
        let me = self.clone();
        std::thread::spawn(move || {
            let held = me.hold();
            turn(&me, held);
            // `turn` gave the loop back (`end`).
        });
        self.cv
            .wait_while(held, |i| i.turn_runs)
            .unwrap_or_else(|e| e.into_inner())
    }

    /// The main thread: runs the turn, if it waits to be woken, until it waits again or ends.
    pub fn wake<'a>(&'a self, mut held: Held<'a, S>) -> Held<'a, S> {
        if !held.blocked {
            return held;
        }
        held.blocked = false;
        held.turn_runs = true;
        self.cv.notify_all();
        self.cv
            .wait_while(held, |i| i.turn_runs)
            .unwrap_or_else(|e| e.into_inner())
    }

    /// The turn: waits until the main thread wakes it, or `timeout` passes.
    pub fn wait<'a>(&'a self, mut held: Held<'a, S>, timeout: Option<Duration>) -> Held<'a, S> {
        held.blocked = true;
        held.turn_runs = false;
        self.cv.notify_all();
        let mut held = match timeout {
            None => self
                .cv
                .wait_while(held, |i| !i.turn_runs)
                .unwrap_or_else(|e| e.into_inner()),
            Some(t) => {
                self.cv
                    .wait_timeout_while(held, t, |i| !i.turn_runs)
                    .unwrap_or_else(|e| e.into_inner())
                    .0
            }
        };
        held.blocked = false;
        held
    }

    /// The turn: gives the loop to the main thread while `work` (I/O nothing wakes) runs, then takes it back.
    pub fn without<'a, R>(
        &'a self,
        mut held: Held<'a, S>,
        work: impl FnOnce() -> R,
    ) -> (Held<'a, S>, R) {
        held.turn_runs = false;
        self.cv.notify_all();
        drop(held);
        let r = work();
        (self.hold(), r)
    }

    /// The turn: it's over.
    pub fn end(&self, mut held: Held<'_, S>) {
        held.turn_runs = false;
        held.blocked = false;
        self.cv.notify_all();
    }
}

/// Reads stdin's lines (`\n`, or `\r\n`) until it ends, as readline's `line` events with `crlfDelay: Infinity`.
pub fn lines(mut each: impl FnMut(&str)) {
    use std::io::BufRead;
    let stdin = std::io::stdin();
    let mut reader = stdin.lock();
    let mut buf = Vec::new();
    loop {
        buf.clear();
        match reader.read_until(b'\n', &mut buf) {
            Ok(0) | Err(_) => return,
            Ok(_) => {
                if buf.last() == Some(&b'\n') {
                    buf.pop();
                }
                if buf.last() == Some(&b'\r') {
                    buf.pop();
                }
                each(&String::from_utf8_lossy(&buf));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whole_floats_are_written_as_javascript_writes_them() {
        assert_eq!(
            js(serde_json::from_str("{\"a\":1.0,\"b\":[2.5,3.0]}").unwrap()).to_string(),
            "{\"a\":1,\"b\":[2.5,3]}"
        );
    }

    #[test]
    fn pieces_are_of_eight_characters() {
        assert_eq!(pieces("Done.\nsteered"), ["Done.\nst", "eered"]);
        assert_eq!(pieces("ééééééééé"), ["éééééééé", "é"]);
        assert!(pieces("").is_empty());
    }

    #[test]
    fn a_turn_runs_until_it_waits_and_again_when_woken() {
        let l = Loop::new(Vec::<&'static str>::new());
        let held = l.hold();
        let mut held = l.start_turn(held, |l, mut held| {
            held.push("turn starts");
            let mut held = l.wait(held, None);
            held.push("turn woken");
            l.end(held);
        });
        held.push("main after start");
        let mut held = l.wake(held);
        held.push("main after wake");
        assert_eq!(
            *held.state,
            [
                "turn starts",
                "main after start",
                "turn woken",
                "main after wake"
            ]
        );
        // Nothing waits: waking does nothing.
        let held = l.wake(held);
        assert_eq!(held.len(), 4);
    }
}
