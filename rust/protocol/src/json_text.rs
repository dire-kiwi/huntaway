//! JSON text the TypeScript server wrote, read as its `JSON.parse` reads it (HE-141). Two things it writes that
//! serde_json refuses as they are:
//!
//! - a lone UTF-16 surrogate escape (`"abc\ud83d"`): `JSON.stringify` of a string cut between the two halves of an
//!   emoji (apps/server/src/assistant/suggestionText.ts). A Rust string can't hold half a character, so it reads as
//!   U+FFFD, the replacement character, as a browser shows it.
//! - JSON nested deeper than serde_json's 128 levels (a tool's result, stored as it came). It is read up to
//!   [`MAX_DEPTH`] levels, on a stack grown for it; deeper than that is an error the caller reads as its fallback or a
//!   placeholder, as it does any text that doesn't parse.
//!
//! Every reader of a row's or a column's JSON text in huntaway-store and huntaway-threads goes through [`from_str`]
//! (`huntaway_store::json_text` is this module), and so does every NDJSON line read ([`crate::ndjson`]): the
//! TypeScript host sends what it stored as it is, so the clients (the GPUI page, `huntaway-rs rpc`) read the same text.
//!
//! The grown stack is the read's only. Code that does more with a deep value than look at it (converts it to a typed
//! struct, clones it, drops it: several frames a level, and a debug build's frames are large) does it on a grown stack
//! too: [`from_str_then`] / [`from_str_as`] for a reader, [`on_stack_for`] / [`on_stack_for_async`] for what follows.
//! What a server reads from its clients is read with [`from_str_shallow`]: serde_json's 128 levels, deeper refused.
//! (docs/plan/rust/01-crates.md, "Deep JSON and the stack".)
//!
//! On wasm32 (the web page) `stacker` builds too and moves Rust's stack in linear memory to one it allocates; the
//! engine's own call stack is the browser's, which a read 1024 levels deep stays inside (apps/web/tests/ui/cutText.test.mjs
//! shows a thread item 1000 levels deep on the GPUI page).

use std::borrow::Cow;
use std::future::Future;
use std::pin::Pin;
use std::task::{Context, Poll};

use serde::de::{DeserializeOwned, Error as _};
use serde_json::Value;

/// The deepest nesting read. Deeper JSON doesn't read: a value this deep is dropped, written and sent by recursive code
/// on an ordinary thread's stack afterwards.
pub const MAX_DEPTH: usize = 1024;

/// Up to this deep, serde_json's own recursion limit (128) holds and the thread's stack is enough.
const SHALLOW: usize = 100;

/// Stack to grow by per level of nesting when reading deeper JSON, generous for a debug build.
const STACK_PER_LEVEL: usize = 16 * 1024;

/// The text of bytes another program, a user's file or the network gave, as `TextDecoder` reads them (a file read, a
/// body): bytes that aren't UTF-8 as U+FFFD, and no byte order mark.
pub fn text_of(bytes: &[u8]) -> Cow<'_, str> {
    String::from_utf8_lossy(bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes))
}

/// Reads JSON text as `T`, as `JSON.parse` would read it: lone surrogate escapes as U+FFFD, nesting up to
/// [`MAX_DEPTH`].
///
/// Only the read is on the grown stack: what `T` holds of the text (a `Value`) is dropped, cloned and written by
/// recursive code on the caller's. A caller that reads a `Value` and then converts it, or that does more with it than
/// a shallow look, reads with [`from_str_then`] (or [`from_str_as`]) instead.
pub fn from_str<T: DeserializeOwned>(text: &str) -> serde_json::Result<T> {
    let (text, depth) = prepare(text);
    within_limit(depth)?;
    on_stack_for(depth, || read_unbounded(&text, depth))
}

/// Reads JSON text as a `Value` ([`from_str`]) and hands it to `then`, the read, `then` and the drop of the `Value` all
/// on a stack grown for the text's depth when it is deep: a `serde_json::from_value` into a typed struct (whose
/// recursion is deeper than the read's), a decoder that looks at the value before choosing its type, a clone of part
/// of it. What `then` answers is on the caller's stack afterwards: keep it as shallow as the caller can handle.
pub fn from_str_then<R>(text: &str, then: impl FnOnce(Value) -> R) -> serde_json::Result<R> {
    let (text, depth) = prepare(text);
    within_limit(depth)?;
    on_stack_for(depth, || read_unbounded::<Value>(&text, depth).map(then))
}

