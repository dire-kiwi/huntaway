//! Small things done to text all over the server.

use std::time::Duration;

/// A title as a folder or branch name: lowercase ASCII letters and digits, a dash between runs of anything else, at most
/// `max` long.
pub fn slug(s: &str, max: usize) -> String {
    let mut out = String::new();
    for c in s.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
        if out.len() >= max {
            break;
        }
    }
    out.trim_matches('-').to_owned()
}

/// The first `max` characters.
pub fn head(s: &str, max: usize) -> &str {
    s.char_indices().nth(max).map_or(s, |(at, _)| &s[..at])
}

/// The last `max` characters.
pub fn tail(s: &str, max: usize) -> &str {
    let long = s.chars().count();
    if long <= max { s } else { s.char_indices().nth(long - max).map_or("", |(at, _)| &s[at..]) }
}

/// The start of a text, of at most `max` bytes.
pub fn cut_at(text: &str, max: usize) -> &str {
    &text[..(0..=max.min(text.len())).rev().find(|at| text.is_char_boundary(*at)).unwrap_or_default()]
}

/// At most `max` bytes, and how many were left out.
pub fn cut(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_owned();
    }
    let kept = cut_at(text, max);
    format!("{kept}\n… [truncated {} bytes]", text.len() - kept.len())
}

/// At most `max` characters, the last an ellipsis when it was cut.
pub fn clip(s: &str, max: usize) -> String {
    if s.chars().count() <= max { s.to_owned() } else { format!("{}…", head(s, max.saturating_sub(1)).trim_end()) }
}

/// The text, or nothing when it is blank.
pub fn some(s: &str) -> Option<String> {
    let s = s.trim();
    (!s.is_empty()).then(|| s.to_owned())
}

pub fn plural(n: usize, one: &str) -> String {
    if n == 1 { format!("{n} {one}") } else { format!("{n} {one}s") }
}

/// "a", "a and b", "a, b and c".
pub fn and<S: AsRef<str>>(list: &[S]) -> String {
    match list {
        [] => String::new(),
        [one] => one.as_ref().to_owned(),
        [all @ .., last] => format!("{} and {}", all.iter().map(AsRef::as_ref).collect::<Vec<_>>().join(", "), last.as_ref()),
    }
}

/// A command's word for a shell.
pub fn quote(s: &str) -> String {
    if !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || "_@%+=:,./-".contains(c)) {
        s.to_owned()
    } else {
        format!("'{}'", s.replace('\'', r"'\''"))
    }
}

pub const fn secs(n: u64) -> Duration {
    Duration::from_secs(n)
}

pub fn hash(text: impl AsRef<[u8]>) -> String {
    use sha2::Digest;
    hex::encode(sha2::Sha256::digest(text.as_ref()))
}

/// As a part of an address (JavaScript's `encodeURIComponent`).
pub fn uri_component(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&b) {
            out.push(char::from(b));
        } else {
            let _ = std::fmt::Write::write_fmt(&mut out, format_args!("%{b:02X}"));
        }
    }
    out
}

/// What `uri_component` made it from, when it was text.
pub fn uri_decoded(s: &str) -> Option<String> {
    let mut out = vec![];
    let mut rest = s.as_bytes();
    while let Some((first, more)) = rest.split_first() {
        if *first == b'%' {
            let digits = more.get(..2).filter(|d| d.iter().all(u8::is_ascii_hexdigit))?;
            out.push(u8::from_str_radix(std::str::from_utf8(digits).ok()?, 16).ok()?);
            rest = &more[2..];
        } else {
            out.push(*first);
            rest = more;
        }
    }
    String::from_utf8(out).ok()
}

pub fn uuid() -> String {
    uuid::Uuid::new_v4().to_string()
}

/// `n` random bytes in hex.
pub fn random_hex(n: usize) -> String {
    use rand::RngCore;
    let mut bytes = vec![0; n];
    rand::rng().fill_bytes(&mut bytes);
    hex::encode(bytes)
}

/// Whether two secrets are the same, in a time that doesn't say how much of them is.
pub fn same_secret(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0, |d, (x, y)| d | (x ^ y)) == 0
}

/// A command line's words, as a shell splits them.
pub fn words(line: &str) -> Vec<String> {
    let (mut out, mut word, mut quote, mut escaped) = (vec![], None::<String>, None, false);
    for c in line.chars() {
        let mut add = |c: Option<char>| word.get_or_insert_with(String::new).extend(c);
        if escaped {
            add(Some(c));
            escaped = false;
        } else if c == '\\' && quote != Some('\'') {
            add(None);
            escaped = true;
        } else if quote.is_some() {
            if quote == Some(c) {
                quote = None;
            } else {
                add(Some(c));
            }
        } else if c == '\'' || c == '"' {
            add(None);
            quote = Some(c);
        } else if c.is_whitespace() {
            out.extend(word.take());
        } else {
            add(Some(c));
        }
    }
    out.extend(word);
    out
}

/// A path without what says nothing: doubled slashes, and one at its end.
pub fn trim_path(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    for c in path.chars() {
        if c != '/' || !out.ends_with('/') {
            out.push(c);
        }
    }
    if out.len() > 1 && out.ends_with('/') {
        out.pop();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titles_as_slugs() {
        assert_eq!(slug("Port the desktop UI: board & thread", 40), "port-the-desktop-ui-board-thread");
        assert_eq!(slug("--Hé llo--", 40), "h-llo");
        assert_eq!(slug("abcdef", 3), "abc");
    }

    #[test]
    fn cut_at_characters() {
        assert_eq!(head("héllo", 2), "hé");
        assert_eq!(tail("héllo", 4), "éllo");
        assert_eq!(clip("hello world", 6), "hello…");
        assert_eq!(and(&["a", "b", "c"]), "a, b and c");
        assert_eq!(quote("it's"), r"'it'\''s'");
    }
}
