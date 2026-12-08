//! What the code editor's keys do to its text, as Monaco does it with a guide's settings (its defaults: indentation
//! detected from the file, brackets and quotes closed as they're typed and typed over, Enter keeping the line's
//! indentation and indenting after an open bracket, `}` taking an indent off, Tab and Shift+Tab on the selected lines).
//! Pure: text and byte offsets in, the edit out, so it's tested without a window.

use std::ops::Range;

/// How the file is indented: a tab, or so many spaces.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Indent {
    pub tab_size: usize,
    pub spaces: bool,
}

impl Default for Indent {
    fn default() -> Self {
        Indent {
            tab_size: 4,
            spaces: true,
        }
    }
}

impl Indent {
    /// One level of indentation as it's inserted.
    pub fn unit(&self) -> String {
        if self.spaces {
            " ".repeat(self.tab_size)
        } else {
            "\t".into()
        }
    }
}

/// One edit: `range` replaced by `text`, and the selection after it (anchor, head).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Edit {
    pub range: Range<usize>,
    pub text: String,
    pub selection: (usize, usize),
}

/// Monaco's `detectIndentation`: the indentation most of the file's indented lines use. A file with more lines indented
/// by tabs than by spaces takes tabs; else spaces, as many as the step between one line and the next most often is
/// (2, 4 or 8); else four.
pub fn detect_indent(text: &str) -> Indent {
    let mut tabs = 0usize;
    let mut spaced = 0usize;
    let mut steps = [0usize; 9];
    let mut prev = 0usize;
    for line in text.lines() {
        if line.trim().is_empty() {
            continue;
        }
        if line.starts_with('\t') {
            tabs += 1;
        } else if line.starts_with(' ') {
            spaced += 1;
        }
        let n = line.len() - line.trim_start_matches(' ').len();
        let step = n.abs_diff(prev);
        if (2..=8).contains(&step) {
            steps[step] += 1;
        }
        prev = n;
    }
    if tabs > spaced {
        return Indent {
            tab_size: 4,
            spaces: false,
        };
    }
    let best = [2, 4, 8]
        .into_iter()
        .max_by_key(|&s| (steps[s], s == 4))
        .unwrap_or(4);
    Indent {
        tab_size: if steps[best] == 0 { 4 } else { best },
        spaces: true,
    }
}

/// The start of the line `at` is on.
pub fn line_start(text: &str, at: usize) -> usize {
    text[..at].rfind('\n').map_or(0, |i| i + 1)
}

/// The end of the line `at` is on (before its line break).
pub fn line_end(text: &str, at: usize) -> usize {
    text[at..].find('\n').map_or(text.len(), |i| at + i)
}

/// A line's leading white space.
pub fn leading(line: &str) -> &str {
    &line[..line.len() - line.trim_start_matches([' ', '\t']).len()]
}

/// How wide `ws` is in columns.
fn columns(ws: &str, tab_size: usize) -> usize {
    ws.chars().fold(0, |c, ch| {
        if ch == '\t' {
            c + tab_size - c % tab_size
        } else {
            c + 1
        }
    })
}