/// Reads JSON text as a `Value` and converts it to `T` with `serde_json::from_value` ([`from_str_then`]): the same `T`
/// a caller reading a `Value` and converting it got, with the conversion on the grown stack.
pub fn from_str_as<T: DeserializeOwned>(text: &str) -> serde_json::Result<T> {
    from_str_then(text, serde_json::from_value::<T>)?
}

/// Reads JSON text as `T` with lone surrogate escapes as U+FFFD, as [`from_str`], but no deeper than serde_json's own
/// limit (128 levels), its error past that: what a server reads from its clients (`POST /api/rpc`, the websocket),
/// where a request that deep is refused (a `Defect`) rather than read on a grown stack and handled by recursive code
/// on a worker's.
pub fn from_str_shallow<T: DeserializeOwned>(text: &str) -> serde_json::Result<T> {
    serde_json::from_str(&prepare(text).0)
}

/// The `id` of an answer (a message with an `id` and no `method`, as JSON-RPC's and CDP's are) that [`from_str`] couldn't
/// read whole (too deep, a field of another type), so that what waits for it is told now rather than never.
pub fn answer_id(text: &str) -> Option<i64> {
    #[derive(serde::Deserialize)]
    struct Answer {
        id: i64,
        method: Option<serde::de::IgnoredAny>,
    }
    // Skipping the other fields doesn't recurse: any depth reads.
    let answer: Answer = serde_json::from_str(&prepare(text).0).ok()?;
    answer.method.is_none().then_some(answer.id)
}

/// Runs `f` on a stack big enough for recursive code over a value `depth` levels deep (a clone, a drop, a write, a
/// typed conversion): the caller's stack when that is shallow, a grown one otherwise.
pub fn on_stack_for<R>(depth: usize, f: impl FnOnce() -> R) -> R {
    if depth <= SHALLOW {
        return f();
    }
    stacker::grow(256 * 1024 + depth.min(MAX_DEPTH) * STACK_PER_LEVEL, f)
}

/// `future`, each of its polls run on a stack big enough for `depth` levels ([`on_stack_for`]): for async code that
/// handles a value read from deep JSON text from end to end (a run's output line decoded, translated, written and
/// dropped). A shallow one is polled as it is.
pub fn on_stack_for_async<F: Future>(depth: usize, future: F) -> OnStackFor<F> {
    OnStackFor {
        depth,
        future: Box::pin(future),
    }
}

/// [`on_stack_for_async`]'s future.
pub struct OnStackFor<F> {
    depth: usize,
    future: Pin<Box<F>>,
}

impl<F: Future> Future for OnStackFor<F> {
    type Output = F::Output;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<F::Output> {
        let depth = self.depth;
        let future = self.future.as_mut();
        on_stack_for(depth, || future.poll(cx))
    }
}

/// How deep the arrays and objects of JSON text nest (as the reads here count it, whether or not it parses).
pub fn depth_of_text(text: &str) -> usize {
    prepare(text).1
}

/// Whether a value `depth` levels deep needs more stack than a thread's own for recursive code over it
/// ([`on_stack_for`] grows one).
pub fn is_deep(depth: usize) -> bool {
    depth > SHALLOW
}

/// How deep a value nests: 0 for a scalar, 1 for an array or object of scalars. Iterative, so it is safe on any stack.
pub fn depth_of(value: &Value) -> usize {
    let mut deepest = 0;
    let mut stack = vec![(value, 0usize)];
    while let Some((v, at)) = stack.pop() {
        let children: Box<dyn Iterator<Item = &Value>> = match v {
            Value::Array(a) => Box::new(a.iter()),
            Value::Object(o) => Box::new(o.values()),
            _ => continue,
        };
        deepest = deepest.max(at + 1);
        stack.extend(children.map(|c| (c, at + 1)));
    }
    deepest
}

fn within_limit(depth: usize) -> serde_json::Result<()> {
    if depth > MAX_DEPTH {
        return Err(serde_json::Error::custom(format!(
            "the JSON is nested {depth} levels deep; at most {MAX_DEPTH} are read"
        )));
    }
    Ok(())
}

