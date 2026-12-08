//! Tokens typed in a new task's description that set its options (apps/web/src/components/layout/taskTokens.ts,
//! IA-220): `/plan` its type or a label, `in:IA` where it goes, `!sonnet` its model, `^high` its effort, `#IA-212` a
//! task it waits for, `from:IA-12` what its worktree starts from, `into:IA-12` the task it merges into, and
//! `/output-style Explanatory` its Claude agent's output style.
//!
//! A token is its prefix at the start of a word, with the value right after it, so `# Heading` isn't one. Only values
//! the dialog knows count, and nothing in a code span or a fenced code block is a token. The TypeScript reads them
//! with regular expressions that look behind and ahead, which Rust's `regex` doesn't; these scanners do what those
//! expressions match. Code is found by a scanner too (fenced blocks and code spans), not by a Markdown parser:
//! indented code blocks aren't taken as code here.

/// `/output-style` and the space after it, as one prefix: its value is the style's name.
pub const STYLE_PREFIX: &str = "/output-style ";
/// The `/` word that starts `/output-style`.
pub const STYLE_WORD: &str = "output-style";

pub const TOKEN_PREFIXES: [&str; 8] = ["/", "in:", "!", "^", "#", "from:", "into:", STYLE_PREFIX];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Token {
    /// One of [`TOKEN_PREFIXES`].
    pub prefix: &'static str,
    /// What follows the prefix, as typed (a quoted style's name without its quotes).
    pub word: String,
    /// Where it is in the text (bytes), the prefix included.
    pub start: usize,
    pub end: usize,
    /// The value it's known as, when it's one.
    pub value: Option<String>,
    /// A style's name written in double quotes.
    pub quoted: bool,
}

/// `\w` as JavaScript has it.
fn word_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

fn at_word_start(text: &str, i: usize) -> bool {
    text[..i]
        .chars()
        .next_back()
        .is_none_or(char::is_whitespace)
}

/// The longest value at `from` that is `[\w<extra>]*\w` and isn't followed by a char of `stop` (or a `\w`): its end.
fn value_end(text: &str, from: usize, extra: &[char], stop: &[char]) -> Option<usize> {
    let run: Vec<(usize, char)> = text[from..]
        .char_indices()
        .take_while(|&(_, c)| word_char(c) || extra.contains(&c))
        .collect();
    for k in (0..run.len()).rev() {
        let (i, c) = run[k];
        if !word_char(c) {
            continue;
        }
        let end = from + i + c.len_utf8();
        let next = text[end..].chars().next();
        if next.is_none_or(|n| !(word_char(n) || stop.contains(&n))) {
            return Some(end);
        }
    }
    None
}

const STOP: [char; 6] = ['/', '@', '#', '^', '[', '-'];

/// `[/!^#]` words, and `in:` and `into:` ones (TOKEN and INTO).
fn plain_tokens(text: &str) -> Vec<(&'static str, usize, usize, usize)> {
    let mut out = Vec::new();
    for (i, c) in text.char_indices() {
        if !at_word_start(text, i) {
            continue;
        }
        let rest = &text[i..];
        let prefix: &'static str = match c {
            '/' => "/",
            '!' => "!",
            '^' => "^",
            '#' => "#",
            _ if rest.starts_with("into:") => "into:",
            _ if rest.starts_with("in:") => "in:",
            _ => continue,
        };
        let from = i + prefix.len();
        if let Some(end) = value_end(text, from, &['.', '-'], &STOP) {
            out.push((prefix, i, from, end));
        }
    }
    out
}

/// `from:` words: up to a space or what ends a sentence (FROM).
fn from_tokens(text: &str) -> Vec<(&'static str, usize, usize, usize)> {
    let mut out = Vec::new();
    for (i, _) in text.match_indices("from:") {
        if !at_word_start(text, i) {
            continue;
        }
        let from = i + 5;
        let run: Vec<(usize, char)> = text[from..]
            .char_indices()
            .take_while(|&(_, c)| !(c.is_whitespace() || "`'\"<>()".contains(c)))
            .collect();
        if let Some(&(j, c)) = run.iter().rev().find(|(_, c)| !".,;:!?".contains(*c)) {
            out.push(("from:", i, from, from + j + c.len_utf8()));
        }
    }
    out
}