/// Tab (`outdent` false) or Shift+Tab. With no selection, or one within a line, Tab puts spaces up to the next tab stop
/// (or a tab) in place of it; across lines, or with Shift, every line the selection touches gains or loses a level.
pub fn tab(text: &str, sel: (usize, usize), indent: Indent, outdent: bool) -> Option<Edit> {
    let (a, b) = (sel.0.min(sel.1), sel.0.max(sel.1));
    let multi = text[a..b].contains('\n');
    if !outdent && !multi {
        let col = columns(&text[line_start(text, a)..a], indent.tab_size);
        let insert = if indent.spaces {
            " ".repeat(indent.tab_size - col % indent.tab_size)
        } else {
            "\t".into()
        };
        let at = a + insert.len();
        return Some(Edit {
            range: a..b,
            text: insert,
            selection: (at, at),
        });
    }
    let first = line_start(text, a);
    // A selection ending at the start of a line doesn't take that line.
    let last_end = if b > a && b == line_start(text, b) && multi {
        b - 1
    } else {
        line_end(text, b)
    };
    let block = &text[first..last_end];
    let unit = indent.unit();
    let mut out = String::with_capacity(block.len() + 16);
    // How much each line's start moved, to move the selection's ends with them.
    let mut shifts: Vec<(usize, isize)> = Vec::new();
    let mut at = first;
    for (i, line) in block.split('\n').enumerate() {
        if i > 0 {
            out.push('\n');
        }
        let shift: isize = if outdent {
            let ws = leading(line);
            let take = if ws.starts_with('\t') {
                1
            } else {
                ws.len().min(indent.tab_size)
            };
            out.push_str(&line[take..]);
            -(take as isize)
        } else if line.is_empty() && multi {
            // Monaco leaves an empty line of a selection as it is.
            0
        } else {
            out.push_str(&unit);
            out.push_str(line);
            unit.len() as isize
        };
        shifts.push((at, shift));
        at += line.len() + 1;
    }
    if out == block {
        return None;
    }
    let moved = |p: usize| -> usize {
        let mut total: isize = 0;
        for &(start, shift) in &shifts {
            if start > p {
                break;
            }
            // A point inside the indentation taken off stays at the line's start.
            if shift < 0 && p < start + (-shift) as usize {
                return (p as isize + total - (p - start) as isize) as usize;
            }
            total += shift;
        }
        (p as isize + total).max(first as isize) as usize
    };
    let sel_after = if sel.0 == sel.1 {
        let p = moved(sel.0);
        (p, p)
    } else {
        (moved(sel.0), moved(sel.1))
    };
    Some(Edit {
        range: first..last_end,
        text: out,
        selection: sel_after,
    })
}

/// The bracket a closer closes.
pub fn opener_of(c: char) -> Option<char> {
    match c {
        ')' => Some('('),
        ']' => Some('['),
        '}' => Some('{'),
        _ => None,
    }
}

/// The bracket an opener is closed by.
pub fn closer_of(c: char) -> Option<char> {
    match c {
        '(' => Some(')'),
        '[' => Some(']'),
        '{' => Some('}'),
        _ => None,
    }
}

/// Whether a language is one of the C family, whose comments are `//` and `/* */` (and doc comments go on with ` * `).
pub fn c_like(lang: &str) -> bool {
    matches!(
        lang,
        "c" | "cpp"
            | "typescript"
            | "typescriptreact"
            | "javascript"
            | "javascriptreact"
            | "tsx"
            | "jsx"
            | "rust"
            | "go"
            | "java"
            | "csharp"
            | "kotlin"
            | "swift"
            | "dart"
            | "scala"
            | "php"
    )
}

/// The quotes a language's editor closes as they're typed (Monaco's languages' `autoClosingPairs`).
pub fn closing_quotes(lang: &str) -> &'static [char] {
    match lang {
        "typescript" | "typescriptreact" | "javascript" | "javascriptreact" | "tsx" | "jsx" => {
            &['"', '\'', '`']
        }
        "python" | "shellscript" | "shell" | "ruby" | "php" | "yaml" | "go" => &['"', '\''],
        "plaintext" | "" => &[],
        _ => &['"'],
    }
}

/// A line comment's start in a language, if it has one.
pub fn line_comment(lang: &str) -> Option<&'static str> {
    if c_like(lang) {
        Some("//")
    } else {
        match lang {
            "python" | "shellscript" | "shell" | "ruby" | "yaml" | "toml" | "dockerfile"
            | "docker" | "makefile" | "r" | "perl" | "elixir" => Some("#"),
            "sql" | "lua" | "haskell" => Some("--"),
            _ => None,
        }
    }
}

/// Monaco's `autoCloseBefore`: what may follow the caret for a typed opener to be closed.
fn closes_before(next: Option<char>) -> bool {
    next.is_none_or(|c| c.is_whitespace() || ";:.,=}])>".contains(c))
}