/// The read itself, serde_json's recursion limit off when the text is deeper than it allows (the caller is on a grown
/// stack then).
fn read_unbounded<T: DeserializeOwned>(text: &str, depth: usize) -> serde_json::Result<T> {
    if depth <= SHALLOW {
        return serde_json::from_str(text);
    }
    let mut de = serde_json::Deserializer::from_str(text);
    de.disable_recursion_limit();
    let value = T::deserialize(&mut de)?;
    de.end()?;
    Ok(value)
}

/// The text with every lone surrogate escape made `\ufffd`, and how deep its arrays and objects nest. One pass; the
/// text is copied only when it has a lone surrogate.
fn prepare(text: &str) -> (Cow<'_, str>, usize) {
    let bytes = text.as_bytes();
    let mut fixed: Option<Vec<u8>> = None;
    let (mut depth, mut deepest, mut in_string) = (0usize, 0usize, false);
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if !in_string {
            match b {
                b'"' => in_string = true,
                b'[' | b'{' => {
                    depth += 1;
                    deepest = deepest.max(depth);
                }
                b']' | b'}' => depth = depth.saturating_sub(1),
                _ => {}
            }
            i += 1;
            continue;
        }
        match b {
            b'"' => {
                in_string = false;
                i += 1;
            }
            b'\\' if bytes.get(i + 1) == Some(&b'u') => {
                match unit_at(bytes, i) {
                    Some(0xD800..=0xDBFF)
                        if matches!(unit_at(bytes, i + 6), Some(0xDC00..=0xDFFF)) =>
                    {
                        // A whole pair: both halves stay.
                        i += 12;
                    }
                    Some(0xD800..=0xDFFF) => {
                        // `\uXXXX` and `\ufffd` are the same length: the copy is patched in place.
                        fixed.get_or_insert_with(|| bytes.to_vec())[i + 2..i + 6]
                            .copy_from_slice(b"fffd");
                        i += 6;
                    }
                    _ => i += 2,
                }
            }
            b'\\' => i += 2,
            _ => i += 1,
        }
    }
    let text = match fixed {
        // Only ASCII hex digits were replaced by ASCII ones: still UTF-8.
        Some(bytes) => Cow::Owned(String::from_utf8(bytes).unwrap_or_else(|_| text.to_owned())),
        None => Cow::Borrowed(text),
    };
    (text, deepest)
}

