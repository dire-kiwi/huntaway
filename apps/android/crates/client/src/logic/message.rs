//! `<a2ui>` blocks in a reply and `a2ui-action` clicks in a user's message, ported from packages/a2ui/src/message.ts.

use serde::{Deserialize, Serialize};
use serde_json::Value;

const OPEN: &str = "<a2ui>";
const CLOSE: &str = "</a2ui>";
const ACTION: &str = "```a2ui-action\n";

/// A piece of a reply: Markdown, or an `<a2ui>` block (its source isn't drawn on a phone). `offset` is where it starts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Segment<'a> {
    Markdown { text: &'a str, offset: usize },
    A2ui { closed: bool, offset: usize },
}

/// Where the `</a2ui>` that ends a block whose source starts at `from` is. The tag counts only outside strings and
/// comments, as in the Express lexer.
fn close_of(text: &str, from: usize) -> Option<usize> {
    let bytes = text.as_bytes();
    let mut i = from;
    while i < bytes.len() {
        let rest = &bytes[i..];
        if rest.starts_with(CLOSE.as_bytes()) {
            return Some(i);
        }
        let raw =
            matches!(rest[0], b'r' | b'R') && rest.get(1) == Some(&b'"') && !text[..i].chars().next_back().is_some_and(|c| c.is_alphanumeric() || c == '_');
        if rest[0] == b'"' || raw {
            let start = i + usize::from(raw);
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
            // A raw string cut at its line's end takes that one character, as the lexer does.
            i = j + quote.len();
        } else if rest[0] == b'#' || rest.starts_with(b"//") || rest.starts_with(b"--") {
            i += rest.iter().position(|b| *b == b'\n')? + 1;
        } else if rest.starts_with(b"/*") {
            i += 2 + rest[2..].windows(2).position(|w| w == b"*/")? + 2;
        } else {
            i += 1;
        }
    }
    None
}

/// Where a later line that is `</a2ui>` alone starts its tag.
fn close_line(text: &str, from: usize) -> Option<usize> {
    let mut at = from;
    for line in text[from..].split_inclusive('\n') {
        if line.trim_matches([' ', '\t', '\n']) == CLOSE {
            return Some(at + line.find(CLOSE).unwrap_or(0));
        }
        at += line.len();
    }
    None
}

/// The run of three or more backticks or tildes that starts `line`, at most three spaces in.
fn fence(line: &str) -> Option<&str> {
    let body = line.trim_start_matches(' ');
    let mark = body.chars().next().filter(|c| matches!(c, '`' | '~'))?;
    let run = &body[..body.len() - body.trim_start_matches(mark).len()];
    (line.len() - body.len() <= 3 && run.len() >= 3).then_some(run)
}

fn push_markdown<'a>(out: &mut Vec<Segment<'a>>, text: &'a str, from: usize, to: usize) {
    if !text[from..to].trim().is_empty() {
        out.push(Segment::Markdown { text: &text[from..to], offset: from });
    }
}

/// A reply split into Markdown and `<a2ui>` blocks. A tag in code or mid-line stays Markdown, and an unclosed block is
/// the rest of the text.
pub fn segments(text: &str) -> Vec<Segment<'_>> {
    if !text.contains(OPEN) {
        return vec![Segment::Markdown { text, offset: 0 }];
    }
    let mut out = Vec::new();
    let mut from = 0;
    let mut open_fence: Option<&str> = None;
    let mut start = 0;
    while start <= text.len() {
        let end = text[start..].find('\n').map(|n| start + n);
        let line = &text[start..end.unwrap_or(text.len())];
        let run = fence(line);
        if let Some(open) = open_fence {
            if run.is_some_and(|r| r.as_bytes()[0] == open.as_bytes()[0] && r.len() >= open.len() && line.trim() == r) {
                open_fence = None;
            }
        } else if run.is_some() {
            open_fence = run;
        } else if line.trim_start().starts_with(OPEN) {
            let open = start + line.len() - line.trim_start().len();
            let source = open + OPEN.len();
            let close = close_of(text, source).or_else(|| close_line(text, source));
            push_markdown(&mut out, text, from, open);
            out.push(Segment::A2ui { closed: close.is_some(), offset: open });
            let Some(close) = close else { return out };
            from = close + CLOSE.len();
            let Some(after) = text[from..].find('\n') else { break };
            start = from + after + 1;
            continue;
        }
        let Some(end) = end else { break };
        start = end + 1;
    }
    push_markdown(&mut out, text, from, text.len());
    out
}

