//! Comments on lines of a diff, kept until they are sent to the agent
//! (apps/web/src/components/changes/lineComments.ts).

use serde::{Deserialize, Serialize};

use super::badges::plural;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Side {
    Old,
    New,
}

/// A line of one side of a file, counted from 1.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct At {
    pub side: Side,
    pub line: u32,
}

/// The lines that a comment is on.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Lines {
    /// Which diff it is, and how the agent is told.
    #[serde(rename = "where")]
    pub diff: String,
    pub source: String,
    pub path: String,
    pub side: Side,
    pub start: u32,
    pub end: u32,
    /// The line it is shown under.
    pub at: At,
    pub lines: Vec<String>,
}

/// A line of a diff: its sign, its text and its numbers.
#[derive(Clone, Copy, Debug)]
pub struct Line<'a> {
    pub sign: char,
    pub text: &'a str,
    pub old: Option<u32>,
    pub new: Option<u32>,
    pub no_newline: bool,
    /// The header of the stretch it is in.
    pub hunk: (usize, &'a str),
}

impl Lines {
    /// What a comment on `picked` is on; nothing without a line.
    pub fn of<'a>(diff: &str, source: &str, path: &str, picked: impl IntoIterator<Item = Line<'a>>) -> Option<Self> {
        let (mut lines, mut old, mut new) = (Vec::new(), Vec::new(), Vec::new());
        let (mut last, mut hunk) = (None, None);
        for l in picked {
            if hunk.is_some_and(|had| had != l.hunk.0) {
                lines.push(l.hunk.1.to_owned());
            }
            hunk = Some(l.hunk.0);
            lines.push(format!("{}{}", l.sign, l.text));
            if l.no_newline {
                lines.push("\\ No newline at end of file".to_owned());
            }
            old.extend(l.old.filter(|_| l.sign != '+'));
            new.extend(l.new.filter(|_| l.sign != '-'));
            last = match l.sign {
                '-' => l.old.map(|line| At { side: Side::Old, line }),
                _ => l.new.map(|line| At { side: Side::New, line }),
            };
        }
        let (side, numbers) = if new.is_empty() { (Side::Old, old) } else { (Side::New, new) };
        let (start, end) = (*numbers.iter().min()?, *numbers.iter().max()?);
        Some(Self { diff: diff.to_owned(), source: source.to_owned(), path: path.to_owned(), side, start, end, at: last?, lines })
    }

    /// `line 4`, `lines 4–6`, `removed line 4`.
    pub fn range(&self) -> String {
        let of = if self.side == Side::Old { "removed " } else { "" };
        if self.start == self.end { format!("{of}line {}", self.start) } else { format!("{of}lines {}–{}", self.start, self.end) }
    }

    fn same_spot(&self, other: &Self) -> bool {
        (&self.diff, &self.path, self.at) == (&other.diff, &other.path, other.at)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Comment {
    pub id: String,
    pub note: String,
    #[serde(flatten)]
    pub on: Lines,
}

/// One that is being written: a new one, or `of` one that was added.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Draft {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub of: Option<String>,
    pub note: String,
    #[serde(flatten)]
    pub on: Lines,
}

/// The comments on a task's changes that weren't sent yet.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Review {
    pub comments: Vec<Comment>,
    pub drafts: Vec<Draft>,
}

impl Review {
    pub fn is_empty(&self) -> bool {
        self.comments.is_empty() && self.drafts.is_empty()
    }

    /// Adds those of another review of the same changes.
    pub fn join(&mut self, other: Self) {
        for c in other.comments {
            if !self.comments.iter().any(|had| had.note == c.note && had.on == c.on) {
                self.comments.push(Comment { id: self.fresh(), ..c });
            }
        }
        for d in other.drafts {
            if !self.drafts.iter().any(|had| had.note == d.note && had.on == d.on) {
                // What it changes is under another id now.
                self.drafts.push(Draft { id: self.fresh(), of: None, ..d });
            }
        }
    }

    /// An id that none of them has.
    fn fresh(&self) -> String {
        let used = |id: &str| self.comments.iter().any(|c| c.id == id) || self.drafts.iter().any(|d| d.id == id);
        (1..).map(|n: u32| format!("c{n}")).find(|id| !used(id)).unwrap_or_default()
    }

