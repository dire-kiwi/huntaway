//! Splitting a reply into Markdown and `<a2ui>` blocks, and the message a click sends (`message.ts`).

use serde_json::{Map, Value, json};

const OPEN: &str = "<a2ui>";
const CLOSE: &str = "</a2ui>";
/// The fence an action's JSON goes in.
pub const ACTION_FENCE: &str = "a2ui-action";

/// A piece of a reply, with where it starts.
#[derive(Clone, Debug, PartialEq)]
pub enum Segment {
    Markdown {
        text: String,
        offset: usize,
    },
    /// `closed` is false while the block is still streaming in, or was never closed.
    Block {
        source: String,
        closed: bool,
        offset: usize,
    },
}

/// Where the `</a2ui>` that ends a block whose source starts at `from` is. The tag counts only outside strings and
/// comments, so `Text("</a2ui>")` stays source.
pub fn close_of(text: &str, from: usize) -> Option<usize> {
    let bytes = text.as_bytes();
    let mut i = from;
    while i < bytes.len() {
        let rest = &bytes[i..];
        if rest.starts_with(CLOSE.as_bytes()) {
            return Some(i);
        }
        let raw = matches!(rest[0], b'r' | b'R') && rest.get(1) == Some(&b'"') && !follows_a_name(text, i);
        if rest[0] == b'"' || raw {
            let start = if raw { i + 1 } else { i };
            let triple = bytes[start..].starts_with(b"\"\"\"");
            let quote: &[u8] = if triple { b"\"\"\"" } else { b"\"" };
            let mut j = start + quote.len();
            while j < bytes.len() && !bytes[j..].starts_with(quote) {
                if !raw && bytes[j] == b'\\' {
                    j += 1;
                } else if raw && !triple && matches!(bytes[j], b'\n' | b'\r') {
                    break;
                }
                j += 1;
            }
            if j >= bytes.len() {
                return None;
            }
            i = j + quote.len();
        } else if rest[0] == b'#' || rest.starts_with(b"//") || rest.starts_with(b"--") {
            // A comment runs to the end of its line, which may not have come yet.
            i += rest.iter().position(|b| *b == b'\n')? + 1;
        } else if rest.starts_with(b"/*") {
            i += 2 + rest[2..].windows(2).position(|w| w == b"*/")? + 2;
        } else {
            i += 1;
        }
    }
    None
}

fn follows_a_name(text: &str, at: usize) -> bool {
    text[..at].chars().next_back().is_some_and(|c| c.is_alphanumeric() || c == '_')
}

/// The fence a line opens or closes: its character, its length, and whether the line is nothing else.
fn fence_of(line: &str) -> Option<(char, usize, bool)> {
    let trimmed = line.trim_start_matches(' ');
    if line.len() - trimmed.len() > 3 {
        return None;
    }
    let mark = trimmed.chars().next().filter(|c| matches!(c, '`' | '~'))?;
    let length = trimmed.chars().take_while(|c| *c == mark).count();
    (length >= 3).then(|| (mark, length, trimmed.trim().len() == length))
}

/// A reply split into Markdown and blocks. A tag in fenced or inline code stays Markdown, and so does one that doesn't
/// start its line. A block whose Express leaves a string or comment open still ends at a later line that is `</a2ui>`
/// alone.
pub fn segments(text: &str) -> Vec<Segment> {
    if !text.contains(OPEN) {
        return vec![Segment::Markdown { text: text.to_string(), offset: 0 }];
    }
    let mut out = Vec::new();
    let mut markdown_from = 0;
    let mut fence: Option<(char, usize)> = None;
    let mut line_start = 0;
    let prose = |out: &mut Vec<Segment>, from: usize, to: usize| {
        if !text[from..to].trim().is_empty() {
            out.push(Segment::Markdown { text: text[from..to].to_string(), offset: from });
        }
    };
    while line_start <= text.len() {
        let end = text[line_start..].find('\n').map(|n| line_start + n);
        let line = &text[line_start..end.unwrap_or(text.len())];
        let mark = fence_of(line);
        if let Some((open, length)) = fence {
            if mark.is_some_and(|(c, n, alone)| c == open && n >= length && alone) {
                fence = None;
            }
        } else if let Some((c, n, _)) = mark {
            fence = Some((c, n));
        } else if line.trim_start().starts_with(OPEN) {
            let open = line_start + line.find(OPEN).unwrap_or(0);
            let from = open + OPEN.len();
            let close = close_of(text, from).or_else(|| close_line(text, from));
            prose(&mut out, markdown_from, open);
            let source = trim_newlines(&text[from..close.unwrap_or(text.len())]).to_string();
            out.push(Segment::Block { source, closed: close.is_some(), offset: open });
            let Some(close) = close else { return out };
            markdown_from = close + CLOSE.len();
            match text[markdown_from..].find('\n') {
                Some(n) => line_start = markdown_from + n + 1,
                None => break,
            }
            continue;
        }
        match end {
            Some(end) => line_start = end + 1,
            None => break,
        }
    }
    prose(&mut out, markdown_from, text.len());
    out
}