/// What each click says: its label, or its action's name.
fn click(label: &str, json: &str) -> Option<String> {
    let action: Value = serde_json::from_str(json).ok()?;
    action.get("surfaceId")?.as_str()?;
    let name = action.get("name")?.as_str()?;
    Some(if label.trim().is_empty() { name.to_owned() } else { label.trim().to_owned() })
}

/// The clicks in a user's message by what they say, and the rest of its text; `None` when it has none.
pub fn clicks_of(text: &str) -> Option<(Vec<String>, String)> {
    let mut clicks = Vec::new();
    let mut rest = String::new();
    // Up to where `text` is in `rest`, and where to look for the next fence.
    let (mut taken, mut from) = (0, 0);
    while let Some(at) = text[from..].find(ACTION).map(|n| from + n) {
        let body = at + ACTION.len();
        from = body;
        if at > 0 && text.as_bytes()[at - 1] != b'\n' {
            continue;
        }
        let Some(json) = text[body..].split('\n').next() else { continue };
        let after = &text[body + json.len()..];
        let Some(tail) = after.strip_prefix("\n```") else { continue };
        if !(tail.is_empty() || tail.starts_with('\n')) {
            continue;
        }
        let before = &text[taken..at];
        let (label, start) = match before.strip_suffix("\n\n") {
            Some(lines) if !lines.is_empty() || taken == 0 => {
                let label = lines.rsplit('\n').next().unwrap_or(lines);
                (label, (taken + lines.len() - label.len()).saturating_sub(1).max(taken))
            }
            _ => ("", at.saturating_sub(1).max(taken)),
        };
        let Some(said) = click(label, json) else { continue };
        clicks.push(said);
        rest.push_str(&text[taken..start]);
        taken = body + json.len() + "\n```".len();
        from = taken;
    }
    rest.push_str(&text[taken..]);
    (!clicks.is_empty()).then(|| (clicks, rest.trim().to_owned()))
}

/// A user's message as the thread shows it: what was clicked instead of its JSON.
pub fn user_text(text: &str) -> String {
    match clicks_of(text) {
        None => text.to_owned(),
        Some((mut parts, rest)) => {
            parts.push(rest);
            parts.retain(|p| !p.is_empty());
            parts.join("\n\n")
        }
    }
}

/// What a list of attached files starts with.
const FILES: &str = "Attached files:";

/// A file that is attached to a message or a description, by its path on the host.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Attached {
    pub id: String,
    pub name: String,
    pub path: String,
}

fn attached(line: &str) -> Option<Attached> {
    let path = line.strip_prefix("- ")?;
    let (before, name) = path.rsplit_once('/')?;
    let (_, id) = before.rsplit_once("/attachments/")?;
    let named = !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'));
    let of = !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
    (named && of).then(|| Attached { id: id.into(), name: name.into(), path: path.into() })
}

/// What a message or a description says, and the files its lists name (`splitAttachments` in packages/client).
pub fn split_attachments(text: &str) -> (String, Vec<Attached>) {
    let lines: Vec<&str> = text.trim_end().split('\n').collect();
    let (mut files, mut rest) = (Vec::new(), Vec::new());
    let mut i = 0;
    while i < lines.len() {
        let block: Vec<Attached> = if lines[i] == FILES { lines[i + 1..].iter().map_while(|l| attached(l)).collect() } else { Vec::new() };
        if block.is_empty() {
            rest.push(lines[i]);
            i += 1;
        } else {
            i += block.len() + 1;
            i += usize::from(lines.get(i) == Some(&""));
            files.extend(block);
        }
    }
    if files.is_empty() { (text.to_owned(), files) } else { (rest.join("\n").trim_end().to_owned(), files) }
}