    pub fn draft(&self, id: &str) -> Option<&Draft> {
        self.drafts.iter().find(|d| d.id == id)
    }

    pub fn write(&mut self, id: &str, note: &str) {
        if let Some(d) = self.drafts.iter_mut().find(|d| d.id == id) {
            note.clone_into(&mut d.note);
        }
    }

    /// The draft of a new comment on `on`: the one that is there already, with these lines.
    pub fn open(&mut self, on: Lines) -> String {
        if let Some(d) = self.drafts.iter_mut().find(|d| d.of.is_none() && d.on.same_spot(&on)) {
            d.on = on;
            return d.id.clone();
        }
        let id = self.fresh();
        self.drafts.push(Draft { id: id.clone(), of: None, note: String::new(), on });
        id
    }

    /// The draft of a change to a comment.
    pub fn edit(&mut self, comment: &str) -> Option<String> {
        if let Some(d) = self.drafts.iter().find(|d| d.of.as_deref() == Some(comment)) {
            return Some(d.id.clone());
        }
        let c = self.comments.iter().find(|c| c.id == comment)?.clone();
        let id = self.fresh();
        self.drafts.push(Draft { id: id.clone(), of: Some(c.id), note: c.note, on: c.on });
        Some(id)
    }

    /// Makes a comment of a draft that says something.
    pub fn add(&mut self, id: &str) -> bool {
        let Some(i) = self.drafts.iter().position(|d| d.id == id && !d.note.trim().is_empty()) else { return false };
        let d = self.drafts.remove(i);
        let comment = Comment { id: d.of.clone().unwrap_or(d.id), note: d.note.trim().to_owned(), on: d.on };
        match self.comments.iter_mut().find(|c| Some(&c.id) == d.of.as_ref()) {
            Some(had) => *had = comment,
            None => self.comments.push(comment),
        }
        true
    }

    pub fn drop_draft(&mut self, id: &str) {
        self.drafts.retain(|d| d.id != id);
    }

    /// Takes away the comments of these ids, and what was changed of them.
    pub fn remove(&mut self, ids: &[String]) {
        self.comments.retain(|c| !ids.contains(&c.id));
        self.drafts.retain(|d| d.of.as_ref().is_none_or(|of| !ids.contains(of)));
    }

    /// Takes away the comments that were sent, as they were then: one that was changed since stays.
    pub fn sent(&mut self, sent: &[Comment]) {
        let gone: Vec<String> = self.comments.iter().filter(|c| sent.contains(c)).map(|c| c.id.clone()).collect();
        self.remove(&gone);
    }

    /// The comments being written that are new ones.
    pub fn unfinished(&self) -> impl Iterator<Item = &Draft> {
        self.drafts.iter().filter(|d| d.of.is_none())
    }
}

/// `comments` as a message to the agent.
pub fn message(comments: &[Comment]) -> String {
    let longest = |line: &str| line.split(|c| c != '`').map(str::len).max().unwrap_or(0);
    let parts = comments.iter().map(|c| {
        let ticks = "`".repeat(c.on.lines.iter().map(|l| longest(l) + 1).max().unwrap_or(0).max(3));
        format!("**{}**, {} ({}):\n{ticks}diff\n{}\n{ticks}\n{}", c.on.path, c.on.range(), c.on.source, c.on.lines.join("\n"), c.note.trim())
    });
    let parts = parts.collect::<Vec<_>>().join("\n\n");
    match comments.len() {
        0 => String::new(),
        1 => format!("A comment on the diff:\n\n{parts}"),
        n => format!("{} on the diff:\n\n{parts}", plural(n, "comment")),
    }
}