/// Whether `at` is inside a string on its line: an odd number of unescaped `quote`s before it.
fn in_string(text: &str, at: usize, quote: char) -> bool {
    let line = &text[line_start(text, at)..at];
    let mut n = 0;
    let mut escaped = false;
    for c in line.chars() {
        if escaped {
            escaped = false;
        } else if c == '\\' {
            escaped = true;
        } else if c == quote {
            n += 1;
        }
    }
    n % 2 == 1
}

/// What typing `ch` over `sel` does beyond inserting it: an opener closed (`(` gives `()`, the caret between), a closer
/// or quote typed over the one closed for it (`over` says which are), `}` typed on an empty line taking an indent off.
/// `None`: insert it as it is.
pub fn typed(
    text: &str,
    sel: (usize, usize),
    ch: char,
    lang: &str,
    indent: Indent,
    over: &[usize],
) -> Option<Edit> {
    let (a, b) = (sel.0.min(sel.1), sel.0.max(sel.1));
    let next = text[b..].chars().next();
    let prev = text[..a].chars().next_back();
    // Typed over the closer that was put in for it.
    if a == b && next == Some(ch) && over.contains(&a) {
        return Some(Edit {
            range: a..a,
            text: String::new(),
            selection: (a + ch.len_utf8(), a + ch.len_utf8()),
        });
    }
    // Around a selection, Monaco's `autoSurround`.
    if a != b && (closer_of(ch).is_some() || closing_quotes(lang).contains(&ch)) {
        let close = closer_of(ch).unwrap_or(ch);
        let inner = &text[a..b];
        return Some(Edit {
            range: a..b,
            text: format!("{ch}{inner}{close}"),
            selection: (a + 1, a + 1 + inner.len()),
        });
    }
    if let Some(close) = closer_of(ch)
        && closes_before(next)
    {
        return Some(Edit {
            range: a..b,
            text: format!("{ch}{close}"),
            selection: (a + 1, a + 1),
        });
    }
    if closing_quotes(lang).contains(&ch)
        && closes_before(next)
        && !prev.is_some_and(|p| p.is_alphanumeric() || p == '_' || p == ch)
        && !in_string(text, a, ch)
    {
        return Some(Edit {
            range: a..b,
            text: format!("{ch}{ch}"),
            selection: (a + 1, a + 1),
        });
    }
    // `}` (or `]`, `)`) as the first thing on its line: indented as the line its opener is on.
    if let Some(open) = opener_of(ch) {
        let start = line_start(text, a);
        if a == b && text[start..a].chars().all(|c| c == ' ' || c == '\t') && a > start {
            let ws = match_opener(text, start, open, ch)
                .map(|o| leading(&text[line_start(text, o)..line_end(text, o)]).to_string());
            let ws = ws.unwrap_or_else(|| {
                let have = &text[start..a];
                let take = if have.ends_with('\t') {
                    1
                } else {
                    have.len().min(indent.tab_size)
                };
                have[..have.len() - take].to_string()
            });
            let at = start + ws.len() + ch.len_utf8();
            return Some(Edit {
                range: start..a,
                text: format!("{ws}{ch}"),
                selection: (at, at),
            });
        }
    }
    None
}

/// The opener (before `before`) that a closer typed at `before` would close, by counting brackets back.
fn match_opener(text: &str, before: usize, open: char, close: char) -> Option<usize> {
    let mut depth = 0usize;
    for (i, c) in text[..before].char_indices().rev() {
        if c == close {
            depth += 1;
        } else if c == open {
            if depth == 0 {
                return Some(i);
            }
            depth -= 1;
        }
    }
    None
}