/// The UTF-16 unit of the `\uXXXX` escape at `at`, if there is one.
fn unit_at(bytes: &[u8], at: usize) -> Option<u32> {
    if bytes.get(at) != Some(&b'\\') || bytes.get(at + 1) != Some(&b'u') {
        return None;
    }
    let hex = std::str::from_utf8(bytes.get(at + 2..at + 6)?).ok()?;
    u32::from_str_radix(hex, 16).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    #[test]
    fn a_lone_surrogate_reads_as_the_replacement_character() {
        // Cut after an emoji's first half, as JSON.stringify writes it.
        assert_eq!(from_str::<String>(r#""abc\ud83d""#).unwrap(), "abc\u{fffd}");
        assert_eq!(
            from_str::<String>(r#""\ude00 and \uD83D\u0041""#).unwrap(),
            "\u{fffd} and \u{fffd}A"
        );
        // A whole pair, an escaped backslash before `u`, and text outside strings are left as they are.
        assert_eq!(
            from_str::<Value>(r#"{"a":"\ud83d\ude00","b":"\\ud83d","c":"x\"\ud83d"}"#).unwrap(),
            json!({ "a": "😀", "b": "\\ud83d", "c": "x\"\u{fffd}" })
        );
        assert_eq!(
            from_str::<Value>("[\"é\",\"\\ud83d\"]").unwrap(),
            json!(["é", "\u{fffd}"])
        );
        // Text that isn't JSON still fails.
        assert!(from_str::<Value>(r#""\ud83"#).is_err());
        assert!(from_str::<Value>("not json").is_err());
    }

    #[test]
    fn bytes_read_as_a_text_decoder_reads_them() {
        assert_eq!(text_of(b"a\xffb"), "a\u{fffd}b");
        assert_eq!(text_of(b"\xef\xbb\xbf{}"), "{}");
        assert!(matches!(text_of("é".as_bytes()), Cow::Borrowed("é")));
    }

    #[test]
    fn an_answer_too_deep_to_read_still_says_whose_it_is() {
        let deep = nested(MAX_DEPTH * 100);
        assert_eq!(
            answer_id(&format!(r#"{{"result":{deep},"x":"\ud83d","id":7}}"#)),
            Some(7)
        );
        assert_eq!(
            answer_id(&format!(r#"{{"id":7,"method":"m","params":{deep}}}"#)),
            None
        );
        assert_eq!(answer_id("not json"), None);
    }

    fn nested(depth: usize) -> String {
        format!("{}1{}", "[".repeat(depth), "]".repeat(depth))
    }

    #[test]
    fn deep_json_reads_up_to_the_limit() {
        assert!(serde_json::from_str::<Value>(&nested(200)).is_err());
        let deep = format!(r#"{{"type":"x","v":{}}}"#, nested(MAX_DEPTH - 1));
        // On a stack the size of a tokio worker's: read, written again and dropped.
        std::thread::Builder::new()
            .stack_size(2 * 1024 * 1024)
            .spawn(move || {
                let value: Value = from_str(&deep).unwrap();
                assert_eq!(serde_json::to_string(&value).unwrap(), deep);
                drop(value);
            })
            .unwrap()
            .join()
            .unwrap();
        let too_deep = from_str::<Value>(&nested(MAX_DEPTH + 1)).unwrap_err();
        assert!(too_deep.to_string().contains("1025 levels deep"));
    }

    /// Objects `levels` deep: `{"a":{"a":…1…}}`.
    fn objects(levels: usize) -> String {
        format!("{}1{}", r#"{"a":"#.repeat(levels), "}".repeat(levels))
    }

    #[derive(serde::Deserialize)]
    struct Line {
        r#type: String,
        input: Value,
    }

    /// On a thread whose stack is a tokio worker's (2 MiB).
    fn on_a_workers_stack(f: impl FnOnce() + Send + 'static) {
        std::thread::Builder::new()
            .stack_size(2 * 1024 * 1024)
            .spawn(f)
            .unwrap()
            .join()
            .unwrap();
    }

    #[test]
    fn deep_objects_convert_to_a_typed_struct_on_the_grown_stack() {
        // A Claude line whose tool input nests objects as deep as is read: read as a Value and converted with
        // from_value, as the agents' decoders do. A debug build's serde_json::from_value recurses several frames a
        // level, and overflowed a worker's stack done there.
        let line = format!(
            r#"{{"type":"assistant","input":{}}}"#,
            objects(MAX_DEPTH - 1)
        );
        on_a_workers_stack(move || {
            let read: Line = from_str_as(&line).unwrap();
            assert_eq!(read.r#type, "assistant");
            assert_eq!(depth_of(&read.input), MAX_DEPTH - 1);
            // What's left of it is the caller's to drop: on a grown stack, as a holder of a value this deep does.
            on_stack_for(MAX_DEPTH, move || drop(read));
            let looked = from_str_then(&line, |v| depth_of(&v)).unwrap();
            assert_eq!(looked, MAX_DEPTH);
            assert!(from_str_as::<Line>(&objects(MAX_DEPTH + 1)).is_err());
            // Not a Line: the conversion's error.
            assert!(from_str_as::<Line>(&objects(MAX_DEPTH)).is_err());
        });
    }

    /// What a reader that only looks at a deep value does with it: clone, write and drop it on a worker's stack, which
    /// holds at [`MAX_DEPTH`] in a debug build. A typed conversion (`from_value`) doesn't, hence [`from_str_then`].
    #[test]
    fn a_deep_value_clones_writes_and_drops_on_a_workers_stack() {
        let text = objects(MAX_DEPTH - 1);
        on_a_workers_stack(move || {
            let v: Value = from_str(&text).unwrap();
            let again = v.clone();
            assert_eq!(serde_json::to_string(&again).unwrap(), text);
            drop(again);
            drop(v);
        });
    }

    #[test]
    fn a_shallow_read_keeps_serde_jsons_limit() {
        assert_eq!(
            from_str_shallow::<String>(r#""abc\ud83d""#).unwrap(),
            "abc\u{fffd}"
        );
        assert_eq!(
            depth_of(&from_str_shallow::<Value>(&objects(100)).unwrap()),
            100
        );
        let refused = from_str_shallow::<Value>(&objects(850)).unwrap_err();
        assert!(
            refused.to_string().starts_with("recursion limit exceeded"),
            "{refused}"
        );
    }
}