/// `/output-style`, spaces or tabs and a style's name, bare or in double quotes (STYLE): `(start, value start, end)`.
fn style_tokens(text: &str) -> Vec<(usize, usize, usize)> {
    let mut out: Vec<(usize, usize, usize)> = Vec::new();
    for (i, _) in text.match_indices("/output-style") {
        // Not one inside the last one's quotes: a regular expression goes on from a match's end.
        if out.last().is_some_and(|&(_, _, end)| i < end) {
            continue;
        }
        if let Some(t) = style_at(text, i) {
            out.push(t);
        }
    }
    out
}

fn style_at(text: &str, i: usize) -> Option<(usize, usize, usize)> {
    if !at_word_start(text, i) || !text[i..].starts_with("/output-style") {
        return None;
    }
    let after = i + "/output-style".len();
    let spaces = text[after..]
        .chars()
        .take_while(|c| *c == ' ' || *c == '\t')
        .count();
    if spaces == 0 {
        return None;
    }
    let from = after + spaces;
    let rest = &text[from..];
    if ["in:", "into:", "from:"]
        .iter()
        .any(|p| rest.starts_with(p))
    {
        return None;
    }
    const STYLE_STOP: [char; 8] = ['/', '@', '#', '^', '[', ':', '"', '-'];
    if let Some(q) = rest.strip_prefix('"') {
        let close = q.find(['"', '\n'])?;
        if q.as_bytes()[close] == b'"' && close > 0 {
            let end = from + 1 + close + 1;
            let next = text[end..].chars().next();
            if next.is_none_or(|n| !(word_char(n) || STYLE_STOP.contains(&n))) {
                return Some((i, from, end));
            }
        }
        return None;
    }
    let end = value_end(text, from, &['.', ':', '-'], &STYLE_STOP)?;
    Some((i, from, end))
}

/// The code in Markdown, as `[start, end)` ranges: fenced blocks (``` or ~~~) and code spans.
pub fn code_ranges(text: &str) -> Vec<(usize, usize)> {
    let mut ranges = Vec::new();
    let mut fence: Option<(usize, char, usize)> = None;
    let mut at = 0;
    let mut prose = Vec::new();
    for line in text.split_inclusive('\n') {
        let trimmed = line.trim_start_matches(' ');
        let indent = line.len() - trimmed.len();
        let marker = trimmed.chars().next().filter(|c| *c == '`' || *c == '~');
        let run = marker.map_or(0, |m| trimmed.chars().take_while(|c| *c == m).count());
        match fence {
            Some((start, m, n)) => {
                if indent < 4 && marker == Some(m) && run >= n && trimmed[run..].trim().is_empty() {
                    ranges.push((start, at + line.trim_end_matches('\n').len()));
                    fence = None;
                }
            }
            None if indent < 4 && run >= 3 => fence = Some((at, marker.unwrap_or('`'), run)),
            None => prose.push((at, line)),
        }
        at += line.len();
    }
    if let Some((start, ..)) = fence {
        ranges.push((start, text.len()));
    }
    // Code spans: a run of backticks closed by a run of the same length, within a paragraph (here: across its lines).
    let mut i = 0;
    let bytes = text.as_bytes();
    while i < bytes.len() {
        if ranges.iter().any(|&(s, e)| i >= s && i < e) || bytes[i] != b'`' {
            i += 1;
            continue;
        }
        let n = bytes[i..].iter().take_while(|b| **b == b'`').count();
        let mut j = i + n;
        let mut closed = None;
        while j < bytes.len() {
            if bytes[j] == b'`' {
                let m = bytes[j..].iter().take_while(|b| **b == b'`').count();
                if m == n {
                    closed = Some(j + m);
                    break;
                }
                j += m;
            } else if bytes[j..].starts_with(b"\n\n") {
                break;
            } else {
                j += 1;
            }
        }
        match closed {
            Some(end) => {
                ranges.push((i, end));
                i = end;
            }
            None => i += n,
        }
    }
    let _ = prose;
    ranges.sort();
    ranges
}

fn in_ranges(at: usize, ranges: &[(usize, usize)]) -> bool {
    ranges.iter().any(|&(s, e)| at >= s && at < e)
}