/// What is typed, with the comments after it.
pub fn with_comments(text: &str, comments: &[Comment]) -> String {
    let said = [text.trim().to_owned(), message(comments)];
    said.into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join("\n\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(sign: char, text: &str, old: u32, new: u32, hunk: usize) -> Line<'_> {
        let header = ["@@ -1,2 +1,2 @@", "@@ -9 +9 @@ fn main"][hunk];
        Line { sign, text, old: Some(old), new: Some(new), no_newline: false, hunk: (hunk, header) }
    }

    fn on(path: &str, picked: &[Line]) -> Lines {
        Lines::of("branch", "the branch's changes", path, picked.iter().copied()).expect("lines")
    }

    #[test]
    fn the_picked_lines_say_where_they_are() {
        let l = on("a.rs", &[line('-', "old", 3, 0, 0), line('+', "new", 0, 3, 0), line(' ', "same", 9, 10, 1)]);
        assert_eq!((l.range().as_str(), l.at), ("lines 3–10", At { side: Side::New, line: 10 }));
        assert_eq!(l.lines, ["-old", "+new", "@@ -9 +9 @@ fn main", " same"]);
        let gone = on("a.rs", &[line('-', "old", 3, 0, 0)]);
        assert_eq!((gone.range().as_str(), gone.at), ("removed line 3", At { side: Side::Old, line: 3 }));
        assert_eq!(Lines::of("branch", "", "a.rs", []), None);
    }

    #[test]
    fn a_comment_is_written_changed_and_taken_away() {
        let mut r = Review::default();
        let first = r.open(on("a.rs", &[line('+', "new", 0, 3, 0)]));
        assert_eq!(r.open(on("a.rs", &[line(' ', "more", 2, 2, 0), line('+', "new", 0, 3, 0)])), first, "one draft for a line");
        assert_eq!(r.draft(&first).map(|d| d.on.start), Some(2));
        assert!(!r.add(&first), "it says nothing");
        r.write(&first, " Why? ");
        assert!(r.add(&first) && r.drafts.is_empty());
        assert_eq!(r.comments[0].note, "Why?");
        let change = r.edit(&first).expect("a draft");
        assert_eq!(r.edit(&first), Some(change.clone()));
        assert_eq!(r.unfinished().count(), 0);
        r.write(&change, "How?");
        assert!(r.add(&change));
        assert_eq!((r.comments.len(), r.comments[0].note.as_str(), r.comments[0].id == first), (1, "How?", true));
        r.edit(&first);
        r.remove(&[first]);
        assert!(r.is_empty());
        assert_eq!(r.edit("gone"), None);
    }

    #[test]
    fn what_was_changed_while_it_was_sent_stays() {
        let mut r = Review::default();
        for (path, note) in [("a.rs", "One"), ("b.rs", "Two")] {
            let id = r.open(on(path, &[line('+', "new", 0, 3, 0)]));
            r.write(&id, note);
            r.add(&id);
        }
        let sent = r.comments.clone();
        r.comments[1].note = "Two, and more".into();
        r.sent(&sent);
        assert_eq!(r.comments.iter().map(|c| c.note.as_str()).collect::<Vec<_>>(), ["Two, and more"]);
    }

    #[test]
    fn the_message_quotes_the_lines_in_a_fence_they_cannot_end() {
        let c = |path: &str, text: &str| Comment { id: path.into(), note: "Fix it".into(), on: on(path, &[line('+', text, 0, 3, 0)]) };
        assert_eq!(message(&[c("a.rs", "x")]), "A comment on the diff:\n\n**a.rs**, line 3 (the branch's changes):\n```diff\n+x\n```\nFix it");
        let two = message(&[c("a.rs", "x"), c("b.md", "````js")]);
        assert!(two.starts_with("2 comments on the diff:\n\n**a.rs**") && two.contains("`````diff\n+````js\n`````\n"), "{two}");
        assert_eq!(with_comments(" Also this ", &[]), "Also this");
        assert!(with_comments("Also this", &[c("a.rs", "x")]).starts_with("Also this\n\nA comment"));
    }

    #[test]
    fn it_is_kept_as_the_web_app_keeps_it() {
        let mut r = Review::default();
        let id = r.open(on("a.rs", &[line('+', "new", 0, 3, 0)]));
        r.write(&id, "Why?");
        r.add(&id);
        r.edit(&id);
        let kept = serde_json::to_value(&r).expect("json");
        assert_eq!(
            (&kept["comments"][0]["where"], &kept["drafts"][0]["of"], &kept["comments"][0]["at"]["side"]),
            (&"branch".into(), &"c1".into(), &"new".into())
        );
        assert_eq!(serde_json::from_value::<Review>(kept).expect("a review"), r);
    }
}
