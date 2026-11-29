//! JavaScript's string semantics, where the TypeScript this crate ports relies on them.

/// JavaScript's whitespace (`\s`, `String.prototype.trim`): its WhiteSpace and LineTerminator characters, which are
/// Unicode's White_Space without U+0085 and with U+FEFF. Rust's `char::is_whitespace` is White_Space.
pub(crate) fn is_ws(c: char) -> bool {
    match c {
        '\t'..='\r'
        | ' '
        | '\u{A0}'
        | '\u{1680}'
        | '\u{2028}'
        | '\u{2029}'
        | '\u{202F}'
        | '\u{205F}' => true,
        '\u{3000}' | '\u{FEFF}' => true,
        _ => ('\u{2000}'..='\u{200A}').contains(&c),
    }
}

/// JavaScript's `\s` as a regular expression's class, for the patterns ported from the TypeScript.
pub(crate) const WS: &str = "[\t\n\u{0B}\u{0C}\r \u{A0}\u{1680}\u{2000}-\u{200A}\u{2028}\u{2029}\u{202F}\u{205F}\u{3000}\u{FEFF}]";

/// What JavaScript's `\s` matches, to go inside a class (`[^\s>]`).
pub(crate) const WS_ITEMS: &str = "\t\n\u{0B}\u{0C}\r \u{A0}\u{1680}\u{2000}-\u{200A}\u{2028}\u{2029}\u{202F}\u{205F}\u{3000}\u{FEFF}";

/// `s.trim()`.
pub(crate) fn trim(s: &str) -> &str {
    s.trim_matches(is_ws)
}

/// `s.trimStart()`.
pub(crate) fn trim_start(s: &str) -> &str {
    s.trim_start_matches(is_ws)
}

/// `s.length`: UTF-16 code units.
pub(crate) fn utf16_len(s: &str) -> usize {
    s.chars().map(char::len_utf16).sum()
}

/// `JSON.stringify(s)` for a string: the same escapes (`\"`, `\\`, `\n` and the like, `\u00xx` for other controls).
pub(crate) fn json_string(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_default()
}

/// A pattern ported from JavaScript with each `\s` (outside a class) its whitespace.
pub(crate) fn with_ws(pattern: &str) -> String {
    pattern.replace(r"\s", WS)
}

/// Case-insensitive ASCII letters spelled out (`png` as `[pP][nN][gG]`), for a JavaScript `/i` pattern: Rust's `(?i)`
/// folds Unicode too (`ſ` matches `s`, `K` (Kelvin) matches `k`), JavaScript's without the `u` flag doesn't.
pub(crate) fn ascii_ci(word: &str) -> String {
    word.chars()
        .map(|c| {
            if c.is_ascii_alphabetic() {
                format!("[{}{}]", c.to_ascii_lowercase(), c.to_ascii_uppercase())
            } else {
                c.to_string()
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn javascript_whitespace() {
        assert!(is_ws('\u{FEFF}') && !is_ws('\u{85}') && is_ws('\u{3000}'));
        assert_eq!(trim("\u{FEFF} a \u{A0}"), "a");
        assert_eq!(utf16_len("é😀"), 3);
        assert_eq!(json_string("a\"\\\n\u{1}"), r#""a\"\\\n\u0001""#);
        assert_eq!(ascii_ci("p1"), "[pP]1");
    }
}
