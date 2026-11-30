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
//! On wasm32 (the web page) `stacker` builds too and moves Rust's stack in linear memory to one it allocates; the
//! engine's own call stack is the browser's, which a read 1024 levels deep stays inside (apps/web/tests/ui/cutText.test.mjs
//! shows a thread item 1000 levels deep on the GPUI page).

use std::borrow::Cow;

use serde::de::{DeserializeOwned, Error as _};

/// The deepest nesting read. Deeper JSON doesn't read: a value this deep is dropped, written and sent by recursive code
/// on an ordinary thread's stack afterwards.
pub const MAX_DEPTH: usize = 1024;

/// Up to this deep, serde_json's own recursion limit (128) holds and the thread's stack is enough.
const SHALLOW: usize = 100;

/// Stack to grow by per level of nesting when reading deeper JSON, generous for a debug build.
const STACK_PER_LEVEL: usize = 16 * 1024;

/// Reads JSON text as `T`, as `JSON.parse` would read it: lone surrogate escapes as U+FFFD, nesting up to
/// [`MAX_DEPTH`].
pub fn from_str<T: DeserializeOwned>(text: &str) -> serde_json::Result<T> {
    let (text, depth) = prepare(text);
    if depth <= SHALLOW {
        return serde_json::from_str(&text);
    }
    if depth > MAX_DEPTH {
        return Err(serde_json::Error::custom(format!(
            "the JSON is nested {depth} levels deep; at most {MAX_DEPTH} are read"
        )));
    }
    stacker::grow(256 * 1024 + depth * STACK_PER_LEVEL, || {
        let mut de = serde_json::Deserializer::from_str(&text);
        de.disable_recursion_limit();
        let value = T::deserialize(&mut de)?;
        de.end()?;
        Ok(value)
    })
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
}
