//! What a message says: its interactive replies and clicks (huntaway-a2ui), and the files that are attached to it.

pub use huntaway_a2ui::message::{Click, Segment, clicks_of, segments};
use serde::{Deserialize, Serialize};

/// A user's message as the thread shows it: what was clicked instead of its JSON.
pub fn user_text(text: &str) -> String {
    match clicks_of(text) {
        None => text.to_owned(),
        Some((clicks, rest)) => {
            let mut parts: Vec<String> = clicks.into_iter().map(Click::said).collect();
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

    #[test]
    fn a_click_is_said_by_its_label_or_its_name() {
        let act =
            |label: &str| format!("{label}\n\n```a2ui-action\n{{\"surfaceId\":\"s\",\"name\":\"save\",\"sourceComponentId\":\"b\",\"context\":{{}}}}\n```");
        assert_eq!(user_text("no clicks here"), "no clicks here");
        assert_eq!(user_text(&act("")), "save");
        assert_eq!(user_text(&format!("{}\n\nand é", act("Chose B"))), "Chose B\n\nand é");
    }
}
