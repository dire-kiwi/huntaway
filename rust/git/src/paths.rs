//! Path and text helpers of the git area (apps/server/src/git/paths.ts, and platform/slug.ts's `slugify`): paths
//! compared by whole components, as Rust's `Path` did in the old server, and git's output split into lines. Paths are
//! text here, as the TypeScript has them (file names are taken as UTF-8). No I/O.

/// The lines of a text, as the TypeScript's `lines` (no last empty line, a `\r` before a `\n` dropped).
pub fn lines(s: &str) -> Vec<&str> {
    let mut out: Vec<&str> = s
        .split('\n')
        .map(|l| l.strip_suffix('\r').unwrap_or(l))
        .collect();
    if out.last() == Some(&"") {
        out.pop();
    }
    out
}

/// `p` without doubled or trailing slashes.
fn trim_slashes(p: &str) -> String {
    let mut s = String::with_capacity(p.len());
    for c in p.chars() {
        if c == '/' && s.ends_with('/') {
            continue;
        }
        s.push(c);
    }
    while s.len() > 1 && s.ends_with('/') {
        s.pop();
    }
    s
}

/// `Path::starts_with`: whether `p` is `base` or inside it, by whole components.
pub fn path_starts_with(p: &str, base: &str) -> bool {
    let a = trim_slashes(p);
    let b = trim_slashes(base);
    if b.is_empty() {
        return p.starts_with('/') == base.starts_with('/') || a.is_empty();
    }
    a == b
        || a.starts_with(&if b == "/" {
            "/".to_owned()
        } else {
            format!("{b}/")
        })
}

/// `Path::strip_prefix`: the rest of `p` after `base` (by whole components), or None.
pub fn strip_path_prefix(p: &str, base: &str) -> Option<String> {
    if !path_starts_with(p, base) {
        return None;
    }
    let a = trim_slashes(p);
    let b = trim_slashes(base);
    if a == b {
        return Some(String::new());
    }
    let skip = if b == "/" { 1 } else { b.len() + 1 };
    Some(a.get(skip..).unwrap_or("").to_owned())
}

/// Whether two paths are the same by their components (`PathBuf == PathBuf`).
pub fn same_path(a: &str, b: &str) -> bool {
    trim_slashes(a) == trim_slashes(b)
}

/// "" for one, "s" for any other count given as text (git's counts come as text).
pub fn plural(n: &str) -> &'static str {
    if n == "1" { "" } else { "s" }
}

/// "" for one, "s" for any other count.
pub fn plural_n(n: usize) -> &'static str {
    if n == 1 { "" } else { "s" }
}

/// `text` cut to at most `max` UTF-8 bytes (at a character's start) and marked so, if it is longer (the old `truncate`).
pub fn truncate(text: &str, max: usize) -> String {
    let bytes = text.as_bytes();
    if bytes.len() <= max {
        return text.to_owned();
    }
    let mut end = max;
    // Back up to a character's first byte (one that is not a UTF-8 continuation byte).
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    format!(
        "{}\n… [truncated {} bytes]",
        &text[..end],
        bytes.len() - end
    )
}

/// `~` and `~/…` in `path` as `home`.
pub fn expand_home(path: &str, home: &str) -> String {
    if path == "~" {
        home.to_owned()
    } else if let Some(rest) = path.strip_prefix("~/") {
        format!("{home}/{rest}")
    } else {
        path.to_owned()
    }
}

/// A title as a folder or branch name (platform/slug.ts): lowercase ASCII letters and digits, a dash between runs of
/// anything else, at most `max` long.
pub fn slugify(s: &str, max: usize) -> String {
    let mut out = String::new();
    let mut dash = false;
    for c in s.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
            dash = false;
        } else if !dash && !out.is_empty() {
            out.push('-');
            dash = true;
        }
        if out.len() >= max {
            break;
        }
    }
    out.trim_matches('-').to_owned()
}

/// The parts of a NUL-separated list, without the empty one at its end.
pub fn split_nul(s: &str) -> Vec<&str> {
    let mut parts: Vec<&str> = s.split('\0').collect();
    if parts.last() == Some(&"") {
        parts.pop();
    }
    parts
}

#[cfg(test)]
mod tests {
    use super::*;

    // Git.test.ts, "paths": compare by whole components.
    #[test]
    fn compare_by_whole_components() {
        assert!(path_starts_with("/a/b/c", "/a/b"));
        assert!(path_starts_with("/a/b/", "/a//b"));
        assert!(!path_starts_with("/a/bc", "/a/b"));
        assert!(path_starts_with("/x", "/"));
        assert_eq!(
            strip_path_prefix("/a/b/c/d", "/a/b").as_deref(),
            Some("c/d")
        );
        assert_eq!(strip_path_prefix("/a/b", "/a/b/").as_deref(), Some(""));
        assert_eq!(strip_path_prefix("/a/bc", "/a/b"), None);
        assert!(same_path("/a//b/", "/a/b"));
        assert_eq!(lines("a\r\nb\n\nc\n"), vec!["a", "b", "", "c"]);
    }

    #[test]
    fn truncates_at_a_character() {
        assert_eq!(truncate("abc", 3), "abc");
        assert_eq!(truncate("abcdef", 3), "abc\n… [truncated 3 bytes]");
        // "é" is two bytes: cut before it rather than inside it.
        assert_eq!(truncate("aé", 2), "a\n… [truncated 2 bytes]");
    }

    #[test]
    fn slugs_and_homes() {
        assert_eq!(slugify("Fix the login!", 40), "fix-the-login");
        assert_eq!(slugify("!!!", 40), "");
        assert_eq!(slugify("Café au lait", 40), "caf-au-lait");
        assert_eq!(slugify("abcdef", 3), "abc");
        assert_eq!(expand_home("~", "/h"), "/h");
        assert_eq!(expand_home("~/x", "/h"), "/h/x");
        assert_eq!(expand_home("/x", "/h"), "/x");
    }
}