/// Everything in the text that could be a token, outside code, before it's looked up (`findTokens`).
pub fn find_tokens(text: &str) -> Vec<Token> {
    let code = code_ranges(text);
    let styles = style_tokens(text);
    let styled: Vec<(usize, usize)> = styles.iter().map(|&(s, _, e)| (s, e)).collect();
    let mut found: Vec<Token> = plain_tokens(text)
        .into_iter()
        .chain(from_tokens(text))
        .filter(|&(_, s, _, _)| !in_ranges(s, &styled))
        .map(|(prefix, start, from, end)| Token {
            prefix,
            word: text[from..end].to_string(),
            start,
            end,
            value: None,
            quoted: false,
        })
        .collect();
    for (start, from, end) in styles {
        let raw = &text[from..end];
        let quoted = raw.starts_with('"');
        found.push(Token {
            prefix: STYLE_PREFIX,
            word: if quoted {
                raw.trim_start_matches('"')
                    .trim_end_matches('"')
                    .to_string()
            } else {
                raw.to_string()
            },
            start,
            end,
            value: None,
            quoted,
        });
    }
    found.retain(|t| !in_ranges(t.start, &code));
    found.sort_by_key(|t| t.start);
    found
}

/// The style names `/output-style` takes: those known, and those written as a deliberate choice: quoted, or a
/// plugin's (`my-plugin:Pirate`).
pub fn style_vocab(tokens: &[Token], known: &[String]) -> Vec<String> {
    known
        .iter()
        .cloned()
        .chain(
            tokens
                .iter()
                .filter(|t| t.prefix == STYLE_PREFIX && (t.quoted || t.word.contains(':')))
                .map(|t| t.word.clone()),
        )
        .collect()
}

/// A style's name as it's written after `/output-style`: in double quotes unless it's a bare one.
pub fn style_text(name: &str) -> String {
    let bare = !name.is_empty()
        && name.chars().all(|c| word_char(c) || ".:-".contains(c))
        && name.chars().last().is_some_and(word_char);
    if bare {
        name.to_string()
    } else {
        format!("\"{name}\"")
    }
}

/// A project `in:` can name.
pub struct Place {
    pub key: String,
    pub host: String,
    pub profile: String,
}

fn slug(s: &str) -> String {
    let mut out = String::new();
    for c in s.to_lowercase().chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c);
        } else if !out.ends_with('-') {
            out.push('-');
        }
    }
    let t = out.trim_matches('-').to_string();
    if t.is_empty() { "x".into() } else { t }
}

fn same(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

/// The word `in:` takes for each place (`placeWords`): its key, or with its host's or profile's name where another
/// place has the same key or it's a reserved word.
pub fn place_words(places: &[Place], reserved: &[&str]) -> Vec<String> {
    let words: Vec<String> = places
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let others: Vec<&Place> = places
                .iter()
                .enumerate()
                .filter(|(j, o)| *j != i && same(&o.key, &p.key))
                .map(|(_, o)| o)
                .collect();
            if others.is_empty() && !reserved.iter().any(|r| same(r, &p.key)) {
                return p.key.clone();
            }
            let (host, profile) = (slug(&p.host), slug(&p.profile));
            if others.iter().all(|o| slug(&o.host) != host) {
                return format!("{}.{host}", p.key);
            }
            if others.iter().all(|o| slug(&o.profile) != profile) {
                return format!("{}.{profile}", p.key);
            }
            format!("{}.{host}.{profile}", p.key)
        })
        .collect();
    words
        .iter()
        .enumerate()
        .map(|(i, w)| {
            if words.iter().enumerate().any(|(j, x)| j != i && same(x, w)) {
                format!("{w}.{}", i + 1)
            } else {
                w.clone()
            }
        })
        .collect()
}

/// The value `word` is in `values`, by any case.
pub fn lookup(values: &[String], word: &str) -> Option<String> {
    values.iter().find(|v| same(v, word)).cloned()
}

/// The tokens with their values from `vocab` (by prefix); those it doesn't know are left without one.
pub fn resolve_tokens(tokens: &[Token], vocab: &dyn Fn(&str) -> Option<Vec<String>>) -> Vec<Token> {
    tokens
        .iter()
        .map(|t| Token {
            value: vocab(t.prefix).and_then(|v| lookup(&v, &t.word)),
            ..t.clone()
        })
        .collect()
}

