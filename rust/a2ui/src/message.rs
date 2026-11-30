//! A2UI in a thread's messages (packages/a2ui/src/message.ts): an agent puts A2UI Express between `<a2ui>` and
//! `</a2ui>` in the text of a reply, and the board draws it as UI where the text is. A click on one of its buttons comes
//! back to the agent as a message of the user's, in the form [`action_message`] writes and [`action_of`] reads. Plain
//! string work, so the server and the UI split a reply the same way.
//!
//! Offsets are byte offsets into the UTF-8 text (the TypeScript's are UTF-16 code units: the same for ASCII text).

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

const OPEN: &str = "<a2ui>";
const CLOSE: &str = "</a2ui>";
/// The fence an action's JSON goes in, in the message a click sends.
pub const ACTION_FENCE: &str = "a2ui-action";

/// A piece of a reply: Markdown, or an `<a2ui>` block's Express source (`closed` false while it is still streaming).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Segment {
    Markdown {
        text: String,
        offset: usize,
    },
    A2ui {
        source: String,
        closed: bool,
        offset: usize,
    },
}

impl Segment {
    pub fn offset(&self) -> usize {
        match self {
            Segment::Markdown { offset, .. } | Segment::A2ui { offset, .. } => *offset,
        }
    }
}

fn is_ident_char(c: Option<char>) -> bool {
    c.is_some_and(|c| c == '_' || c.is_alphanumeric())
}

/// Where the `</a2ui>` that ends a block whose source starts at `from` is, or `None` while it hasn't come. As in the
/// Express lexer, the tag counts only outside strings (`"…"`, `"""…"""`, raw ones with no escapes) and comments (`#`,
/// `//`, `--`, `/* … */`), so `Text("</a2ui>")` stays source.
pub fn close_of(text: &str, from: usize) -> Option<usize> {
    // Every token is ASCII, so the scan is over bytes: no byte of a multi-byte character is one of them.
    let b = text.as_bytes();
    let at = |i: usize| b.get(i).copied();
    let find = |from: usize, what: &[u8]| {
        b.get(from..)?
            .windows(what.len())
            .position(|w| w == what)
            .map(|p| p + from)
    };
    let mut i = from;
    while i < b.len() {
        if b[i..].starts_with(CLOSE.as_bytes()) {
            return Some(i);
        }
        let c = b[i];
        if c == b'"'
            || ((c == b'r' || c == b'R')
                && at(i + 1) == Some(b'"')
                && !is_ident_char(text[..i].chars().next_back()))
        {
            let raw = c != b'"';
            let start = if raw { i + 1 } else { i };
            let quote: &[u8] = if b[start..].starts_with(b"\"\"\"") {
                b"\"\"\""
            } else {
                b"\""
            };
            let triple = quote.len() == 3;
            let mut j = start + quote.len();
            while j < b.len() && !b[j..].starts_with(quote) {
                if !raw && b[j] == b'\\' {
                    j += 1;
                } else if !triple && raw && (b[j] == b'\n' || b[j] == b'\r') {
                    break;
                }
                j += 1;
            }
            if j >= b.len() {
                return None;
            }
            i = j + quote.len();
        } else if c == b'#'
            || (c == b'/' && at(i + 1) == Some(b'/'))
            || (c == b'-' && at(i + 1) == Some(b'-'))
        {
            // A comment runs to the end of its line, which hasn't come yet.
            i = find(i, b"\n")? + 1;
        } else if c == b'/' && at(i + 1) == Some(b'*') {
            i = find(i + 2, b"*/")? + 2;
        } else {
            i += 1;
        }
    }
    None
}

/// A fence that opens a code block at the start of a line: its character and its run (`^ {0,3}(`{3,}|~{3,})`).
fn fence_of(line: &str) -> Option<&str> {
    let spaces = line.bytes().take_while(|&c| c == b' ').count();
    if spaces > 3 {
        return None;
    }
    let rest = &line[spaces..];
    let ch = *rest.as_bytes().first()?;
    if ch != b'`' && ch != b'~' {
        return None;
    }
    let run = rest.bytes().take_while(|&c| c == ch).count();
    (run >= 3).then(|| &rest[..run])
}

/// JavaScript's `String.prototype.trim` whitespace.
fn is_js_space(c: char) -> bool {
    c.is_whitespace() || c == '\u{feff}'
}