/// Where a later line that is `</a2ui>` alone starts its tag.
fn close_line(text: &str, from: usize) -> Option<usize> {
    let mut at = from;
    for line in text[from..].split_inclusive('\n') {
        if line.trim() == CLOSE {
            return Some(at + line.find(CLOSE)?);
        }
        at += line.len();
    }
    None
}

/// Without the blank lines at either end.
fn trim_newlines(s: &str) -> &str {
    let lead = s.len() - s.trim_start().len();
    let s = s[..lead].rfind('\n').map_or(s, |n| &s[n + 1..]);
    let kept = s.trim_end().len();
    s[kept..].find('\n').map_or(s, |n| &s[..kept + n])
}

/// Whether a reply has a block that is drawn (not one shown in code).
pub fn has_block(text: &str) -> bool {
    text.contains(OPEN) && segments(text).iter().any(|s| matches!(s, Segment::Block { .. }))
}

/// What a click on a surface says, as the agent reads it back.
#[derive(Clone, Debug, PartialEq)]
pub struct Action {
    pub surface: String,
    pub name: String,
    pub source: String,
    pub context: Map<String, Value>,
}

/// The message a click sends the agent: a line a person reads, then the action as JSON in its fence. `label` is the
/// line, by default the action's name.
pub fn action_message(action: &Action, label: Option<&str>) -> String {
    let given = label.unwrap_or_default().split_whitespace().collect::<Vec<_>>().join(" ");
    let line = if given.is_empty() { format!("Chose “{}”", action.name) } else { given };
    let body = json!({ "surfaceId": action.surface, "name": action.name, "sourceComponentId": action.source, "context": action.context });
    format!("{line}\n\n```{ACTION_FENCE}\n{body}\n```")
}

/// A click in a user's message: the line before its fence, and its action.
#[derive(Clone, Debug, PartialEq)]
pub struct Click {
    pub label: String,
    pub action: Action,
}

impl Click {
    /// What it says in a line: its label, or its action's name.
    pub fn said(self) -> String {
        if self.label.is_empty() { self.action.name } else { self.label }
    }
}

/// The clicks in a user's message and the rest of its text, or `None` when it has none. A message can hold more than
/// one, and other text: what was sent while a run was busy is joined into one.
pub fn clicks_of(text: &str) -> Option<(Vec<Click>, String)> {
    if !text.contains(ACTION_FENCE) {
        return None;
    }
    let lines: Vec<&str> = text.split('\n').collect();
    let open = format!("```{ACTION_FENCE}");
    let mut clicks = Vec::new();
    let mut rest: Vec<&str> = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let action = (lines[i] == open && lines.get(i + 2) == Some(&"```")).then(|| action_from(lines[i + 1])).flatten();
        let Some(action) = action else {
            rest.push(lines[i]);
            i += 1;
            continue;
        };
        let mut label = "";
        if rest.last() == Some(&"") && rest.len() > 1 {
            rest.pop();
            label = rest.pop().unwrap_or_default();
        }
        clicks.push(Click { label: label.trim().to_string(), action });
        i += 3;
    }
    (!clicks.is_empty()).then(|| (clicks, rest.join("\n").trim().to_string()))
}

/// A message `action_message` wrote, and nothing else.
pub fn action_of(text: &str) -> Option<Click> {
    let (mut clicks, rest) = clicks_of(text)?;
    if clicks.len() == 1 && rest.is_empty() { clicks.pop() } else { None }
}

fn action_from(json: &str) -> Option<Action> {
    let value: Value = serde_json::from_str(json).ok()?;
    Some(Action {
        surface: value["surfaceId"].as_str()?.to_string(),
        name: value["name"].as_str()?.to_string(),
        source: value["sourceComponentId"].as_str().unwrap_or_default().to_string(),
        context: value["context"].as_object().cloned().unwrap_or_default(),
    })
}