/// The value the last known token with `prefix` sets.
pub fn last_value(tokens: &[Token], prefix: &str) -> Option<String> {
    tokens
        .iter()
        .rev()
        .find(|t| t.prefix == prefix && t.value.is_some())
        .and_then(|t| t.value.clone())
}

/// Every value tokens with `prefix` set, once each, in order.
pub fn all_values(tokens: &[Token], prefix: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for t in tokens.iter().filter(|t| t.prefix == prefix) {
        if let Some(v) = &t.value
            && !out.contains(v)
        {
            out.push(v.clone());
        }
    }
    out
}

/// The text without `tokens`, tidied (`removeTokens`): a token takes a space next to it along, a line left with
/// nothing but tokens goes (with a blank line next to it, if that leaves two), and blank lines at the start and
/// spaces at the end go.
pub fn remove_tokens(text: &str, tokens: &[Token]) -> String {
    if tokens.is_empty() {
        return text.to_string();
    }
    let mut lines: Vec<(String, bool)> = Vec::new();
    let mut at = 0;
    for line in text.split('\n') {
        let end = at + line.len();
        let mut mine: Vec<&Token> = tokens
            .iter()
            .filter(|t| t.start >= at && t.end <= end)
            .collect();
        mine.sort_by_key(|t| std::cmp::Reverse(t.start));
        let mut out = line.to_string();
        // The start of the one after, already gone: one that reaches into it is left.
        let mut next = usize::MAX;
        for t in &mine {
            let mut s = t.start - at;
            let mut e = t.end - at;
            if e > next {
                continue;
            }
            next = s;
            if e < out.len() && matches!(out.as_bytes()[e], b' ' | b'\t') {
                e += 1;
            } else {
                while s > 0 && matches!(out.as_bytes()[s - 1], b' ' | b'\t') {
                    s -= 1;
                }
            }
            out.replace_range(s..e, "");
        }
        let emptied = !mine.is_empty() && out.trim().is_empty();
        lines.push((out, emptied));
        at = end + 1;
    }
    let blank = |l: Option<&(String, bool)>| l.is_some_and(|l| l.0.trim().is_empty());
    let mut kept: Vec<(String, bool)> = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let line = &lines[i];
        if !line.1 {
            kept.push(line.clone());
            i += 1;
            continue;
        }
        let next = lines.get(i + 1);
        if (blank(kept.last()) || kept.is_empty()) && blank(next) && !next.is_some_and(|n| n.1) {
            i += 1;
        }
        i += 1;
    }
    let joined = kept.into_iter().map(|l| l.0).collect::<Vec<_>>().join("\n");
    // `^(?:[ \t]*\n)+`: blank lines at the start.
    let mut start = 0;
    while let Some(nl) = joined[start..].find('\n') {
        if joined[start..start + nl]
            .chars()
            .all(|c| c == ' ' || c == '\t')
        {
            start += nl + 1;
        } else {
            break;
        }
    }
    joined[start..].trim_end().to_string()
}

/// The text without its known tokens, as its agent is given it.
pub fn strip_tokens(text: &str, tokens: &[Token]) -> String {
    let known: Vec<Token> = tokens
        .iter()
        .filter(|t| t.value.is_some())
        .cloned()
        .collect();
    remove_tokens(text, &known)
}

/// A token being typed at the caret: its prefix, what's typed of its value so far, and the word it's in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Completion {
    pub prefix: &'static str,
    pub query: String,
    pub start: usize,
    pub end: usize,
}

