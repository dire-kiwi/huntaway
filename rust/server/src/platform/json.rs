//! JSON that others wrote: rows, agents' lines, messages. JavaScript cuts text by UTF-16 units and writes and reads the
//! half of a pair that leaves (`\ud83d`), which is no character to Rust: it is read as U+FFFD, one unit too.

use std::borrow::Cow;

use serde::de::DeserializeOwned;
use serde_json::Result;

pub fn from_str<T: DeserializeOwned>(text: &str) -> Result<T> {
    serde_json::from_str(text).or_else(|why| match without_half_pairs(text) {
        Cow::Owned(whole) => serde_json::from_str(&whole),
        Cow::Borrowed(_) => Err(why),
    })
}

pub fn from_slice<T: DeserializeOwned>(bytes: &[u8]) -> Result<T> {
    serde_json::from_slice(bytes).or_else(|why| std::str::from_utf8(bytes).map_or(Err(why), from_str))
}

/// The text with U+FFFD for every escape that is half a pair; the text itself when it has none.
pub fn without_half_pairs(text: &str) -> Cow<'_, str> {
    let unit = |at: usize| {
        let digits = text.get(at..at + 6)?.strip_prefix("\\u")?;
        u32::from_str_radix(digits, 16).ok()
    };
    let (mut out, mut kept, mut at) = (String::new(), 0, 0);
    while let Some(next) = text[at..].find('\\') {
        at += next;
        at += match (unit(at), unit(at + 6)) {
            (Some(0xd800..=0xdbff), Some(0xdc00..=0xdfff)) => 12,
            (Some(0xd800..=0xdfff), _) => {
                out.push_str(&text[kept..at]);
                out.push_str("\\ufffd");
                kept = at + 6;
                6
            }
            (Some(_), _) => 6,
            // An escape is one more character, which may be a backslash.
            (None, _) => 1 + text[at + 1..].chars().next().map_or(0, char::len_utf8),
        };
    }
    if kept == 0 { Cow::Borrowed(text) } else { Cow::Owned(out + &text[kept..]) }
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::*;

    #[test]
    fn half_pairs_are_read() {
        let read = |text: &str| from_str::<Value>(text).map(|v| v["a"].as_str().unwrap_or_default().to_owned()).ok();
        for (text, said) in [
            (r#"{"a":"cut \ud83d"}"#, "cut \u{fffd}"),
            (r#"{"a":"\ude00 \ud83d\ude00 \ud83d\ud83d\ude00"}"#, "\u{fffd} 😀 \u{fffd}😀"),
            (r#"{"a":"\ud83d\n\u0041\\ud83d"}"#, "\u{fffd}\nA\\ud83d"),
            (r#"{"\udc00":1,"a":"é\ud83dé"}"#, "é\u{fffd}é"),
        ] {
            assert_eq!(read(text).as_deref(), Some(said), "{text}");
            assert_eq!(from_slice::<Value>(text.as_bytes()).unwrap()["a"], said);
        }
        for broken in [r#"{"a":"\ud83d""#, r#"{"a":"\"#, r#"{"a":"\ud83"}"#, "\\é", ""] {
            assert!(read(broken).is_none(), "{broken}");
        }
        assert!(from_slice::<Value>(b"{\"a\":\"\\ud83d\xff\"}").is_err());
    }
}