/// A reply split into Markdown and `<a2ui>` blocks. A tag in fenced code or in inline code stays Markdown (an agent
/// showing how a block is written), and so does one that isn't at the start of a line. A block whose Express leaves a
/// string or a comment open still ends at a later line that is `</a2ui>` alone (its Express is wrong, which drawing
/// it says, but the text after it is the reply's). An unclosed block is the rest of the text, `closed: false`: it is
/// still streaming in, or the agent forgot to close it.
pub fn segments(text: &str) -> Vec<Segment> {
    if !text.contains(OPEN) {
        return vec![Segment::Markdown {
            text: text.to_string(),
            offset: 0,
        }];
    }
    let mut out = Vec::new();
    let mut markdown_from = 0;
    let mut fence: Option<(u8, usize)> = None;
    let mut line_start = 0;
    while line_start <= text.len() {
        let nl = text[line_start..].find('\n').map(|n| n + line_start);
        let line_end = nl.unwrap_or(text.len());
        let line = &text[line_start..line_end];
        let f = fence_of(line);
        if let Some((ch, len)) = fence {
            if let Some(run) = f
                && run.as_bytes()[0] == ch
                && run.len() >= len
                && line.trim_matches(is_js_space) == run
            {
                fence = None;
            }
        } else if let Some(run) = f {
            fence = Some((run.as_bytes()[0], run.len()));
        } else if line.trim_start_matches(is_js_space).starts_with(OPEN) {
            let open = line_start + line.find(OPEN).unwrap_or(0);
            let source_from = open + OPEN.len();
            let close = close_of(text, source_from).or_else(|| close_line(text, source_from));
            push_markdown(&mut out, text, markdown_from, open);
            let source = &text[source_from..close.unwrap_or(text.len())];
            out.push(Segment::A2ui {
                source: trim_newlines(source).to_string(),
                closed: close.is_some(),
                offset: open,
            });
            let Some(close) = close else { return out };
            markdown_from = close + CLOSE.len();
            match text[markdown_from..].find('\n') {
                None => break,
                Some(after) => {
                    line_start = markdown_from + after + 1;
                    continue;
                }
            }
        }
        match nl {
            None => break,
            Some(nl) => line_start = nl + 1,
        }
    }
    push_markdown(&mut out, text, markdown_from, text.len());
    out
}

fn is_line_terminator(c: char) -> bool {
    matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}')
}

/// Where a later line that is `</a2ui>` alone starts its tag, or `None` (`/^[ \t]*<\/a2ui>[ \t]*$/m`).
fn close_line(text: &str, from: usize) -> Option<usize> {
    let rest = &text[from..];
    let mut starts = vec![0];
    starts.extend(
        rest.char_indices()
            .filter(|(_, c)| is_line_terminator(*c))
            .map(|(i, c)| i + c.len_utf8()),
    );
    for start in starts {
        let line = &rest[start..];
        let lead = line
            .bytes()
            .take_while(|&c| c == b' ' || c == b'\t')
            .count();
        let Some(after) = line[lead..].strip_prefix(CLOSE) else {
            continue;
        };
        let tail = after.trim_start_matches([' ', '\t']);
        if tail.chars().next().is_none_or(is_line_terminator) {
            return Some(from + start + lead);
        }
    }
    None
}

fn push_markdown(out: &mut Vec<Segment>, text: &str, from: usize, to: usize) {
    let part = &text[from..to];
    if !part.trim_matches(is_js_space).is_empty() {
        out.push(Segment::Markdown {
            text: part.to_string(),
            offset: from,
        });
    }
}

/// `s.replace(/^\s*\n/, "").replace(/\n\s*$/, "")`.
fn trim_newlines(s: &str) -> &str {
    let lead = s.find(|c: char| !is_js_space(c)).unwrap_or(s.len());
    let s = match s[..lead].rfind('\n') {
        Some(n) => &s[n + 1..],
        None => s,
    };
    let trail = s
        .rfind(|c: char| !is_js_space(c))
        .map_or(0, |i| i + s[i..].chars().next().map_or(0, char::len_utf8));
    match s[trail..].find('\n') {
        Some(n) => &s[..trail + n],
        None => s,
    }
}

/// Whether a reply has an `<a2ui>` block the board draws (not one shown in code).
pub fn has_block(text: &str) -> bool {
    text.contains(OPEN)
        && segments(text)
            .iter()
            .any(|s| matches!(s, Segment::A2ui { .. }))
}

/// What a click on an A2UI surface's action says, as the agent reads it back.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Action {
    pub surface_id: String,
    pub name: String,
    pub source_component_id: String,
    pub context: Map<String, Value>,
}

