//! Comments on a task's diff for its agent (apps/web/src/components/changes/lineComments.ts): lines picked in the
//! Changes tab, each with a note. They wait in the task's review until a message takes them to the agent, all in one,
//! kept in the page's storage under `ia.review.<host>:<task>` in the React app's format (state/drafts.ts's
//! `LineReview`), so switching UI keeps them.

use serde::{Deserialize, Serialize};

use super::diffs::FileDiff;

/// Where the lines were picked (`branch` here) and what the agent is told of it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommentSource {
    pub key: String,
    pub label: String,
}

/// What comments on the branch's changes are on (Patches.tsx's `branchSource`).
pub fn branch_source(base: Option<&str>) -> CommentSource {
    CommentSource {
        key: "branch".into(),
        label: match base {
            Some(b) => format!("the branch's changes against {b}, uncommitted ones too"),
            None => "the branch's changes".into(),
        },
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Side {
    Old,
    New,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct At {
    pub side: Side,
    pub line: u32,
}

/// The lines a comment is on, and what it shows of them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommentLines {
    #[serde(rename = "where")]
    pub where_: String,
    pub source: String,
    pub path: String,
    pub side: Side,
    pub start: u32,
    pub end: u32,
    pub at: At,
    pub lines: Vec<String>,
}

/// A comment, or (with `of`, the comment it changes) a draft of one. The fields are in the React app's order.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Comment {
    #[serde(flatten)]
    pub lines: CommentLines,
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub of: Option<String>,
    pub note: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Review {
    pub comments: Vec<Comment>,
    pub drafts: Vec<Comment>,
}

/// The key a task's review is kept under.
pub fn review_key(host: &str, task: &str) -> String {
    format!("ia.review.{host}:{task}")
}

/// A new comment's id: the time in base 36 and a random number in base 36 (lineComments.ts's `newId`).
pub fn new_id() -> String {
    fn b36(mut n: u64) -> String {
        let digits = b"0123456789abcdefghijklmnopqrstuvwxyz";
        let mut out = Vec::new();
        loop {
            out.push(digits[(n % 36) as usize]);
            n /= 36;
            if n == 0 {
                break;
            }
        }
        out.reverse();
        String::from_utf8(out).unwrap_or_default()
    }
    let now = web_time::SystemTime::now()
        .duration_since(web_time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    // Not crypto: unique enough within one review, as the React app's id needs to be.
    thread_local!(static SEQ: std::cell::Cell<u64> = const { std::cell::Cell::new(0x9e37_79b9) });
    let r = SEQ.with(|s| {
        let mut x = s.get() ^ now;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        s.set(x);
        x & 0xffff_ffff
    });
    format!("{}{}", b36(now), b36(r))
}

fn same_spot(a: &CommentLines, b: &CommentLines) -> bool {
    a.where_ == b.where_ && a.path == b.path && a.at == b.at
}

impl Review {
    /// Starts a comment on some lines, or gives the one already being written under the same line. Returns its id.
    pub fn open_draft(&mut self, lines: CommentLines) -> String {
        if let Some(open) = self
            .drafts
            .iter_mut()
            .find(|d| d.of.is_none() && same_spot(&d.lines, &lines))
        {
            // The lines picked now, keeping what's been written.
            open.lines = lines;
            return open.id.clone();
        }
        let id = new_id();
        self.drafts.push(Comment {
            lines,
            id: id.clone(),
            of: None,
            note: String::new(),
        });
        id
    }

    /// Changes a comment that's been added: a draft of it, shown in its place.
    pub fn edit_comment(&mut self, comment_id: &str) -> Option<String> {
        if let Some(d) = self
            .drafts
            .iter()
            .find(|d| d.of.as_deref() == Some(comment_id))
        {
            return Some(d.id.clone());
        }
        let c = self.comments.iter().find(|c| c.id == comment_id)?.clone();
        let id = new_id();
        self.drafts.push(Comment {
            id: id.clone(),
            of: Some(c.id.clone()),
            ..c
        });
        Some(id)
    }

    pub fn set_draft_note(&mut self, id: &str, note: &str) {
        if let Some(d) = self.drafts.iter_mut().find(|d| d.id == id) {
            d.note = note.to_string();
        }
    }

    pub fn drop_draft(&mut self, id: &str) {
        self.drafts.retain(|d| d.id != id);
    }

    /// Adds a draft to the review (or puts the comment it changes back, changed). False if it has no note.
    pub fn save_draft(&mut self, id: &str) -> bool {
        let Some(d) = self.drafts.iter().find(|x| x.id == id).cloned() else {
            return false;
        };
        if d.note.trim().is_empty() {
            return false;
        }
        let c = Comment {
            id: d.of.clone().unwrap_or(d.id.clone()),
            of: None,
            note: d.note.trim().to_string(),
            lines: d.lines.clone(),
        };
        self.drafts.retain(|x| x.id != id);
        match d
            .of
            .as_ref()
            .and_then(|of| self.comments.iter_mut().find(|x| &x.id == of))
        {
            Some(slot) => *slot = c,
            None => self.comments.push(c),
        }
        true
    }

    /// Takes comments off the review (sent, or deleted), and any drafts changing them.
    pub fn remove_comments(&mut self, ids: &[String]) {
        self.comments.retain(|c| !ids.contains(&c.id));
        self.drafts
            .retain(|d| d.of.as_ref().is_none_or(|of| !ids.contains(of)));
    }

    pub fn is_empty(&self) -> bool {
        self.comments.is_empty() && self.drafts.is_empty()
    }
}

/// A line of a diff, by hunk and line in it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LinePos {
    pub hunk: usize,
    pub line: usize,
}

/// The lines picked in a file's diff (in order), as a comment shows them, or None if there are none.
pub fn comment_lines(
    file: &FileDiff,
    source: &CommentSource,
    picked: &[LinePos],
) -> Option<CommentLines> {
    let mut lines = Vec::new();
    let (mut old, mut new) = (Vec::new(), Vec::new());
    let mut last: Option<At> = None;
    let mut hunk: Option<usize> = None;
    for p in picked {
        let Some(h) = file.hunks.get(p.hunk) else {
            continue;
        };
        let Some(l) = h.lines.get(p.line) else {
            continue;
        };
        if hunk.is_some_and(|k| k != p.hunk) {
            lines.push(format!("{}{}", h.header(), h.heading));
        }
        hunk = Some(p.hunk);
        lines.push(format!("{}{}", l.kind, l.text));
        if l.no_eol {
            lines.push("\\ No newline at end of file".into());
        }
        if let (Some(o), true) = (l.old, l.kind != '+') {
            old.push(o);
        }
        if let (Some(n), true) = (l.new, l.kind != '-') {
            new.push(n);
        }
        last = Some(if l.kind == '-' {
            At {
                side: Side::Old,
                line: l.old.unwrap_or(0),
            }
        } else {
            At {
                side: Side::New,
                line: l.new.unwrap_or(0),
            }
        });
    }
    let at = last?;
    let (side, nums) = if new.is_empty() {
        (Side::Old, old)
    } else {
        (Side::New, new)
    };
    Some(CommentLines {
        where_: source.key.clone(),
        source: source.label.clone(),
        path: file.path.clone(),
        side,
        start: nums.iter().copied().min().unwrap_or(0),
        end: nums.iter().copied().max().unwrap_or(0),
        at,
        lines,
    })
}

/// "line 3", "lines 3–5", or "removed lines 3–5".
pub fn line_range(c: &CommentLines) -> String {
    let n = if c.start == c.end {
        format!("line {}", c.start)
    } else {
        format!("lines {}–{}", c.start, c.end)
    };
    if c.side == Side::Old {
        format!("removed {n}")
    } else {
        n
    }
}

/// Whether a comment goes under a line of a diff: the last line it's on.
pub fn is_under(
    c: &CommentLines,
    where_: &str,
    path: &str,
    kind: char,
    old: Option<u32>,
    new: Option<u32>,
) -> bool {
    c.where_ == where_
        && c.path == path
        && match c.at.side {
            Side::Old => kind == '-' && old == Some(c.at.line),
            Side::New => kind != '-' && new == Some(c.at.line),
        }
}

/// The comments as one message for the agent.
pub fn review_message(comments: &[Comment]) -> String {
    if comments.is_empty() {
        return String::new();
    }
    let parts: Vec<String> = comments
        .iter()
        .map(|c| {
            let longest = c
                .lines
                .lines
                .iter()
                .flat_map(|l| l.split(|ch| ch != '`').map(|run| run.len() + 1))
                .filter(|&n| n > 1)
                .max()
                .unwrap_or(0);
            let ticks = "`".repeat(longest.max(3));
            format!(
                "**{}**, {} ({}):\n{ticks}diff\n{}\n{ticks}\n{}",
                c.lines.path,
                line_range(&c.lines),
                c.lines.source,
                c.lines.lines.join("\n"),
                c.note.trim()
            )
        })
        .collect();
    let head = if comments.len() == 1 {
        "A comment".to_string()
    } else {
        format!("{} comments", comments.len())
    };
    format!("{head} on the diff:\n\n{}", parts.join("\n\n"))
}

#[cfg(test)]
mod tests {
    use super::super::diffs::parse_diff;
    use super::*;

    fn file() -> FileDiff {
        parse_diff(
            &[
                "diff --git a/src/a.ts b/src/a.ts",
                "--- a/src/a.ts",
                "+++ b/src/a.ts",
                "@@ -1,4 +1,4 @@ function f() {",
                " one",
                "-two",
                "+TWO",
                " three",
                " four",
                "@@ -10,3 +10,2 @@",
                " ten",
                "-eleven",
                " twelve",
                "",
            ]
            .join("\n"),
        )
        .remove(0)
    }

    fn src() -> CommentSource {
        CommentSource {
            key: "unstaged".into(),
            label: "unstaged changes".into(),
        }
    }

    fn at(hunk: usize, lines: &[usize]) -> Vec<LinePos> {
        lines.iter().map(|&line| LinePos { hunk, line }).collect()
    }

    fn with(c: CommentLines, id: &str, note: &str) -> Comment {
        Comment {
            lines: c,
            id: id.into(),
            of: None,
            note: note.into(),
        }
    }

    // lineComments.test.ts's cases.
    #[test]
    fn a_comments_lines() {
        let f = file();
        let c = comment_lines(&f, &src(), &at(0, &[1, 2, 3])).unwrap();
        assert_eq!(
            serde_json::to_value(&c).unwrap(),
            serde_json::json!({
                "where": "unstaged", "source": "unstaged changes", "path": "src/a.ts", "side": "new",
                "start": 2, "end": 3, "at": { "side": "new", "line": 3 }, "lines": ["-two", "+TWO", " three"],
            })
        );
        assert_eq!(line_range(&c), "lines 2–3");
        let removed = comment_lines(&f, &src(), &at(1, &[1])).unwrap();
        assert_eq!(
            (removed.side, removed.start, removed.end, removed.at.clone()),
            (
                Side::Old,
                11,
                11,
                At {
                    side: Side::Old,
                    line: 11
                }
            )
        );
        assert_eq!(line_range(&removed), "removed line 11");
        assert_eq!(comment_lines(&f, &src(), &[]), None);
    }

    #[test]
    fn lines_across_hunks() {
        let f = file();
        let mut picked = at(0, &[4]);
        picked.extend(at(1, &[0, 1]));
        let c = comment_lines(&f, &src(), &picked).unwrap();
        assert_eq!(c.lines, [" four", "@@ -10,3 +10,2 @@", " ten", "-eleven"]);
        assert_eq!((c.start, c.end), (4, 10));
        assert_eq!(
            c.at,
            At {
                side: Side::Old,
                line: 11
            }
        );
    }

    #[test]
    fn the_message_for_the_agent() {
        let f = file();
        let commit = CommentSource {
            key: "commit:abc".into(),
            label: "commit abc12345".into(),
        };
        let msg = review_message(&[
            with(
                comment_lines(&f, &src(), &at(0, &[1, 2])).unwrap(),
                "a",
                "Why upper case?",
            ),
            with(
                comment_lines(&f, &commit, &at(1, &[1])).unwrap(),
                "b",
                "  Keep this one.\n",
            ),
        ]);
        assert_eq!(
            msg,
            [
                "2 comments on the diff:",
                "",
                "**src/a.ts**, line 2 (unstaged changes):",
                "```diff",
                "-two",
                "+TWO",
                "```",
                "Why upper case?",
                "",
                "**src/a.ts**, removed line 11 (commit abc12345):",
                "```diff",
                "-eleven",
                "```",
                "Keep this one.",
            ]
            .join("\n")
        );
        let md = parse_diff(
            "diff --git a/r.md b/r.md\n--- a/r.md\n+++ b/r.md\n@@ -1 +1 @@\n-```sh\n+````sh\n",
        )
        .remove(0);
        let msg = review_message(&[with(
            comment_lines(&md, &src(), &at(0, &[0, 1])).unwrap(),
            "a",
            "n",
        )]);
        assert!(
            msg.contains("`````diff\n-```sh\n+````sh\n`````\nn"),
            "{msg}"
        );
    }

    #[test]
    fn drafts_opened_once_per_line_saved_edited_and_sent() {
        let f = file();
        let mut r = Review::default();
        let d = r.open_draft(comment_lines(&f, &src(), &at(0, &[2])).unwrap());
        assert_eq!(
            r.open_draft(comment_lines(&f, &src(), &at(0, &[1, 2])).unwrap()),
            d
        );
        assert_eq!(r.drafts.len(), 1);
        assert_eq!(r.drafts[0].lines.lines, ["-two", "+TWO"]);
        assert!(!r.save_draft(&d));
        r.set_draft_note(&d, " Upper case? ");
        let json = serde_json::to_string(&r).unwrap();
        assert!(json.contains("\"note\":\" Upper case? \""));
        // The React app's field order.
        assert!(
            json.starts_with("{\"comments\":[],\"drafts\":[{\"where\":\"unstaged\",\"source\"")
        );
        assert!(r.save_draft(&d));
        assert_eq!((r.drafts.len(), r.comments.len()), (0, 1));
        assert_eq!(r.comments[0].note, "Upper case?");
        let id = r.comments[0].id.clone();
        let e = r.edit_comment(&id).unwrap();
        assert_eq!(r.edit_comment(&id), Some(e.clone()));
        r.set_draft_note(&e, "Lower case.");
        r.save_draft(&e);
        assert_eq!(
            r.comments
                .iter()
                .map(|c| (c.id.clone(), c.note.clone()))
                .collect::<Vec<_>>(),
            [(id.clone(), "Lower case.".to_string())]
        );
        r.edit_comment(&id);
        r.remove_comments(std::slice::from_ref(&id));
        assert!(r.is_empty());
    }
}