/// Enter over `sel`: a line break with the line's indentation, one more after an open bracket (the closer that follows
/// put on a line of its own), a doc comment's ` * ` carried on. A line that was only white space loses it (Monaco's
/// `trimAutoWhitespace`).
pub fn enter(text: &str, sel: (usize, usize), lang: &str, indent: Indent) -> Edit {
    let (a, b) = (sel.0.min(sel.1), sel.0.max(sel.1));
    let start = line_start(text, a);
    let before = &text[start..a];
    let after_end = line_end(text, b);
    let after = &text[b..after_end];
    let ws = leading(before).to_string();
    let unit = indent.unit();
    // A line of white space only: its white space goes.
    if before.trim().is_empty() && after.trim().is_empty() && !before.is_empty() {
        let ws = before.to_string();
        return Edit {
            range: start..b,
            text: format!("\n{ws}"),
            selection: (start + 1 + ws.len(), start + 1 + ws.len()),
        };
    }
    let trimmed = before.trim_end();
    let last = trimmed.chars().next_back();
    let first_after = after.trim_start().chars().next();
    // Monaco's TypeScript and JavaScript carry a doc comment on (their `onEnterRules`); its C and the rest don't.
    if matches!(
        lang,
        "typescript" | "typescriptreact" | "javascript" | "javascriptreact" | "tsx" | "jsx"
    ) {
        let t = before.trim_start();
        // A doc comment begun: ` * ` on the next line, and its end after it when the caret was before ` */`.
        if t.starts_with("/**") && !t[3..].contains("*/") {
            let lead = format!("\n{ws} * ");
            let caret = a + lead.len();
            let rest = if after.trim_start().starts_with("*/") {
                format!("\n{ws} ")
            } else {
                String::new()
            };
            return Edit {
                range: a..b,
                text: format!("{lead}{rest}"),
                selection: (caret, caret),
            };
        }
        // Inside one: ` * ` again.
        if (t.starts_with("* ") || t == "*") && !t.contains("*/") {
            let lead = format!("\n{ws}* ");
            let caret = a + lead.len();
            return Edit {
                range: a..b,
                text: lead,
                selection: (caret, caret),
            };
        }
    }
    let opens = last.is_some_and(|c| closer_of(c).is_some())
        || (lang == "python" && trimmed.ends_with(':'));
    if opens {
        let inner = format!("\n{ws}{unit}");
        let caret = a + inner.len();
        let closes = last
            .and_then(closer_of)
            .is_some_and(|c| first_after == Some(c));
        let text = if closes {
            format!("{inner}\n{ws}")
        } else {
            inner
        };
        // The white space between the caret and the closer goes.
        let end = if closes {
            b + (after.len() - after.trim_start().len())
        } else {
            b
        };
        return Edit {
            range: a..end,
            text,
            selection: (caret, caret),
        };
    }
    let lead = format!("\n{ws}");
    let caret = a + lead.len();
    Edit {
        range: a..b,
        text: lead,
        selection: (caret, caret),
    }
}

/// Backspace with the caret between a pair closed for it (`(|)`, `"|"`): both go.
pub fn backspace_pair(text: &str, at: usize, over: &[usize]) -> Option<Range<usize>> {
    let prev = text[..at].chars().next_back()?;
    let next = text[at..].chars().next()?;
    let pairs = closer_of(prev) == Some(next) || (prev == next && "\"'`".contains(prev));
    (pairs && over.contains(&at)).then(|| at - prev.len_utf8()..at + next.len_utf8())
}

/// Home: to the line's first character that isn't white space, or to its start when the caret is there already.
pub fn smart_home(text: &str, at: usize) -> usize {
    let start = line_start(text, at);
    let first = start + leading(&text[start..line_end(text, start)]).len();
    if at == first { start } else { first }
}

