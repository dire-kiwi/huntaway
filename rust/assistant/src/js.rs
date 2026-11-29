//! JavaScript's string functions as the TypeScript's learning area uses them: `trim` (JavaScript's whitespace, not
//! Rust's), `length` and `slice` in UTF-16 units.

/// JavaScript's whitespace (`\s`, and what `String.prototype.trim` strips).
pub fn is_space(c: char) -> bool {
    matches!(
        c,
        '\t' | '\n' | '\u{0B}' | '\u{0C}' | '\r' | ' ' | '\u{A0}' | '\u{1680}' | '\u{2000}'
            ..='\u{200A}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202F}'
                | '\u{205F}'
                | '\u{3000}'
                | '\u{FEFF}'
    )
}

/// `text.trim()`.
pub fn trim(text: &str) -> &str {
    text.trim_matches(is_space)
}

/// `text.length`: UTF-16 units.
pub fn len(text: &str) -> usize {
    text.encode_utf16().count()
}

/// `text.slice(0, n)`, in UTF-16 units (a pair it would split is left out whole).
pub fn prefix(text: &str, n: usize) -> &str {
    let mut units = 0;
    for (i, c) in text.char_indices() {
        units += c.len_utf16();
        if units > n {
            return &text[..i];
        }
    }
    text
}

/// `text.slice(-n)`, in UTF-16 units.
pub fn suffix(text: &str, n: usize) -> &str {
    let mut units = 0;
    for (i, c) in text.char_indices().rev() {
        units += c.len_utf16();
        if units > n {
            return &text[i + c.len_utf8()..];
        }
    }
    text
}

/// `(s ?? "").trim()`, None when it's blank (the learning area's `blank`).
pub fn blank(s: Option<&str>) -> Option<String> {
    let t = trim(s.unwrap_or(""));
    (!t.is_empty()).then(|| t.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slices_by_utf16_units() {
        assert_eq!(len("é😀"), 3);
        assert_eq!(prefix("abc", 2), "ab");
        assert_eq!(prefix("a😀b", 2), "a");
        assert_eq!(suffix("abcdef", 3), "def");
        assert_eq!(suffix("ab", 5), "ab");
        assert_eq!(trim("\u{FEFF} x \n"), "x");
        assert_eq!(blank(Some("  ")), None);
    }
}