/// The token the caret is in, to suggest values for, unless it's in code (`completionAt`).
pub fn completion_at(text: &str, caret: usize) -> Option<Completion> {
    let before = text.get(..caret)?;
    let word_start = before
        .char_indices()
        .rev()
        .find(|(_, c)| c.is_whitespace())
        .map_or(0, |(i, c)| i + c.len_utf8());
    let word = &before[word_start..];
    let (prefix, start, query_from): (&'static str, usize, usize) = if word.starts_with("from:") {
        ("from:", word_start, word_start + 5)
    } else if let Some((start, from)) = style_typed(before) {
        (STYLE_PREFIX, start, from)
    } else {
        let p: &'static str = if word.starts_with("into:") {
            "into:"
        } else if word.starts_with("in:") {
            "in:"
        } else {
            match word.chars().next() {
                Some('/') => "/",
                Some('!') => "!",
                Some('^') => "^",
                Some('#') => "#",
                _ => return None,
            }
        };
        let q = &word[p.len()..];
        if !q.chars().all(|c| word_char(c) || c == '.' || c == '-') {
            return None;
        }
        (p, word_start, word_start + p.len())
    };
    if in_ranges(start, &code_ranges(text)) {
        return None;
    }
    let typed = &before[query_from..];
    let quoted = prefix == STYLE_PREFIX && typed.starts_with('"');
    let after = &text[caret..];
    let take = |ok: &dyn Fn(char) -> bool| {
        after
            .chars()
            .take_while(|c| ok(*c))
            .map(char::len_utf8)
            .sum::<usize>()
    };
    let rest = if prefix != STYLE_PREFIX {
        if prefix == "from:" {
            take(&|c: char| !c.is_whitespace())
        } else {
            take(&|c: char| word_char(c) || c == '.' || c == '-')
        }
    } else if quoted {
        style_at(text, start).map_or(0, |(_, _, end)| end.saturating_sub(caret))
    } else if typed.is_empty() {
        0
    } else {
        take(&|c: char| word_char(c) || ".:-".contains(c))
    };
    Some(Completion {
        prefix,
        query: if quoted {
            typed[1..].to_string()
        } else {
            typed.to_string()
        },
        start,
        end: caret + rest,
    })
}

/// An `/output-style` being typed at the end of `before`: where it starts and where its name does.
fn style_typed(before: &str) -> Option<(usize, usize)> {
    for (i, _) in before.rmatch_indices("/output-style") {
        if !at_word_start(before, i) {
            continue;
        }
        let after = i + "/output-style".len();
        let spaces = before[after..]
            .chars()
            .take_while(|c| *c == ' ' || *c == '\t')
            .count();
        if spaces == 0 {
            continue;
        }
        let from = after + spaces;
        let rest = &before[from..];
        if ["in:", "into:", "from:"]
            .iter()
            .any(|p| rest.starts_with(p))
        {
            continue;
        }
        let ok = match rest.strip_prefix('"') {
            Some(q) => !q.contains(['"', '\n']),
            None => rest.chars().all(|c| word_char(c) || ".:-".contains(c)),
        };
        if ok {
            return Some((i, from));
        }
    }
    None
}