/// `text` with a list of the files at `paths` after it.
pub fn with_attachments(text: &str, paths: &[String]) -> String {
    if paths.is_empty() {
        return text.to_owned();
    }
    let list = paths.iter().fold(FILES.to_owned(), |all, path| format!("{all}\n- {path}"));
    if text.trim().is_empty() { list } else { format!("{}\n\n{list}", text.trim_end()) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn attached_files_are_told_from_what_was_written() {
        let paths = ["/data/attachments/0af1/a.png".to_owned(), "/data/attachments/0af2/b-1.txt".to_owned()];
        let said = with_attachments("Look at this. ", &paths);
        let (text, files) = split_attachments(&said);
        assert_eq!((text.as_str(), files.len(), files[1].id.as_str(), files[1].name.as_str()), ("Look at this.", 2, "0af2", "b-1.txt"));
        assert_eq!(split_attachments(&with_attachments("", &paths[..1])).0, "");
        let odd = format!("{FILES}\n- /tmp/a.png");
        assert_eq!(split_attachments(&odd), (odd.clone(), Vec::new()));
    }

    fn kinds(text: &str) -> Vec<&'static str> {
        segments(text).iter().map(|s| if matches!(s, Segment::Markdown { .. }) { "markdown" } else { "a2ui" }).collect()
    }

    fn act(name: &str, label: &str) -> String {
        format!("{label}\n\n```a2ui-action\n{{\"surfaceId\":\"s\",\"name\":\"{name}\",\"sourceComponentId\":\"b\",\"context\":{{}}}}\n```")
    }

    #[test]
    fn splits_prose_and_blocks() {
        assert_eq!(segments("Just **text**."), [Segment::Markdown { text: "Just **text**.", offset: 0 }]);
        assert_eq!(
            segments("Pick one:\n<a2ui>\nsurface(\"pick\")\nroot = Text(\"Hi\")\n</a2ui>\nThanks."),
            [
                Segment::Markdown { text: "Pick one:\n", offset: 0 },
                Segment::A2ui { closed: true, offset: 10 },
                Segment::Markdown { text: "\nThanks.", offset: 58 },
            ]
        );
        assert_eq!(kinds("<a2ui>\nroot = Text(\"a\")\n</a2ui>\nand\n<a2ui>\nroot = Text(\"b\")\n</a2ui>"), ["a2ui", "markdown", "a2ui"]);
        assert_eq!(segments("Here:\n<a2ui>\nroot = Card(Text(\"half")[1], Segment::A2ui { closed: false, offset: 6 });
    }

    #[test]
    fn a_tag_in_a_string_comment_or_code_is_not_a_block() {
        let text = "<a2ui>\nroot = Text(\"</a2ui> is the tag\") # not </a2ui> here\nx = Text(\"\"\"\n</a2ui>\n\"\"\")\n</a2ui>\nafter";
        assert_eq!(segments(text)[1], Segment::Markdown { text: "\nafter", offset: text.len() - 6 });
        let fenced = "Write it like this:\n```\n<a2ui>\nroot = Text(\"x\")\n</a2ui>\n```\n~~~md\n<a2ui>\n~~~";
        assert_eq!(segments(fenced), [Segment::Markdown { text: fenced, offset: 0 }]);
        assert_eq!(kinds("The tag is `<a2ui>`, then the Express."), ["markdown"]);
        assert_eq!(kinds("```js\nconst a = \"<a2ui>\"\n```\n<a2ui>\nroot = Text(\"x\")\n</a2ui>"), ["markdown", "a2ui"]);
        let raw = "root = Text(r\"a\\\") </a2ui>";
        assert_eq!(close_of(raw, 0), raw.find("</a2ui>"));
    }

    #[test]
    fn a_block_with_a_string_left_open_ends_at_a_later_closing_line() {
        let text = "<a2ui>\nsurface(\"c\")\nroot = Text(\"5\" tall\")\n</a2ui>\nAfter text";
        assert!(matches!(segments(text)[..], [Segment::A2ui { closed: true, .. }, Segment::Markdown { text: "\nAfter text", .. }]));
        assert_eq!(kinds("<a2ui>\nsurface(\"c\")\n-- say \"hi\nroot = Text(\"x\")\n</a2ui>\nAfter"), ["a2ui", "markdown"]);
    }

    #[test]
    fn reads_clicks_and_the_text_around_them() {
        assert_eq!(clicks_of(&act("save", "Chose B")), Some((vec!["Chose B".into()], String::new())));
        assert_eq!(clicks_of(&format!("{}\n\nalso rename it", act("save", "Clicked"))), Some((vec!["Clicked".into()], "also rename it".into())));
        assert_eq!(clicks_of(&format!("{}\n\n{}", act("save", "One"), act("skip", "Two"))), Some((vec!["One".into(), "Two".into()], String::new())));
        assert_eq!(clicks_of("no clicks here"), None);
        assert_eq!(clicks_of("x\n\n```a2ui-action\nnot json\n```"), None);
        assert_eq!(clicks_of("x\n\n```a2ui-action\n{\"name\":\"a\"}\n```"), None);
        assert_eq!(user_text(&act("save", "")), "save");
        assert_eq!(user_text(&format!("{}\n\nand é", act("save", "Chose B"))), "Chose B\n\nand é");
    }
}