/// Ctrl+/: the selected lines commented with `prefix`, or uncommented when every one of them is.
pub fn toggle_comment(text: &str, sel: (usize, usize), prefix: &str) -> Option<Edit> {
    let (a, b) = (sel.0.min(sel.1), sel.0.max(sel.1));
    let first = line_start(text, a);
    let last_end = if b > a && b == line_start(text, b) {
        b - 1
    } else {
        line_end(text, b)
    };
    let block = &text[first..last_end];
    let lines: Vec<&str> = block.split('\n').collect();
    let all = lines
        .iter()
        .filter(|l| !l.trim().is_empty())
        .all(|l| l[leading(l).len()..].starts_with(prefix));
    let col = lines
        .iter()
        .filter(|l| !l.trim().is_empty())
        .map(|l| leading(l).len())
        .min()
        .unwrap_or(0);
    let out: Vec<String> = lines
        .iter()
        .map(|l| {
            if l.trim().is_empty() {
                l.to_string()
            } else if all {
                let ws = leading(l);
                let rest = &l[ws.len() + prefix.len()..];
                format!("{ws}{}", rest.strip_prefix(' ').unwrap_or(rest))
            } else {
                format!("{}{prefix} {}", &l[..col], &l[col..])
            }
        })
        .collect();
    let out = out.join("\n");
    if out == block {
        return None;
    }
    let delta = out.len() as isize - block.len() as isize;
    let head = (sel.1 as isize + if sel.1 >= sel.0 { delta } else { 0 }).max(first as isize);
    let anchor = (sel.0 as isize + if sel.0 > sel.1 { delta } else { 0 }).max(first as isize);
    let (anchor, head) = if sel.0 == sel.1 {
        let p = (sel.0 as isize
            + if all {
                -(prefix.len() as isize + 1)
            } else {
                prefix.len() as isize + 1
            })
        .clamp(first as isize, (first + out.len()) as isize) as usize;
        (p, p)
    } else {
        (anchor as usize, head as usize)
    };
    Some(Edit {
        range: first..last_end,
        text: out,
        selection: (anchor, head),
    })
}

/// Where `before` became `after`: the offset of the first character that differs, and how many bytes went and came there.
pub fn changed(before: &str, after: &str) -> (usize, usize, usize) {
    let start: usize = before
        .chars()
        .zip(after.chars())
        .take_while(|(a, b)| a == b)
        .map(|(c, _)| c.len_utf8())
        .sum();
    let (b, a) = (&before[start..], &after[start..]);
    let tail: usize = b
        .chars()
        .rev()
        .zip(a.chars().rev())
        .take_while(|(a, b)| a == b)
        .map(|(c, _)| c.len_utf8())
        .sum();
    (start, b.len() - tail, a.len() - tail)
}

/// The bracket matching the one at or just before `at`, as the pair's two offsets: Monaco's bracket match.
pub fn matching_bracket(text: &str, at: usize) -> Option<(usize, usize)> {
    let after = text[at..].chars().next();
    let before = text[..at]
        .chars()
        .next_back()
        .map(|c| (at - c.len_utf8(), c));
    let candidates = [after.map(|c| (at, c)), before];
    for (i, c) in candidates.into_iter().flatten() {
        if let Some(close) = closer_of(c) {
            let mut depth = 0usize;
            for (j, d) in text[i..].char_indices() {
                if d == c {
                    depth += 1;
                } else if d == close {
                    depth -= 1;
                    if depth == 0 {
                        return Some((i, i + j));
                    }
                }
            }
        } else if let Some(open) = opener_of(c) {
            return match_opener(text, i, open, c).map(|o| (o, i));
        }
    }
    None
}

/// Every place `query` is in `text`, without regard to case (Monaco's find, as it starts).
pub fn find_all(text: &str, query: &str) -> Vec<Range<usize>> {
    if query.is_empty() {
        return vec![];
    }
    let hay = text.to_lowercase();
    let needle = query.to_lowercase();
    // Lower-casing can change a character's length; then match on the text itself.
    let same = |c: char| c.to_lowercase().map(char::len_utf8).sum::<usize>() == c.len_utf8();
    if !text.chars().all(same) || !query.chars().all(same) {
        return text
            .match_indices(query)
            .map(|(i, m)| i..i + m.len())
            .collect();
    }
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(i) = hay[from..].find(&needle) {
        let s = from + i;
        out.push(s..s + needle.len());
        from = s + needle.len().max(1);
    }
    out
}