/// Puts `prefix` and `value` in place of the word being completed, with a space after, and where the caret goes.
pub fn insert_completion(
    text: &str,
    start: usize,
    end: usize,
    prefix: &str,
    value: &str,
) -> (String, usize) {
    let token = format!(
        "{prefix}{}",
        if prefix == STYLE_PREFIX {
            style_text(value)
        } else {
            value.to_string()
        }
    );
    let after = &text[end..];
    let space = if after.starts_with(' ') { "" } else { " " };
    (
        format!("{}{token}{space}{after}", &text[..start]),
        start + token.len() + 1,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(text: &str) -> Vec<(&'static str, String)> {
        find_tokens(text)
            .into_iter()
            .map(|t| (t.prefix, t.word))
            .collect()
    }

    // The cases of apps/web/src/components/layout/taskTokens.test.ts that this scanner covers.
    #[test]
    fn finds_tokens_at_word_starts_only() {
        assert_eq!(
            words("Fix it /plan in:IA !sonnet ^high #IA-212 from:IA-12 into:IA-3"),
            vec![
                ("/", "plan".into()),
                ("in:", "IA".into()),
                ("!", "sonnet".into()),
                ("^", "high".into()),
                ("#", "IA-212".into()),
                ("from:", "IA-12".into()),
                ("into:", "IA-3".into()),
            ]
        );
        assert!(words("# Heading").is_empty());
        assert!(words("me/plan a#b").is_empty());
        // A full stop after a value isn't part of it; a path, a bracket or another prefix after it is no token.
        assert_eq!(words("wait for #IA-2."), vec![("#", "IA-2".into())]);
        assert!(words("/home/me").is_empty());
        assert!(words("!claude-opus-5-5[1m]").is_empty());
        assert_eq!(
            words("from:feature/x."),
            vec![("from:", "feature/x".into())]
        );
    }

    #[test]
    fn not_in_code() {
        assert!(words("`/plan` and\n```\n#IA-1\n```").is_empty());
        assert_eq!(words("`x` /plan"), vec![("/", "plan".into())]);
        // A character of more than one byte after a backtick.
        assert!(words("`é").is_empty());
        assert!(words("`café /plan` ok").is_empty());
        assert_eq!(words("`日本` /plan"), vec![("/", "plan".into())]);
        assert_eq!(words("`日本\n\n/plan"), vec![("/", "plan".into())]);
    }

    #[test]
    fn styles_are_one_token() {
        let t = find_tokens("Do it /output-style Explanatory now");
        assert_eq!(t.len(), 1);
        assert_eq!(
            (t[0].prefix, t[0].word.as_str()),
            (STYLE_PREFIX, "Explanatory")
        );
        let q = find_tokens("/output-style \"Code Review\"");
        assert_eq!(q[0].word, "Code Review");
        assert!(q[0].quoted);
        // `in:` after it is its own token, not a style.
        assert_eq!(
            words("/output-style in:IA"),
            vec![("/", "output-style".into()), ("in:", "IA".into())]
        );
        assert_eq!(style_text("Code Review"), "\"Code Review\"");
        assert_eq!(style_text("my-plugin:Pirate"), "my-plugin:Pirate");
    }

    #[test]
    fn a_style_in_another_ones_quotes_is_part_of_its_name() {
        let text = "Do /output-style \"my /output-style Explanatory one\" now";
        let t = find_tokens(text);
        assert_eq!(t.len(), 1, "{t:?}");
        assert_eq!(t[0].word, "my /output-style Explanatory one");
        assert_eq!(remove_tokens(text, &t), "Do now");
        // Tokens that overlap, however they were made.
        let token = |start, end| Token {
            start,
            end,
            ..t[0].clone()
        };
        remove_tokens("one two three four", &[token(0, 13), token(4, 18)]);
    }

    #[test]
    fn strips_known_tokens_and_tidies() {
        let text = "/plan\n\nMake it faster !opus\n\nin:IA";
        let vocab = |p: &str| -> Option<Vec<String>> {
            match p {
                "/" => Some(vec!["plan".into()]),
                "!" => Some(vec!["opus".into()]),
                "in:" => Some(vec!["IA".into()]),
                _ => None,
            }
        };
        let tokens = resolve_tokens(&find_tokens(text), &vocab);
        assert_eq!(strip_tokens(text, &tokens), "Make it faster");
        assert_eq!(last_value(&tokens, "!"), Some("opus".into()));
        // An unknown value stays text.
        let t = resolve_tokens(&find_tokens("in:someone #123"), &vocab);
        assert_eq!(strip_tokens("in:someone #123", &t), "in:someone #123");
    }

    #[test]
    fn completes_at_the_caret() {
        let c = completion_at("Fix /pl", 7).unwrap();
        assert_eq!(
            (c.prefix, c.query.as_str(), c.start, c.end),
            ("/", "pl", 4, 7)
        );
        let c = completion_at("in:DE more", 5).unwrap();
        assert_eq!((c.prefix, c.query.as_str(), c.end), ("in:", "DE", 5));
        assert_eq!(completion_at("in:DEMO more", 5).unwrap().end, 7);
        assert!(completion_at("plain", 5).is_none());
        assert!(completion_at("`/p", 3).is_none());
        let c = completion_at("/output-style Ex", 16).unwrap();
        assert_eq!(
            (c.prefix, c.query.as_str(), c.start),
            (STYLE_PREFIX, "Ex", 0)
        );
        assert_eq!(
            insert_completion("Fix /pl", 4, 7, "/", "plan"),
            ("Fix /plan ".into(), 10)
        );
        assert_eq!(
            insert_completion("a #x b", 2, 4, "#", "IA-1"),
            ("a #IA-1 b".into(), 8)
        );
    }

    #[test]
    fn place_words_tell_keys_apart() {
        let p = |key: &str, host: &str, profile: &str| Place {
            key: key.into(),
            host: host.into(),
            profile: profile.into(),
        };
        assert_eq!(
            place_words(
                &[
                    p("IA", "laptop", "work"),
                    p("IA", "desk", "work"),
                    p("HE", "x", "y"),
                    p("none", "x", "y")
                ],
                &["group", "none"]
            ),
            ["IA.laptop", "IA.desk", "HE", "none.x"]
        );
    }
}
