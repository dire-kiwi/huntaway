//! JavaScript's string functions where they differ from Rust's: what `trim` and `\s` take for white space.

/// JavaScript's white space and line terminators (`String.prototype.trim`, `\s`): unlike Rust's `char::is_whitespace`,
/// U+FEFF is one and U+0085 is not.
pub fn is_space(c: char) -> bool {
    ('\u{2000}'..='\u{200A}').contains(&c)
        || matches!(
            c,
            '\t' | '\n'
                | '\u{0B}'
                | '\u{0C}'
                | '\r'
                | ' '
                | '\u{A0}'
                | '\u{1680}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202F}'
                | '\u{205F}'
                | '\u{3000}'
                | '\u{FEFF}'
        )
}

/// `s.trim()`.
pub fn trim(s: &str) -> &str {
    s.trim_matches(is_space)
}

/// `s.trimStart()`.
pub fn trim_start(s: &str) -> &str {
    s.trim_start_matches(is_space)
}

/// `s.trimEnd()`.
pub fn trim_end(s: &str) -> &str {
    s.trim_end_matches(is_space)
}

/// `s?.trim() || null`: the trimmed text, or None when it is blank or absent.
pub fn trimmed(s: Option<&str>) -> Option<&str> {
    s.map(trim).filter(|t| !t.is_empty())
}