/// The message a click sends the agent: a line a person reads, then the action as JSON in an `a2ui-action` fence
/// (what the rules tell the agent to read). `label` is the line, by default the action's name.
pub fn action_message(action: &Action, label: Option<&str>) -> String {
    let body = serde_json::json!({
        "surfaceId": action.surface_id,
        "name": action.name,
        "sourceComponentId": action.source_component_id,
        "context": action.context,
    });
    let given = label.map(|l| {
        l.split(is_js_space)
            .filter(|w| !w.is_empty())
            .collect::<Vec<_>>()
            .join(" ")
    });
    let line = match given {
        Some(g) if !g.is_empty() => g,
        _ => format!("Chose “{}”", action.name),
    };
    format!("{line}\n\n```{ACTION_FENCE}\n{body}\n```")
}

/// A click in a user's message: the line before its fence, and its action.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Click {
    pub label: String,
    pub action: Action,
}

/// The clicks of a message, and the rest of its text.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Clicks {
    pub clicks: Vec<Click>,
    pub rest: String,
}

/// A match of `(?:^|\n)(?:([^\n]*)\n\n)?```a2ui-action\n([^\n]*)\n```(?=\n|$)` at `p`: its end, label and JSON.
fn click_at(text: &str, p: usize) -> Option<(usize, Option<&str>, &str)> {
    let fence_open = format!("```{ACTION_FENCE}\n");
    let tail = |q: usize| -> Option<(usize, &str)> {
        let rest = text[q..].strip_prefix(fence_open.as_str())?;
        let json_from = q + fence_open.len();
        let nl = rest.find('\n')?;
        let json = &rest[..nl];
        let after = json_from + nl + 1;
        if !text[after..].starts_with("```") {
            return None;
        }
        let end = after + 3;
        (end == text.len() || text.as_bytes()[end] == b'\n').then_some((end, json))
    };
    let mut starts = Vec::new();
    if p == 0 {
        starts.push(0);
    }
    if text.as_bytes().get(p) == Some(&b'\n') {
        starts.push(p + 1);
    }
    for q in starts {
        // With the label first (`[^\n]*` then `\n\n`), then without it.
        let eol = text[q..].find('\n').map_or(text.len(), |n| n + q);
        if text[eol..].starts_with("\n\n")
            && let Some((end, json)) = tail(eol + 2)
        {
            return Some((end, Some(&text[q..eol]), json));
        }
        if let Some((end, json)) = tail(q) {
            return Some((end, None, json));
        }
    }
    None
}

/// The clicks in a user's message, and the rest of its text, or `None` when it has none. A message can hold more
/// than one, and other text: what was sent while a run was busy is joined into one message (two clicks, or a click
/// and a line the user typed).
pub fn clicks_of(text: &str) -> Option<Clicks> {
    if !text.contains(ACTION_FENCE) {
        return None;
    }
    let mut clicks = Vec::new();
    let mut rest = String::new();
    let mut last = 0;
    let mut p = 0;
    while p <= text.len() {
        if let Some((end, label, json)) = click_at(text, p) {
            rest.push_str(&text[last..p]);
            match action_from(json) {
                Some(action) => clicks.push(Click {
                    label: label.unwrap_or("").trim_matches(is_js_space).to_string(),
                    action,
                }),
                None => rest.push_str(&text[p..end]),
            }
            last = end;
            p = end;
            continue;
        }
        // A match starts at the text's start or at a newline.
        match text[p..].find('\n') {
            Some(n) if n > 0 => p += n,
            Some(_) => p += 1,
            None => break,
        }
    }
    rest.push_str(&text[last..]);
    if clicks.is_empty() {
        None
    } else {
        Some(Clicks {
            clicks,
            rest: rest.trim_matches(is_js_space).to_string(),
        })
    }
}

/// A message [`action_message`] wrote, and nothing else: its line and its action, or `None`.
pub fn action_of(text: &str) -> Option<Click> {
    let found = clicks_of(text)?;
    if found.clicks.len() == 1 && found.rest.is_empty() {
        found.clicks.into_iter().next()
    } else {
        None
    }
}

fn action_from(json: &str) -> Option<Action> {
    let Ok(Value::Object(value)) = huntaway_protocol::json_text::from_str::<Value>(json) else {
        return None;
    };
    let (Some(Value::String(surface_id)), Some(Value::String(name))) =
        (value.get("surfaceId"), value.get("name"))
    else {
        return None;
    };
    Some(Action {
        surface_id: surface_id.clone(),
        name: name.clone(),
        source_component_id: match value.get("sourceComponentId") {
            Some(Value::String(s)) => s.clone(),
            _ => String::new(),
        },
        context: match value.get("context") {
            Some(Value::Object(c)) => c.clone(),
            _ => Map::new(),
        },
    })
}