/// The word (letters, digits, `_`, `$`) at or just before `at`, as a range; for completion and hovers.
pub fn word_at(text: &str, at: usize) -> Range<usize> {
    let is_word = |c: char| c.is_alphanumeric() || c == '_' || c == '$';
    let start = text[..at]
        .char_indices()
        .rev()
        .take_while(|(_, c)| is_word(*c))
        .last()
        .map_or(at, |(i, _)| i);
    let end = at
        + text[at..]
            .char_indices()
            .take_while(|(_, c)| is_word(*c))
            .last()
            .map_or(0, |(i, c)| i + c.len_utf8());
    start..end
}

/// Whether `item` is offered for `typed`: its letters in order, without regard to case (Monaco's filter, simply).
pub fn fuzzy(item: &str, typed: &str) -> bool {
    let mut chars = item.chars().flat_map(char::to_lowercase);
    typed
        .chars()
        .flat_map(char::to_lowercase)
        .all(|t| chars.any(|c| c == t))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn apply(text: &str, e: &Edit) -> String {
        format!(
            "{}{}{}",
            &text[..e.range.start],
            e.text,
            &text[e.range.end..]
        )
    }

    const TWO: Indent = Indent {
        tab_size: 2,
        spaces: true,
    };

    #[test]
    fn indentation_is_detected() {
        assert_eq!(detect_indent("a {\n  b\n  c {\n    d\n  }\n}\n"), TWO);
        assert_eq!(detect_indent("int f() {\n    return 1;\n}\n").tab_size, 4);
        assert!(!detect_indent("a\n\tb\n\tc\n").spaces);
        assert_eq!(detect_indent("plain\ntext\n"), Indent::default());
    }

    #[test]
    fn tab_puts_spaces_to_the_next_stop() {
        let e = tab("ab", (1, 1), TWO, false).unwrap();
        assert_eq!(apply("ab", &e), "a b");
        assert_eq!(e.selection, (2, 2));
        let e = tab("abcd", (1, 3), Indent::default(), false).unwrap();
        assert_eq!(apply("abcd", &e), "a   d");
    }

    #[test]
    fn tab_and_shift_tab_on_lines() {
        let text = "a\nb\n\nc";
        let e = tab(text, (0, 6), TWO, false).unwrap();
        assert_eq!(apply(text, &e), "  a\n  b\n\n  c");
        assert_eq!(e.selection, (2, 12));
        let text = "  a\n    b";
        let e = tab(text, (3, 9), TWO, true).unwrap();
        assert_eq!(apply(text, &e), "a\n  b");
        let e = tab("  a", (3, 3), TWO, true).unwrap();
        assert_eq!(e.selection, (1, 1));
        assert!(tab("a", (1, 1), TWO, true).is_none());
    }

    #[test]
    fn enter_keeps_and_adds_indentation() {
        let text = "  if (x) {}";
        let e = enter(text, (10, 10), "c", TWO);
        assert_eq!(apply(text, &e), "  if (x) {\n    \n  }");
        assert_eq!(e.selection, (15, 15));
        let text = "  a";
        let e = enter(text, (3, 3), "c", TWO);
        assert_eq!(apply(text, &e), "  a\n  ");
        // A line of white space only gives it up.
        let text = "a\n  ";
        let e = enter(text, (4, 4), "c", TWO);
        assert_eq!(apply(text, &e), "a\n\n  ");
        // A doc comment goes on in TypeScript, not in C.
        let text = "/**";
        assert_eq!(
            apply(text, &enter(text, (3, 3), "typescript", TWO)),
            "/**\n * "
        );
        assert_eq!(apply(text, &enter(text, (3, 3), "c", TWO)), "/**\n");
    }

    #[test]
    fn brackets_and_quotes_close_and_are_typed_over() {
        let e = typed("f", (1, 1), '(', "c", TWO, &[]).unwrap();
        assert_eq!(apply("f", &e), "f()");
        assert_eq!(e.selection, (2, 2));
        // Before a word, not closed.
        assert!(typed("fx", (1, 1), '(', "c", TWO, &[]).is_none());
        let e = typed("f()", (2, 2), ')', "c", TWO, &[2]).unwrap();
        assert_eq!(apply("f()", &e), "f()");
        assert_eq!(e.selection, (3, 3));
        // Not typed over when it wasn't put in for it.
        assert!(typed("f()", (2, 2), ')', "c", TWO, &[]).is_none());
        assert_eq!(
            apply("x = ", &typed("x = ", (4, 4), '"', "c", TWO, &[]).unwrap()),
            "x = \"\""
        );
        // C closes no single quotes; TypeScript does.
        assert!(typed("", (0, 0), '\'', "c", TWO, &[]).is_none());
        assert!(typed("", (0, 0), '\'', "typescript", TWO, &[]).is_some());
        // Around a selection.
        let e = typed("ab", (0, 2), '(', "c", TWO, &[]).unwrap();
        assert_eq!(apply("ab", &e), "(ab)");
    }

    #[test]
    fn a_closer_on_an_empty_line_is_indented_as_its_opener() {
        let text = "  if (x) {\n    a;\n    ";
        let e = typed(text, (text.len(), text.len()), '}', "c", TWO, &[]).unwrap();
        assert_eq!(apply(text, &e), "  if (x) {\n    a;\n  }");
    }

    #[test]
    fn backspace_takes_a_pair_closed_for_it() {
        assert_eq!(backspace_pair("f()", 2, &[2]), Some(1..3));
        assert_eq!(backspace_pair("f()", 2, &[]), None);
    }

    #[test]
    fn comments_toggle() {
        let text = "  a\n  b";
        let e = toggle_comment(text, (0, 7), "//").unwrap();
        let done = apply(text, &e);
        assert_eq!(done, "  // a\n  // b");
        let e = toggle_comment(&done, (0, done.len()), "//").unwrap();
        assert_eq!(apply(&done, &e), text);
    }

    #[test]
    fn brackets_match() {
        let t = "f(a[1], {b})";
        assert_eq!(matching_bracket(t, 1), Some((1, 11)));
        assert_eq!(matching_bracket(t, 12), Some((1, 11)));
        assert_eq!(matching_bracket(t, 3), Some((3, 5)));
        assert_eq!(matching_bracket("abc", 1), None);
    }

    /// Characters that share their first bytes with those beside them.
    #[test]
    fn what_changed_is_whole_characters() {
        assert_eq!(changed("// 日本", "// 本"), (3, 3, 0));
        assert_eq!(changed("ив", "в"), (0, 2, 0));
        assert_eq!(changed("😀😁", "😁"), (0, 4, 0));
        assert_eq!(changed("aéb", "aèb"), (1, 2, 2));
        assert_eq!(changed("aa", "a"), (1, 1, 0));
        assert_eq!(changed("", "é"), (0, 0, 2));
        assert_eq!(changed("same", "same"), (4, 0, 0));
    }

    #[test]
    fn comments_lines_indented_with_other_spaces() {
        for ws in ["\u{a0}", "\u{3000}", " \u{a0}"] {
            let line = format!("{ws}# x = 1");
            let on = toggle_comment(&line, (0, 0), "#").unwrap();
            let off = toggle_comment(&on.text, (0, 0), "#").unwrap();
            assert_eq!(off.text, line);
        }
        let e = toggle_comment("  # a\n\t# b", (0, 9), "#").unwrap();
        assert_eq!(e.text, "  a\n\tb");
    }

    #[test]
    fn finding_and_words() {
        assert_eq!(find_all("Add add ADD", "add"), vec![0..3, 4..7, 8..11]);
        // "İ" is longer in lower case and "ẞ" shorter: the ranges are still the text's.
        assert_eq!(find_all("İẞẞ add", "add"), vec![9..12]);
        assert_eq!(word_at("int total = add", 15), 12..15);
        assert_eq!(word_at("a.b", 2), 2..3);
        assert!(fuzzy("printf", "ptf"));
        assert!(!fuzzy("printf", "fp"));
        assert_eq!(smart_home("  ab", 4), 2);
        assert_eq!(smart_home("  ab", 2), 0);
    }
}
